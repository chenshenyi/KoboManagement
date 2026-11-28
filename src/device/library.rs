//! 讀取 KoboReader.sqlite 的書籍、書櫃與書櫃內容。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use rusqlite::types::ValueRef;

use crate::device::database::check_interrupted_write;
use crate::device::layout::{ONBOARD_PREFIX, WAL_HEADER_BYTES, WAL_SUFFIX, database_path, sidecar};
use crate::problem::{Outcome, Problem};

pub const READ_STATUS_UNREAD: i64 = 0;
pub const READ_STATUS_READING: i64 = 1;
pub const READ_STATUS_FINISHED: i64 = 2;

/// KoboReader.sqlite 以文字存布林值
pub const KOBO_FALSE: &str = "false";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BookFormat {
    Pdf,
    Epub,
    Kepub,
    /// 有聲書等非電子書格式
    Other,
}

impl BookFormat {
    pub fn from_mime_type(mime_type: &str) -> Self {
        match mime_type {
            "application/pdf" => Self::Pdf,
            "application/epub+zip" => Self::Epub,
            "application/x-kobo-epub+zip" => Self::Kepub,
            _ => Self::Other,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Epub => "EPUB",
            Self::Kepub => "KEPUB",
            Self::Other => "OTHER",
        }
    }
}

impl fmt::Display for BookFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.label())
    }
}

/// Kobo 從 Google Drive 下載的書放在這裡，路徑接 `GDriveItem.Path`（以 / 開頭）
const DRIVE_CONTENT_FOLDER: &str = ".kobo/google_drive";
/// `content` 的列是否已下載（SQL 條件，掃描與清快取的交易內確認共用）。
/// 只有 `IsDownloaded` 明確是 false／0（`'false'`、`'0'` 或整數 0，不分大小寫）才算未下載；
/// 其他值（欄位預設的整數 1、`'true'`、NULL…）都算已下載，判斷不了時寧可不刪
macro_rules! is_downloaded_sql {
    () => {
        "(IsDownloaded is null or lower(IsDownloaded) not in ('false', '0'))"
    };
}
pub(crate) use is_downloaded_sql;

const BOOKS_SQL: &str = concat!(
    "select ContentID, Title, ___PercentRead, ReadStatus, ",
    is_downloaded_sql!(),
    ", MimeType, ImageId from content where ContentType = 6 order by ContentID"
);
const SHELVES_SQL: &str = "select Name, _IsDeleted from Shelf order by Name";
const MEMBERSHIPS_SQL: &str = "select ShelfName, ContentId from ShelfContent where _IsDeleted = 'false'";
const HAS_DRIVE_TABLE_SQL: &str = "select count(*) from sqlite_master where type = 'table' and name = 'GDriveItem'";
const DRIVE_ITEMS_SQL: &str = "select Path from GDriveItem order by Path";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Book {
    pub content_id: String,
    pub title: String,
    pub percent_read: i64,
    pub read_status: i64,
    pub downloaded: bool,
    pub format: BookFormat,
    /// 封面檔名的前綴（.kobo-images 底下）
    pub image_id: String,
}

