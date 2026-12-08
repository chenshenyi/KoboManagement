//! 已經在 Kobo 上的 PDF 直接最佳化（跟匯入時的「PDF 最佳化」相同，`import::pdf`）。
//!
//! 換書檔走跟改寫 epub 封面同一套保護（`covers::book::store::BookWriter`：原書檔備份到 `backups/books/`、
//! 預覽後被改過就拒絕、暫存檔換回、寫後比對、失敗換回）。書檔換過之後 Plato 給的識別碼（修改時間＋大小）會變，
//! 所以接著把書庫資料與閱讀紀錄搬到新的識別碼、刪掉舊縮圖讓 Plato 重畫（跟 Plato 自己發現識別碼變了時一樣）；不搬的話 Plato 會當成同路徑的新檔，重新從書檔讀書籍資料，
//! 蓋掉改過的標題與分類。手寫筆跡圖層以檔名對應、記的是原檔的座標（最佳化後的 PDF 每頁記著對應原檔的範圍），不用改。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::Timestamp;

use super::database::{Book, EPOCH_FILE, THUMBNAILS_DIR, fingerprint};
use super::states::state_path;
use super::store::Library;
use crate::covers::book::store::{BookWriter, Digest, PDF_SUFFIX, Replacement, content_digest};
use crate::device::database::fault::faults_from_environment;
use crate::device::report::format_size;
use crate::import::pdf::{OptimizedPdf, is_optimized, optimize_pdf_bytes};
use crate::paths::backups_dir;
use crate::paths::migration::require_migrated;
use crate::problem::{Outcome, Problem};

const PDF_KIND: &str = "pdf";
/// 書檔備份資料夾的識別：跟 Kobo 原廠的 `ContentID` 分開
const BACKUP_KEY_PREFIX: &str = "plato:";
pub const OPTIMIZE_NOTICE: &str =
    "最佳化後每頁是一張灰階圖：不能選字、搜尋，PDF 的目錄不會帶過去；原書檔備份在 backups/books/。";

/// 要最佳化的一本書：預覽時讀到的內容與雜湊
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Optimization {
    pub book: Book,
    pub path: PathBuf,
    before: Digest,
    content: Vec<u8>,
}

/// 規劃最佳化；不是 PDF、已經最佳化過、讀不到書檔時回傳原因。同一本書只做一次
pub fn plan_optimization(library: &Library, ids: &[String]) -> Outcome<Vec<Optimization>> {
    plan(library, ids, false).map(|(plan, _)| plan)
}

/// 同 [`plan_optimization`]，但已經最佳化過的書不算錯誤，略過並另外回傳（視窗一次勾選所有 PDF 時用）
pub fn plan_optimization_skipping_done(library: &Library, ids: &[String]) -> Outcome<(Vec<Optimization>, Vec<Book>)> {
    plan(library, ids, true)
}

fn plan(library: &Library, ids: &[String], skip_done: bool) -> Outcome<(Vec<Optimization>, Vec<Book>)> {
    if !library.home.join(EPOCH_FILE).exists() {
        return Err(Problem::Fatal(format!("書庫裡沒有 {EPOCH_FILE}：先在 Kobo 上開一次 Plato，讓它建立書庫")));
    }
    let mut plan: Vec<Optimization> = Vec::new();
    let mut done = Vec::new();
    for id in ids {
        let book = library.database.book(id).ok_or_else(|| Problem::Usage(format!("書庫裡沒有 {id}")))?;
        if plan.iter().any(|optimization| optimization.book.id == book.id) {
            continue;
        }
        if book.kind != PDF_KIND {
            return Err(Problem::Usage(format!("「{}」不是 PDF，只有 PDF 能最佳化", book.path)));
        }
        let path = library.home.join(&book.path);
        let content = fs::read(&path).map_err(|error| Problem::Fatal(format!("讀取 {}：{error}", path.display())))?;
        if is_optimized(&content) {
            if skip_done {
                done.push(book);
                continue;
            }
            return Err(Problem::Usage(format!("「{}」已經最佳化過", book.path)));
        }
        plan.push(Optimization { before: content_digest(&content), book, path, content });
    }
    Ok((plan, done))
}

/// 略過的書（已經最佳化過）
pub fn skipped_lines(done: &[Book]) -> Vec<String> {
    done.iter().map(|book| format!("略過「{}」：已經最佳化過", display_title(book))).collect()
}

fn display_title(book: &Book) -> &str {
    if book.title.is_empty() { &book.path } else { &book.title }
}

/// 動作清單（dry-run 與 --apply 相同）
pub fn optimization_lines(plan: &[Optimization], applied: bool) -> Vec<String> {
    let verb = if applied { "已最佳化" } else { "將最佳化" };
    plan.iter()
        .map(|optimization| {
            let book = &optimization.book;
            format!("{verb}「{}」（{}）", display_title(book), book.path)
        })
        .collect()
}

