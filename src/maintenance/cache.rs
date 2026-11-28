//! 清掉 Kobo 資料庫裡「顯示未下載」的本地快取：Google Drive 清單與書城書的紀錄、封面。
//!
//! 只刪 Kobo 上的紀錄；Drive 或 Kobo 帳號裡還在的話，下次同步可能再出現。

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{Transaction, params};

use crate::device::database::write_database;
use crate::device::layout::relative_path;
use crate::device::library::{Book, Library, drive_content_id, is_downloaded_sql};
use crate::maintenance::junk::walk_files;
use crate::problem::{Outcome, Problem};

const COVERS_DIR: &str = ".kobo-images";
/// 封面檔名：`<ImageId> - N3_LIBRARY_FULL.parsed` 等
const COVER_SEPARATOR: &str = " - ";
const DELETE_DRIVE_ITEM_SQL: &str = "delete from GDriveItem where Path = ?";
const DELETE_CONTENT_SQL: &str = "delete from content where ContentID = ? or BookID = ?";
const DELETE_TABS_SQL: &str = "delete from volume_tabs where volumeId = ?";
const DELETE_MEMBERSHIPS_SQL: &str = "delete from ShelfContent where ContentId = ?";
/// 掃描後到寫入前，書可能已經在 Kobo 上下載了：寫入的交易裡用跟掃描相同的條件再確認一次
const STORE_DOWNLOADED_SQL: &str =
    concat!("select count(*) from content where ContentID = ? and ", is_downloaded_sql!());
const DRIVE_DOWNLOADED_SQL: &str = "select count(*) from content where ContentID = ?";
const NOTICE: &str = "只刪 Kobo 上的紀錄；Drive 或 Kobo 帳號裡還在的話，下次同步可能再出現";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachePlan {
    /// `GDriveItem.Path`（以 / 開頭）
    pub drive_paths: Vec<String>,
    pub store_books: Vec<Book>,
}

impl CachePlan {
    pub const fn is_empty(&self) -> bool {
        self.drive_paths.is_empty() && self.store_books.is_empty()
    }
}

pub fn plan_cache_cleanup(library: &Library) -> CachePlan {
    let drive_paths =
        library.drive_items.iter().filter(|item| !item.downloaded).map(|item| item.path.clone()).collect();
    let mut store_books: Vec<Book> = library
        .books
        .iter()
        .filter(|book| relative_path(&book.content_id).is_none() && !book.downloaded)
        .cloned()
        .collect();
    store_books.sort_by(|left, right| left.title.cmp(&right.title));
    CachePlan { drive_paths, store_books }
}

pub fn cache_lines(plan: &CachePlan, cover_count: usize, apply: bool) -> Vec<String> {
    if plan.is_empty() {
        return Vec::new();
    }
    let verb = if apply { "刪除" } else { "將刪除" };
    let mut lines = vec![format!("\n== 本地快取：顯示未下載的項目（{NOTICE}）")];
    if !plan.drive_paths.is_empty() {
        lines.push(format!("  {verb} Google Drive 清單 {} 筆：", plan.drive_paths.len()));
        lines.extend(plan.drive_paths.iter().map(|path| format!("    {}", path.strip_prefix('/').unwrap_or(path))));
    }
    if !plan.store_books.is_empty() {
        lines.push(format!("  {verb} 書城書紀錄 {} 本（含封面 {cover_count} 個檔）：", plan.store_books.len()));
        lines.extend(plan.store_books.iter().map(|book| format!("    {}", book.title)));
    }
    lines
}

pub fn is_cover_of(file_name: &str, image_ids: &HashSet<&str>) -> bool {
    file_name.split_once(COVER_SEPARATOR).is_some_and(|(image_id, _)| image_ids.contains(image_id))
}

pub fn cover_files(volume: &Path, books: &[Book]) -> Vec<PathBuf> {
    let image_ids: HashSet<&str> =
        books.iter().map(|book| book.image_id.as_str()).filter(|image_id| !image_id.is_empty()).collect();
    let covers = volume.join(COVERS_DIR);
    if image_ids.is_empty() || !covers.is_dir() {
        return Vec::new();
    }
    let mut files: Vec<PathBuf> = walk_files(&covers)
        .into_iter()
        .filter(|path| is_cover_of(&path.file_name().unwrap_or_default().to_string_lossy(), &image_ids))
        .collect();
    files.sort();
    files
}

