//! 寫入前的檢查：殘留的 -wal、有沒有其他程式開著資料庫、試開前後的 -wal／-shm、檔案雜湊。

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, OpenFlags};
use sha2::{Digest as _, Sha256};

use super::writeback::remove_if_exists;
use crate::device::layout::{SHM_SUFFIX, WAL_HEADER_BYTES, WAL_SUFFIX, sidecar};

const LOCKING_MODE_SQL: &str = "pragma locking_mode = exclusive";
const BEGIN_SQL: &str = "begin immediate";
const READ_SQL: &str = "select count(*) from sqlite_master";
const ROLLBACK_SQL: &str = "rollback";
pub const INTEGRITY_SQL: &str = "pragma integrity_check";
pub const INTEGRITY_OK: &str = "ok";
const READ_CHUNK_BYTES: usize = 64 * 1024;

pub type Digest = Vec<u8>;

/// 裝置上擋住寫入的殘留：-wal 有交易（大小），Kobo 還沒寫回主檔，換掉主檔會弄丟它們。
/// 沒有 -wal 只有 -shm 時沒有未寫回的交易，照樣可寫（-shm 只是共享記憶體，寫入時一起刪掉）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Residual {
    WalWithContent(u64),
}

fn file_size(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|metadata| metadata.len())
}

/// -wal 不存在或比檔頭短（不含交易，FAT 上關閉後留下的空檔）時可以寫
pub fn residual(database: &Path) -> Option<Residual> {
    file_size(&sidecar(database, WAL_SUFFIX)).filter(|size| *size >= WAL_HEADER_BYTES).map(Residual::WalWithContent)
}

/// 試開失敗的原因
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    /// `SQLITE_BUSY`／`SQLITE_LOCKED`：其他程式開著或鎖住
    Locked(String),
    /// 唯讀、I/O 錯誤、不是資料庫等
    Other(String),
}

/// 以獨占模式開啟並開始寫入交易，不等待：其他程式開著（即使只是讀）或鎖住時回傳 `Locked`。
/// 只開交易就 rollback，不改主檔；呼叫前要先確認 -wal 沒有內容（關閉時會 checkpoint）
pub fn probe_lock(database: &Path) -> Result<(), ProbeError> {
    let probe = || -> rusqlite::Result<()> {
        let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.busy_timeout(Duration::ZERO)?;
        connection.query_row(LOCKING_MODE_SQL, [], |_| Ok(()))?;
        connection.execute_batch(BEGIN_SQL)?;
        connection.query_row(READ_SQL, [], |_| Ok(()))?;
        connection.execute_batch(ROLLBACK_SQL)?;
        connection.close().map_err(|(_, error)| error)
    };
    probe().map_err(|error| match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => ProbeError::Locked(error.to_string()),
        _ => ProbeError::Other(error.to_string()),
    })
}

/// 試開前的 -wal／-shm（路徑與內容）。試開關閉時 SQLite 可能刪掉空的 -wal、留下 -shm，
/// 沒寫成功就要放回試開前的樣子，裝置才真的沒被動過
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecars {
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
}

impl Sidecars {
    pub fn capture(database: &Path) -> Self {
        let files = [WAL_SUFFIX, SHM_SUFFIX]
            .into_iter()
            .map(|suffix| {
                let path = sidecar(database, suffix);
                let content = fs::read(&path).ok();
                (path, content)
            })
            .collect();
        Self { files }
    }

    /// 不見的補回原本的內容；原本沒有的，只在 -wal 沒有交易時刪掉（不刪別的程式剛寫的 -wal）。
    /// 還在的檔不覆寫：其他程式可能正開著它
    pub fn put_back(&self, database: &Path) {
        for (path, content) in &self.files {
            match (content, path.exists()) {
                (Some(bytes), false) => fs::write(path, bytes).unwrap_or_default(),
                (None, true) if residual(database).is_none() => remove_if_exists(path).unwrap_or_default(),
                _ => {}
            }
        }
    }
}

/// 在本機暫存複本上跑 `integrity_check`（不開裝置上的檔，裝置上不會多出 -wal／-shm）；
/// 有交易的 -wal 一起複製，跟 Kobo 看到的內容相同。主檔不見、打不開或檢查沒過時回傳原因
pub fn check_copy(database: &Path) -> Result<(), String> {
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let copy = directory.path().join(database.file_name().unwrap_or_default());
    fs::copy(database, &copy).map_err(|error| format!("讀不到主檔：{error}"))?;
    if residual(database).is_some() {
        fs::copy(sidecar(database, WAL_SUFFIX), sidecar(&copy, WAL_SUFFIX)).map_err(|error| error.to_string())?;
    }
    let connection = Connection::open(&copy).map_err(|error| format!("打不開：{error}"))?;
    let result: String =
        connection.query_row(INTEGRITY_SQL, [], |row| row.get(0)).map_err(|error| format!("檢查失敗：{error}"))?;
    if result == INTEGRITY_OK { Ok(()) } else { Err(format!("integrity_check 沒過（{result}）")) }
}

pub fn digest(path: &Path) -> io::Result<Digest> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; READ_CHUNK_BYTES];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hasher.finalize().to_vec());
        }
        hasher.update(buffer.get(..count).unwrap_or_default());
    }
}
