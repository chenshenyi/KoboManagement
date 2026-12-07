//! 改寫 epub／kepub 書檔裡的封面圖：這是這個工具「不改書檔」的唯一例外，每次都要明確選擇
//! （CLI 的 `cover set --book-file`、視窗的勾選加確認），預設只換封面快取。
//!
//! 只處理側載（含 Google Drive 下載）、沒有 DRM 的書：有 `META-INF/encryption.xml`（含字型混淆）或 `rights.xml` 一律拒絕。
//! 已宣告封面（EPUB2 的 `meta name="cover"` 與 EPUB3 的 `cover-image` 都算）時，只換書檔裡找得到的 JPEG／PNG 封面：
//! 新圖轉成原本的格式寫回原本的路徑，OPF、`dc:identifier`、其他項目都不動（`archive`）；宣告了卻找不到就拒絕。
//! 完全沒宣告時（例：kaf-cli 沒帶 `-cover` 轉出的書）新增一張 JPEG 放在 OPF 同層，OPF 只插入兩行（`package::plan_added_cover`），
//! 新圖接在 zip 最後。檔名不變，ContentID 也不變。
//! 規劃時就在記憶體裡做好新檔並驗證（能解析、只有封面項與 OPF 變、mimetype 第一且不壓縮、OPF 可解析、封面項在），
//! 寫入與還原見 `store`。資料庫不動；未在真機驗證。

pub mod archive;
pub mod package;
pub mod store;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::Timestamp;

use self::archive::{Archive, MAX_ARCHIVE_BYTES, verify_rewrite};
use self::package::{CoverItem, cover_items, plan_added_cover, protection};
use self::store::{
    BOOK_BACKUPS_KEPT, BOOKS_BACKUP_DIR, BookWriter, Digest, EPUB_SUFFIX, OriginalBackup, Replacement,
    book_backup_directory, content_digest, original_backup,
};
use super::Size;
use super::rendering::{SourceImage, encode_book_cover};
use crate::device::database::backup_directory;
use crate::device::database::digest;
use crate::device::database::fault::faults_from_environment;
use crate::device::layout::relative_path;
use crate::device::library::{Book, BookFormat};
use crate::device::report::format_size;
use crate::edits::lookup::book_label;
use crate::paths::backups_label;
use crate::paths::migration::require_migrated;
use crate::problem::{Outcome, Problem};

const DRIVE_FOLDER: &str = ".kobo/google_drive/";
pub const BOOK_FILE_NOTICE: &str =
    "改寫書檔是這個工具唯一會改書檔的功能；改寫前會備份原書檔，可以用「還原原書檔」換回。";
pub const BOOK_DATABASE_NOTICE: &str = "改寫書檔裡的封面時資料庫不動。";
pub const ASPECT_NOTICE: &str = "新封面的長寬比跟原封面不同時，書裡的封面頁可能變形或留白。";
pub const DRIVE_NOTICE: &str =
    "這本是 Google Drive 下載的書：Drive 重新同步或重新下載時，可能被雲端的原檔蓋回，或被 Kobo 當成新書。";

/// 不能改寫書檔的原因；可以時是 None
pub fn book_refusal(book: &Book) -> Option<&'static str> {
    super::refusal(book).or(match book.format {
        BookFormat::Epub | BookFormat::Kepub => None,
        BookFormat::Pdf | BookFormat::Other => Some("只能改寫 epub、kepub 書檔裡的封面（PDF 只換封面快取）"),
    })
}

pub fn is_drive_book(book: &Book) -> bool {
    relative_path(&book.content_id).is_some_and(|relative| relative.starts_with(DRIVE_FOLDER))
}

fn book_path(volume: &Path, book: &Book) -> Outcome<PathBuf> {
    relative_path(&book.content_id)
        .map(|relative| volume.join(relative))
        .ok_or_else(|| Problem::Fatal(format!("{}：書城的書不能改寫", book_label(book))))
}

/// 書檔裡換掉的一張封面圖
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacedCover {
    pub item: CoverItem,
    /// 書檔原本沒有宣告封面、這次新增的
    pub added: bool,
    pub size: Size,
    pub bytes: u64,
}

