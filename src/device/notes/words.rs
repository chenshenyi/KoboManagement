//! 生字本（`WordList`）：在 Kobo 上查字典時加入的單字。韌體 4.38 的欄位是 `Text`、`VolumeId`（書的 `ContentID`）、
//! `DictSuffix`（字典的語言後綴）、`DateCreated`；欄位動態讀，缺的當成空值。真機的生字本是空的，未在真機驗證。

use std::collections::BTreeSet;

use rusqlite::Connection;
use rusqlite::types::ValueRef;

use super::{Listing, column_or_null, contains_text, display_title, missing_table, table_columns};
use crate::device::library::{query_rows, text_at};

const WORD_TABLE: &str = "WordList";
const WORD_REQUIRED: &str = "Text";
const BOOK_COLUMN: &str = "VolumeId";
const NO_DICTIONARY: &str = "未記錄";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordItem {
    pub word: String,
    /// 查字時在讀的書（`VolumeId`）；沒有記錄時是空字串
    pub book_id: String,
    /// 書名；沒有記錄時是空字串
    pub book_title: String,
    /// `DictSuffix` 去掉開頭的「-」（例：`-en` → `en`）
    pub dictionary: String,
    pub created: String,
}

impl WordItem {
    /// 字典的顯示名稱；沒有記錄時是「未記錄」
    pub fn dictionary_label(&self) -> &str {
        if self.dictionary.is_empty() { NO_DICTIONARY } else { &self.dictionary }
    }
}

/// 生字的篩選：書、字典（`dictionary_label`）、文字（單字與書名）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordFilter {
    pub book: Option<String>,
    pub dictionary: Option<String>,
    pub text: String,
}

impl WordFilter {
    pub fn matches(&self, item: &WordItem) -> bool {
        self.book.as_ref().is_none_or(|book| *book == item.book_id)
            && self.dictionary.as_ref().is_none_or(|dictionary| dictionary == item.dictionary_label())
            && contains_text(&self.text, [&item.word, &item.book_title])
    }
}

fn word_sql(columns: &BTreeSet<String>) -> String {
    let book = column_or_null(columns, "w", BOOK_COLUMN);
    let join = if columns.contains(BOOK_COLUMN) {
        "left join content book on book.ContentID = w.VolumeId and book.ContentType = 6"
    } else {
        ""
    };
    let title = if join.is_empty() { "null" } else { "book.Title" };
    let created = column_or_null(columns, "w", "DateCreated");
    format!(
        "select w.Text, {book}, {}, {created}, {title} from WordList w {join} order by {created} desc, w.Text",
        column_or_null(columns, "w", "DictSuffix"),
    )
}

fn word_from_row(values: &[ValueRef<'_>]) -> WordItem {
    let book_id = text_at(values, 1);
    let book_title = if book_id.is_empty() { String::new() } else { display_title(&book_id, &text_at(values, 4)) };
    WordItem {
        word: text_at(values, 0),
        book_id,
        book_title,
        dictionary: text_at(values, 2).trim().trim_start_matches('-').to_owned(),
        created: text_at(values, 3),
    }
}

/// 生字本：新加入的在前；沒有 `WordList` 表時是空清單加說明
pub fn query_words(connection: &Connection) -> rusqlite::Result<Listing<WordItem>> {
    let columns = table_columns(connection, WORD_TABLE)?;
    if let Some(missing) = missing_table(&columns, WORD_TABLE, WORD_REQUIRED, "生字") {
        return Ok(Listing { items: Vec::new(), missing: Some(missing) });
    }
    let items = query_rows(connection, &word_sql(&columns), word_from_row)?;
    Ok(Listing { items: items.into_iter().filter(|item| !item.word.trim().is_empty()).collect(), missing: None })
}
