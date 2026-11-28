//! 改書庫的操作：歸櫃與移動書櫃、改標題（單本與批次）、書籍資料與已讀／未讀、刪除筆記與生字、把改標題與書櫃合成一次寫入，以及指定書時用的找書。

pub mod batch;
pub mod changes;
pub mod lookup;
pub mod metadata;
pub mod notes;
pub mod renaming;
pub mod shelving;

use std::fmt;

/// 寫入交易裡的失敗（`write_database` 的閉包回傳）：SQLite 本身的錯誤，或要改的值在預覽之後被改過
#[derive(Debug)]
pub enum EditError {
    Sqlite(rusqlite::Error),
    /// 過期：說明哪本書被改過、沒有寫入（直接顯示給使用者）
    Stale(String),
    /// 交易內的其他失敗（例：刪除前另存被刪的內容失敗）：整批不寫
    Aborted(String),
}

impl From<rusqlite::Error> for EditError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(error) => error.fmt(f),
            Self::Stale(reason) | Self::Aborted(reason) => f.write_str(reason),
        }
    }
}
