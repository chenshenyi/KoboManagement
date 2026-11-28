//! 寫入 KoboReader.sqlite 的唯一入口：檢查、備份、在本機副本上交易、驗證後經暫存檔整檔換回裝置。
//!
//! 流程（`Session::write`）：
//! 1. 裝置上留著上次中斷的暫存檔 → 停下來，給復原步驟
//! 2. 裝置上的 `-wal` 有交易 → 拒絕（Kobo 還有交易沒寫回主檔，要先在 Kobo 上正常退出或開關一次）；
//!    空的 `-wal`、只有 `-shm` 照樣可寫，寫完一起刪掉
//! 3. 以獨占模式試開資料庫，被其他程式開著或鎖住 → 拒絕
//! 4. 複製到本機暫存目錄並記下雜湊，在副本上以單一交易整批執行，checkpoint 完、`PRAGMA integrity_check` 必須是 ok
//! 5. 備份主檔與 `-wal`／`-shm`（若存在）到 `<資料>/kobo-management/backups/db/`（`paths`）
//! 6. 寫回前再算一次裝置上的雜湊，跟複製時不同就中止（過期）；剩餘空間不夠就中止
//! 7. 寫到裝置上的暫存檔、fsync、rename 取代主檔，刪掉舊的 `-wal`／`-shm`，重讀比對雜湊
//!
//! FAT 上 rename 覆蓋不是原子的：rename 回錯時主檔可能已經不在，所以失敗時一律重新比對裝置上主檔的雜湊，
//! 跟複製時相同才算沒動（刪掉這次的備份、把試開時動到的 `-wal`／`-shm` 放回去）；否則從備份還原，
//! 還原也失敗就停下來，印出備份位置與手動還原步驟。成功後只保留最近 `BACKUPS_KEPT` 份備份。
//!
//! 重讀比對雜湊讀到的可能是系統的快取而不是磁碟上的內容；落到磁碟靠前面對暫存檔與資料夾的 fsync
//! （`F_FULLFSYNC`，不支援時退回 fsync），這一步主要抓寫入或 rename 本身出錯。

pub mod backup;
mod checks;
pub mod fault;
mod writeback;

#[cfg(test)]
mod tests;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{Connection, Transaction};

use backup::{BACKUPS_KEPT, BackupSet, DATABASE_NAMING, create_backup, latest_backup, remove_backup, rotate_backups};
pub use checks::digest;
use checks::{Digest, INTEGRITY_OK, INTEGRITY_SQL, ProbeError, Residual, Sidecars, check_copy, probe_lock, residual};
use fault::{FaultPoint, faults_from_environment};
use writeback::remove_sidecars;
pub use writeback::{STAGING_SUFFIX, remove_if_exists, replace_with, staging_path};

use crate::device::eject::{EJECT_STEP, eject_how};
use crate::device::layout::{SHM_SUFFIX, WAL_SUFFIX, disk_usage, sidecar};
use crate::device::report::format_size;
use crate::device::snapshot::{connection_before_write, remember_own_write};
use crate::paths::migration::require_migrated;
use crate::paths::{DB_BACKUP_DIR, backups_dir, backups_label};
use crate::problem::{Outcome, Problem};

const TIMESTAMP_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";
const CHECKPOINT_SQL: &str = "pragma wal_checkpoint(TRUNCATE)";
/// 暫存檔之外再留的空間（FAT 的目錄項目等）
const SPACE_HEADROOM_BYTES: u64 = 1024 * 1024;
const UNCHANGED: &str = "Kobo 上的資料庫沒有變更。";
const SETTLE_ON_KOBO: &str =
    concat!("請先退出 Kobo（", eject_how!(), "）、拔掉 USB 讓 Kobo 回到正常畫面（或開關機一次），再重新連線後重試。");
/// 寫入成功後提醒：沒有安全退出就拔線，FAT 上的寫入可能還沒落到磁碟
pub const EJECT_NOTICE: &str = concat!("請先退出 Kobo（", eject_how!(), "）再拔 USB。");

