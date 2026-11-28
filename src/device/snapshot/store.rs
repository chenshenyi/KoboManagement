//! 快照資料夾的讀寫：`<snapshots>/<YYYYmmdd-HHMMSS[-序號]>/`，一次連線一份（資料夾名稱是那次連線第一次讀取的時間）。
//!
//! 每份放資料庫（含存在的 -wal／-shm）與 `.kobo`、`.kobo/Kobo` 底下的 `*.conf`（不含 `device.salt.conf`），
//! 另有兩個這個工具的紀錄：`identity`（資料庫主檔與 -wal 的雜湊）與 `own-writes`（這次連線內工具自己寫入後的 identity，一行一個）。
//!
//! 讀取時（`save`）：
//! - 內容跟最新一份完全相同 → 不動。
//! - 資料庫的 identity 跟最新一份相同（只有設定檔不同），或是這次連線內工具自己寫出來的 → 同一次連線：原地換成現在的內容，
//!   資料夾名稱與 `own-writes` 保留，比較基準（前一份）不變。
//! - 其他（資料庫在工具以外被改過：Kobo 拔掉用過再接上）→ 新的一次連線：存一份新的，只保留最近 keep 次連線。
//!
//! 先寫進 `.partial-*` 暫存資料夾再 rename；中斷留下的暫存資料夾下次存快照時清掉。

use std::fs::{self, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use jiff::Timestamp;

use crate::covers::book::store::hex;
use crate::device::database::backup::{BackupNaming, backup_key, backup_path, copy_private};
use crate::device::database::digest;
use crate::device::layout::{APPLEDOUBLE_PREFIX, DB_RELATIVE, SHM_SUFFIX, WAL_HEADER_BYTES, WAL_SUFFIX, sidecar};
use crate::paths::create_private_dir;

/// 資料夾名稱只有時間（與同一秒的序號）
pub const SNAPSHOT_NAMING: BackupNaming = BackupNaming { prefix: "", suffix: "" };
const STAGING_PREFIX: &str = ".partial-";
const OWNER_ONLY_MODE: u32 = 0o700;
/// 快照裡的檔案（含工具自己的紀錄）只有本人能讀寫
const PRIVATE_FILE_MODE: u32 = 0o600;
/// 設定檔所在的資料夾（相對於磁碟根目錄），只看這一層、不往下找
const CONFIG_FOLDERS: [&str; 2] = [".kobo", ".kobo/Kobo"];
const CONFIG_SUFFIX: &str = ".conf";
/// 韌體擁有的裝置金鑰，不複製
const EXCLUDED_CONFIG: &str = "device.salt.conf";
pub const IDENTITY_FILE: &str = "identity";
pub const OWN_WRITES_FILE: &str = "own-writes";
const NO_WAL: &str = "no-wal";

/// 這次讀取對快照做了什麼
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// 內容跟最新一份相同
    Unchanged,
    /// 同一次連線（工具自己的寫入、只有設定檔不同）：原地更新
    Updated,
    /// 新的一次連線
    NewConnection,
}

/// 資料庫的身分：主檔與 -wal（沒有或比檔頭短時記為沒有）的雜湊
pub fn database_identity(database: &Path) -> io::Result<String> {
    let main = hex(&digest(database)?);
    let wal_path = sidecar(database, WAL_SUFFIX);
    // 比檔頭還短的 -wal（空的）沒有任何交易，跟沒有一樣：清理（clean）刪掉空的 -wal、寫入失敗還原時刪 -wal／-shm
    // 都不經 write_database，不能因此被當成新的一次連線
    let has_wal =
        fs::metadata(&wal_path).is_ok_and(|metadata| metadata.is_file() && metadata.len() >= WAL_HEADER_BYTES);
    let wal = if has_wal { hex(&digest(&wal_path)?) } else { NO_WAL.to_owned() };
    Ok(format!("{main} {wal}"))
}

/// 要放進快照的檔案（相對於磁碟根目錄、以 / 分隔，依路徑排序）：資料庫與存在的 -wal／-shm、設定檔
pub fn snapshot_files(root: &Path) -> Vec<String> {
    let mut files: Vec<String> = [String::new(), WAL_SUFFIX.to_owned(), SHM_SUFFIX.to_owned()]
        .into_iter()
        .map(|suffix| format!("{DB_RELATIVE}{suffix}"))
        .filter(|relative| root.join(relative).is_file())
        .collect();
    for folder in CONFIG_FOLDERS {
        let Ok(entries) = fs::read_dir(root.join(folder)) else { continue };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            let wanted =
                name.ends_with(CONFIG_SUFFIX) && name != EXCLUDED_CONFIG && !name.starts_with(APPLEDOUBLE_PREFIX);
            if wanted && entry.path().is_file() {
                files.push(format!("{folder}/{name}"));
            }
        }
    }
    files.sort();
    files
}

/// 快照資料夾，由舊到新；名稱不符合時間格式的（暫存資料夾、使用者自己放的）不算
pub fn list_snapshots(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(directory) else { return Vec::new() };
    let mut snapshots: Vec<((String, u32), PathBuf)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| Some((backup_key(path.file_name()?.to_str()?, SNAPSHOT_NAMING)?, path)))
        .collect();
    snapshots.sort();
    snapshots.into_iter().map(|(_, path)| path).collect()
}

/// 只保留最新的 keep 份（一份＝一次連線）；回傳刪掉的。刪不掉的略過
pub fn prune_snapshots(directory: &Path, keep: usize) -> Vec<PathBuf> {
    let snapshots = list_snapshots(directory);
    let expired = snapshots.len().saturating_sub(keep);
    snapshots.into_iter().take(expired).filter(|path| fs::remove_dir_all(path).is_ok()).collect()
}

