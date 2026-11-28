//! 寫入流程的測試：用假 Kobo 的資料庫（tests/kobo-fixture）跑每條成功與失敗的路徑。

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tempfile::TempDir;

use super::*;
use crate::device::library::open_library;
use crate::problem::{EXIT_FAILED, EXIT_REFUSED, EXIT_RESTORE_FAILED, EXIT_RESTORED};

const SCHEMA: &str = include_str!("../../../tests/kobo-fixture/schema.sql");
const DATA: &str = include_str!("../../../tests/kobo-fixture/data.sql");
const RENAMED: &str = "測試寫入的標題";
const RENAME_SQL: &str = "update content set Title = ? where ContentType = 6 and ContentID = \
                          (select min(ContentID) from content where ContentType = 6)";
const TITLE_SQL: &str = "select Title from content where ContentType = 6 order by ContentID limit 1";
const PLENTY: u64 = u64::MAX;

struct Device {
    root: TempDir,
    database: PathBuf,
}

impl Device {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let database = root.path().join("volume/.kobo/KoboReader.sqlite");
        fs::create_dir_all(database.parent().unwrap()).unwrap();
        let connection = Connection::open(&database).unwrap();
        connection.execute_batch("pragma page_size = 1024").unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        connection.execute_batch(DATA).unwrap();
        connection.query_row("pragma journal_mode = wal", [], |_| Ok(())).unwrap();
        connection.close().unwrap();
        Self { root, database }
    }

    fn backups(&self) -> PathBuf {
        self.root.path().join("backups").join("db")
    }

    fn session(&self, faults: &[FaultPoint], free_space: fn(&Path) -> Result<u64, String>) -> Session<'_> {
        Session {
            database: &self.database,
            backup_directory: self.backups(),
            now: "2026-11-24T08:00:00Z".parse().unwrap(),
            free_space,
            faults: faults.to_vec(),
        }
    }

    fn rename(&self, faults: &[FaultPoint]) -> Result<BackupSet, WriteError> {
        self.session(faults, |_| Ok(PLENTY)).write(rename)
    }

    fn digest(&self) -> Digest {
        digest(&self.database).unwrap()
    }

    fn backup_count(&self) -> usize {
        fs::read_dir(self.backups()).map_or(0, Iterator::count)
    }

    fn title(&self) -> String {
        let copy = self.root.path().join("read.sqlite");
        fs::copy(&self.database, &copy).unwrap();
        Connection::open(&copy).unwrap().query_row(TITLE_SQL, [], |row| row.get(0)).unwrap()
    }

    /// 資料庫雜湊與 -wal、-shm、暫存檔的有無
    fn state(&self) -> (Digest, Vec<String>) {
        (self.digest(), self.leftovers())
    }

    fn leftovers(&self) -> Vec<String> {
        [WAL_SUFFIX, SHM_SUFFIX, ".kobo-writing"]
            .into_iter()
            .filter(|suffix| sidecar(&self.database, suffix).exists())
            .map(str::to_owned)
            .collect()
    }
}

fn rename(transaction: &Transaction<'_>) -> rusqlite::Result<()> {
    transaction.execute(RENAME_SQL, [RENAMED]).map(|_| ())
}

/// 拒絕或沒動到裝置的失敗：資料庫逐位元組不變、-wal／-shm 的有無跟之前一樣、沒有暫存檔、沒有備份
fn assert_untouched(device: &Device, before: &(Digest, Vec<String>), label: &str) {
    assert_eq!(&device.digest(), &before.0, "{label}：資料庫應不變");
    assert_eq!(device.leftovers(), before.1, "{label}：-wal／-shm／暫存檔應跟之前一樣");
    assert_eq!(device.backup_count(), 0, "{label}：不應留下備份");
}

#[test]
fn writes_through_local_copy_and_backs_up() {
    let device = Device::new();
    let before = device.digest();
    let backup = device.rename(&[]).unwrap();
    assert_eq!(device.title(), RENAMED);
    assert_eq!(digest(&backup.main).unwrap(), before, "備份應等於寫入前");
    assert_eq!(backup.sidecars, Vec::<PathBuf>::new());
    assert_eq!(device.leftovers(), Vec::<String>::new());
    assert_eq!(device.backup_count(), 1);
}