/// 每本書最佳化前後的大小
pub fn size_lines(results: &[(Book, OptimizedPdf)]) -> Vec<String> {
    results
        .iter()
        .map(|(book, optimized)| {
            format!(
                "  {}：{} 頁，{} → {}",
                book.path,
                optimized.pages,
                format_size(optimized.source_bytes),
                format_size(optimized.output_bytes)
            )
        })
        .collect()
}

/// Plato 算識別碼用的修改時間：距 `.fat32-epoch` 修改時間的秒數（早於它時取差的絕對值，跟 Plato 一樣）
fn seconds_since_epoch(modified: SystemTime, epoch: SystemTime) -> u64 {
    modified.duration_since(epoch).map_or_else(|early| early.duration().as_secs(), |late| late.as_secs())
}

fn file_id(home: &Path, path: &Path) -> io::Result<(String, u64)> {
    let epoch = fs::metadata(home.join(EPOCH_FILE))?.modified()?;
    let metadata = fs::metadata(path)?;
    Ok((fingerprint(seconds_since_epoch(metadata.modified()?, epoch), metadata.len()), metadata.len()))
}

/// 已換過書檔的一本：舊識別碼、新識別碼與大小
struct Rekey {
    id: String,
    new_id: String,
    size: u64,
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// 閱讀紀錄搬到新的識別碼、刪掉舊縮圖；回傳沒做成的
fn move_sidecars(home: &Path, rekeys: &[Rekey]) -> Vec<String> {
    let mut failures = Vec::new();
    for rekey in rekeys {
        let (state, new_state) = (state_path(home, &rekey.id), state_path(home, &rekey.new_id));
        if let Err(error) = ignore_missing(fs::rename(&state, &new_state)) {
            failures.push(format!("  {} → {}：{error}", state.display(), new_state.display()));
        }
        let thumbnail = home.join(THUMBNAILS_DIR).join(format!("{}.png", rekey.id));
        if let Err(error) = ignore_missing(fs::remove_file(&thumbnail)) {
            failures.push(format!("  {}：{error}", thumbnail.display()));
        }
    }
    failures
}

/// 依序最佳化並換掉書檔，最後把換過的書一次搬到新的識別碼（書庫資料的備份放在 backups）。
/// 中途有一本失敗時，已換過的照樣搬，再回報失敗
pub fn apply_optimization(
    library: &Library,
    plan: &[Optimization],
    backups: &Path,
) -> Outcome<Vec<(Book, OptimizedPdf)>> {
    require_migrated()?;
    let writer = BookWriter {
        backup_root: backups_dir()?,
        now: Timestamp::now(),
        faults: faults_from_environment(),
        suffix: PDF_SUFFIX,
    };
    let mut results = Vec::new();
    let mut rekeys = Vec::new();
    let mut failure = None;
    for optimization in plan {
        let replaced =
            optimize_pdf_bytes(optimization.content.clone(), &optimization.path).and_then(|(output, info)| {
                let change = Replacement { book: &optimization.path, before: &optimization.before, content: &output };
                writer.write(&format!("{BACKUP_KEY_PREFIX}{}", optimization.book.path), change).map(|_| info)
            });
        let identified = replaced.and_then(|info| {
            let (new_id, size) = file_id(&library.home, &optimization.path).map_err(|error| {
                Problem::Fatal(format!(
                    "書檔已最佳化，但讀不到 {} 的修改時間：{error}。拔掉 USB 後 Plato 會把它當成新檔、重新讀取書籍資料",
                    optimization.path.display()
                ))
            })?;
            Ok((info, new_id, size))
        });
        match identified {
            Ok((info, new_id, size)) => {
                rekeys.push(Rekey { id: optimization.book.id.clone(), new_id, size });
                results.push((optimization.book.clone(), info));
            }
            Err(problem) => {
                failure = Some(problem);
                break;
            }
        }
    }
    library.write(backups, |database| {
        rekeys.iter().try_for_each(|rekey| database.rekey(&rekey.id, &rekey.new_id, rekey.size))
    })?;
    let unmoved = move_sidecars(&library.home, &rekeys);
    if let Some(problem) = failure {
        return Err(problem);
    }
    if !unmoved.is_empty() {
        return Err(Problem::Fatal(format!(
            "書檔已最佳化，但這些閱讀紀錄沒搬到新的識別碼（Plato 會當成沒讀過）或舊縮圖沒刪掉：\n{}",
            unmoved.join("\n")
        )));
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn seconds_are_distance_from_the_epoch_either_way() {
        let epoch = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        assert_eq!(seconds_since_epoch(epoch + Duration::from_secs(5), epoch), 5);
        assert_eq!(seconds_since_epoch(epoch - Duration::from_secs(5), epoch), 5);
    }
}
