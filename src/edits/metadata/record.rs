//! 從 `content` 讀出一本書的書籍資料（可改的欄位與唯讀的統計、檔案資訊）。
//!
//! 值保留 SQLite 讀到的原樣（[`Value`]）：寫入時交易內用 `欄位 is 舊值` 再確認一次，
//! 不先轉成字串，型別不同或 NULL 與空字串不同都不會被誤判成沒變。

use std::collections::BTreeMap;

use rusqlite::Connection;
use rusqlite::types::{Value, ValueRef};

use crate::device::library::{KOBO_FALSE, is_downloaded_sql, query_rows};
use crate::device::reading::kobo_time;
use crate::device::report::read_status_label;

/// 讀寫的 `content` 欄位
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Column {
    Title,
    Attribution,
    Publisher,
    Description,
    Language,
    Isbn,
    Series,
    SeriesId,
    SeriesNumber,
    SeriesNumberFloat,
    TitleKana,
    AttributionKana,
    ReadStatus,
    PercentRead,
    DateLastRead,
    ChapterIdBookmarked,
    FirstTimeReading,
    MimeType,
    DateCreated,
    FileSize,
    TimeSpentReading,
    RestOfBookEstimate,
    TimesStartedReading,
    LastTimeFinishedReading,
}

impl Column {
    /// 依讀取順序（也是 [`RECORD_SQL`] 的欄位順序，第 0 欄是 `ContentID`）
    pub const ALL: [Self; 24] = [
        Self::Title,
        Self::Attribution,
        Self::Publisher,
        Self::Description,
        Self::Language,
        Self::Isbn,
        Self::Series,
        Self::SeriesId,
        Self::SeriesNumber,
        Self::SeriesNumberFloat,
        Self::TitleKana,
        Self::AttributionKana,
        Self::ReadStatus,
        Self::PercentRead,
        Self::DateLastRead,
        Self::ChapterIdBookmarked,
        Self::FirstTimeReading,
        Self::MimeType,
        Self::DateCreated,
        Self::FileSize,
        Self::TimeSpentReading,
        Self::RestOfBookEstimate,
        Self::TimesStartedReading,
        Self::LastTimeFinishedReading,
    ];

    /// SQL 欄位名稱（固定字串，可以直接組進 SQL）
    pub const fn name(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Attribution => "Attribution",
            Self::Publisher => "Publisher",
            Self::Description => "Description",
            Self::Language => "Language",
            Self::Isbn => "ISBN",
            Self::Series => "Series",
            Self::SeriesId => "SeriesID",
            Self::SeriesNumber => "SeriesNumber",
            Self::SeriesNumberFloat => "SeriesNumberFloat",
            Self::TitleKana => "titleKana",
            Self::AttributionKana => "attributionKana",
            Self::ReadStatus => "ReadStatus",
            Self::PercentRead => "___PercentRead",
            Self::DateLastRead => "DateLastRead",
            Self::ChapterIdBookmarked => "ChapterIDBookmarked",
            Self::FirstTimeReading => "FirstTimeReading",
            Self::MimeType => "MimeType",
            Self::DateCreated => "DateCreated",
            Self::FileSize => "___FileSize",
            Self::TimeSpentReading => "TimeSpentReading",
            Self::RestOfBookEstimate => "RestOfBookEstimate",
            Self::TimesStartedReading => "TimesStartedReading",
            Self::LastTimeFinishedReading => "LastTimeFinishedReading",
        }
    }

    /// 預覽與訊息裡的名稱
    pub const fn label(self) -> &'static str {
        match self {
            Self::Title => "標題",
            Self::Attribution => "作者",
            Self::Publisher => "出版社",
            Self::Description => "簡介",
            Self::Language => "語言",
            Self::Isbn => "ISBN",
            Self::Series => "系列",
            Self::SeriesId => "系列 ID",
            Self::SeriesNumber => "集數",
            Self::SeriesNumberFloat => "集數（排序用）",
            Self::TitleKana => "標題讀音",
            Self::AttributionKana => "作者讀音",
            Self::ReadStatus => "閱讀狀態",
            Self::PercentRead => "進度",
            Self::DateLastRead => "最後閱讀",
            Self::ChapterIdBookmarked => "閱讀位置",
            Self::FirstTimeReading => "首次閱讀",
            Self::MimeType => "格式",
            Self::DateCreated => "建立日期",
            Self::FileSize => "大小",
            Self::TimeSpentReading => "累計閱讀時間",
            Self::RestOfBookEstimate => "預估剩餘",
            Self::TimesStartedReading => "開始閱讀次數",
            Self::LastTimeFinishedReading => "最後讀完",
        }
    }
}

/// 書那一列（`ContentType` 6）的欄位，另加是否已下載與有作者的章節列數
const RECORD_SQL: &str = concat!(
    "select ContentID, Title, Attribution, Publisher, Description, Language, ISBN, Series, SeriesID, SeriesNumber, ",
    "SeriesNumberFloat, titleKana, attributionKana, ReadStatus, ___PercentRead, DateLastRead, ChapterIDBookmarked, ",
    "FirstTimeReading, MimeType, DateCreated, ___FileSize, TimeSpentReading, RestOfBookEstimate, TimesStartedReading, ",
    "LastTimeFinishedReading, ",
    is_downloaded_sql!(),
    ", (select count(*) from content chapter where chapter.BookID = content.ContentID and chapter.ContentType = 9 ",
    "and chapter.Attribution is not null) from content where ContentType = 6 order by ContentID"
);
/// 已經在用的系列名稱 → `SeriesID`（設定系列時沿用，跟 Kobo Utilities 一樣）
const SERIES_IDS_SQL: &str = "select Series, SeriesID from content where ContentType = 6 and Series is not null \
                              and SeriesID is not null and SeriesID != '' order by ContentID";

