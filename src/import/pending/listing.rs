//! 暫存的匯入資料：列出（`kobo pending`／「整理」頁）與清除（`kobo pending --clear`）。
//! 太舊（記下超過 [`STALE_DAYS`] 天、Kobo 資料庫裡還沒有）或別台 Kobo 匯入時記下的會標出來，可以只清這些；
//! Kobo 已經匯入、只是還沒歸櫃的標「可以歸櫃」，不算太舊。

use std::collections::BTreeSet;
use std::path::Path;

use jiff::{Span, Timestamp};

use super::{PendingBook, PendingFile, load, save};
use crate::device::layout::relative_path;

/// 記下超過這麼多天還在等，就提示可能不需要了（例：匯入後在 Kobo 上刪掉、或換了檔名重新匯入）
pub const STALE_DAYS: i64 = 30;
const HOURS_PER_DAY: i64 = 24;
/// 怎麼清除（CLI 與視窗共用一句；視窗也有按鈕）
pub const CLEAR_HOW: &str = "不需要了可以清除（「整理」頁的「暫存的匯入資料」，或 kobo pending --clear）";

/// 要清掉哪些
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearScope {
    All,
    /// 只清太舊或別台 Kobo 的
    Stale,
}

/// 清單上的標記
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    OtherDevice,
    /// 記下超過 30 天、Kobo 資料庫裡還沒有這本
    Old,
    /// Kobo 已經匯入、還沒歸櫃（下次歸櫃就寫進資料庫；不算太舊、--stale 不清）
    Ready,
}

impl Flag {
    pub const fn label(self) -> &'static str {
        match self {
            Self::OtherDevice => "別台 Kobo",
            Self::Old => "超過 30 天還沒被 Kobo 匯入",
            Self::Ready => "可以歸櫃",
        }
    }

    const fn stale(self) -> bool {
        matches!(self, Self::OtherDevice | Self::Old)
    }
}

/// 判斷標記用的：目前接上的 Kobo 序號、資料庫裡的書（Kobo 沒接上、讀不到時是 None：不標太舊也不標可以歸櫃）、現在時間
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub device: Option<&'a str>,
    pub on_kobo: Option<&'a BTreeSet<String>>,
    pub now: Timestamp,
}

/// 別台 Kobo 匯入時記下的（不知道目前是哪台時不算）
pub fn other_device(book: &PendingBook, device: Option<&str>) -> bool {
    book.device.is_some() && device.is_some() && book.device.as_deref() != device
}

/// 記下超過 [`STALE_DAYS`] 天（時間讀不懂時不算）
pub fn recorded_long_ago(book: &PendingBook, now: Timestamp) -> bool {
    let limit = Span::new().hours(STALE_DAYS * HOURS_PER_DAY);
    book.imported
        .parse::<Timestamp>()
        .ok()
        .and_then(|imported| imported.checked_add(limit).ok())
        .is_some_and(|deadline| deadline < now)
}

pub fn flag(content_id: &str, book: &PendingBook, context: &Context<'_>) -> Option<Flag> {
    if other_device(book, context.device) {
        return Some(Flag::OtherDevice);
    }
    let on_kobo = context.on_kobo?.contains(content_id);
    if on_kobo { Some(Flag::Ready) } else { recorded_long_ago(book, context.now).then_some(Flag::Old) }
}

pub fn label_of(content_id: &str) -> String {
    relative_path(content_id).unwrap_or(content_id).to_owned()
}

/// 一本的一行：路徑、記下的日期、標記、填了什麼
fn book_line(content_id: &str, book: &PendingBook, context: &Context<'_>) -> String {
    let date = book.imported.get(..10).unwrap_or(&book.imported);
    let marked = flag(content_id, book, context).map_or_default(|flag| format!("，{}", flag.label()));
    format!("  {}（記下於 {date}{marked}）：{}", label_of(content_id), book.info.lines().join("、"))
}

/// 列出暫存的資料
pub fn pending_lines(file: &PendingFile, context: &Context<'_>) -> Vec<String> {
    if file.books.is_empty() {
        return vec!["沒有暫存的匯入資料".to_owned()];
    }
    let mut lines = vec![format!("== 暫存的匯入資料（{} 本，Kobo 匯入後歸櫃時寫進資料庫）", file.books.len())];
    lines.extend(file.books.iter().map(|(content_id, book)| book_line(content_id, book, context)));
    lines
}

/// 要清掉的書（`ContentID`）；只清太舊或別台的時候，Kobo 已經匯入、等著歸櫃的不清
pub fn plan_clear(file: &PendingFile, scope: ClearScope, context: &Context<'_>) -> Vec<String> {
    file.books
        .iter()
        .filter(|(content_id, book)| {
            scope == ClearScope::All || flag(content_id, book, context).is_some_and(Flag::stale)
        })
        .map(|(content_id, _)| content_id.clone())
        .collect()
}

pub fn clear_lines(cleared: &[String], apply: bool) -> Vec<String> {
    if cleared.is_empty() {
        return vec!["沒有要清除的暫存資料".to_owned()];
    }
    let verb = if apply { "已清除" } else { "將清除" };
    let mut lines = vec![format!("{verb} {} 本的暫存資料（不改 Kobo 上的書與資料庫）：", cleared.len())];
    lines.extend(cleared.iter().map(|content_id| format!("  {}", label_of(content_id))));
    lines
}

/// 從暫存檔刪掉這些書（讀不懂時不動）
pub fn remove_books(path: &Path, content_ids: &[String]) -> Result<(), String> {
    if content_ids.is_empty() {
        return Ok(());
    }
    let removed: BTreeSet<&str> = content_ids.iter().map(String::as_str).collect();
    let mut file = load(path)?;
    file.books.retain(|content_id, _| !removed.contains(content_id.as_str()));
    save(path, &file)
}
