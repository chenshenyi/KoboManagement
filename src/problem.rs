//! 錯誤模型：子命令失敗的幾種情況與結束碼。
//!
//! 純函式的預期失敗回傳 `Result<T, String>`（原因字串）；有副作用的函式回傳 `Result<T, Problem>`，
//! 由 `main` 決定怎麼結束（`Usage` 印用法、exit 2；其他印訊息到 stderr，以 `exit_code` 結束）。

use std::fmt;

/// 結束碼：0 成功、1 一般錯誤、2 用法錯誤、3 拒絕（寫入前檢查沒過；上次寫入中斷時唯讀指令也是）、
/// 4 寫入失敗已還原、5 寫入失敗且還原失敗
pub const EXIT_FAILED: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
pub const EXIT_REFUSED: u8 = 3;
pub const EXIT_RESTORED: u8 = 4;
pub const EXIT_RESTORE_FAILED: u8 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// 參數有誤：以子命令的用法說明結束（exit 2）
    Usage(String),
    /// 無法完成（exit 1）；寫入資料庫時代表真機沒被改動
    Fatal(String),
    /// 寫入前的檢查沒過（上次中斷的暫存檔、有交易的 -wal、被鎖住、複製後被改過、空間不足），真機沒被改動（exit 3）；
    /// 上次中斷的暫存檔也擋唯讀的讀取
    Refused(String),
    /// 已動到真機才失敗，已從備份還原（exit 4）
    Restored(String),
    /// 已動到真機才失敗，從備份還原也失敗；訊息含備份位置與手動還原步驟（exit 5）
    RestoreFailed(String),
}

impl Problem {
    pub fn message(&self) -> &str {
        match self {
            Self::Usage(message)
            | Self::Fatal(message)
            | Self::Refused(message)
            | Self::Restored(message)
            | Self::RestoreFailed(message) => message,
        }
    }

    /// 在訊息後面接一行說明，種類（結束碼）不變
    pub fn with_note(self, note: &str) -> Self {
        let append = |message: String| format!("{message}\n{note}");
        match self {
            Self::Usage(message) => Self::Usage(append(message)),
            Self::Fatal(message) => Self::Fatal(append(message)),
            Self::Refused(message) => Self::Refused(append(message)),
            Self::Restored(message) => Self::Restored(append(message)),
            Self::RestoreFailed(message) => Self::RestoreFailed(append(message)),
        }
    }

    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_) => EXIT_USAGE,
            Self::Fatal(_) => EXIT_FAILED,
            Self::Refused(_) => EXIT_REFUSED,
            Self::Restored(_) => EXIT_RESTORED,
            Self::RestoreFailed(_) => EXIT_RESTORE_FAILED,
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// 有副作用的操作的結果
pub type Outcome<T = ()> = Result<T, Problem>;

/// 預期中的失敗（原因字串）轉成無法完成
pub fn fatal<T>(result: Result<T, String>) -> Outcome<T> {
    result.map_err(Problem::Fatal)
}