/// 一本書的書籍資料
#[derive(Debug, Clone, PartialEq)]
pub struct BookRecord {
    pub content_id: String,
    pub values: BTreeMap<Column, Value>,
    pub downloaded: bool,
    /// 作者欄有值的章節列（`ContentType` 9）數；改作者時一起改
    pub chapters_with_attribution: i64,
}

fn owned(value: Option<&ValueRef<'_>>) -> Value {
    match value {
        None | Some(ValueRef::Null) => Value::Null,
        Some(ValueRef::Integer(number)) => Value::Integer(*number),
        Some(ValueRef::Real(number)) => Value::Real(*number),
        Some(ValueRef::Text(text)) => Value::Text(String::from_utf8_lossy(text).into_owned()),
        Some(ValueRef::Blob(bytes)) => Value::Blob(bytes.to_vec()),
    }
}

fn record_from_row(values: &[ValueRef<'_>]) -> BookRecord {
    let integer = |index: usize| match values.get(index) {
        Some(ValueRef::Integer(value)) => *value,
        _ => 0,
    };
    let extra = Column::ALL.len() + 1;
    BookRecord {
        content_id: owned(values.first()).text().to_owned(),
        values: Column::ALL
            .iter()
            .zip(values.iter().skip(1))
            .map(|(column, value)| (*column, owned(Some(value))))
            .collect(),
        downloaded: integer(extra) != 0,
        chapters_with_attribution: integer(extra + 1),
    }
}

impl BookRecord {
    pub fn value(&self, column: Column) -> &Value {
        self.values.get(&column).unwrap_or(&Value::Null)
    }

    /// 欄位的文字；NULL 與非文字是空字串
    pub fn text(&self, column: Column) -> &str {
        self.value(column).text()
    }

    pub fn integer(&self, column: Column) -> i64 {
        match self.value(column) {
            Value::Integer(value) => *value,
            Value::Null | Value::Real(_) | Value::Text(_) | Value::Blob(_) => 0,
        }
    }

    /// 書庫顯示用的名稱：標題，沒有標題時用 `ContentID`
    pub fn name(&self) -> &str {
        let title = self.text(Column::Title);
        if title.is_empty() { &self.content_id } else { title }
    }
}

/// 取文字的小工具
pub trait ValueText {
    fn text(&self) -> &str;
}

impl ValueText for Value {
    fn text(&self) -> &str {
        match self {
            Self::Text(text) => text,
            Self::Null | Self::Integer(_) | Self::Real(_) | Self::Blob(_) => "",
        }
    }
}

/// 預覽顯示用的文字：閱讀狀態寫成「閱讀中」、進度加 %、時間取到分鐘、首次閱讀寫成是／否、
/// 閱讀位置只留章節檔名（`ContentID` 之後的部分）；其他同 [`display_value`]
pub fn shown_value(column: Column, value: &Value) -> Option<String> {
    match (column, value) {
        (Column::ReadStatus, Value::Integer(status)) => Some(read_status_label(*status).to_owned()),
        (Column::PercentRead, Value::Integer(percent)) => Some(format!("{percent}%")),
        (Column::DateLastRead | Column::LastTimeFinishedReading | Column::DateCreated, Value::Text(time)) => {
            Some(kobo_time(time))
        }
        (Column::FirstTimeReading, Value::Text(flag)) => Some(if flag == KOBO_FALSE { "否" } else { "是" }.to_owned()),
        (Column::ChapterIdBookmarked, Value::Text(chapter)) => {
            Some(chapter.rsplit(['!', '#']).next().unwrap_or(chapter).to_owned())
        }
        _ => display_value(value),
    }
}

/// 值顯示成文字：NULL 是 None（畫面上顯示「（空）」），數字照原樣
pub fn display_value(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Integer(number) => Some(number.to_string()),
        Value::Real(number) => Some(number.to_string()),
        Value::Text(text) => Some(text.clone()),
        Value::Blob(bytes) => Some(format!("（{} 位元組的二進位資料）", bytes.len())),
    }
}

pub fn query_records(connection: &Connection) -> rusqlite::Result<Vec<BookRecord>> {
    query_rows(connection, RECORD_SQL, record_from_row)
}

/// 系列名稱 → `SeriesID`；同名有多個 ID 時取第一個（依 `ContentID`）
pub fn query_series_ids(connection: &Connection) -> rusqlite::Result<BTreeMap<String, String>> {
    let pairs = query_rows(connection, SERIES_IDS_SQL, |values| {
        (owned(values.first()).text().to_owned(), owned(values.get(1)).text().to_owned())
    })?;
    let mut series_ids = BTreeMap::new();
    for (series, series_id) in pairs {
        series_ids.entry(series).or_insert(series_id);
    }
    Ok(series_ids)
}
