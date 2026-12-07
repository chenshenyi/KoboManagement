//! Plato 的閱讀紀錄：`<書庫>/.reading-states/<識別碼>.json`（Plato 的 `ReaderInfo`）。
//!
//! 沒有這個檔表示還沒讀過。`currentPage`／`pagesCount` 在 PDF 是頁數，在 epub 是內容的位元組位置與總長，
//! 兩者相除都是進度。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::database::READING_STATES_DIR;

/// 閱讀狀態（對應 Kobo 的未讀／閱讀中／已讀）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Unread,
    Reading,
    Finished,
}

impl Status {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unread => "未讀",
            Self::Reading => "閱讀中",
            Self::Finished => "已讀",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadingState {
    pub current_page: u64,
    pub pages_count: u64,
    pub finished: bool,
    /// 最後開啟的時間（Plato 的日期格式）
    pub opened: String,
    pub bookmarks: usize,
    pub annotations: usize,
}

impl ReadingState {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let entry: Map<String, Value> =
            serde_json::from_slice(bytes).map_err(|error| format!("讀不懂閱讀紀錄：{error}"))?;
        let number = |key: &str| entry.get(key).and_then(Value::as_u64).unwrap_or_default();
        let count = |key: &str| entry.get(key).and_then(Value::as_array).map_or(0, Vec::len);
        Ok(Self {
            current_page: number("currentPage"),
            pages_count: number("pagesCount"),
            finished: entry.get("finished").and_then(Value::as_bool).unwrap_or_default(),
            opened: entry.get("opened").and_then(Value::as_str).unwrap_or_default().to_owned(),
            bookmarks: count("bookmarks"),
            annotations: count("annotations"),
        })
    }

    /// 進度百分比（0–100，四捨五入）；讀完是 100
    pub fn percent(&self) -> u8 {
        if self.finished {
            return 100;
        }
        // 四捨五入：(目前 × 200 + 總數) ÷ (總數 × 2)
        let ratio = (u128::from(self.current_page) * 200 + u128::from(self.pages_count))
            .checked_div(u128::from(self.pages_count) * 2)
            .unwrap_or_default();
        u8::try_from(ratio.min(100)).unwrap_or(100)
    }
}

pub const fn status(state: Option<&ReadingState>) -> Status {
    match state {
        None => Status::Unread,
        Some(state) if state.finished => Status::Finished,
        Some(_) => Status::Reading,
    }
}

pub fn state_path(home: &Path, id: &str) -> PathBuf {
    home.join(READING_STATES_DIR).join(format!("{id}.json"))
}

/// 讀一本書的閱讀紀錄；沒有檔案或讀不懂時是 None（讀不懂的不影響其他書）
pub fn read_state(home: &Path, id: &str) -> Option<ReadingState> {
    fs::read(state_path(home, id)).ok().and_then(|bytes| ReadingState::parse(&bytes).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_and_status() {
        let reading = ReadingState::parse(br#"{"currentPage": 30, "pagesCount": 120, "finished": false, "bookmarks": [3, 9], "opened": "2026-11-03 21:00:00"}"#).unwrap();
        assert_eq!((reading.percent(), reading.bookmarks, status(Some(&reading))), (25, 2, Status::Reading));
        let finished = ReadingState::parse(br#"{"currentPage": 3, "pagesCount": 120, "finished": true}"#).unwrap();
        assert_eq!((finished.percent(), status(Some(&finished))), (100, Status::Finished));
        assert_eq!(ReadingState::default().percent(), 0, "沒有頁數");
        assert_eq!(status(None), Status::Unread);
        assert!(ReadingState::parse(b"[]").is_err());
    }
}
