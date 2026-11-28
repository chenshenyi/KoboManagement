//! 裝置快照與差異：每次讀取 Kobo（每個子命令、視窗的「重新讀取」）把資料庫與 `.kobo` 底下的設定檔複製到
//! `<資料>/kobo-management/snapshots/<序號>/`（`paths`；每台 Kobo 分開），以「上次接上 Kobo」為基準列出這段期間的變化（`diff`、總覽的「跟上次比較」）。
//!
//! - 一次連線一份（`store`）：同一次連線內工具自己寫入後重讀，原地更新這次連線的那份，比較基準不變；
//!   資料庫在工具以外被改過（Kobo 拔掉用過再接上）才算新的一次連線。
//! - 每台 Kobo（`.kobo/version` 的序號）分開：只跟同一台比較，保留最近 `KOBO_SNAPSHOTS_KEPT`（預設 10）次連線也是算同一台的；
//!   一次連線寫入再多次也不會把舊連線輪掉。
//! - 存不了快照只是警告，讀取與寫入照常；對 Kobo 只讀不寫。快照含設定檔（可能有帳號資訊），資料夾只有本人能讀寫。

pub mod changes;
mod store;
#[cfg(test)]
mod tests;

use std::env;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use jiff::civil::DateTime;

use crate::device::database::backup::backup_key;
use crate::device::database::check_interrupted_write;
use crate::device::info::device_serial;
use crate::device::layout::DB_RELATIVE;
use crate::device::library::{Library, read_library};
use crate::paths::{Kind, app_dir};
use crate::problem::{Outcome, Problem};
use changes::{LibraryChanges, compare_libraries};
pub use store::Saved;
use store::{SNAPSHOT_NAMING, current_connection, list_snapshots, note_own_write, save};

/// `<資料>/kobo-management/` 底下的快照資料夾
pub const SNAPSHOTS_DIR: &str = "snapshots";
pub const DEFAULT_SNAPSHOTS_KEPT: usize = 10;
/// 保留幾次連線的環境變數（正整數）；沒設時是 [`DEFAULT_SNAPSHOTS_KEPT`]
pub const SNAPSHOTS_KEPT_VARIABLE: &str = "KOBO_SNAPSHOTS_KEPT";
const STAMP_FORMAT: &str = "%Y%m%d-%H%M%S";
const UNKNOWN_DEVICE: &str = "unknown-device";
const LABEL_FORMAT: &str = "%Y-%m-%d %H:%M";

/// 環境變數的值 → 保留幾次連線；沒設時用預設值
pub fn parse_kept(value: Option<&str>) -> Result<usize, String> {
    let Some(text) = value else { return Ok(DEFAULT_SNAPSHOTS_KEPT) };
    match text.trim().parse::<usize>() {
        Ok(count) if count > 0 => Ok(count),
        _ => Err(format!("{SNAPSHOTS_KEPT_VARIABLE} 要是正整數（保留幾次連線的裝置快照），目前是「{text}」")),
    }
}

/// 快照的根目錄：`<資料>/kobo-management/snapshots`（底下每台 Kobo 一個資料夾）
pub fn snapshots_root() -> Outcome<PathBuf> {
    Ok(app_dir(Kind::Data)?.join(SNAPSHOTS_DIR))
}

/// 每台 Kobo 的資料夾名稱：`.kobo/version` 的序號（只留英數、`-`、`_`）；讀不到序號時是 `unknown-device`
pub fn device_folder(serial: Option<&str>) -> String {
    let cleaned: String = serial
        .unwrap_or_default()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
        .collect();
    if cleaned.is_empty() { UNKNOWN_DEVICE.to_owned() } else { cleaned }
}

/// 這台 Kobo 的快照資料夾：只跟同一台比較、輪替也只算同一台（接過別的 Kobo 不會把這台的快照輪掉）
pub fn snapshot_directory(volume: &Path) -> Outcome<PathBuf> {
    Ok(snapshots_root()?.join(device_folder(device_serial(volume).as_deref())))
}

/// 讀取 Kobo 前呼叫：存這次的快照。資料庫不存在或上次寫入中斷時不存（讀取本身會說明原因）；
/// 失敗時回傳原因，呼叫端只當警告（[`snapshot_warning`]），讀取照常
pub fn take_snapshot(volume: &Path) -> Result<Option<Saved>, String> {
    let database = volume.join(DB_RELATIVE);
    if !database.is_file() || check_interrupted_write(&database).is_err() {
        return Ok(None);
    }
    let keep = parse_kept(env::var(SNAPSHOTS_KEPT_VARIABLE).ok().as_deref())?;
    let directory = snapshot_directory(volume).map_err(|problem| problem.message().to_owned())?;
    save(volume, &directory, Timestamp::now(), keep)
        .map(Some)
        .map_err(|error| format!("寫入 {} 失敗：{error}", directory.display()))
}

/// 存不了快照時給使用者的提示（CLI 印到 stderr、視窗寫在「跟上次比較」）
pub fn snapshot_warning(reason: &str) -> String {
    format!("注意：這次沒有存到裝置快照（{reason}），讀取照常，但無法跟上次接上時比較。")
}

/// 寫入資料庫前呼叫：裝置上的資料庫是不是這次連線的快照記得的狀態（是的話寫入後要記下來）
pub fn connection_before_write(database: &Path) -> Option<PathBuf> {
    // `<磁碟>/.kobo/KoboReader.sqlite` → 磁碟
    let volume = database.parent()?.parent()?;
    current_connection(&snapshot_directory(volume).ok()?, database)
}

/// 寫入資料庫成功後呼叫：把新的狀態記成這次連線內工具自己的寫入，重讀時不換比較基準。記不下來時略過
/// （下次讀取會把它當成新的一次連線，只影響比較的基準，不影響寫入）
pub fn remember_own_write(connection: Option<&Path>, database: &Path) {
    if let Some(snapshot) = connection {
        note_own_write(snapshot, database).unwrap_or_default();
    }
}

/// 快照資料夾名稱 → 顯示用的時間（`2026-11-24 10:15`，同一秒的第二份起加「#序號」）
pub fn snapshot_label(snapshot: &Path) -> String {
    let name = snapshot.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let Some((stamp, counter)) = backup_key(&name, SNAPSHOT_NAMING) else { return name };
    let time = DateTime::strptime(STAMP_FORMAT, &stamp).map_or(stamp, |time| time.strftime(LABEL_FORMAT).to_string());
    if counter == 0 { time } else { format!("{time} #{counter}") }
}

/// 跟上次接上時的比較
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// 上次連線的時間（[`snapshot_label`]）
    pub previous: String,
    pub changes: LibraryChanges,
}

/// 現在的書庫跟這台 Kobo 上次連線的快照比較（最新一份是這次連線，比的是前一份，內容是上次連線最後看到的狀態）；
/// 只有一次連線時回傳 None
pub fn compare_with_previous(volume: &Path, library: &Library) -> Outcome<Option<Comparison>> {
    let mut snapshots = list_snapshots(&snapshot_directory(volume)?);
    snapshots.pop();
    let Some(previous) = snapshots.pop() else { return Ok(None) };
    let before = read_library(&previous.join(DB_RELATIVE))
        .map_err(|problem| Problem::Fatal(format!("讀取上次接上時的快照失敗：{}", problem.message())))?;
    Ok(Some(Comparison { previous: snapshot_label(&previous), changes: compare_libraries(&before, library) }))
}