/// 改寫書檔的計畫：新檔已在記憶體做好、驗證過
#[derive(Debug, Clone)]
pub struct BookPlan {
    pub book: Book,
    pub path: PathBuf,
    /// 規劃時讀到的書檔的雜湊；寫入前 Kobo 上的書檔必須還是這樣
    before: Digest,
    pub original_bytes: u64,
    rewritten: Vec<u8>,
    pub covers: Vec<ReplacedCover>,
}

fn byte_count(content: &[u8]) -> u64 {
    u64::try_from(content.len()).unwrap_or(u64::MAX)
}

fn read_book(path: &Path) -> Result<Vec<u8>, String> {
    let size = fs::metadata(path).map_err(|error| format!("讀取 {}：{error}", path.display()))?.len();
    if size > MAX_ARCHIVE_BYTES {
        return Err(format!("書檔太大（{}，上限 {}），不改寫", format_size(size), format_size(MAX_ARCHIVE_BYTES)));
    }
    fs::read(path).map_err(|error| format!("讀取 {}：{error}", path.display()))
}

/// 讀書檔、找封面、在記憶體裡做好新檔並驗證
fn rewrite(original: Vec<u8>, source: &SourceImage) -> Result<(Vec<u8>, Vec<ReplacedCover>), String> {
    let archive = Archive::parse(original)?;
    if let Some(reason) = protection(&archive) {
        return Err(reason.to_owned());
    }
    if !archive.mimetype_first() {
        return Err("書檔的第一個項目不是不壓縮的 mimetype，不改寫".to_owned());
    }
    let mut items = cover_items(&archive)?;
    let mut replacements = BTreeMap::new();
    let mut additions = Vec::new();
    let mut covers = Vec::new();
    if items.is_empty() {
        let added = plan_added_cover(&archive)?;
        let (size, bytes) = encode_book_cover(source, added.item.format)?;
        covers.push(ReplacedCover { size, bytes: byte_count(&bytes), item: added.item.clone(), added: true });
        replacements.insert(added.opf_path, added.opf);
        additions.push((added.item.path.clone(), bytes));
        items.push(added.item);
    } else {
        for item in items.iter().cloned() {
            let (size, bytes) = encode_book_cover(source, item.format)?;
            covers.push(ReplacedCover { size, bytes: byte_count(&bytes), item: item.clone(), added: false });
            replacements.insert(item.path, bytes);
        }
    }
    let rewritten = Archive::parse(archive.rewrite(&replacements, &additions)?)
        .map_err(|reason| format!("改寫後的書檔解析不了：{reason}"))?;
    verify_rewrite(&archive, &rewritten, &replacements, &additions)?;
    if cover_items(&rewritten)? != items {
        return Err("改寫後書檔裡的封面項目跟預期不同".to_owned());
    }
    Ok((rewritten.into_bytes(), covers))
}

/// 不能改寫（書城、PDF、DRM、沒有封面、格式不支援）時失敗，Kobo 沒被改動
pub fn plan_book(volume: &Path, book: &Book, source: &SourceImage) -> Outcome<BookPlan> {
    let label = book_label(book);
    if let Some(reason) = book_refusal(book) {
        return Err(Problem::Fatal(format!("{label}：{reason}")));
    }
    let path = book_path(volume, book)?;
    let original = read_book(&path).map_err(|reason| Problem::Fatal(format!("{label}：{reason}")))?;
    let before = content_digest(&original);
    let original_bytes = byte_count(&original);
    let (rewritten, covers) =
        rewrite(original, source).map_err(|reason| Problem::Fatal(format!("{label}：{reason}")))?;
    Ok(BookPlan { book: book.clone(), path, before, original_bytes, rewritten, covers })
}

fn relative_label(book: &Book) -> String {
    relative_path(&book.content_id).unwrap_or_default().to_owned()
}

fn book_notices(book: &Book) -> Vec<String> {
    let mut lines = vec![
        format!("注意：{BOOK_FILE_NOTICE}"),
        format!("注意：{ASPECT_NOTICE}"),
        format!("注意：{BOOK_DATABASE_NOTICE}"),
    ];
    if is_drive_book(book) {
        lines.push(format!("注意：{DRIVE_NOTICE}"));
    }
    lines
}

