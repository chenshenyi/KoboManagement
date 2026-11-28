//! 測試共用的書籍與書庫資料。

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::Path;

use rusqlite::types::Value;

use crate::device::layout::book_stem;
use crate::device::library::{Book, BookFormat, Library};
use crate::edits::metadata::record::{BookRecord, Column};

pub const TOUR_PDF: &str = "file:///mnt/onboard/.kobo/google_drive/春演-山谷之歌.pdf";
pub const NOVEL_EPUB: &str = "file:///mnt/onboard/Books/小說/書海奇航.kepub.epub";
pub const STORE_ID: &str = "073b65b9-903a-43a0-abcb-2b85d5bfa5fe";

/// 依副檔名給格式（書城書沒有副檔名，Kobo 書城多半是 EPUB）
fn format_of(content_id: &str) -> BookFormat {
    let path = Path::new(content_id);
    let is =
        |extension: Option<&OsStr>, wanted: &str| extension.is_some_and(|found| found.eq_ignore_ascii_case(wanted));
    let inner = path.file_stem().map(Path::new).and_then(Path::extension);
    if is(path.extension(), "pdf") {
        BookFormat::Pdf
    } else if is(inner, "kepub") {
        BookFormat::Kepub
    } else {
        BookFormat::Epub
    }
}

/// 標題預設為檔名去掉副檔名（Kobo 匯入側載書的預設），格式依副檔名
pub fn make_book(content_id: &str) -> Book {
    Book {
        content_id: content_id.to_owned(),
        title: book_stem(content_id).to_owned(),
        percent_read: 0,
        read_status: 0,
        downloaded: true,
        format: format_of(content_id),
        image_id: String::new(),
    }
}

pub fn titled(content_id: &str, title: &str) -> Book {
    Book { title: title.to_owned(), ..make_book(content_id) }
}

pub fn shelves(entries: &[(&str, bool)]) -> BTreeMap<String, bool> {
    entries.iter().map(|(name, deleted)| ((*name).to_owned(), *deleted)).collect()
}

pub fn memberships(entries: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    entries.iter().map(|(shelf, content_id)| ((*shelf).to_owned(), (*content_id).to_owned())).collect()
}

pub fn make_library(content_ids: &[&str], shelf_entries: &[(&str, bool)], member_entries: &[(&str, &str)]) -> Library {
    Library {
        books: content_ids.iter().map(|content_id| make_book(content_id)).collect(),
        shelves: shelves(shelf_entries),
        memberships: memberships(member_entries),
        drive_items: Vec::new(),
    }
}

/// 書籍資料（`content` 的書那一列）：沒給的欄位是 NULL；已下載、沒有章節列作者
pub fn make_record(content_id: &str, values: &[(Column, Value)]) -> BookRecord {
    BookRecord {
        content_id: content_id.to_owned(),
        values: values.iter().cloned().collect(),
        downloaded: true,
        chapters_with_attribution: 0,
    }
}

/// 文字值
pub fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}
