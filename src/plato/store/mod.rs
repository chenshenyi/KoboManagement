//! 開啟 Plato 的書庫與寫回 `.metadata.json`：寫回一律經 [`Library::write`]。
//!
//! 什麼時候改是安全的：Plato 在 USB 分享前把書庫寫到磁碟、拔掉 USB 後從磁碟重讀並掃描新檔
//! （Plato 的 `app.rs`：`PrepareShare` 前 `library.flush()`，`Unplug` 時 `library.reload()` 再 `import`），
//! Plato 沒在執行時（從原廠介面接 USB）也不會蓋掉這裡的改動。

mod backup;
mod writeback;

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use jiff::Timestamp;

use super::database::{Database, METADATA_FILE};
use super::settings::{SETTINGS_FILE, library_location};
use crate::paths::backups_dir;
use crate::problem::{Outcome, Problem};
use backup::{BACKUPS_KEPT, BackupNaming, rotate_backups, save_backup};
use writeback::{remove_if_exists, replace_with, staging_path};

/// 書庫資料的備份：`backups/plato/metadata-<時間>.json`
const BACKUP_DIR: &str = "plato";
const NAMING: BackupNaming = BackupNaming { prefix: "metadata-", suffix: ".json" };

/// 讀進來的書庫：寫回時比對讀取時的內容，中間被改過就拒絕
#[derive(Debug, Clone)]
pub struct Library {
    /// 書庫資料夾（Mac 上的路徑）
    pub home: PathBuf,
    pub database: Database,
    original: Vec<u8>,
}

fn read_failed(path: &Path, error: &io::Error) -> Problem {
    Problem::Fatal(format!("讀取 {} 失敗：{error}", path.display()))
}

/// 開啟 Kobo 上 Plato 選用的書庫
pub fn open(volume: &Path) -> Outcome<Library> {
    let settings_path = volume.join(SETTINGS_FILE);
    let settings = match fs::read_to_string(&settings_path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(read_failed(&settings_path, &error)),
    };
    let location = library_location(settings.as_deref()).map_err(Problem::Fatal)?;
    let home = volume.join(&location.relative);
    let path = home.join(METADATA_FILE);
    if staging_path(&path).exists() {
        return Err(Problem::Refused(format!(
            "上次寫入 {} 時中斷，留下了暫存檔 {}；先確認書庫資料完整（備份在 {}），再刪掉暫存檔",
            path.display(),
            staging_path(&path).display(),
            backup_directory()?.display()
        )));
    }
    let original = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err(Problem::Fatal(format!(
                "找不到 Plato 的書庫資料 {}：先在 Kobo 上開一次 Plato，讓它建立書庫",
                path.display()
            )));
        }
        Err(error) => return Err(read_failed(&path, &error)),
    };
    let database =
        Database::parse(&original).map_err(|reason| Problem::Fatal(format!("{}：{reason}", path.display())))?;
    Ok(Library { home, database, original })
}

/// 書庫資料的備份資料夾
pub fn backup_directory() -> Outcome<PathBuf> {
    Ok(backups_dir()?.join(BACKUP_DIR))
}

impl Library {
    pub fn metadata_path(&self) -> PathBuf {
        self.home.join(METADATA_FILE)
    }

    /// 在讀進來的資料上套用 edit 再寫回 Kobo，備份放在 backups（平常是 [`backup_directory`]）；內容沒變時不寫。
    /// 寫回前備份、確認檔案在讀取後沒被改過，寫完讀回比對，不符時從備份還原。
    /// 回傳這次的備份（沒寫時是 None）
    pub fn write(
        &self,
        directory: &Path,
        edit: impl FnOnce(&mut Database) -> Result<(), String>,
    ) -> Outcome<Option<PathBuf>> {
        let mut database = self.database.clone();
        edit(&mut database).map_err(Problem::Refused)?;
        if database == self.database {
            return Ok(None);
        }
        let bytes = database.to_bytes().map_err(Problem::Fatal)?;
        let path = self.metadata_path();
        let unchanged = || -> Result<(), String> {
            let current = fs::read(&path).map_err(|error| format!("讀取 {}：{error}", path.display()))?;
            if current == self.original {
                Ok(())
            } else {
                Err(format!("{} 在讀取之後被改過（Plato 或其他程式），重新讀取再試", path.display()))
            }
        };
        unchanged().map_err(Problem::Refused)?;
        let backup = save_backup(directory, Timestamp::now(), NAMING, &self.original).map_err(|error| {
            Problem::Fatal(format!("備份書庫資料到 {} 失敗（Kobo 沒被改動）：{error}", directory.display()))
        })?;
        let work = tempfile::tempdir().map_err(|error| Problem::Fatal(format!("建立暫存目錄失敗：{error}")))?;
        let local = work.path().join(METADATA_FILE);
        fs::write(&local, &bytes).map_err(|error| Problem::Fatal(format!("寫入暫存檔失敗：{error}")))?;
        replace_with(&local, &path, unchanged).map_err(|reason| {
            remove_if_exists(&backup).unwrap_or_default();
            Problem::Fatal(format!("寫入書庫資料失敗（Kobo 沒被改動）：{reason}"))
        })?;
        if fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
            return Err(restore(&backup, &path));
        }
        rotate_backups(directory, BACKUPS_KEPT, NAMING);
        Ok(Some(backup))
    }
}