fn read_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path).map_or_default(|text| text.lines().map(str::to_owned).collect())
}

/// 這份快照代表的資料庫：存的時候的 identity，與這次連線內工具自己寫出來的
pub fn known_identities(snapshot: &Path) -> Vec<String> {
    let mut identities = read_lines(&snapshot.join(IDENTITY_FILE));
    identities.extend(read_lines(&snapshot.join(OWN_WRITES_FILE)));
    identities
}

fn same_content(volume: &Path, files: &[String], snapshot: &Path) -> bool {
    snapshot_files(snapshot) == files
        && files.iter().all(|relative| {
            matches!((fs::read(volume.join(relative)), fs::read(snapshot.join(relative))), (Ok(left), Ok(right)) if left == right)
        })
}

fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(PRIVATE_FILE_MODE).open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// 複製到暫存資料夾：檔案、identity，與要沿用的 own-writes
fn stage(
    volume: &Path,
    files: &[String],
    identity: &str,
    own_writes: &[String],
    directory: &Path,
) -> io::Result<PathBuf> {
    let staging = tempfile::Builder::new().prefix(STAGING_PREFIX).tempdir_in(directory)?.keep();
    let copied = (|| -> io::Result<()> {
        for relative in files {
            let destination = staging.join(relative);
            if let Some(parent) = destination.parent() {
                create_private_dir(parent)?;
            }
            copy_private(&volume.join(relative), &destination)?;
        }
        write_private(&staging.join(IDENTITY_FILE), &format!("{identity}\n"))?;
        if !own_writes.is_empty() {
            write_private(&staging.join(OWN_WRITES_FILE), &format!("{}\n", own_writes.join("\n")))?;
        }
        Ok(())
    })();
    match copied {
        Ok(()) => Ok(staging),
        Err(error) => {
            fs::remove_dir_all(&staging).unwrap_or_default();
            Err(error)
        }
    }
}

/// 新的一次連線的資料夾：依時間命名，而且一定排在最新一份後面（同一秒內輪替刪掉舊的之後，
/// 空出來的名稱可能排在前面，下次輪替反而被當成最舊的刪掉）
pub fn new_connection_path(directory: &Path, now: Timestamp) -> PathBuf {
    let candidate = backup_path(directory, now, SNAPSHOT_NAMING);
    let key = |path: &Path| backup_key(path.file_name()?.to_str()?, SNAPSHOT_NAMING);
    let latest = list_snapshots(directory).pop().and_then(|path| key(&path));
    match (key(&candidate), latest) {
        (Some(new), Some((stamp, counter))) if new <= (stamp.clone(), counter) => {
            directory.join(format!("{stamp}-{}", counter + 1))
        }
        _ => candidate,
    }
}

/// 先前中斷（當機、強制結束）留下的暫存資料夾；刪不掉的略過
fn remove_staging(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    for entry in entries.flatten() {
        let is_staging = entry.file_name().to_str().is_some_and(|name| name.starts_with(STAGING_PREFIX));
        if is_staging && entry.path().is_dir() {
            fs::remove_dir_all(entry.path()).unwrap_or_default();
        }
    }
}

/// 把 volume 存進 directory（不存在就建立，權限只有本人）：見模組說明。只讀取 volume，不在上面建立或修改任何檔案
pub fn save(volume: &Path, directory: &Path, now: Timestamp, keep: usize) -> io::Result<Saved> {
    create_private_dir(directory)?;
    // 設定檔可能含帳號資訊：已存在的資料夾也改成只有本人讀得到
    fs::set_permissions(directory, Permissions::from_mode(OWNER_ONLY_MODE))?;
    remove_staging(directory);
    let files = snapshot_files(volume);
    let identity = database_identity(&volume.join(DB_RELATIVE))?;
    let latest = list_snapshots(directory).pop();
    if latest.as_ref().is_some_and(|latest| same_content(volume, &files, latest)) {
        return Ok(Saved::Unchanged);
    }
    let Some(latest) = latest.filter(|latest| known_identities(latest).contains(&identity)) else {
        let staging = stage(volume, &files, &identity, &[], directory)?;
        fs::rename(&staging, new_connection_path(directory, now))?;
        prune_snapshots(directory, keep);
        return Ok(Saved::NewConnection);
    };
    let own_writes = read_lines(&latest.join(OWN_WRITES_FILE));
    let staging = stage(volume, &files, &identity, &own_writes, directory)?;
    // 舊的先改成暫存名稱再換上新的；中途中斷時下次會清掉暫存資料夾（這次連線的那份不見，比較基準不受影響）
    let name = latest.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let retired = directory.join(format!("{STAGING_PREFIX}retired-{name}"));
    fs::rename(&latest, &retired)?;
    fs::rename(&staging, &latest)?;
    fs::remove_dir_all(&retired).unwrap_or_default();
    Ok(Saved::Updated)
}

/// 寫入資料庫前：最新一份是不是這次連線（裝置上的資料庫是它記得的狀態）；是的話回傳它
pub fn current_connection(directory: &Path, database: &Path) -> Option<PathBuf> {
    let identity = database_identity(database).ok()?;
    list_snapshots(directory).pop().filter(|latest| known_identities(latest).contains(&identity))
}

/// 寫入成功後把新的 identity 記到這次連線的快照：重讀時認得是自己寫的，不當成新的一次連線
pub fn note_own_write(snapshot: &Path, database: &Path) -> io::Result<()> {
    let identity = database_identity(database)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(PRIVATE_FILE_MODE)
        .open(snapshot.join(OWN_WRITES_FILE))?;
    file.set_permissions(Permissions::from_mode(PRIVATE_FILE_MODE))?;
    writeln!(file, "{identity}")?;
    file.sync_all()
}