#[test]
fn empty_wal_and_shm_do_not_block_and_are_removed() {
    let device = Device::new();
    fs::write(sidecar(&device.database, WAL_SUFFIX), b"").unwrap();
    fs::write(sidecar(&device.database, SHM_SUFFIX), b"").unwrap();
    device.rename(&[]).unwrap();
    assert_eq!(device.title(), RENAMED);
    assert_eq!(device.leftovers(), Vec::<String>::new());
}

#[test]
fn refuses_wal_with_content() {
    let device = Device::new();
    fs::write(sidecar(&device.database, WAL_SUFFIX), vec![1; 32]).unwrap();
    fs::write(sidecar(&device.database, SHM_SUFFIX), vec![0; 32]).unwrap();
    let before = device.state();
    let error = device.rename(&[]).unwrap_err();
    assert_eq!(error, WriteError::Refused(Refusal::Residual(Residual::WalWithContent(32))));
    assert_eq!(Problem::from(error).exit_code(), EXIT_REFUSED);
    assert_untouched(&device, &before, "有交易的 -wal");
}

#[test]
fn lonely_shm_does_not_block_and_is_removed() {
    let device = Device::new();
    fs::write(sidecar(&device.database, SHM_SUFFIX), vec![0; 32]).unwrap();
    device.rename(&[]).unwrap();
    assert_eq!(device.title(), RENAMED);
    assert_eq!(device.leftovers(), Vec::<String>::new());
}

/// 試開會刪掉空的 -wal、留下 -shm；沒寫成功時要放回去，下一次才寫得進去
#[test]
fn failed_write_puts_sidecars_back_and_next_write_succeeds() {
    let device = Device::new();
    fs::write(sidecar(&device.database, WAL_SUFFIX), b"").unwrap();
    fs::write(sidecar(&device.database, SHM_SUFFIX), b"").unwrap();
    let before = device.state();
    for faults in [&[FaultPoint::AfterCopy][..], &[FaultPoint::BeforeRename]] {
        device.rename(faults).unwrap_err();
        assert_untouched(&device, &before, faults[0].name());
    }
    device.rename(&[]).unwrap();
    assert_eq!(device.title(), RENAMED);
    assert_eq!(device.leftovers(), Vec::<String>::new());
}

#[test]
fn refuses_after_interrupted_write_with_recovery_steps() {
    let device = Device::new();
    let staging = sidecar(&device.database, ".kobo-writing");
    fs::write(&staging, b"half").unwrap();
    let before = device.state();
    let error = device.rename(&[]).unwrap_err();
    assert!(matches!(&error, WriteError::Refused(Refusal::Interrupted { main: Ok(()), .. })), "主檔完好：{error:?}");
    let message = Problem::from(error).message().to_owned();
    for needle in [staging.display().to_string(), "完好".to_owned(), "rm '".to_owned()] {
        assert!(message.contains(&needle), "缺少 {needle}：{message}");
    }
    assert!(!message.contains("sqlite3"), "不要叫使用者對裝置跑 sqlite3：{message}");
    assert_untouched(&device, &before, "中斷的暫存檔");
    let volume = device.database.parent().unwrap().parent().unwrap();
    let opened = open_library(volume);
    assert!(opened.is_err_and(|problem| problem.exit_code() == EXIT_REFUSED), "讀取也要擋");
    assert_untouched(&device, &before, "讀取時檢查主檔");
}

