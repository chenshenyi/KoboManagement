//! 閱讀紀錄：每本書的累計閱讀時間、最後閱讀時間、進度，與書籤、折角、畫線、筆記。
//!
//! 只讀不寫：資料庫一律讀暫存複本（`library::read_copy`），匯出的 Markdown 不能寫到 Kobo 上。
//! 欄位：`content.TimeSpentReading`（秒）、`DateLastRead`、`___PercentRead`、`ReadStatus`；
//! `Bookmark.VolumeID` 是書的 `ContentID`、`Bookmark.ContentID` 是章節（對到 `content` 的章節列才有章節名稱），
//! `Type` 是 dogear／highlight／note／markup，`Hidden` 為真的不列。

pub mod markdown;

#[cfg(test)]
mod tests;

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::types::ValueRef;

use crate::device::database::check_interrupted_write;
use crate::device::layout::{database_path, on_device, posix_name, relative_path};
use crate::device::library::{READ_STATUS_UNREAD, integer_at, query_rows, read_copy, text_at};
use crate::device::natural::natural_order;
use crate::problem::{Outcome, Problem};
use markdown::reading_log_text;

const BOOKS_SQL: &str = "select ContentID, Title, Attribution, ___PercentRead, ReadStatus, TimeSpentReading, \
     DateLastRead from content where ContentType = 6 order by ContentID";
/// 同一本書依章節順序（`VolumeIndex`）、章節內位置、建立時間排；對不到章節列的排在最後
const ANNOTATIONS_SQL: &str = "select b.VolumeID, b.Type, b.Text, b.Annotation, b.ContextString, b.ChapterProgress, \
     b.DateCreated, c.Title from Bookmark b left join content c on c.ContentID = b.ContentID \
     where b.Hidden is null or lower(b.Hidden) not in ('true', '1') \
     order by b.VolumeID, c.VolumeIndex is null, c.VolumeIndex, b.ChapterProgress, b.DateCreated, b.BookmarkID";
const PERCENT: f64 = 100.0;
const OUTPUT_ON_DEVICE: &str = "閱讀紀錄不能存到 Kobo 上（匯出只讀不寫 Kobo），請換到電腦上的資料夾";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AnnotationKind {
    DogEar,
    Highlight,
    Note,
    Markup,
    Other,
}

impl AnnotationKind {
    pub const ALL: [Self; 5] = [Self::DogEar, Self::Highlight, Self::Note, Self::Markup, Self::Other];

