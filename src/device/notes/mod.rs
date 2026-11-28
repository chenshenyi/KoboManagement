//! 筆記與生字本：列出 Kobo 上的書籤（折角、畫線、筆記、手寫）與生字本（`WordList`），依書、類型、文字篩選。
//!
//! 只讀不寫：資料庫一律讀暫存複本（`library::read_copy`），匯出（`export`）不能寫到 Kobo 上。
//! 欄位用 `PRAGMA table_info` 動態讀：韌體上沒有這個表或缺欄位時不整個失敗，缺的欄位當成空值，
//! 沒有表時清單是空的並附上說明。真機（韌體 4.38，2026-11-25）只有折角、生字本是空的，
//! 畫線、筆記、生字本的欄位依研究與合成資料，未在真機驗證。

pub mod export;
pub mod markups;
pub mod words;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::types::ValueRef;

use crate::device::database::check_interrupted_write;
use crate::device::layout::{database_path, posix_name, relative_path};
use crate::device::library::{query_rows, read_copy, text_at};
use crate::device::natural::natural_order;
use crate::device::reading::{Annotation, AnnotationKind, annotation_from_row};
use crate::problem::Outcome;
use words::{WordFilter, WordItem, query_words};

const BOOKMARK_TABLE: &str = "Bookmark";
/// 對到書與章節要用的欄位；缺了就沒辦法列出
const BOOKMARK_REQUIRED: &str = "VolumeID";
/// 依 `annotation_from_row` 的欄位順序；缺的欄位以 null 代替
const BOOKMARK_COLUMNS: [&str; 6] = ["Type", "Text", "Annotation", "ContextString", "ChapterProgress", "DateCreated"];
const HIDDEN_COLUMN: &str = "Hidden";
const CHAPTER_COLUMN: &str = "ContentID";
const ID_COLUMN: &str = "BookmarkID";

/// 一則書籤或標註，連同所屬的書
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteItem {
    /// 書的 `ContentID`（`Bookmark.VolumeID`）
    pub book_id: String,
    /// 書名；書庫裡沒有這本書時用檔名或 `ContentID`
    pub book_title: String,
    pub author: String,
    /// `Bookmark.BookmarkID`：手寫註解的檔名（`.kobo/markups/<BookmarkID>.jpg`／`.svg`）；沒有這個欄位時是空字串
    pub bookmark_id: String,
    /// `Bookmark.Text` 原樣（null 是空字串；`annotation.text` 沒有原文時換成上下文）：刪除時在交易內比對
    pub stored_text: String,
    pub annotation: Annotation,
}

/// 一張清單：項目，或讀不到時的說明（韌體上沒有這個表或缺必要欄位）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing<T> {
    pub items: Vec<T>,
    pub missing: Option<String>,
}

impl<T> Default for Listing<T> {
    fn default() -> Self {
        Self { items: Vec::new(), missing: None }
    }
}

/// 筆記頁一次讀出的資料（同一份暫存複本）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notebook {
    pub notes: Listing<NoteItem>,
    pub words: Listing<WordItem>,
}

/// 標註的篩選：書（`ContentID`）、類型（空的是全部）、文字（不分大小寫，比對原文、筆記、章節與書名）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NoteFilter {
    pub book: Option<String>,
    pub kinds: BTreeSet<AnnotationKind>,
    pub text: String,
}

impl NoteFilter {
    pub fn matches(&self, item: &NoteItem) -> bool {
        self.book.as_ref().is_none_or(|book| *book == item.book_id)
            && (self.kinds.is_empty() || self.kinds.contains(&item.annotation.kind))
            && contains_text(
                &self.text,
                [&item.annotation.text, &item.annotation.note, &item.annotation.chapter, &item.book_title],
            )
    }
}

/// `needle` 是空的，或出現在任一個欄位裡（不分大小寫、去掉前後空白）
pub fn contains_text<'a>(needle: &str, fields: impl IntoIterator<Item = &'a String>) -> bool {
    let needle = needle.trim().to_lowercase();
    needle.is_empty() || fields.into_iter().any(|field| field.to_lowercase().contains(&needle))
}

/// 篩選後的項目（保持原本的順序）
pub fn filter_notes<'a>(items: &'a [NoteItem], filter: &NoteFilter) -> Vec<&'a NoteItem> {
    items.iter().filter(|item| filter.matches(item)).collect()
}

/// 篩選後的生字
pub fn filter_words<'a>(items: &'a [WordItem], filter: &WordFilter) -> Vec<&'a WordItem> {
    items.iter().filter(|item| filter.matches(item)).collect()
}