/// 清快取的結果：備份位置，與在確認之後已經下載、所以沒刪的項目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheCleanup {
    pub backup: PathBuf,
    /// Drive 清單的路徑（以 / 開頭）
    pub downloaded_drive: Vec<String>,
    /// 書城書的標題
    pub downloaded_store: Vec<String>,
}

impl CacheCleanup {
    /// 有項目因為已下載而略過時的說明
    pub fn skipped_lines(&self) -> Vec<String> {
        let skipped: Vec<&str> = self
            .downloaded_drive
            .iter()
            .map(|path| path.strip_prefix('/').unwrap_or(path))
            .chain(self.downloaded_store.iter().map(String::as_str))
            .collect();
        if skipped.is_empty() {
            return Vec::new();
        }
        vec![format!("有 {} 筆在確認之後已經下載到 Kobo，沒有刪除：{}", skipped.len(), skipped.join("、"))]
    }
}

fn exists(transaction: &Transaction<'_>, sql: &str, content_id: &str) -> rusqlite::Result<bool> {
    transaction.query_row(sql, params![content_id], |row| row.get::<_, i64>(0)).map(|count| count > 0)
}

/// 計畫裡仍未下載的才刪；回傳已經下載、所以留下的（Drive 路徑、書城書）
fn delete_not_downloaded<'plan>(
    transaction: &Transaction<'_>,
    plan: &'plan CachePlan,
) -> rusqlite::Result<(Vec<String>, Vec<&'plan Book>)> {
    let mut downloaded_drive = Vec::new();
    let mut downloaded_store = Vec::new();
    for path in &plan.drive_paths {
        if exists(transaction, DRIVE_DOWNLOADED_SQL, &drive_content_id(path))? {
            downloaded_drive.push(path.clone());
        } else {
            transaction.execute(DELETE_DRIVE_ITEM_SQL, params![path])?;
        }
    }
    for book in &plan.store_books {
        if exists(transaction, STORE_DOWNLOADED_SQL, &book.content_id)? {
            downloaded_store.push(book);
            continue;
        }
        transaction.execute(DELETE_CONTENT_SQL, params![book.content_id, book.content_id])?;
        transaction.execute(DELETE_TABS_SQL, params![book.content_id])?;
        transaction.execute(DELETE_MEMBERSHIPS_SQL, params![book.content_id])?;
    }
    Ok((downloaded_drive, downloaded_store))
}