#[test]
fn interrupted_write_with_damaged_main_points_to_backup() {
    for with_backup in [true, false] {
        let device = Device::new();
        if with_backup {
            device.rename(&[]).unwrap();
        }
        fs::write(&device.database, vec![7; 4096]).unwrap();
        let staging = sidecar(&device.database, ".kobo-writing");
        fs::write(&staging, b"half").unwrap();
        let error = device.rename(&[]).unwrap_err();
        assert!(
            matches!(&error, WriteError::Refused(Refusal::Interrupted { main: Err(_), .. })),
            "主檔損壞：{error:?}"
        );
        let message = Problem::from(error).message().to_owned();
        let expected = if with_backup { "cp '" } else { "沒有備份" };
        assert!(message.contains(expected), "{with_backup}：缺少 {expected}：{message}");
        assert!(!message.contains("sqlite3"), "{message}");
    }
}

#[test]
fn other_open_errors_are_general_failures() {
    {
        let device = Device::new();
        fs::write(&device.database, vec![7; 4096]).unwrap();
        let before = device.state();
        let error = device.rename(&[]).unwrap_err();
        assert!(matches!(error, WriteError::Failed(_)), "不是資料庫：{error:?}");
        assert_untouched(&device, &before, "不是資料庫");
    }
    {
        let device = Device::new();
        let mut permissions = fs::metadata(&device.database).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&device.database, permissions).unwrap();
        let before = device.state();
        let error = device.rename(&[]).unwrap_err();
        assert!(matches!(error, WriteError::Failed(_)), "唯讀：{error:?}");
        assert_eq!(Problem::from(error).exit_code(), EXIT_FAILED);
        assert_untouched(&device, &before, "唯讀");
    }
}

#[test]
fn check_writable_refuses_without_touching_anything() {
    {
        let device = Device::new();
        fs::write(sidecar(&device.database, WAL_SUFFIX), vec![1; 64]).unwrap();
        let before = device.state();
        assert!(check_writable(&device.database).is_err_and(|problem| problem.exit_code() == EXIT_REFUSED));
        assert_untouched(&device, &before, "check_writable");
    }
    {
        let device = Device::new();
        fs::write(sidecar(&device.database, WAL_SUFFIX), b"").unwrap();
        fs::write(sidecar(&device.database, SHM_SUFFIX), b"").unwrap();
        let before = device.state();
        check_writable(&device.database).unwrap();
        assert_untouched(&device, &before, "check_writable 通過");
    }
}

#[test]
fn refuses_when_another_connection_holds_the_database() {
    for lock in ["begin exclusive", "select count(*) from content"] {
        let device = Device::new();
        let before = device.state();
        let other = Connection::open(&device.database).unwrap();
        if lock.starts_with("begin") {
            other.execute_batch(lock).unwrap();
        } else {
            other.query_row(lock, [], |_| Ok(())).unwrap();
        }
        let error = device.rename(&[]).unwrap_err();
        assert!(matches!(error, WriteError::Refused(Refusal::Locked(_))), "{lock}: {error:?}");
        drop(other);
        assert_untouched(&device, &before, lock);
    }
}

#[test]
fn failures_before_rename_leave_device_untouched() {
    for point in [FaultPoint::AfterCopy, FaultPoint::BeforeRename] {
        let device = Device::new();
        let before = device.state();
        let error = device.rename(&[point]).unwrap_err();
        assert!(matches!(&error, WriteError::Failed(reason) if reason.contains(point.name())), "{error:?}");
        assert_eq!(Problem::from(error).exit_code(), EXIT_FAILED);
        assert_untouched(&device, &before, point.name());
    }
}

#[test]
fn sql_error_leaves_device_untouched() {
    let device = Device::new();
    let before = device.state();
    let error = device
        .session(&[], |_| Ok(PLENTY))
        .write(|transaction| transaction.execute("update 沒有這個表 set a = 1", []).map(|_| ()))
        .unwrap_err();
    assert!(matches!(&error, WriteError::Failed(reason) if reason.contains("沒有這個表")), "{error:?}");
    assert_untouched(&device, &before, "SQL 錯誤");
}