/// 寫入前的檢查沒過；裝置都沒被改動
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// 上次寫回時被終止，裝置上留著暫存檔；`latest` 是最新的備份
    Interrupted {
        staging: PathBuf,
        database: PathBuf,
        latest: Option<PathBuf>,
        /// 在本機複本上檢查主檔的結果（`Err` 是原因）
        main: Result<(), String>,
    },
    Residual(Residual),
    /// 被其他程式開著或鎖住（SQLite 的錯誤訊息）
    Locked(String),
    /// 複製之後裝置上的資料庫被改過
    Stale,
    NoSpace {
        needed: u64,
        available: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// 結束碼 3
    Refused(Refusal),
    /// 裝置沒被改動（結束碼 1）
    Failed(String),
    /// 已動到裝置才失敗，已從備份還原（結束碼 4）
    Restored { reason: String, backup: PathBuf },
    /// 已動到裝置才失敗，還原也失敗（結束碼 5）
    RestoreFailed { reason: String, restore_error: String, backup: BackupSet, database: PathBuf },
}

impl Refusal {
    fn message(&self) -> String {
        let reason = match self {
            Self::Interrupted { staging, database, latest, main } => {
                return interrupted_steps(staging, database, latest.as_deref(), main);
            }
            Self::Residual(Residual::WalWithContent(size)) => format!(
                "KoboReader.sqlite-wal 裡還有 Kobo 沒寫回主檔的交易（{}）。{SETTLE_ON_KOBO}",
                format_size(*size)
            ),
            Self::Locked(error) => {
                format!("資料庫正被其他程式使用（被鎖住：{error}）。請關閉其他開著 Kobo 資料庫的程式後再試。")
            }
            Self::Stale => "複製之後 Kobo 上的資料庫被改過，為了不蓋掉那些變更而中止，請重新執行。".to_owned(),
            Self::NoSpace { needed, available } => format!(
                "Kobo 剩餘空間不足（需要 {}，只剩 {}），請先清出空間。",
                format_size(*needed),
                format_size(*available)
            ),
        };
        format!("拒絕寫入：{reason}{UNCHANGED}")
    }
}

/// 上次寫回中斷時的復原步驟；主檔已在本機複本上檢查過，使用者不必自己對裝置跑 sqlite3
/// （macOS 的 sqlite3 開裝置上的資料庫會在 Kobo 上留下 -wal／-shm）
fn interrupted_steps(staging: &Path, database: &Path, latest: Option<&Path>, main: &Result<(), String>) -> String {
    let staging = staging.display();
    let database_text = database.display();
    // 第一行短，視窗側欄只顯示這一行
    let headline = format!("上次寫入 Kobo 時被中斷，處理之前不會讀寫資料庫。\n暫存檔：{staging}");
    let steps = match (main, latest) {
        (Ok(()), _) => {
            format!("已在電腦上的複本檢查主檔：完好（integrity_check：ok）。\n請刪掉暫存檔後重新讀取：rm '{staging}'")
        }
        (Err(reason), Some(backup)) => format!(
            "已在電腦上的複本檢查主檔：{reason}。\n請從最新的備份還原後重新讀取：\n\
             cp '{backup}' '{database_text}'\nrm -f '{staging}' '{wal}' '{shm}'",
            backup = backup.display(),
            wal = sidecar(database, WAL_SUFFIX).display(),
            shm = sidecar(database, SHM_SUFFIX).display(),
        ),
        (Err(reason), None) => format!(
            "已在電腦上的複本檢查主檔：{reason}。\n{} 裡沒有備份：先不要再寫入，\
             把 {staging} 與 {database_text} 複製到電腦保存，再決定怎麼救。",
            backups_label(DB_BACKUP_DIR)
        ),
    };
    format!("{headline}\n{steps}")
}

/// 還原失敗時給使用者照做的步驟
fn manual_restore_steps(backup: &BackupSet, database: &Path) -> String {
    let files: Vec<String> = backup.files().map(|path| path.display().to_string()).collect();
    format!(
        "請手動還原（照做前不要再執行任何寫入）：\n  1. cp '{}' '{}'\n  2. rm -f '{}' '{}'\n  3. {EJECT_STEP}\n備份檔：{}",
        backup.main.display(),
        database.display(),
        sidecar(database, WAL_SUFFIX).display(),
        sidecar(database, SHM_SUFFIX).display(),
        files.join("、"),
    )
}