/// Kobo 看得到的 Google Drive 檔案；path 相對於 Drive 上的 Kobo 資料夾、以 / 開頭
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveItem {
    pub path: String,
    pub downloaded: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Library {
    pub books: Vec<Book>,
    /// 書櫃名稱 → 是否已標記刪除（依名稱排序）
    pub shelves: BTreeMap<String, bool>,
    /// 未刪除的 (書櫃名稱, `ContentID`)
    pub memberships: BTreeSet<(String, String)>,
    pub drive_items: Vec<DriveItem>,
}

pub fn text_at(values: &[ValueRef<'_>], index: usize) -> String {
    match values.get(index) {
        Some(ValueRef::Text(text)) => String::from_utf8_lossy(text).into_owned(),
        _ => String::new(),
    }
}

pub fn integer_at(values: &[ValueRef<'_>], index: usize) -> i64 {
    match values.get(index) {
        Some(ValueRef::Integer(value)) => *value,
        _ => 0,
    }
}

/// 第 5 欄是 `is_downloaded_sql!` 算出的 0／1。欄位不足或型別不符時用預設值（空字串、0、未下載、OTHER）
pub fn book_from_row(values: &[ValueRef<'_>]) -> Book {
    Book {
        content_id: text_at(values, 0),
        title: text_at(values, 1),
        percent_read: integer_at(values, 2),
        read_status: integer_at(values, 3),
        downloaded: integer_at(values, 4) != 0,
        format: BookFormat::from_mime_type(&text_at(values, 5)),
        image_id: text_at(values, 6),
    }
}

pub fn drive_content_id(drive_path: &str) -> String {
    format!("{ONBOARD_PREFIX}{DRIVE_CONTENT_FOLDER}{drive_path}")
}

pub fn drive_items(paths: &[String], content_ids: &HashSet<&str>) -> Vec<DriveItem> {
    paths
        .iter()
        .map(|path| DriveItem { path: path.clone(), downloaded: content_ids.contains(drive_content_id(path).as_str()) })
        .collect()
}

/// 每一列轉成 `ValueRef` 陣列交給 convert
pub fn query_rows<T>(
    connection: &Connection,
    sql: &str,
    convert: impl Fn(&[ValueRef<'_>]) -> T,
) -> rusqlite::Result<Vec<T>> {
    let mut statement = connection.prepare(sql)?;
    let count = statement.column_count();
    let mut rows = statement.query([])?;
    let mut converted = Vec::new();
    while let Some(row) = rows.next()? {
        let values = (0..count).map(|index| row.get_ref(index)).collect::<rusqlite::Result<Vec<_>>>()?;
        converted.push(convert(&values));
    }
    Ok(converted)
}

pub fn query_library(connection: &Connection) -> rusqlite::Result<Library> {
    let books = query_rows(connection, BOOKS_SQL, book_from_row)?;
    let shelves = query_rows(connection, SHELVES_SQL, |values| (text_at(values, 0), text_at(values, 1) != KOBO_FALSE))?
        .into_iter()
        .collect();
    let memberships = query_rows(connection, MEMBERSHIPS_SQL, |values| (text_at(values, 0), text_at(values, 1)))?
        .into_iter()
        .collect();
    let has_drive_table = query_rows(connection, HAS_DRIVE_TABLE_SQL, |values| integer_at(values, 0))?
        .first()
        .is_some_and(|count| *count != 0);
    let drive_paths = if has_drive_table {
        query_rows(connection, DRIVE_ITEMS_SQL, |values| text_at(values, 0))?
    } else {
        Vec::new()
    };
    let content_ids: HashSet<&str> = books.iter().map(|book| book.content_id.as_str()).collect();
    let drive_items = drive_items(&drive_paths, &content_ids);
    Ok(Library { books, shelves, memberships, drive_items })
}

/// 讀暫存複本：資料庫為 WAL 模式，在 FAT 磁碟上直接開啟會留下 -wal/-shm
pub fn read_copy<T>(database: &Path, query: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Outcome<T> {
    let result = (|| -> Result<T, String> {
        let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
        let copy = directory.path().join(database.file_name().unwrap_or_default());
        fs::copy(database, &copy).map_err(|error| error.to_string())?;
        let wal = sidecar(database, WAL_SUFFIX);
        if fs::metadata(&wal).is_ok_and(|metadata| metadata.len() >= WAL_HEADER_BYTES) {
            fs::copy(&wal, sidecar(&copy, WAL_SUFFIX)).map_err(|error| error.to_string())?;
        }
        let connection = Connection::open(&copy).map_err(|error| error.to_string())?;
        let value = query(&connection).map_err(|error| error.to_string())?;
        connection.close().map_err(|(_, error)| error.to_string())?;
        Ok(value)
    })();
    result.map_err(|error| Problem::Fatal(format!("讀取 {} 失敗：{error}", database.display())))
}

pub fn read_library(database: &Path) -> Outcome<Library> {
    read_copy(database, query_library)
}

pub fn open_library(volume: &Path) -> Outcome<(PathBuf, Library)> {
    let database = database_path(volume)?;
    check_interrupted_write(&database)?;
    let library = read_library(&database)?;
    Ok((database, library))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_from_row_maps_mime_type() {
        for (mime_type, expected) in [
            ("application/pdf", BookFormat::Pdf),
            ("application/epub+zip", BookFormat::Epub),
            ("application/x-kobo-epub+zip", BookFormat::Kepub),
            ("application/octet-stream", BookFormat::Other),
        ] {
            let row = [
                ValueRef::Text(b"id"),
                ValueRef::Text("書名".as_bytes()),
                ValueRef::Integer(12),
                ValueRef::Integer(1),
                ValueRef::Integer(1),
                ValueRef::Text(mime_type.as_bytes()),
            ];
            let book = book_from_row(&row);
            assert_eq!(book.format, expected, "{mime_type}");
            assert!(book.downloaded);
        }
    }

    #[test]
    fn short_row_uses_defaults() {
        let book = book_from_row(&[ValueRef::Text(b"id")]);
        assert_eq!(
            (book.title.as_str(), book.percent_read, book.downloaded, book.format),
            ("", 0, false, BookFormat::Other)
        );
    }

    #[test]
    fn drive_items_match_downloaded_content() {
        let downloaded: HashSet<&str> = HashSet::from(["file:///mnt/onboard/.kobo/google_drive/春演-山谷之歌.pdf"]);
        let paths = ["/春演-山谷之歌.pdf".to_owned(), "/小說/V71.epub".to_owned()];
        assert_eq!(
            drive_items(&paths, &downloaded),
            [
                DriveItem { path: "/春演-山谷之歌.pdf".to_owned(), downloaded: true },
                DriveItem { path: "/小說/V71.epub".to_owned(), downloaded: false },
            ]
        );
    }

    #[test]
    fn query_library_reads_kobo_schema() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(
            "create table content (ContentID text, Title text, ___PercentRead integer, ReadStatus integer, \
               IsDownloaded text, MimeType text, ImageId text, ContentType integer);
             create table Shelf (Name text, _IsDeleted text);
             create table ShelfContent (ShelfName text, ContentId text, _IsDeleted text);
             insert into content values ('file:///mnt/onboard/Books/a.pdf', 'a', 30, 1, 'true', 'application/pdf', '', 6);
             insert into content values ('file:///mnt/onboard/Books/a.pdf!chapter', 'x', 0, 0, 'true', '', '', 9);
             insert into Shelf values ('乙', 'false'), ('甲', 'true');
             insert into ShelfContent values ('乙', 'file:///mnt/onboard/Books/a.pdf', 'false'),
                                             ('甲', 'file:///mnt/onboard/Books/a.pdf', 'true');",
        )
        .unwrap();
        let library = query_library(&connection).unwrap();
        assert_eq!(library.books.len(), 1);
        assert_eq!(library.books[0].percent_read, 30);
        assert_eq!(library.shelves, BTreeMap::from([("乙".to_owned(), false), ("甲".to_owned(), true)]));
        assert_eq!(
            library.memberships,
            BTreeSet::from([("乙".to_owned(), "file:///mnt/onboard/Books/a.pdf".to_owned())])
        );
        assert_eq!(library.drive_items, []);
    }
}