#[test]
fn failures_after_rename_restore_from_backup() {
    for point in [FaultPoint::AfterRename, FaultPoint::Verify] {
        let device = Device::new();
        let before = device.digest();
        let error = device.rename(&[point]).unwrap_err();
        assert!(matches!(&error, WriteError::Restored { reason, .. } if reason.contains(point.name())), "{error:?}");
        assert_eq!(Problem::from(error).exit_code(), EXIT_RESTORED);
        assert_eq!(device.digest(), before, "{}：應還原成寫入前", point.name());
        assert_eq!(device.backup_count(), 1, "{}：還原後備份要留著", point.name());
        assert_eq!(device.leftovers(), Vec::<String>::new());
    }
}

/// FAT 上 rename 回錯時主檔可能已經不在：不能當成沒動、不能刪備份
#[test]
fn lost_rename_keeps_backup_and_restores() {
    {
        let device = Device::new();
        let before = device.digest();
        let error = device.rename(&[FaultPoint::RenameLost]).unwrap_err();
        assert!(matches!(&error, WriteError::Restored { reason, .. } if reason.contains("rename-lost")), "{error:?}");
        assert_eq!(device.digest(), before);
        assert_eq!(device.backup_count(), 1);
    }
    {
        let device = Device::new();
        let error = device.rename(&[FaultPoint::RenameLost, FaultPoint::Restore]).unwrap_err();
        let WriteError::RestoreFailed { backup, .. } = &error else { panic!("{error:?}") };
        assert!(backup.main.exists(), "備份要留著");
        let problem = Problem::from(error.clone());
        assert_eq!(problem.exit_code(), EXIT_RESTORE_FAILED);
        assert!(problem.message().contains("手動還原"), "{}", problem.message());
    }
}

#[test]
fn failed_restore_prints_backup_and_manual_steps() {
    let device = Device::new();
    let error = device.rename(&[FaultPoint::AfterRename, FaultPoint::Restore]).unwrap_err();
    let WriteError::RestoreFailed { backup, .. } = &error else { panic!("{error:?}") };
    assert!(backup.main.exists());
    let problem = Problem::from(error.clone());
    assert_eq!(problem.exit_code(), EXIT_RESTORE_FAILED);
    for needle in [backup.main.display().to_string(), device.database.display().to_string(), "手動還原".to_owned()]
    {
        assert!(problem.message().contains(&needle), "缺少 {needle}：{}", problem.message());
    }
}

#[test]
fn refuses_when_device_changed_after_copy() {
    let device = Device::new();
    let database = device.database.clone();
    let error = device
        .session(&[], |_| Ok(PLENTY))
        .write(|transaction| {
            // 本機副本在交易中時，另一個程式改了裝置上的資料庫
            let other = Connection::open(&database)?;
            other.execute("update content set Title = '別人改的' where ContentType = 6", [])?;
            other.close().map_err(|(_, error)| error)?;
            rename(transaction)
        })
        .unwrap_err();
    assert_eq!(error, WriteError::Refused(Refusal::Stale));
    assert_eq!(device.backup_count(), 0);
    assert_eq!(device.title(), "別人改的", "不應蓋掉別人的變更");
}

#[test]
fn refuses_when_space_is_short() {
    let device = Device::new();
    let before = device.state();
    let error = device.session(&[], |_| Ok(1024)).write(rename).unwrap_err();
    assert!(matches!(error, WriteError::Refused(Refusal::NoSpace { available: 1024, .. })), "{error:?}");
    assert!(Problem::from(error).message().contains("空間不足"));
    assert_untouched(&device, &before, "空間不足");
}

#[test]
fn backups_rotate_after_success() {
    let device = Device::new();
    fs::create_dir_all(device.backups()).unwrap();
    for day in 1..=BACKUPS_KEPT {
        fs::write(device.backups().join(format!("KoboReader-202610{day:02}-120000.sqlite")), b"old").unwrap();
    }
    fs::write(device.backups().join("我的筆記.txt"), b"keep").unwrap();
    device.rename(&[]).unwrap();
    assert!(!device.backups().join("KoboReader-20261001-120000.sqlite").exists());
    assert!(device.backups().join("KoboReader-20261002-120000.sqlite").exists());
    assert!(device.backups().join("我的筆記.txt").exists());
    assert_eq!(device.backup_count(), BACKUPS_KEPT + 1);
}