impl From<WriteError> for Problem {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::Refused(refusal) => Self::Refused(refusal.message()),
            WriteError::Failed(reason) => Self::Fatal(format!("寫入資料庫失敗：{reason}。{UNCHANGED}")),
            WriteError::Restored { reason, backup } => Self::Restored(format!(
                "寫入資料庫失敗：{reason}。已從備份還原 Kobo 上的資料庫（備份在 {}）。",
                backup.display()
            )),
            WriteError::RestoreFailed { reason, restore_error, backup, database } => Self::RestoreFailed(format!(
                "寫入資料庫失敗：{reason}。從備份還原也失敗：{restore_error}。Kobo 上的資料庫可能已損壞。\n{}",
                manual_restore_steps(&backup, &database)
            )),
        }
    }
}

/// rename 之前或之後失敗
enum Stage {
    Untouched(WriteError),
    Touched(String),
}

/// 一次寫入需要的外部條件；測試換掉剩餘空間與故障注入
pub struct Session<'a> {
    pub database: &'a Path,
    pub backup_directory: PathBuf,
    pub now: Timestamp,
    pub free_space: fn(&Path) -> Result<u64, String>,
    pub faults: Vec<FaultPoint>,
}

fn device_free_space(directory: &Path) -> Result<u64, String> {
    disk_usage(directory).map(|usage| usage.free).map_err(|problem| problem.message().to_owned())
}

fn failed(step: &str) -> impl Fn(io::Error) -> WriteError + '_ {
    move |error| WriteError::Failed(format!("{step}：{error}"))
}