/// 在同一個交易內刪資料庫紀錄，成功後再刪封面。計畫是掃描當下算的，所以每一筆在交易裡再確認仍未下載才刪：
/// 書城書看 `IsDownloaded`，Drive 清單看對應的書是否已出現在 `content`；已下載的連同封面都留下
pub fn apply_cache_cleanup(database: &Path, plan: &CachePlan, covers: &[PathBuf]) -> Outcome<CacheCleanup> {
    let mut downloaded = (Vec::new(), Vec::new());
    let backup = write_database(database, |transaction| {
        downloaded = delete_not_downloaded(transaction, plan)?;
        Ok::<(), rusqlite::Error>(())
    })?;
    let (downloaded_drive, downloaded_store) = downloaded;
    let kept_images: HashSet<&str> =
        downloaded_store.iter().map(|book| book.image_id.as_str()).filter(|image_id| !image_id.is_empty()).collect();
    for cover in covers {
        if is_cover_of(&cover.file_name().unwrap_or_default().to_string_lossy(), &kept_images) {
            continue;
        }
        match fs::remove_file(cover) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(Problem::Fatal(format!("資料庫已更新，但刪除封面失敗：{error}")));
            }
            _ => {}
        }
    }
    let downloaded_store = downloaded_store.into_iter().map(|book| book.title.clone()).collect();
    Ok(CacheCleanup { backup, downloaded_drive, downloaded_store })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::library::{DriveItem, query_library};
    use crate::fixtures::{STORE_ID, TOUR_PDF, make_book, make_library, titled};

    const DOWNLOADED_STORE: &str = "f05d99ee-6816-4518-ac4e-70c7ccc5c78e";

    fn library() -> Library {
        Library {
            books: vec![
                make_book(TOUR_PDF),
                Book { downloaded: false, ..titled(STORE_ID, "茶道全書") },
                titled(DOWNLOADED_STORE, "香水"),
            ],
            drive_items: vec![
                DriveItem { path: "/春演-山谷之歌.pdf".to_owned(), downloaded: true },
                DriveItem { path: "/DS01/夢境.pdf".to_owned(), downloaded: false },
            ],
            ..make_library(&[], &[], &[])
        }
    }

    #[test]
    fn only_not_downloaded_items() {
        let plan = plan_cache_cleanup(&library());
        assert_eq!(plan.drive_paths, ["/DS01/夢境.pdf"]);
        assert_eq!(plan.store_books.iter().map(|book| book.content_id.as_str()).collect::<Vec<_>>(), [STORE_ID]);
        assert!(!plan.is_empty());
    }

    #[test]
    fn nothing_to_clean() {
        let library = Library {
            books: vec![make_book(TOUR_PDF)],
            drive_items: vec![DriveItem { path: "/春演-山谷之歌.pdf".to_owned(), downloaded: true }],
            ..make_library(&[], &[], &[])
        };
        let plan = plan_cache_cleanup(&library);
        assert!(plan.is_empty());
        assert_eq!(cache_lines(&plan, 0, false), Vec::<String>::new());
    }

    #[test]
    fn lines() {
        let lines = cache_lines(&plan_cache_cleanup(&library()), 2, false);
        assert!(lines[0].contains("同步可能再出現"));
        for expected in [
            "  將刪除 Google Drive 清單 1 筆：",
            "    DS01/夢境.pdf",
            "  將刪除 書城書紀錄 1 本（含封面 2 個檔）：",
            "    茶道全書",
        ] {
            assert!(lines.iter().any(|line| line == expected), "缺少 {expected}");
        }
    }

    #[test]
    fn cover_names() {
        let ids = HashSet::from(["98767c80-5258-4784-8429-78f9f3c826d7"]);
        for (name, expected) in [
            ("98767c80-5258-4784-8429-78f9f3c826d7 - N3_LIBRARY_FULL.parsed", true),
            ("98767c80-5258-4784-8429-78f9f3c826d7", false),
            ("other - N3_LIBRARY_FULL.parsed", false),
        ] {
            assert_eq!(is_cover_of(name, &ids), expected, "{name}");
        }
    }

    const PENDING_STORE: &str = "22222222-2222-4222-8222-222222222222";
    const PENDING_DRIVE: &str = "/待下載/遠方.epub";

    fn fixture_database() -> rusqlite::Connection {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch(include_str!("../../tests/kobo-fixture/schema.sql")).unwrap();
        connection.execute_batch(include_str!("../../tests/kobo-fixture/data.sql")).unwrap();
        connection
    }

    fn pending_plan() -> CachePlan {
        CachePlan {
            drive_paths: vec![PENDING_DRIVE.to_owned()],
            store_books: vec![Book { downloaded: false, ..titled(PENDING_STORE, "書城示範：未下載") }],
        }
    }

    fn count(transaction: &Transaction<'_>, sql: &str, value: &str) -> i64 {
        transaction.query_row(sql, params![value], |row| row.get(0)).unwrap()
    }

    const CONTENT_ROWS: &str = "select count(*) from content where ContentID = ?1 or BookID = ?1";
    const SHELF_ROWS: &str = "select count(*) from ShelfContent where ContentId = ?";
    const DRIVE_ROWS: &str = "select count(*) from GDriveItem where Path = ?";

    #[test]
    fn deletes_what_is_still_not_downloaded() {
        let mut connection = fixture_database();
        let transaction = connection.transaction().unwrap();
        let plan = pending_plan();
        let (drive, store) = delete_not_downloaded(&transaction, &plan).unwrap();
        assert_eq!((drive.len(), store.len()), (0, 0));
        assert_eq!(count(&transaction, CONTENT_ROWS, PENDING_STORE), 0);
        assert_eq!(count(&transaction, SHELF_ROWS, PENDING_STORE), 0);
        assert_eq!(count(&transaction, DRIVE_ROWS, PENDING_DRIVE), 0);
    }

    #[test]
    fn keeps_books_downloaded_after_the_scan() {
        let mut connection = fixture_database();
        let transaction = connection.transaction().unwrap();
        // 掃描之後：書城書在 Kobo 上下載了、Drive 的書也下載了（content 多了對應的書）
        transaction
            .execute("update content set IsDownloaded = 'true' where ContentID = ?", params![PENDING_STORE])
            .unwrap();
        transaction
            .execute(
                "insert into content (ContentID, ContentType, MimeType, Title, ___UserID) \
                 values (?, '6', 'application/epub+zip', '遠方', 'fixture_user')",
                params![drive_content_id(PENDING_DRIVE)],
            )
            .unwrap();
        let plan = pending_plan();
        let (drive, store) = delete_not_downloaded(&transaction, &plan).unwrap();
        assert_eq!(drive, [PENDING_DRIVE]);
        assert_eq!(store.iter().map(|book| book.content_id.as_str()).collect::<Vec<_>>(), [PENDING_STORE]);
        // 書、章節、書櫃關係與 Drive 清單都還在
        assert_eq!(count(&transaction, CONTENT_ROWS, PENDING_STORE), 2);
        assert_eq!(count(&transaction, SHELF_ROWS, PENDING_STORE), 1);
        assert_eq!(count(&transaction, DRIVE_ROWS, PENDING_DRIVE), 1);
    }

    #[test]
    fn only_explicit_false_counts_as_not_downloaded() {
        // 欄位宣告是 BIT，Kobo 實際存文字 'true'／'false'，但也可能存成整數
        for (value, kept) in
            [("1", true), ("'true'", true), ("'x'", true), ("0", false), ("'0'", false), ("'false'", false)]
        {
            let mut connection = fixture_database();
            let transaction = connection.transaction().unwrap();
            let sql = format!("update content set IsDownloaded = {value} where ContentID = ?");
            transaction.execute(&sql, params![PENDING_STORE]).unwrap();
            let plan = pending_plan();
            let (_, store) = delete_not_downloaded(&transaction, &plan).unwrap();
            assert_eq!(store.len() == 1, kept, "IsDownloaded = {value}");
            assert_eq!(count(&transaction, CONTENT_ROWS, PENDING_STORE) > 0, kept, "IsDownloaded = {value}");
        }
    }

    #[test]
    fn scan_uses_the_same_downloaded_rule() {
        // 欄位預設是整數 1：掃描也要當成已下載，不列進清除計畫
        for (value, listed) in
            [("1", false), ("'true'", false), ("'TRUE'", false), ("0", true), ("'0'", true), ("'False'", true)]
        {
            let connection = fixture_database();
            let sql = format!("update content set IsDownloaded = {value} where ContentID = ?");
            connection.execute(&sql, params![PENDING_STORE]).unwrap();
            let plan = plan_cache_cleanup(&query_library(&connection).unwrap());
            let is_listed = plan.store_books.iter().any(|book| book.content_id == PENDING_STORE);
            assert_eq!(is_listed, listed, "IsDownloaded = {value}");
        }
    }

    #[test]
    fn skipped_lines_name_the_downloaded_items() {
        let cleanup = |drive: &[&str], store: &[&str]| CacheCleanup {
            backup: PathBuf::from("/備份"),
            downloaded_drive: drive.iter().map(|path| (*path).to_owned()).collect(),
            downloaded_store: store.iter().map(|title| (*title).to_owned()).collect(),
        };
        assert_eq!(cleanup(&[], &[]).skipped_lines(), Vec::<String>::new());
        assert_eq!(
            cleanup(&[PENDING_DRIVE], &["書城示範：未下載"]).skipped_lines(),
            ["有 2 筆在確認之後已經下載到 Kobo，沒有刪除：待下載/遠方.epub、書城示範：未下載"]
        );
    }
}
