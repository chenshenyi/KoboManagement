//! 備份 KoboReader.sqlite（主檔與存在的 -wal、-shm）到 `backups/db/`（`paths`），只保留最近幾份。
//!
//! 檔名：`KoboReader-<當地時間 YYYYmmdd-HHMMSS>[-<序號>].sqlite`，-wal／-shm 接在主檔名後面。
//! 輪替只刪符合這個命名的檔，資料夾裡其他檔案不動。`Kobo eReader.conf` 的備份用同樣的時間與序號，
//! 名稱換成 `Kobo eReader-….conf`（`BackupNaming`），放在 `backups/conf/`。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::iter;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::writeback::remove_if_exists;
use crate::device::layout::{SHM_SUFFIX, WAL_SUFFIX, sidecar};
use crate::paths::create_private_dir;

/// 成功寫入後保留的備份份數（一份＝主檔與它的 -wal／-shm）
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

/// `KoboReader.sqlite` 的備份
pub const DATABASE_NAMING: BackupNaming = BackupNaming { prefix: "KoboReader-", suffix: ".sqlite" };

/// 先以 0600 建立新檔再寫內容，中途不會有沿用來源權限的時候；目標已存在時失敗（備份不覆蓋）
pub fn copy_private(source: &Path, target: &Path) -> io::Result<()> {
    let mut input = fs::File::open(source)?;
    let mut output = fs::OpenOptions::new().write(true).create_new(true).mode(BACKUP_MODE).open(target)?;
    io::copy(&mut input, &mut output)?;
    // umask 只會拿掉權限，保險起見明確設一次
    output.set_permissions(fs::Permissions::from_mode(BACKUP_MODE))?;
    output.sync_all()
}

/// 一次寫入的備份
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupSet {
    pub main: PathBuf,
    /// 有一起備份的 -wal／-shm
    pub sidecars: Vec<PathBuf>,
}

impl BackupSet {
    pub fn files(&self) -> impl Iterator<Item = &PathBuf> {
        iter::once(&self.main).chain(&self.sidecars)
    }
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

/// 複製主檔與存在的 -wal、-shm；中途失敗時刪掉已複製的部分
pub fn create_backup(directory: &Path, now: Timestamp, database: &Path) -> io::Result<BackupSet> {
    create_private_dir(directory)?;
    let mut set = BackupSet { main: backup_path(directory, now, DATABASE_NAMING), sidecars: Vec::new() };
    let mut copy_all = || -> io::Result<()> {
        copy_private(database, &set.main)?;
        for suffix in [WAL_SUFFIX, SHM_SUFFIX] {
            let source = sidecar(database, suffix);
            if source.is_file() {
                let target = sidecar(&set.main, suffix);
                set.sidecars.push(target.clone());
                copy_private(&source, &target)?;
            }
        }
        Ok(())
    };
    match copy_all() {
        Ok(()) => Ok(set),
        Err(error) => {
            remove_backup(&set);
            Err(error)
        }
    }
}

/// 刪掉這次的備份（裝置沒被改動時，備份跟裝置上的一樣，留著沒有用）
pub fn remove_backup(set: &BackupSet) {
    for path in set.files() {
        remove_if_exists(path).unwrap_or_default();
    }
}

/// 檔名符合備份的命名時，回傳它屬於哪一份（時間、序號；沒有序號是 0）
pub fn backup_key(name: &str, naming: BackupNaming) -> Option<(String, u32)> {
    let main = name
        .strip_suffix(WAL_SUFFIX)
        .or_else(|| name.strip_suffix(SHM_SUFFIX))
        .unwrap_or(name)
        .strip_suffix(naming.suffix)?
        .strip_prefix(naming.prefix)?;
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

/// 最新一份備份的主檔
pub fn latest_backup(directory: &Path, naming: BackupNaming) -> Option<PathBuf> {
    fs::read_dir(directory)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            let is_main = name.ends_with(naming.suffix);
            backup_key(name, naming).filter(|_| is_main).map(|key| (key, path))
        })
        .max()
        .map(|(_, path)| path)
}

