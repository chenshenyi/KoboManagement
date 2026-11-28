//! 第一次執行時把舊位置的檔案複製到 XDG 的位置：**複製並比對雜湊、舊的保留**（確認沒問題後使用者自己刪）。
//!
//! - `~/kobo-backup-db/` 第一層的檔案（資料庫備份 `KoboReader-*.sqlite` 與 `-wal`／`-shm`）→ `backups/db/`，
//!   第一層的資料夾（`conf`、`covers`、`books`）→ `backups/` 底下同名的資料夾，裡面的結構照舊。
//! - `~/Library/Application Support/KoboManagement/ui.json` → `<設定>/kobo-management/ui.json`。
//! - 新位置已經有同名檔時不覆蓋：內容相同算已複製，不同就留著新位置的並在說明裡列出。
//! - 全部成功才寫下紀錄（狀態資料夾的 `migrated-from-legacy.txt`），之後不再檢查、也不再提示；
//!   中途失敗時刪掉這次複製到一半的那個檔，下次執行再試。讀資料庫的暫存複本不在這裡，不搬。
//! - 舊資料夾裡有讀不了的資料夾也算失敗（不能確定都複製了）。
//! - **還沒成功遷移時，會建立備份的寫入一律拒絕**（[`require_migrated`]，結束碼 3）：新位置缺了舊備份時，
//!   改寫過的書檔、封面會被當成「原本的」備份起來；唯讀的指令照常。

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use super::{
    DB_BACKUP_DIR, Kind, LEGACY_BACKUPS, LEGACY_SETTINGS, app_dir, backups_dir, display_in, home, settings_file,
};
use crate::device::database::backup::copy_private;
use crate::device::database::{digest, remove_if_exists};
use crate::problem::{Outcome, Problem};

const MARKER_FILE: &str = "migrated-from-legacy.txt";
const DIRECTORY_MODE: u32 = 0o700;

/// 遷移需要知道的位置（測試換成暫存目錄）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locations {
    pub home: PathBuf,
    pub backups: PathBuf,
    pub settings: PathBuf,
    pub state: PathBuf,
}

impl Locations {
    pub fn current() -> Outcome<Self> {
        Ok(Self { home: home()?, backups: backups_dir()?, settings: settings_file()?, state: app_dir(Kind::State)? })
    }

    pub fn legacy_backups(&self) -> PathBuf {
        self.home.join(LEGACY_BACKUPS)
    }

    pub fn legacy_settings(&self) -> PathBuf {
        self.home.join(LEGACY_SETTINGS)
    }

    pub fn marker(&self) -> PathBuf {
        self.state.join(MARKER_FILE)
    }
}

/// 舊資料夾底下所有的檔案（遞迴）；資料夾不存在是空的，讀不了的資料夾是錯誤（不能確定都複製了）
fn legacy_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("讀不了 {}：{error}", directory.display())),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("讀不了 {}：{error}", directory.display()))?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|error| format!("讀不了 {}：{error}", path.display()))?;
        if file_type.is_dir() {
            files.extend(legacy_files(&path)?);
        } else {
            files.push(path);
        }
    }
    Ok(files)
}

/// 要複製的（舊檔, 新位置）；依舊檔路徑排序。舊資料夾有讀不了的地方時失敗
pub fn copy_pairs(locations: &Locations) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let legacy = locations.legacy_backups();
    let mut pairs: Vec<(PathBuf, PathBuf)> = legacy_files(&legacy)?
        .into_iter()
        .filter_map(|file| {
            let relative = file.strip_prefix(&legacy).ok()?.to_path_buf();
            // 第一層的檔案是資料庫備份，放進 db/；資料夾裡的照原本的結構
            let target = if relative.components().count() == 1 {
                locations.backups.join(DB_BACKUP_DIR).join(&relative)
            } else {
                locations.backups.join(&relative)
            };
            Some((file, target))
        })
        .collect();
    let settings = locations.legacy_settings();
    if settings.is_file() {
        pairs.push((settings, locations.settings.clone()));
    }
    pairs.sort();
    Ok(pairs)
}