/// 章節與章節內位置（例：「第二章 星港，章節 25%」）
pub fn location(chapter: &str, percent: Option<i64>) -> String {
    match (chapter.trim(), percent) {
        ("", Some(percent)) => format!("章節 {percent}%"),
        ("", None) => String::new(),
        (chapter, Some(percent)) => format!("{chapter}，章節 {percent}%"),
        (chapter, None) => chapter.to_owned(),
    }
}

/// 書名；書庫裡沒有標題時用檔名，書城書沒有列時用 `ContentID`
pub fn display_title(book_id: &str, title: &str) -> String {
    if title.trim().is_empty() {
        relative_path(book_id).map_or(book_id, posix_name).to_owned()
    } else {
        title.to_owned()
    }
}

/// 表的欄位名稱；沒有這個表時是空的
pub fn table_columns(connection: &Connection, table: &str) -> rusqlite::Result<BTreeSet<String>> {
    query_rows(connection, &format!("select name from pragma_table_info('{table}')"), |values| text_at(values, 0))
        .map(|names| names.into_iter().collect())
}

/// 有這個欄位就寫 `alias.欄位`，沒有就是 null
pub fn column_or_null(columns: &BTreeSet<String>, alias: &str, column: &str) -> String {
    if columns.contains(column) { format!("{alias}.{column}") } else { "null".to_owned() }
}

/// 沒有表或缺必要欄位時的說明
pub fn missing_table(columns: &BTreeSet<String>, table: &str, required: &str, what: &str) -> Option<String> {
    if columns.is_empty() {
        Some(format!("這台 Kobo 的資料庫沒有 {table} 表，沒有{what}可以列出（韌體版本不同時可能沒有這個功能）。"))
    } else if columns.contains(required) {
        None
    } else {
        Some(format!("這台 Kobo 的 {table} 表沒有 {required} 欄，無法對到書，沒有列出{what}。"))
    }
}

fn bookmark_sql(columns: &BTreeSet<String>) -> String {
    let fields: Vec<String> = BOOKMARK_COLUMNS.iter().map(|column| column_or_null(columns, "b", column)).collect();
    let has_chapter = columns.contains(CHAPTER_COLUMN);
    let chapter_join = if has_chapter { "left join content c on c.ContentID = b.ContentID" } else { "" };
    let (chapter_title, chapter_order) =
        if has_chapter { ("c.Title", "c.VolumeIndex is null, c.VolumeIndex, ") } else { ("null", "") };
    let hidden = if columns.contains(HIDDEN_COLUMN) {
        "where b.Hidden is null or lower(b.Hidden) not in ('true', '1')"
    } else {
        ""
    };
    let progress = column_or_null(columns, "b", "ChapterProgress");
    let created = column_or_null(columns, "b", "DateCreated");
    let bookmark_id = column_or_null(columns, "b", ID_COLUMN);
    format!(
        "select b.VolumeID, {}, {chapter_title}, book.Title, book.Attribution, {bookmark_id} from Bookmark b {chapter_join} \
         left join content book on book.ContentID = b.VolumeID and book.ContentType = 6 {hidden} \
         order by b.VolumeID, {chapter_order}{progress}, {created}",
        fields.join(", ")
    )
}

fn note_from_row(values: &[ValueRef<'_>]) -> NoteItem {
    let (book_id, annotation) = annotation_from_row(values);
    let book_title = display_title(&book_id, &text_at(values, 8));
    NoteItem {
        book_id,
        book_title,
        author: text_at(values, 9),
        bookmark_id: text_at(values, 10),
        stored_text: text_at(values, 2),
        annotation,
    }
}

/// 所有沒隱藏的書籤與標註：依書名自然排序，同一本依章節順序、章節內位置、建立時間
pub fn query_notes(connection: &Connection) -> rusqlite::Result<Listing<NoteItem>> {
    let columns = table_columns(connection, BOOKMARK_TABLE)?;
    if let Some(missing) = missing_table(&columns, BOOKMARK_TABLE, BOOKMARK_REQUIRED, "書籤與標註") {
        return Ok(Listing { items: Vec::new(), missing: Some(missing) });
    }
    let mut items = query_rows(connection, &bookmark_sql(&columns), note_from_row)?;
    items.sort_by(|left, right| {
        natural_order(&left.book_title, &right.book_title).then_with(|| left.book_id.cmp(&right.book_id))
    });
    Ok(Listing { items, missing: None })
}

pub fn query_notebook(connection: &Connection) -> rusqlite::Result<Notebook> {
    Ok(Notebook { notes: query_notes(connection)?, words: query_words(connection)? })
}

/// 讀 Kobo 上的書籤、標註與生字本（暫存複本，不改裝置）
pub fn read_notebook(volume: &Path) -> Outcome<Notebook> {
    let database = database_path(volume)?;
    check_interrupted_write(&database)?;
    read_copy(&database, query_notebook)
}
