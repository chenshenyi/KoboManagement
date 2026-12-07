//! 寫入 Kobo 前的備份：存到 `backups/<種類>/`（`paths`），檔名 `<前綴><當地時間 YYYYmmdd-HHMMSS>[-<序號>]<副檔名>`，
//! 只保留最近幾份。輪替只刪符合這個命名的檔，資料夾裡其他檔案不動。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::writeback::remove_if_exists;
use crate::paths::create_private_dir;

/// 成功寫入後保留的備份份數
pub const BACKUPS_KEPT: usize = 20;
const BACKUP_STAMP_FORMAT: &str = "%Y%m%d-%H%M%S";
const DATE_DIGITS: usize = 8;
const TIME_DIGITS: usize = 6;
/// 備份檔只給自己讀寫。`fs::copy` 會沿用來源的權限：FAT 上的 Kobo 檔案在 macOS 是 0700（-rwx------），
/// 一般磁碟上的複本是 0644，備份權限會跟著來源不一致（2026-11-25 實測），所以自己建檔、一律 0600
const BACKUP_MODE: u32 = 0o600;

/// 備份檔名的開頭與結尾（中間是時間與序號）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupNaming {
    pub prefix: &'static str,
    pub suffix: &'static str,
}

/// 依時間（當地時間）命名；同一秒內已有備份時加上序號，不覆蓋先前的備份
pub fn backup_path(directory: &Path, now: Timestamp, naming: BackupNaming) -> PathBuf {
    let stem = format!("{}{}", naming.prefix, now.to_zoned_datetime(TimeZone::system()).strftime(BACKUP_STAMP_FORMAT));
    let suffix = naming.suffix;
    let mut candidate = directory.join(format!("{stem}{suffix}"));
    let mut counter = 1;
    while candidate.exists() {
        candidate = directory.join(format!("{stem}-{counter}{suffix}"));
        counter += 1;
    }
    candidate
}

/// 把 bytes 存成一份新的備份（0600，不覆蓋舊的）；回傳備份的位置
pub fn save_backup(directory: &Path, now: Timestamp, naming: BackupNaming, bytes: &[u8]) -> io::Result<PathBuf> {
    create_private_dir(directory)?;
    let path = backup_path(directory, now, naming);
    let mut output = fs::OpenOptions::new().write(true).create_new(true).mode(BACKUP_MODE).open(&path)?;
    let written = io::Write::write_all(&mut output, bytes)
        .and_then(|()| output.set_permissions(fs::Permissions::from_mode(BACKUP_MODE)))
        .and_then(|()| output.sync_all());
    if written.is_err() {
        remove_if_exists(&path).unwrap_or_default();
    }
    written.map(|()| path)
}

/// 檔名符合備份的命名時，回傳它屬於哪一份（時間、序號；沒有序號是 0）
pub fn backup_key(name: &str, naming: BackupNaming) -> Option<(String, u32)> {
    let main = name.strip_suffix(naming.suffix)?.strip_prefix(naming.prefix)?;
    let (date, rest) = main.split_once('-')?;
    let (time, counter) = rest.split_once('-').map_or((rest, None), |(time, counter)| (time, Some(counter)));
    let digits = |text: &str, length: usize| text.len() == length && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(date, DATE_DIGITS) || !digits(time, TIME_DIGITS) {
        return None;
    }
    let counter = match counter {
        None => 0,
        Some(text) if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) => text.parse().ok()?,
        Some(_) => return None,
    };
    Some((format!("{date}-{time}"), counter))
}

/// 只保留最新的 keep 份；回傳刪掉的檔案。刪不掉的略過（不影響已完成的寫入）
pub fn rotate_backups(directory: &Path, keep: usize, naming: BackupNaming) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(directory) else { return Vec::new() };
    let mut backups: BTreeMap<(String, u32), PathBuf> = BTreeMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let key = path.file_name().and_then(|name| name.to_str()).and_then(|name| backup_key(name, naming));
        if let Some(key) = key.filter(|_| path.is_file()) {
            backups.insert(key, path);
        }
    }
    let expired = backups.len().saturating_sub(keep);
    backups.into_values().take(expired).filter(|path| remove_if_exists(path).is_ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMING: BackupNaming = BackupNaming { prefix: "metadata-", suffix: ".json" };

    #[test]
    fn same_second_gets_numbered_names_and_private_files() {
        let directory = tempfile::tempdir().unwrap();
        let now: Timestamp = "2026-11-09T07:36:43Z".parse().unwrap();
        let first = save_backup(directory.path(), now, NAMING, b"1").unwrap();
        let second = save_backup(directory.path(), now, NAMING, b"2").unwrap();
        assert_ne!(first, second);
        assert!(second.to_string_lossy().ends_with("-1.json"), "{}", second.display());
        assert_eq!(fs::metadata(&first).unwrap().permissions().mode() & 0o777, BACKUP_MODE);
        assert_eq!(fs::read(&second).unwrap(), b"2");
    }

    #[test]
    fn rotation_keeps_the_newest_and_ignores_other_files() {
        let directory = tempfile::tempdir().unwrap();
        for second in 0..4 {
            let now: Timestamp = format!("2026-11-09T07:36:4{second}Z").parse().unwrap();
            save_backup(directory.path(), now, NAMING, b"x").unwrap();
        }
        fs::write(directory.path().join("notes.txt"), b"").unwrap();
        assert_eq!(rotate_backups(directory.path(), 2, NAMING).len(), 2);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 3);
        for name in ["metadata-20261109-073643.json.tmp", "other-20261109-073643.json", "metadata-2026-07.json"] {
            assert_eq!(backup_key(name, NAMING), None, "{name}");
        }
    }
}
