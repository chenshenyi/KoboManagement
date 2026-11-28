//! 測試用的故障注入：`KOBO_FAULT=fault:<注入點>[,<注入點>…]`。
//!
//! 值一定要以 `fault:` 開頭才算數；只有 debug 建置或帶 `fault-injection` feature 的建置會讀這個環境變數，
//! 正式的 release 建置（`mise run package`）連讀取的程式碼都沒有編進去。

#[cfg(any(debug_assertions, feature = "fault-injection"))]
use std::env;

/// 寫入流程中可以讓它失敗的地方
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultPoint {
    /// 複製到本機之後（裝置還沒動）
    AfterCopy,
    /// 暫存檔寫好、rename 之前（裝置還沒動）
    BeforeRename,
    /// rename 之後（已動到裝置，要還原）
    AfterRename,
    /// rename 回錯且主檔已不在（FAT 上 rename 覆蓋不是原子的；已動到裝置，要還原）
    RenameLost,
    /// 重讀比對雜湊時當成不符（已動到裝置，要還原）
    Verify,
    /// 還原本身失敗
    Restore,
}

impl FaultPoint {
    #[cfg(any(debug_assertions, feature = "fault-injection"))]
    const ALL: [Self; 6] =
        [Self::AfterCopy, Self::BeforeRename, Self::RenameLost, Self::AfterRename, Self::Verify, Self::Restore];

    pub const fn name(self) -> &'static str {
        match self {
            Self::AfterCopy => "after-copy",
            Self::BeforeRename => "before-rename",
            Self::RenameLost => "rename-lost",
            Self::AfterRename => "after-rename",
            Self::Verify => "verify",
            Self::Restore => "restore",
        }
    }
}

#[cfg(any(debug_assertions, feature = "fault-injection"))]
const FAULT_VARIABLE: &str = "KOBO_FAULT";
#[cfg(any(debug_assertions, feature = "fault-injection"))]
const FAULT_PREFIX: &str = "fault:";

/// 沒有 `fault:` 前綴的值整個忽略；不認得的注入點略過
#[cfg(any(debug_assertions, feature = "fault-injection"))]
pub fn parse_faults(value: &str) -> Vec<FaultPoint> {
    value.strip_prefix(FAULT_PREFIX).map_or_default(|points| {
        points
            .split(',')
            .filter_map(|name| FaultPoint::ALL.into_iter().find(|point| point.name() == name.trim()))
            .collect()
    })
}

#[cfg(any(debug_assertions, feature = "fault-injection"))]
pub fn faults_from_environment() -> Vec<FaultPoint> {
    env::var(FAULT_VARIABLE).map_or_default(|value| parse_faults(&value))
}

#[cfg(not(any(debug_assertions, feature = "fault-injection")))]
pub const fn faults_from_environment() -> Vec<FaultPoint> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_explicit_prefix() {
        for (value, expected) in [
            ("fault:after-copy", vec![FaultPoint::AfterCopy]),
            ("fault:after-rename,restore", vec![FaultPoint::AfterRename, FaultPoint::Restore]),
            ("after-copy", vec![]),
            ("FAULT:after-copy", vec![]),
            ("fault:沒有這個點", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(parse_faults(value), expected, "{value}");
        }
    }
}