    /// `Bookmark.Type`；舊韌體沒有 Type 時依有沒有筆記、文字判斷
    pub fn from_row(kind: &str, text: &str, note: &str) -> Self {
        match kind {
            "note" => Self::Note,
            "" if !note.is_empty() => Self::Note,
            "highlight" => Self::Highlight,
            "" if !text.is_empty() => Self::Highlight,
            "dogear" | "" => Self::DogEar,
            "markup" => Self::Markup,
            _ => Self::Other,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::DogEar => "折角",
            Self::Highlight => "畫線",
            Self::Note => "筆記",
            Self::Markup => "手寫",
            Self::Other => "其他",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    pub kind: AnnotationKind,
    /// 章節名稱；對不到章節列時是空字串
    pub chapter: String,
    /// 在章節內的位置（0～100）
    pub chapter_percent: Option<i64>,
    /// 畫線的文字；折角沒有時用前後文（`ContextString`）
    pub text: String,
    pub note: String,
    pub created: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookActivity {
    pub content_id: String,
    pub title: String,
    pub author: String,
    pub percent_read: i64,
    pub read_status: i64,
    /// 累計閱讀秒數（`TimeSpentReading`）
    pub seconds: i64,
    /// Kobo 記錄的原始字串（UTC）；沒讀過是空字串
    pub last_read: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadingEntry {
    pub book: BookActivity,
    pub annotations: Vec<Annotation>,
}

impl ReadingEntry {
    /// 標題；沒有標題時用檔名
    pub fn name(&self) -> &str {
        if self.book.title.is_empty() {
            relative_path(&self.book.content_id).map_or(self.book.content_id.as_str(), posix_name)
        } else {
            &self.book.title
        }
    }

    const fn has_activity(&self) -> bool {
        let book = &self.book;
        book.seconds > 0
            || !book.last_read.is_empty()
            || book.percent_read > 0
            || book.read_status != READ_STATUS_UNREAD
            || !self.annotations.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadingLog {
    /// 有閱讀紀錄的書，最近讀的在前
    pub entries: Vec<ReadingEntry>,
    /// 沒有任何閱讀紀錄、沒列出的書
    pub untouched: usize,
}

impl ReadingLog {
    pub fn total_seconds(&self) -> i64 {
        self.entries.iter().map(|entry| entry.book.seconds.max(0)).sum()
    }

    pub fn count(&self, kind: AnnotationKind) -> usize {
        self.entries.iter().flat_map(|entry| &entry.annotations).filter(|annotation| annotation.kind == kind).count()
    }
}

/// Kobo 的時間字串（`2026-01-02T03:04:05Z`、`2026-01-02T03:04:05.000`）取到分鐘：`2026-01-02 03:04`；
/// 格式不符時原樣回傳
pub fn kobo_time(raw: &str) -> String {
    match (raw.get(..10), raw.get(10..11), raw.get(11..16)) {
        (Some(date), Some("T"), Some(time)) => format!("{date} {time}"),
        _ => raw.to_owned(),
    }
}

fn real_at(values: &[ValueRef<'_>], index: usize) -> Option<f64> {
    match values.get(index) {
        Some(ValueRef::Real(value)) => Some(*value),
        #[expect(clippy::cast_precision_loss, clippy::as_conversions, reason = "章節位置只取百分比")]
        Some(ValueRef::Integer(value)) => Some(*value as f64),
        _ => None,
    }
}

fn percent(progress: f64) -> i64 {
    #[expect(clippy::cast_possible_truncation, clippy::as_conversions, reason = "已限制在 0～100")]
    let rounded = (progress * PERCENT).round().clamp(0.0, PERCENT) as i64;
    rounded
}

pub fn activity_from_row(values: &[ValueRef<'_>]) -> BookActivity {
    BookActivity {
        content_id: text_at(values, 0),
        title: text_at(values, 1),
        author: text_at(values, 2),
        percent_read: integer_at(values, 3),
        read_status: integer_at(values, 4),
        seconds: integer_at(values, 5),
        last_read: text_at(values, 6),
    }
}

/// (書的 `ContentID`, 標註)
pub fn annotation_from_row(values: &[ValueRef<'_>]) -> (String, Annotation) {
    let text = text_at(values, 2);
    let note = text_at(values, 3);
    let kind = AnnotationKind::from_row(&text_at(values, 1), &text, &note);
    let text = if text.trim().is_empty() { text_at(values, 4) } else { text };
    let annotation = Annotation {
        kind,
        chapter: text_at(values, 7),
        chapter_percent: real_at(values, 5).map(percent),
        text,
        note,
        created: text_at(values, 6),
    };
    (text_at(values, 0), annotation)
}

/// 標註依書分組；只留有閱讀紀錄的書，最近讀的在前（沒讀過的在最後），同時間依書名自然排序
pub fn aggregate(books: Vec<BookActivity>, bookmarks: Vec<(String, Annotation)>) -> ReadingLog {
    let mut by_book: HashMap<String, Vec<Annotation>> = HashMap::new();
    for (content_id, annotation) in bookmarks {
        by_book.entry(content_id).or_default().push(annotation);
    }
    let mut log = ReadingLog::default();
    for book in books {
        let annotations = by_book.remove(&book.content_id).unwrap_or_default();
        let entry = ReadingEntry { book, annotations };
        if entry.has_activity() {
            log.entries.push(entry);
        } else {
            log.untouched += 1;
        }
    }
    log.entries.sort_by(compare_entries);
    log
}

fn compare_entries(left: &ReadingEntry, right: &ReadingEntry) -> Ordering {
    let (left_time, right_time) = (kobo_time(&left.book.last_read), kobo_time(&right.book.last_read));
    left_time
        .is_empty()
        .cmp(&right_time.is_empty())
        .then_with(|| right_time.cmp(&left_time))
        .then_with(|| natural_order(left.name(), right.name()))
}

pub fn query_reading_log(connection: &Connection) -> rusqlite::Result<ReadingLog> {
    let books = query_rows(connection, BOOKS_SQL, activity_from_row)?;
    let annotations = query_rows(connection, ANNOTATIONS_SQL, annotation_from_row)?;
    Ok(aggregate(books, annotations))
}

/// 讀 Kobo 上的閱讀紀錄（暫存複本，不改裝置）
pub fn read_reading_log(volume: &Path) -> Outcome<ReadingLog> {
    let database = database_path(volume)?;
    check_interrupted_write(&database)?;
    read_copy(&database, query_reading_log)
}

/// 匯出 Markdown 到 output（電腦上的檔案；在 Kobo 上就拒絕），回傳匯出的內容
pub fn export_reading_log(volume: &Path, output: &Path) -> Outcome<ReadingLog> {
    if on_device(volume, output)? {
        return Err(Problem::Usage(format!("{OUTPUT_ON_DEVICE}：{}", output.display())));
    }
    let log = read_reading_log(volume)?;
    fs::write(output, reading_log_text(&log))
        .map_err(|error| Problem::Fatal(format!("寫入 {} 失敗：{error}", output.display())))?;
    Ok(log)
}
