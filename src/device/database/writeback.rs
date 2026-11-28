//! 把本機的檔案換到裝置上：寫暫存檔、fsync、rename 取代；刪掉主檔旁的 -wal／-shm。

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use nix::unistd::fsync;

use crate::device::layout::{APPLEDOUBLE_PREFIX, SHM_SUFFIX, WAL_SUFFIX, sidecar};

/// 寫回時的暫存檔（跟主檔同一個資料夾，rename 才是同一個檔案系統內的取代）
pub const STAGING_SUFFIX: &str = ".kobo-writing";

pub fn staging_path(database: &Path) -> PathBuf {
    sidecar(database, STAGING_SUFFIX)
}

pub fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// `sync_all` 在 macOS 是 `F_FULLFSYNC`；比照 SQLite，它有任何錯誤都退回一般的 fsync
fn sync_file(file: &File) -> io::Result<()> {
    file.sync_all().or_else(|_| fsync(file).map_err(io::Error::from))
}

/// 只複製內容（不帶 xattr，FAT 上才不會多出 `._` 檔）並 fsync
fn copy_data(source: &Path, target: &Path) -> io::Result<()> {
    let mut reader = File::open(source)?;
    let mut writer = File::create(target)?;
    io::copy(&mut reader, &mut writer)?;
    sync_file(&writer)
}

/// 資料夾的 fsync 讓 rename 落到磁碟；有些檔案系統不支援，失敗時不算錯
fn sync_directory(directory: &Path) {
    File::open(directory).and_then(|handle| sync_file(&handle)).unwrap_or_default();
}

/// 把 source 的內容換成 target：寫到 target 旁的暫存檔、fsync、執行 `before_rename`、rename。
/// rename 之前任何一步失敗都刪掉暫存檔，target 不變
pub fn replace_with(
    source: &Path,
    target: &Path,
    before_rename: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let staging = staging_path(target);
    let result = copy_data(source, &staging)
        .map_err(|error| format!("寫入暫存檔 {}：{error}", staging.display()))
        .and_then(|()| before_rename())
        .and_then(|()| {
            let name = target.file_name().unwrap_or_default().to_string_lossy();
            fs::rename(&staging, target).map_err(|error| format!("以暫存檔取代 {name}：{error}"))
        });
    match result {
        Ok(()) => {
            sync_directory(target.parent().unwrap_or_else(|| Path::new(".")));
            Ok(())
        }
        Err(reason) => {
            remove_if_exists(&staging).unwrap_or_default();
            Err(reason)
        }
    }
}

/// 刪掉 -wal、-shm 與它們的 `._` 檔。FAT 上 SQLite 拿不到刪除它們需要的鎖，關閉後會留著；
/// 取代主檔之後舊的 -wal／-shm 也不再對應新的主檔
pub fn remove_sidecars(database: &Path) -> io::Result<()> {
    for path in [sidecar(database, WAL_SUFFIX), sidecar(database, SHM_SUFFIX)] {
        let mut appledouble = OsString::from(APPLEDOUBLE_PREFIX);
        appledouble.push(path.file_name().unwrap_or_default());
        remove_if_exists(&path)?;
        remove_if_exists(&path.with_file_name(appledouble))?;
    }
    Ok(())
}