/// 還沒成功遷移：沒有紀錄，而且舊位置有檔（或舊資料夾讀不了）
pub fn pending(locations: &Locations) -> bool {
    !locations.marker().exists() && copy_pairs(locations).map_or(true, |pairs| !pairs.is_empty())
}

/// 會建立備份的寫入前呼叫：還沒成功遷移就拒絕（結束碼 3），唯讀的指令不用呼叫。
/// 只檢查、不複製（複製在命令列執行子命令前、視窗開啟時做）
pub fn require_migrated() -> Outcome {
    let locations = Locations::current()?;
    if !pending(&locations) {
        return Ok(());
    }
    let reason = copy_pairs(&locations).err().unwrap_or_else(|| "上次複製失敗或還沒複製".to_owned());
    Err(Problem::Refused(format!(
        "拒絕寫入：舊位置（{}、{}）的備份還沒成功複製到新位置（{}）。\n\
         這時寫入會把已經改過的書檔、封面當成「原本的」備份起來，所以先不做會建立備份的寫入；唯讀的指令照常。\n\
         原因：{reason}\n處理好之後再執行一次就會重新複製；位置見 `mise run kobo -- paths`。",
        display_in(&locations.legacy_backups(), &locations.home),
        display_in(&locations.legacy_settings(), &locations.home),
        display_in(&locations.backups, &locations.home)
    )))
}

fn create_directory(path: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(DIRECTORY_MODE)
        .create(path)
        .map_err(|error| format!("建立 {}：{error}", path.display()))
}

fn same_content(left: &Path, right: &Path) -> Result<bool, String> {
    let read = |path: &Path| digest(path).map_err(|error| format!("讀取 {}：{error}", path.display()));
    Ok(read(left)? == read(right)?)
}

/// 複製一個檔案並比對雜湊；新位置已有內容不同的檔時不覆蓋，回傳 false
fn copy_one(source: &Path, target: &Path) -> Result<bool, String> {
    if target.exists() {
        return same_content(source, target);
    }
    create_directory(target.parent().unwrap_or(target))?;
    copy_private(source, target).map_err(|error| {
        remove_if_exists(target).unwrap_or_default();
        format!("複製 {} → {}：{error}", source.display(), target.display())
    })?;
    if same_content(source, target)? {
        Ok(true)
    } else {
        remove_if_exists(target).unwrap_or_default();
        Err(format!("複製 {} 後內容不同", source.display()))
    }
}