pub fn book_plan_lines(plan: &BookPlan, apply: bool) -> Vec<String> {
    let mut lines = vec![format!(
        "{}：{}（檔名不變，{} → {}）",
        if apply { "已改寫書檔裡的封面" } else { "將改寫書檔裡的封面" },
        relative_label(&plan.book),
        format_size(plan.original_bytes),
        format_size(byte_count(&plan.rewritten))
    )];
    for cover in &plan.covers {
        if cover.added {
            lines.push(format!(
                "  新增 {}（{}，{}）：書檔原本沒有宣告封面，OPF 只插入 manifest 與 metadata 各一行；\
                 新封面只在 OPF 宣告，書裡不會多一頁封面",
                cover.item.path,
                cover.item.format.label(),
                cover.size
            ));
        } else {
            lines.push(format!("  {}（{}）→ {}", cover.item.path, cover.item.format.label(), cover.size));
        }
    }
    lines.push(format!(
        "{}書檔備份到 {}（最初的原書檔永遠保留，之後的版本留最近 {BOOK_BACKUPS_KEPT} 份）",
        if apply { "已把改寫前的" } else { "改寫前把" },
        backups_label(BOOKS_BACKUP_DIR)
    ));
    lines.extend(book_notices(&plan.book));
    lines
}

fn writer() -> Outcome<BookWriter> {
    require_migrated()?;
    Ok(BookWriter {
        backup_root: backup_directory()?,
        now: Timestamp::now(),
        faults: faults_from_environment(),
        suffix: EPUB_SUFFIX,
    })
}

/// 寫入書檔（CLI 與視窗共用）；成功時回傳備份位置
pub fn apply_book(plan: &BookPlan) -> Outcome<PathBuf> {
    apply_book_with(&writer()?, plan)
}

pub fn apply_book_with(writer: &BookWriter, plan: &BookPlan) -> Outcome<PathBuf> {
    let change = Replacement { book: &plan.path, before: &plan.before, content: &plan.rewritten };
    writer.write(&plan.book.content_id, change)
}

/// 可以還原的原書檔：有原書檔備份、Kobo 上的書是這個工具最近一次寫的那份。沒有備份時不讀書檔（讀書檔要算整本的雜湊）
pub fn restorable_backup(volume: &Path, backup_root: &Path, book: &Book) -> Option<OriginalBackup> {
    let original =
        original_backup(&book_backup_directory(backup_root, &book.content_id), &book.content_id, EPUB_SUFFIX)?;
    let current = digest(&book_path(volume, book).ok()?).ok()?;
    original.written_by_us(&current).then_some(original)
}

/// 有最初的原書檔備份（只看備份資料夾，不讀書檔；能不能還原要等 [`plan_book_restore`] 算過雜湊才知道）
pub fn has_original_backup(backup_root: &Path, book: &Book) -> bool {
    original_backup(&book_backup_directory(backup_root, &book.content_id), &book.content_id, EPUB_SUFFIX).is_some()
}

/// 還原原書檔的計畫：一律回到最初的原書檔
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookRestorePlan {
    pub book: Book,
    pub path: PathBuf,
    pub original: OriginalBackup,
}

pub fn plan_book_restore(volume: &Path, backup_root: &Path, book: &Book) -> Outcome<BookRestorePlan> {
    let label = book_label(book);
    let path = book_path(volume, book)?;
    let directory = book_backup_directory(backup_root, &book.content_id);
    if original_backup(&directory, &book.content_id, EPUB_SUFFIX).is_none() {
        return Err(Problem::Fatal(format!("{label}：沒有原書檔的備份（還沒改寫過書檔）")));
    }
    let original = restorable_backup(volume, backup_root, book).ok_or_else(|| {
        Problem::Refused(format!(
            "{label}：Kobo 上的書檔不是這個工具最近一次改寫的那份（已經還原過，或被重新下載、換過），不還原。備份在 {}。",
            directory.display()
        ))
    })?;
    Ok(BookRestorePlan { book: book.clone(), path, original })
}

pub fn book_restore_lines(plan: &BookRestorePlan, apply: bool) -> Vec<String> {
    vec![
        format!(
            "{}：{}",
            if apply {
                "已把書檔換回最初的原書檔"
            } else {
                "將把書檔換回最初的原書檔（第一次改寫前的樣子）"
            },
            relative_label(&plan.book)
        ),
        format!("  原書檔備份：{}", plan.original.path.display()),
        "封面快取另外用 cover restore（視窗的「還原原封面」）換回。".to_owned(),
    ]
}

pub fn apply_book_restore(plan: &BookRestorePlan) -> Outcome {
    writer()?.restore(&plan.original, &plan.path)
}
