//! 閱讀紀錄排成 Markdown（純函式）。CLI 印到 stdout、匯出寫進檔案，內容相同。

use crate::device::layout::relative_path;
use crate::device::reading::{Annotation, AnnotationKind, ReadingEntry, ReadingLog, kobo_time};
use crate::device::report::read_status_label;

const HEADING: &str = "# Kobo 閱讀紀錄";
pub const TIME_NOTE: &str = "- 時間是 Kobo 記錄的 UTC 時間";
const NO_RECORD: &str = "沒有任何閱讀紀錄。";
const NOT_RECORDED: &str = "沒有紀錄";
const UNDER_A_MINUTE: &str = "不到 1 分鐘";
const STORE_SOURCE: &str = "書城";
const SECONDS_PER_MINUTE: i64 = 60;
const MINUTES_PER_HOUR: i64 = 60;
/// Markdown 會當成語法的字元，在文字裡一律加反斜線
const MARKDOWN_SPECIAL: [char; 11] = ['\\', '`', '*', '_', '[', ']', '<', '>', '#', '|', '~'];

/// 秒數寫成「2 小時 5 分鐘」；0 或負數是「沒有紀錄」
pub fn format_duration(seconds: i64) -> String {
    if seconds <= 0 {
        return NOT_RECORDED.to_owned();
    }
    let minutes = seconds.div_euclid(SECONDS_PER_MINUTE);
    let (hours, minutes) = (minutes.div_euclid(MINUTES_PER_HOUR), minutes.rem_euclid(MINUTES_PER_HOUR));
    match (hours, minutes) {
        (0, 0) => UNDER_A_MINUTE.to_owned(),
        (0, _) => format!("{minutes} 分鐘"),
        (_, 0) => format!("{hours} 小時"),
        _ => format!("{hours} 小時 {minutes} 分鐘"),
    }
}

/// 一行文字：換行與連續空白併成一個空白，Markdown 語法字元加反斜線
pub fn inline_text(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut escaped = String::with_capacity(joined.len());
    for character in joined.chars() {
        if MARKDOWN_SPECIAL.contains(&character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn summary_lines(log: &ReadingLog) -> Vec<String> {
    let untouched = if log.untouched > 0 {
        format!("（另有 {} 本沒有閱讀紀錄，未列出）", log.untouched)
    } else {
        String::new()
    };
    let books = format!("- 有閱讀紀錄的書：{} 本{untouched}", log.entries.len());
    let counts: Vec<String> = AnnotationKind::ALL
        .into_iter()
        .filter_map(|kind| Some((kind, log.count(kind))).filter(|(_, count)| *count > 0))
        .map(|(kind, count)| format!("{} {count}", kind.label()))
        .collect();
    let annotations = if counts.is_empty() { "沒有".to_owned() } else { counts.join("、") };
    vec![
        books,
        format!("- 累計閱讀時間：{}", format_duration(log.total_seconds())),
        format!("- 書籤與標註：{annotations}"),
        TIME_NOTE.to_owned(),
    ]
}

pub fn annotation_lines(index: usize, annotation: &Annotation) -> Vec<String> {
    let location = match (annotation.chapter.trim(), annotation.chapter_percent) {
        ("", Some(percent)) => format!("章節 {percent}%"),
        ("", None) => String::new(),
        (chapter, Some(percent)) => format!("{}，章節 {percent}%", inline_text(chapter)),
        (chapter, None) => inline_text(chapter),
    };
    let parts = [format!("{}. **{}**", index + 1, annotation.kind.label()), location, kobo_time(&annotation.created)];
    let mut lines = vec![parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")];
    for (label, text) in [("原文", &annotation.text), ("筆記", &annotation.note)] {
        if !text.trim().is_empty() {
            lines.push(format!("   - {label}：{}", inline_text(text)));
        }
    }
    lines
}

fn entry_lines(entry: &ReadingEntry) -> Vec<String> {
    let book = &entry.book;
    let mut lines = vec![String::new(), format!("## {}", inline_text(entry.name())), String::new()];
    if !book.author.trim().is_empty() {
        lines.push(format!("- 作者：{}", inline_text(&book.author)));
    }
    lines.push(
        relative_path(&book.content_id)
            .map_or_else(|| format!("- 來源：{STORE_SOURCE}"), |relative| format!("- 檔案：{}", inline_text(relative))),
    );
    lines.push(format!("- 進度：{}%（{}）", book.percent_read, read_status_label(book.read_status)));
    lines.push(format!("- 累計閱讀時間：{}", format_duration(book.seconds)));
    let last_read = if book.last_read.is_empty() { NOT_RECORDED.to_owned() } else { kobo_time(&book.last_read) };
    lines.push(format!("- 最後閱讀：{last_read}"));
    if !entry.annotations.is_empty() {
        lines.extend([String::new(), format!("### 書籤與標註（{}）", entry.annotations.len()), String::new()]);
        lines.extend(entry.annotations.iter().enumerate().flat_map(|(index, item)| annotation_lines(index, item)));
    }
    lines
}

/// 整份 Markdown 的每一行
pub fn reading_log_lines(log: &ReadingLog) -> Vec<String> {
    let mut lines = vec![HEADING.to_owned(), String::new()];
    lines.extend(summary_lines(log));
    if log.entries.is_empty() {
        lines.extend([String::new(), NO_RECORD.to_owned()]);
    }
    lines.extend(log.entries.iter().flat_map(entry_lines));
    lines
}

/// 寫進檔案的內容：跟 CLI 印到 stdout 的位元組相同（每行接換行）
pub fn reading_log_text(log: &ReadingLog) -> String {
    let mut text = reading_log_lines(log).join("\n");
    text.push('\n');
    text
}