/// 在本機副本上以單一交易執行 write，checkpoint 後檢查完整性
fn apply_locally<E: fmt::Display>(
    local: &Path,
    write: impl FnOnce(&Transaction<'_>) -> Result<(), E>,
) -> Result<(), String> {
    let mut connection = Connection::open(local).map_err(|error| error.to_string())?;
    let transaction = connection.transaction().map_err(|error| error.to_string())?;
    write(&transaction).map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;
    let (busy, log, checkpointed): (i64, i64, i64) = connection
        .query_row(CHECKPOINT_SQL, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(|error| error.to_string())?;
    if busy != 0 || log != checkpointed {
        return Err(format!("本機副本的 checkpoint 沒完成（busy {busy}、log {log}、checkpointed {checkpointed}）"));
    }
    let integrity: String =
        connection.query_row(INTEGRITY_SQL, [], |row| row.get(0)).map_err(|error| error.to_string())?;
    if integrity != INTEGRITY_OK {
        return Err(format!("完整性檢查沒過（{integrity}）"));
    }
    connection.close().map_err(|(_, error)| error.to_string())?;
    if sidecar(local, WAL_SUFFIX).exists() {
        return Err("本機副本關閉後還留著 -wal".to_owned());
    }
    Ok(())
}

/// 上次寫回中斷留下的暫存檔
fn interrupted(database: &Path, backup_directory: &Path) -> Option<Refusal> {
    let staging = staging_path(database);
    staging.exists().then(|| Refusal::Interrupted {
        staging,
        database: database.to_path_buf(),
        latest: latest_backup(backup_directory, DATABASE_NAMING),
        main: check_copy(database),
    })
}

/// 試開前的檢查與試開；回傳試開前的 -wal／-shm。失敗時已把它們放回去
fn preflight(database: &Path, backup_directory: &Path) -> Result<Sidecars, WriteError> {
    if let Some(refusal) = interrupted(database, backup_directory) {
        return Err(WriteError::Refused(refusal));
    }
    if let Some(found) = residual(database) {
        return Err(WriteError::Refused(Refusal::Residual(found)));
    }
    let sidecars = Sidecars::capture(database);
    probe_lock(database).map_err(|error| {
        sidecars.put_back(database);
        match error {
            ProbeError::Locked(reason) => WriteError::Refused(Refusal::Locked(reason)),
            ProbeError::Other(reason) => WriteError::Failed(format!("開啟資料庫：{reason}")),
        }
    })?;
    Ok(sidecars)
}

/// 備份的根目錄（`paths::backups_dir`：`<資料>/kobo-management/backups`），資料庫、設定檔、書封、書檔的備份各在底下一個資料夾
pub fn backup_directory() -> Outcome<PathBuf> {
    backups_dir()
}

/// 資料庫的備份：`backups/db/`
pub fn database_backup_directory() -> Outcome<PathBuf> {
    Ok(backups_dir()?.join(DB_BACKUP_DIR))
}

/// 讀取前也要擋：上次寫回中斷時，主檔可能不完整
pub fn check_interrupted_write(database: &Path) -> Outcome {
    let directory = database_backup_directory()?;
    interrupted(database, &directory).map_or(Ok(()), |refusal| Err(WriteError::Refused(refusal).into()))
}

/// 寫入前的檢查（中斷的暫存檔、有交易的 -wal、被鎖住），不寫入；讓 clean 在刪任何檔案前先確定資料庫寫得進去
pub fn check_writable(database: &Path) -> Outcome {
    let directory = database_backup_directory()?;
    let sidecars = preflight(database, &directory)?;
    sidecars.put_back(database);
    Ok(())
}

impl Session<'_> {
    /// 寫入成功時回傳這次的備份
    pub fn write<E: fmt::Display>(
        &self,
        write: impl FnOnce(&Transaction<'_>) -> Result<(), E>,
    ) -> Result<BackupSet, WriteError> {
        let sidecars = preflight(self.database, &self.backup_directory)?;
        let result = self.write_checked(write);
        if matches!(result, Err(WriteError::Refused(_) | WriteError::Failed(_))) {
            sidecars.put_back(self.database);
        }
        result
    }

    fn write_checked<E: fmt::Display>(
        &self,
        write: impl FnOnce(&Transaction<'_>) -> Result<(), E>,
    ) -> Result<BackupSet, WriteError> {
        let work = tempfile::tempdir().map_err(failed("建立暫存目錄"))?;
        let local = work.path().join(self.database.file_name().unwrap_or_default());
        fs::copy(self.database, &local).map_err(failed("複製資料庫"))?;
        let original = digest(&local).map_err(failed("計算雜湊"))?;
        self.inject(FaultPoint::AfterCopy).map_err(WriteError::Failed)?;
        apply_locally(&local, write).map_err(WriteError::Failed)?;
        let written = digest(&local).map_err(failed("計算雜湊"))?;
        let needed = fs::metadata(&local).map_err(failed("讀取副本大小"))?.len() + SPACE_HEADROOM_BYTES;
        let backup = create_backup(&self.backup_directory, self.now, self.database).map_err(failed("備份資料庫"))?;
        match self.replace(&local, &original, &written, needed, &backup) {
            Ok(()) => {
                rotate_backups(&self.backup_directory, BACKUPS_KEPT, DATABASE_NAMING);
                Ok(backup)
            }
            Err(Stage::Untouched(error)) => {
                remove_backup(&backup);
                Err(error)
            }
            Err(Stage::Touched(reason)) => Err(self.restore(&backup, &original, reason)),
        }
    }

    fn inject(&self, point: FaultPoint) -> Result<(), String> {
        if self.faults.contains(&point) { Err(format!("注入的故障：{}", point.name())) } else { Ok(()) }
    }

    /// 模擬 FAT 上 rename 失敗、主檔卻已經不在
    fn lose_rename(&self) -> Result<(), String> {
        if !self.faults.contains(&FaultPoint::RenameLost) {
            return Ok(());
        }
        fs::remove_file(self.database).map_err(|error| error.to_string())?;
        self.inject(FaultPoint::RenameLost)
    }

    fn unchanged_since_copy(&self, original: &Digest, backup: &BackupSet) -> Result<bool, String> {
        let device = digest(self.database).map_err(|error| error.to_string())?;
        let backed_up = digest(&backup.main).map_err(|error| error.to_string())?;
        Ok(residual(self.database).is_none() && &device == original && &backed_up == original)
    }

    fn replace(
        &self,
        local: &Path,
        original: &Digest,
        written: &Digest,
        needed: u64,
        backup: &BackupSet,
    ) -> Result<(), Stage> {
        let untouched = |reason: String| Stage::Untouched(WriteError::Failed(reason));
        if !self.unchanged_since_copy(original, backup).map_err(untouched)? {
            return Err(Stage::Untouched(WriteError::Refused(Refusal::Stale)));
        }
        let directory = self.database.parent().unwrap_or_else(|| Path::new("."));
        let available = (self.free_space)(directory).map_err(untouched)?;
        if available < needed {
            return Err(Stage::Untouched(WriteError::Refused(Refusal::NoSpace { needed, available })));
        }
        let replaced = replace_with(local, self.database, || {
            self.inject(FaultPoint::BeforeRename)?;
            self.lose_rename()
        });
        if let Err(reason) = replaced {
            // FAT 上 rename 覆蓋不是原子的：確認主檔還是複製時的樣子，才算沒動
            let intact = digest(self.database).is_ok_and(|device| &device == original);
            return Err(if intact { untouched(reason) } else { Stage::Touched(reason) });
        }
        let touched = (|| -> Result<(), String> {
            self.inject(FaultPoint::AfterRename)?;
            remove_sidecars(self.database).map_err(|error| format!("刪除舊的 -wal／-shm：{error}"))?;
            self.inject(FaultPoint::Verify)?;
            let reread = digest(self.database).map_err(|error| format!("重讀資料庫：{error}"))?;
            if &reread == written { Ok(()) } else { Err("重讀後的雜湊跟寫入的不同".to_owned()) }
        })();
        touched.map_err(Stage::Touched)
    }

    /// 把備份的主檔換回裝置（同樣經暫存檔、fsync、rename），刪掉 -wal／-shm 後比對雜湊。
    /// 備份時的 -wal 一定是空的（有內容的會被拒絕），-shm 只是共享記憶體，所以不放回去
    fn restore(&self, backup: &BackupSet, original: &Digest, reason: String) -> WriteError {
        let result = (|| -> Result<(), String> {
            self.inject(FaultPoint::Restore)?;
            replace_with(&backup.main, self.database, || Ok(()))?;
            remove_sidecars(self.database).map_err(|error| error.to_string())?;
            let restored = digest(self.database).map_err(|error| error.to_string())?;
            if &restored == original { Ok(()) } else { Err("還原後的雜湊跟備份不同".to_owned()) }
        })();
        match result {
            Ok(()) => WriteError::Restored { reason, backup: backup.main.clone() },
            Err(restore_error) => {
                // 還原沒成功時留下的暫存檔不影響手動還原，盡量清掉；清不掉也不改變結果
                remove_if_exists(&staging_path(self.database)).unwrap_or_default();
                WriteError::RestoreFailed {
                    reason,
                    restore_error,
                    backup: backup.clone(),
                    database: self.database.to_path_buf(),
                }
            }
        }
    }
}

/// 寫入資料庫的唯一入口（CLI 與視窗共用）：成功時回傳備份的主檔位置。
/// `write` 在交易內執行，可以回傳自己的錯誤型別（例：[`crate::edits::EditError`] 的「預覽之後被改過」）；
/// 錯誤的文字會接在「寫入資料庫失敗：」後面，整個交易不寫
pub fn write_database<E: fmt::Display>(
    database: &Path,
    write: impl FnOnce(&Transaction<'_>) -> Result<(), E>,
) -> Outcome<PathBuf> {
    require_migrated()?;
    let session = Session {
        database,
        backup_directory: database_backup_directory()?,
        now: Timestamp::now(),
        free_space: device_free_space,
        faults: faults_from_environment(),
    };
    // 同一次連線內自己的寫入：寫完記到這次連線的快照，重讀時不換「跟上次接上比較」的基準
    let connection = connection_before_write(database);
    let backup = session.write(write).map(|backup| backup.main).map_err(Problem::from)?;
    remember_own_write(connection.as_deref(), database);
    Ok(backup)
}

/// 寫入後告訴使用者備份在哪
pub fn backup_notice(backup: &Path) -> String {
    format!("已備份資料庫 → {}", backup.display())
}

/// Kobo 資料庫裡的時間格式（UTC）
pub fn kobo_timestamp(now: Timestamp) -> String {
    now.strftime(TIMESTAMP_FORMAT).to_string()
}

#[cfg(test)]
mod timestamp_tests {
    use super::*;

    #[test]
    fn kobo_timestamp_is_utc() {
        let now: Timestamp = "2026-11-09T07:36:43Z".parse().unwrap();
        assert_eq!(kobo_timestamp(now), "2026-11-09T07:36:43Z");
    }
}