/// 只保留最新的 keep 份；回傳刪掉的檔案。刪不掉的略過（不影響已完成的寫入）
pub fn rotate_backups(directory: &Path, keep: usize, naming: BackupNaming) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(directory) else { return Vec::new() };
    let mut sets: BTreeMap<(String, u32), Vec<PathBuf>> = BTreeMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let key = path.file_name().and_then(|name| name.to_str()).and_then(|name| backup_key(name, naming));
        if let Some(key) = key.filter(|_| path.is_file()) {
            sets.entry(key).or_default().push(path);
        }
    }
    let expired = sets.len().saturating_sub(keep);
    sets.into_values().take(expired).flatten().filter(|path| remove_if_exists(path).is_ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_second_gets_numbered_names() {
        let directory = tempfile::tempdir().unwrap();
        let now: Timestamp = "2026-11-09T07:36:43Z".parse().unwrap();
        let first = backup_path(directory.path(), now, DATABASE_NAMING);
        fs::write(&first, b"").unwrap();
        let second = backup_path(directory.path(), now, DATABASE_NAMING);
        fs::write(&second, b"").unwrap();
        let third = backup_path(directory.path(), now, DATABASE_NAMING);
        let stem = first.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let suffixes: Vec<String> = [&first, &second, &third]
            .iter()
            .map(|path| path.file_name().unwrap_or_default().to_string_lossy().replacen(&stem, "", 1))
            .collect();
        assert_eq!(suffixes, [".sqlite", "-1.sqlite", "-2.sqlite"]);
    }

    #[test]
    fn backups_are_private_whatever_the_source_mode() {
        let source = tempfile::tempdir().unwrap();
        let database = source.path().join("KoboReader.sqlite");
        for (path, mode) in [(database.clone(), 0o700), (sidecar(&database, WAL_SUFFIX), 0o644)] {
            fs::write(&path, b"x").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }
        let directory = tempfile::tempdir().unwrap();
        let set = create_backup(directory.path(), "2026-11-25T05:00:00Z".parse().unwrap(), &database).unwrap();
        assert_eq!(set.sidecars.len(), 1);
        for path in set.files() {
            let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, BACKUP_MODE, "{}", path.display());
        }
    }

    #[test]
    fn recognises_only_own_names() {
        for (name, expected) in [
            ("KoboReader-20261109-073643.sqlite", Some(("20261109-073643", 0))),
            ("KoboReader-20261109-073643-2.sqlite", Some(("20261109-073643", 2))),
            ("KoboReader-20261109-073643-2.sqlite-wal", Some(("20261109-073643", 2))),
            ("KoboReader-20261109-073643.sqlite-shm", Some(("20261109-073643", 0))),
            ("KoboReader-20261109-073643.sqlite.bak", None),
            ("KoboReader-2026119-073643.sqlite", None),
            ("KoboReader-20261109-073643-.sqlite", None),
            ("KoboReader-20261109-073643-x.sqlite", None),
            ("KoboReader.sqlite", None),
            ("Other-20261109-073643.sqlite", None),
            ("notes.txt", None),
        ] {
            let actual = backup_key(name, DATABASE_NAMING);
            assert_eq!(actual, expected.map(|(stamp, counter)| (stamp.to_owned(), counter)), "{name}");
        }
    }

    #[test]
    fn rotation_keeps_newest_sets_and_foreign_files() {
        let directory = tempfile::tempdir().unwrap();
        let mut names = Vec::new();
        for day in 1..=22 {
            names.push(format!("KoboReader-202611{day:02}-120000.sqlite"));
        }
        names.push("KoboReader-20261101-120000.sqlite-wal".to_owned());
        names.push("KoboReader-20261101-120000-1.sqlite".to_owned());
        names.push("KoboReader-20261122-120000-1.sqlite".to_owned());
        names.push("KoboReader-20261122-120000-1.sqlite-shm".to_owned());
        let foreign = ["notes.txt", "KoboReader-手動.sqlite", "Other-20261101-120000.sqlite"];
        for name in names.iter().map(String::as_str).chain(foreign) {
            fs::write(directory.path().join(name), b"x").unwrap();
        }
        let mut removed: Vec<String> = rotate_backups(directory.path(), 20, DATABASE_NAMING)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        removed.sort();
        // 24 份：最舊的 4 份（11/01、11/01-1、11/02、11/03）被刪，含 11/01 的 -wal
        assert_eq!(
            removed,
            [
                "KoboReader-20261101-120000-1.sqlite",
                "KoboReader-20261101-120000.sqlite",
                "KoboReader-20261101-120000.sqlite-wal",
                "KoboReader-20261102-120000.sqlite",
                "KoboReader-20261103-120000.sqlite",
            ]
        );
        for name in foreign {
            assert!(directory.path().join(name).exists(), "{name}");
        }
        assert!(directory.path().join("KoboReader-20261122-120000-1.sqlite-shm").exists());
    }
}