/// 還沒遷移過而且舊位置有東西時複製過來；回傳要告訴使用者的說明（沒做事時是空的）。
/// 失敗時回傳原因（舊的都還在，下次再試）
pub fn migrate(locations: &Locations) -> Result<Vec<String>, String> {
    if locations.marker().exists() {
        return Ok(Vec::new());
    }
    let pairs = copy_pairs(locations)?;
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let mut kept = Vec::new();
    for (source, target) in &pairs {
        if !copy_one(source, target)? {
            kept.push(display_in(target, &locations.home));
        }
    }
    let shown = |path: &Path| display_in(path, &locations.home);
    let mut lines = vec![format!(
        "檔案位置改成 XDG：已把舊位置的 {} 個檔案複製到新位置並比對過內容（舊的保留，確認沒問題後可以自己刪）：",
        pairs.len()
    )];
    if locations.legacy_backups().is_dir() {
        lines.push(format!("  {}/ → {}/", shown(&locations.legacy_backups()), shown(&locations.backups)));
    }
    if locations.legacy_settings().is_file() {
        lines.push(format!("  {} → {}", shown(&locations.legacy_settings()), shown(&locations.settings)));
    }
    lines.extend(kept.iter().map(|path| {
        format!(
            "  新位置已有內容不同的 {path}：保留新位置的、沒有覆蓋，舊位置那份**沒有被複製**——刪舊資料夾前請自己比對、處理"
        )
    }));
    lines.push("所有位置：`mise run kobo -- paths`。".to_owned());
    create_directory(&locations.state)?;
    fs::write(locations.marker(), lines.join("\n"))
        .map_err(|error| format!("寫入 {}：{error}", locations.marker().display()))?;
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn locations(root: &Path) -> Locations {
        Locations {
            home: root.to_path_buf(),
            backups: root.join("data/kobo-management/backups"),
            settings: root.join("config/kobo-management/ui.json"),
            state: root.join("state/kobo-management"),
        }
    }

    fn write(path: &Path, content: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    #[test]
    fn copies_verifies_keeps_old_and_tells_once() {
        let root = tempfile::tempdir().unwrap();
        let places = locations(root.path());
        let legacy = places.legacy_backups();
        write(&legacy.join("KoboReader-20261125-120000.sqlite"), b"db");
        write(&legacy.join("conf/Kobo eReader-20261125-120000.conf"), b"conf");
        write(&legacy.join("books/0123/original.epub"), b"epub");
        write(&places.legacy_settings(), b"{}");
        let lines = migrate(&places).unwrap();
        assert!(lines[0].contains("4 個檔案"), "{lines:?}");
        for (target, content) in [
            ("data/kobo-management/backups/db/KoboReader-20261125-120000.sqlite", &b"db"[..]),
            ("data/kobo-management/backups/conf/Kobo eReader-20261125-120000.conf", b"conf"),
            ("data/kobo-management/backups/books/0123/original.epub", b"epub"),
            ("config/kobo-management/ui.json", b"{}"),
        ] {
            let path = root.path().join(target);
            assert_eq!(fs::read(&path).unwrap(), content, "{target}");
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "{target}");
        }
        assert!(legacy.join("KoboReader-20261125-120000.sqlite").is_file(), "舊的保留");
        assert!(places.legacy_settings().is_file());
        assert_eq!(migrate(&places).unwrap(), Vec::<String>::new(), "只告訴一次");
    }

    #[test]
    fn never_overwrites_and_nothing_to_do_leaves_no_marker() {
        let root = tempfile::tempdir().unwrap();
        let places = locations(root.path());
        assert_eq!(migrate(&places).unwrap(), Vec::<String>::new());
        assert!(!places.marker().exists(), "沒有舊檔就不寫紀錄");
        assert!(!pending(&places), "沒有舊檔不擋寫入");
        write(&places.legacy_settings(), b"{\"old\":1}");
        write(&places.settings, b"{\"new\":1}");
        let lines = migrate(&places).unwrap();
        assert!(lines.iter().any(|line| line.contains("沒有覆蓋")), "{lines:?}");
        assert_eq!(fs::read(&places.settings).unwrap(), b"{\"new\":1}");
    }

    #[test]
    fn unreadable_legacy_folder_counts_as_failure_and_blocks_writes() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let places = locations(root.path());
        let locked = places.legacy_backups().join("books");
        write(&locked.join("0123/original.epub"), b"epub");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let result = migrate(&places);
        let still_pending = pending(&places);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err_and(|reason| reason.contains("讀不了")), "讀不了的資料夾算失敗");
        assert!(still_pending, "失敗後還算沒遷移，寫入要擋");
        assert!(!places.marker().exists());
    }

    #[test]
    fn failure_leaves_no_marker_so_next_run_retries() {
        let root = tempfile::tempdir().unwrap();
        let places = locations(root.path());
        write(&places.legacy_backups().join("KoboReader-1.sqlite"), b"db");
        // 新位置的 db 被一個檔案佔住，建不了資料夾
        write(&places.backups.join(DB_BACKUP_DIR), b"not a directory");
        assert!(migrate(&places).is_err());
        assert!(!places.marker().exists());
        assert!(pending(&places), "失敗後還算沒遷移");
        assert!(places.legacy_backups().join("KoboReader-1.sqlite").is_file());
    }
}