fn restore(backup: &Path, path: &Path) -> Problem {
    match replace_with(backup, path, || Ok(())) {
        Ok(()) => Problem::Restored(format!("寫入後讀回的書庫資料不符，已從備份還原（{}）", backup.display())),
        Err(reason) => Problem::RestoreFailed(format!(
            "寫入後讀回的書庫資料不符，從備份還原也失敗：{reason}\n手動還原：把 {} 複製成 {}",
            backup.display(),
            path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "{\n  \"00000000000000AA\": {\n    \"title\": \"舊\",\n    \"file\": {\"path\": \"Books/a.epub\", \"kind\": \"epub\", \"size\": 1},\n    \"added\": \"2026-11-01 08:00:00\"\n  }\n}";

    fn volume_with(settings: Option<&str>, library: &str) -> tempfile::TempDir {
        let volume = tempfile::tempdir().unwrap();
        if let Some(settings) = settings {
            fs::create_dir_all(volume.path().join(".adds/plato")).unwrap();
            fs::write(volume.path().join(SETTINGS_FILE), settings).unwrap();
        }
        fs::create_dir_all(volume.path().join(library)).unwrap();
        fs::write(volume.path().join(library).join(METADATA_FILE), SAMPLE).unwrap();
        volume
    }

    #[test]
    fn opens_the_selected_library() {
        let settings = "[[libraries]]\nname = \"講義\"\npath = \"/mnt/onboard/講義\"\n";
        let volume = volume_with(Some(settings), "講義");
        let library = open(volume.path()).unwrap();
        assert_eq!((library.home.as_path(), library.database.books().len()), (volume.path().join("講義").as_path(), 1));
        assert!(open(tempfile::tempdir().unwrap().path()).unwrap_err().message().contains("先在 Kobo 上開一次 Plato"));
    }

    #[test]
    fn writes_with_a_backup_and_refuses_stale_reads() {
        let backups = tempfile::tempdir().unwrap();
        let volume = volume_with(None, "");
        let library = open(volume.path()).unwrap();
        let remove =
            |database: &mut Database| database.remove("00000000000000AA").map(|_| ()).ok_or_else(|| "沒有".to_owned());
        let backup = library.write(backups.path(), remove).unwrap();
        assert_eq!(fs::read_to_string(backup.unwrap()).unwrap(), SAMPLE, "備份是改之前的內容");
        assert_eq!(open(volume.path()).unwrap().database.books(), []);
        assert_eq!(library.write(backups.path(), |_| Ok(())).unwrap(), None, "沒有改動就不寫");

        let stale = library.write(backups.path(), remove);
        assert!(matches!(stale, Err(Problem::Refused(message)) if message.contains("被改過")));
        assert!(!staging_path(&library.metadata_path()).exists());
    }

    #[test]
    fn edit_errors_refuse_without_writing() {
        let backups = tempfile::tempdir().unwrap();
        let volume = volume_with(None, "");
        let library = open(volume.path()).unwrap();
        let refused = library
            .write(backups.path(), |database| database.remove("FFFF").map(|_| ()).ok_or_else(|| "沒有".to_owned()));
        assert!(matches!(refused, Err(Problem::Refused(_))));
        assert_eq!(fs::read_to_string(library.metadata_path()).unwrap(), SAMPLE);
        assert_eq!(fs::read_dir(backups.path()).map_or(0, Iterator::count), 0, "沒寫就沒有備份");
    }
}
