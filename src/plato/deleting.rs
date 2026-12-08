//! 刪除書：從 Plato 的書庫資料拿掉，並刪掉書檔、閱讀紀錄、縮圖與手寫筆跡圖層（直接刪除，不留副本）。
//!
//! 先寫書庫資料、成功後才刪檔案：書庫資料寫不進去時什麼都不刪；刪檔案失敗時書庫裡已經沒有這本書，
//! 留下的書檔下次拔掉 USB 時會被 Plato 當成新書匯入，訊息會列出沒刪掉的檔案。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::database::{Book, INK_DIR, THUMBNAILS_DIR};
use super::states::state_path;
use super::store::Library;
use crate::device::layout::sidecar;
use crate::problem::{Outcome, Problem};

/// 刪除成功後的提醒（CLI 與視窗共用）
pub const DELETED_NOTICE: &str = "刪除完成，退出 USB 後 Plato 的書庫就不會再出現這些書。";

/// 手寫筆跡圖層換了原檔時留下的舊圖層（Plato 擴充版的 `ink.rs`）
const OLD_INK_SUFFIX: &str = ".old";

/// 一本要刪的書與它在 Kobo 上的檔案（只列出存在的）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deletion {
    pub book: Book,
    pub files: Vec<PathBuf>,
}

fn ink_layer(home: &Path, book_path: &str) -> PathBuf {
    let book = home.join(book_path);
    let name = book.file_name().unwrap_or_default().to_string_lossy().into_owned();
    book.parent().unwrap_or(home).join(INK_DIR).join(format!("{name}.json"))
}

/// 一本書在 Kobo 上的所有檔案（不管存不存在）
pub fn book_files(home: &Path, book: &Book) -> Vec<PathBuf> {
    let ink = ink_layer(home, &book.path);
    vec![
        home.join(&book.path),
        state_path(home, &book.id),
        home.join(THUMBNAILS_DIR).join(format!("{}.png", book.id)),
        sidecar(&ink, OLD_INK_SUFFIX),
        ink,
    ]
}

/// 規劃刪除；識別碼不在書庫裡時回傳原因，同一本書只刪一次
pub fn plan_deletion(library: &Library, ids: &[String]) -> Result<Vec<Deletion>, String> {
    let mut plan: Vec<Deletion> = Vec::new();
    for id in ids {
        let book = library.database.book(id).ok_or_else(|| format!("書庫裡沒有 {id}"))?;
        if plan.iter().any(|deletion| deletion.book.id == book.id) {
            continue;
        }
        let files = book_files(&library.home, &book).into_iter().filter(|path| path.exists()).collect();
        plan.push(Deletion { book, files });
    }
    Ok(plan)
}

/// 刪除計畫的文字（dry-run 與 --apply 相同）
pub fn deletion_lines(plan: &[Deletion], home: &Path, applied: bool) -> Vec<String> {
    let verb = if applied { "已刪除" } else { "將刪除" };
    let mut lines = Vec::new();
    for deletion in plan {
        let title = if deletion.book.title.is_empty() { &deletion.book.path } else { &deletion.book.title };
        lines.push(format!("{verb}「{title}」（{}）", deletion.book.path));
        for path in &deletion.files {
            lines.push(format!("  {}", path.strip_prefix(home).unwrap_or(path).display()));
        }
    }
    if !applied && !plan.is_empty() {
        lines.push("（直接刪除，不留副本；書庫資料寫入前會備份）".to_owned());
    }
    lines
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        // FAT 上刪掉主檔時 macOS 會連帶刪掉 `._` 檔；已經不在的檔案不算失敗
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// 從書庫資料拿掉這些書（經 [`Library::write`]，備份放在 backups），再刪檔案
pub fn apply_deletion(library: &Library, plan: &[Deletion], backups: &Path) -> Outcome {
    library.write(backups, |database| {
        for deletion in plan {
            database.remove(&deletion.book.id).ok_or_else(|| format!("書庫裡沒有 {}", deletion.book.id))?;
        }
        Ok(())
    })?;
    let failures: Vec<String> = plan
        .iter()
        .flat_map(|deletion| &deletion.files)
        .filter_map(|path| remove_file(path).err().map(|error| format!("  {}：{error}", path.display())))
        .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Problem::Fatal(format!("書已從書庫資料拿掉，但這些檔案沒刪掉，請手動刪除：\n{}", failures.join("\n"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plato::database::METADATA_FILE;
    use crate::plato::store::open;

    const SAMPLE: &str = r#"{
  "00000000000000AA": {"title": "星海旅人", "file": {"path": "Books/星海旅人.pdf", "kind": "pdf", "size": 3}, "added": "2026-11-01 08:00:00"},
  "00000000000000BB": {"file": {"path": "Books/講義.pdf", "kind": "pdf", "size": 3}, "added": "2026-11-02 08:00:00"}
}"#;

    #[test]
    fn plan_lists_existing_files_only() {
        let volume = tempfile::tempdir().unwrap();
        let home = volume.path();
        fs::create_dir_all(home.join("Books/.ink")).unwrap();
        fs::create_dir_all(home.join(".reading-states")).unwrap();
        fs::write(home.join(METADATA_FILE), SAMPLE).unwrap();
        fs::write(home.join("Books/星海旅人.pdf"), b"pdf").unwrap();
        fs::write(home.join(".reading-states/00000000000000AA.json"), b"{}").unwrap();
        fs::write(home.join("Books/.ink/星海旅人.pdf.json"), b"{}").unwrap();
        let library = open(home).unwrap();

        let ids = ["00000000000000AA".to_owned(), "00000000000000AA".to_owned()];
        let plan = plan_deletion(&library, &ids).unwrap();
        assert_eq!(plan.len(), 1, "同一本只刪一次");
        assert_eq!(
            deletion_lines(&plan, home, false),
            [
                "將刪除「星海旅人」（Books/星海旅人.pdf）",
                "  Books/星海旅人.pdf",
                "  .reading-states/00000000000000AA.json",
                "  Books/.ink/星海旅人.pdf.json",
                "（直接刪除，不留副本；書庫資料寫入前會備份）",
            ]
        );
        assert!(plan_deletion(&library, &["FFFF".to_owned()]).unwrap_err().contains("書庫裡沒有"));

        let backups = tempfile::tempdir().unwrap();
        apply_deletion(&library, &plan, backups.path()).unwrap();
        let after = open(home).unwrap();
        assert_eq!(
            after.database.books().iter().map(|book| book.id.as_str()).collect::<Vec<_>>(),
            ["00000000000000BB"]
        );
        assert!(plan[0].files.iter().all(|path| !path.exists()), "檔案都刪掉了");
        assert!(home.join("Books/.ink").is_dir(), "只刪檔案，不刪資料夾");
    }
}
