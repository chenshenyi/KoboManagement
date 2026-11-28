//! 唯讀的書籍資訊（視窗側欄的「閱讀」「檔案」分頁）：閱讀統計與檔案資訊，以及讀出書籍資料。

use std::collections::BTreeMap;
use std::path::Path;

use super::record::{BookRecord, Column, display_value, query_records, query_series_ids};
use crate::device::layout::relative_path;
use crate::device::library::{BookFormat, read_copy};
use crate::device::reading::kobo_time;
use crate::device::reading::markdown::format_duration;
use crate::device::report::{format_size, read_status_label};
use crate::problem::Outcome;

/// Kobo 從 Google Drive 下載的書所在的資料夾（相對於磁碟根目錄）
const DRIVE_FOLDER: &str = ".kobo/google_drive/";
const NO_RECORD: &str = "沒有紀錄";
const EMPTY: &str = "（空）";
/// 一行裡把簡介的換行顯示成這個
const NEWLINE_MARK: &str = " ⏎ ";
/// `book-info` 列出的可改欄位
const EDITABLE: [Column; 8] = [
    Column::Title,
    Column::Attribution,
    Column::Publisher,
    Column::Description,
    Column::Language,
    Column::Isbn,
    Column::Series,
    Column::SeriesNumber,
];

/// 書籍資料與系列 ID 對照（[`super::plan_metadata`] 的輸入），從暫存複本讀
pub fn read_records(database: &Path) -> Outcome<(Vec<BookRecord>, BTreeMap<String, String>)> {
    read_copy(database, |connection| Ok((query_records(connection)?, query_series_ids(connection)?)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadingStats {
    pub status: &'static str,
    pub percent: i64,
    /// 累計閱讀時間（例：2 小時 5 分鐘）
    pub time_spent: String,
    /// 最後閱讀（Kobo 記的時間，取到分鐘）
    pub last_read: String,
    pub last_finished: String,
    pub times_started: i64,
    /// 預估剩餘時間：`RestOfBookEstimate` 跟 `TimeSpentReading` 一樣當成秒數（未在真機驗證）
    pub rest_of_book: String,
}

fn time_or_none(record: &BookRecord, column: Column) -> String {
    let raw = record.text(column);
    if raw.is_empty() { NO_RECORD.to_owned() } else { kobo_time(raw) }
}

pub fn reading_stats(record: &BookRecord) -> ReadingStats {
    ReadingStats {
        status: read_status_label(record.integer(Column::ReadStatus)),
        percent: record.integer(Column::PercentRead),
        time_spent: format_duration(record.integer(Column::TimeSpentReading)),
        last_read: time_or_none(record, Column::DateLastRead),
        last_finished: time_or_none(record, Column::LastTimeFinishedReading),
        times_started: record.integer(Column::TimesStartedReading),
        rest_of_book: format_duration(record.integer(Column::RestOfBookEstimate)),
    }
}

/// 書從哪裡來
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Sideloaded,
    Drive,
    Store,
}

impl Origin {
    pub fn of(content_id: &str) -> Self {
        match relative_path(content_id) {
            None => Self::Store,
            Some(relative) if relative.starts_with(DRIVE_FOLDER) => Self::Drive,
            Some(_) => Self::Sideloaded,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sideloaded => "側載",
            Self::Drive => "Google Drive",
            Self::Store => "書城",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    /// 相對於 Kobo 磁碟根目錄的路徑；書城書沒有檔案，是 None
    pub path: Option<String>,
    pub format: &'static str,
    /// 大小（`___FileSize`）；沒有紀錄時是「沒有紀錄」
    pub size: String,
    /// 建立日期（`DateCreated`；Kobo 的 `DateAdded` 多半是空的）
    pub date_created: String,
    pub origin: Origin,
    pub downloaded: bool,
}

pub fn file_info(record: &BookRecord) -> FileInfo {
    let size = u64::try_from(record.integer(Column::FileSize)).ok().filter(|size| *size > 0);
    FileInfo {
        path: relative_path(&record.content_id).map(str::to_owned),
        format: BookFormat::from_mime_type(record.text(Column::MimeType)).label(),
        size: size.map_or_else(|| NO_RECORD.to_owned(), format_size),
        date_created: time_or_none(record, Column::DateCreated),
        origin: Origin::of(&record.content_id),
        downloaded: record.downloaded,
    }
}

/// 一本書的全部資訊（CLI 的 `book-info`）：可改的欄位、閱讀統計、檔案資訊
pub fn info_lines(record: &BookRecord) -> Vec<String> {
    let mut lines = vec![format!("{}（{}）", record.name(), relative_path(&record.content_id).unwrap_or("書城"))];
    for column in EDITABLE {
        let value = display_value(record.value(column)).filter(|text| !text.is_empty());
        let value = value.map_or_else(|| EMPTY.to_owned(), |text| text.replace('\n', NEWLINE_MARK));
        lines.push(format!("  {}：{value}", column.label()));
    }
    let stats = reading_stats(record);
    lines.extend([
        "閱讀".to_owned(),
        format!("  狀態：{} {}%", stats.status, stats.percent),
        format!("  累計閱讀時間：{}", stats.time_spent),
        format!("  最後閱讀：{}", stats.last_read),
        format!("  最後讀完：{}", stats.last_finished),
        format!("  開始閱讀次數：{}", stats.times_started),
        format!("  預估剩餘：{}", stats.rest_of_book),
    ]);
    let file = file_info(record);
    lines.extend([
        "檔案".to_owned(),
        format!("  路徑：{}", file.path.as_deref().unwrap_or("（書城的書沒有檔案）")),
        format!("  格式：{}", file.format),
        format!("  大小：{}", file.size),
        format!("  建立日期：{}", file.date_created),
        format!("  來源：{}", file.origin.label()),
        format!("  已下載：{}", if file.downloaded { "是" } else { "否" }),
    ]);
    lines
}
