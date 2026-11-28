//! 改 `Kobo eReader.conf`：規劃（`plan_conf`）只換掉要改的那幾行的值，寫入（`apply_conf`）比照資料庫的保護：
//!
//! 1. 留著上次中斷的暫存檔 → 拒絕
//! 2. 裝置上的檔案跟預覽時讀到的不同（被改過）→ 拒絕
//! 3. 剩餘空間不夠 → 拒絕
//! 4. 備份到 `backups/conf/`（`paths`，0600），備份的內容必須跟預覽時相同
//! 5. 寫到旁邊的暫存檔、fsync、rename 取代，重讀比對
//!
//! 失敗時重讀裝置上的檔案：跟寫入前相同就算沒動（刪掉這次的備份）；不同就從備份還原，還原也失敗時給出手動步驟。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::Timestamp;

use super::keys::{KnownKey, known_key};
use super::{Conf, EJECT_NOTICE, Value};
use crate::device::database::backup::{
    BACKUPS_KEPT, BackupNaming, BackupSet, backup_path, copy_private, remove_backup, rotate_backups,
};
use crate::device::database::fault::{FaultPoint, faults_from_environment};
use crate::device::database::{backup_directory, remove_if_exists, replace_with, staging_path};
use crate::device::eject::EJECT_STEP;
use crate::device::layout::disk_usage;
use crate::device::report::format_size;
use crate::paths::create_private_dir;
use crate::paths::migration::require_migrated;
use crate::problem::{Outcome, Problem};

/// 設定檔的備份：`backups/conf/Kobo eReader-<時間>[-<序號>].conf`
pub const CONF_NAMING: BackupNaming = BackupNaming { prefix: "Kobo eReader-", suffix: ".conf" };
const CONF_BACKUP_DIR_NAME: &str = "conf";
/// 暫存檔之外再留的空間（FAT 的目錄項目等）
const SPACE_HEADROOM_BYTES: u64 = 1024 * 1024;
const UNCHANGED: &str = "Kobo 上的設定檔沒有變更。";

pub fn conf_backup_directory(backup_root: &Path) -> PathBuf {
    backup_root.join(CONF_BACKUP_DIR_NAME)
}

/// 一個設定的改動
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfChange {
    pub known: &'static KnownKey,
    pub line: usize,
    pub old: String,
    pub new: String,
}

/// 預覽與寫入用的計畫：`original` 是預覽時讀到的整個檔案，寫入前裝置上的檔案必須還是這樣
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfPlan {
    pub path: PathBuf,
    pub original: Vec<u8>,
    pub updated: Vec<u8>,
    pub changes: Vec<ConfChange>,
}

impl ConfPlan {
    /// 警示級的改動（要再確認一次）
    pub fn warnings(&self) -> Vec<&'static KnownKey> {
        self.changes.iter().map(|change| change.known).filter(|known| known.warning.is_some()).collect()
    }
}

/// 除了 `changed` 這幾行，兩份內容逐行（連同換行）相同、行數相同
pub fn only_lines_changed(original: &[u8], updated: &[u8], changed: &BTreeSet<usize>) -> bool {
    let before: Vec<&[u8]> = original.split(|byte| *byte == b'\n').collect();
    let after: Vec<&[u8]> = updated.split(|byte| *byte == b'\n').collect();
    before.len() == after.len()
        && before.iter().zip(&after).enumerate().all(|(line, (old, new))| changed.contains(&line) || old == new)
}

/// 依 `鍵=值` 的要求算出新內容；要求有問題時一次列出全部原因（不在白名單、只顯示、檔案裡沒有、值不對、重複）。
/// 值跟目前相同的要求略過
pub fn plan_conf(conf: &Conf, requests: &[(String, String)]) -> Result<ConfPlan, Vec<String>> {
    let settings = conf.settings();
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    let mut edits = Vec::new();
    for (name, text) in requests {
        if !seen.insert(name.as_str()) {
            problems.push(format!("{name} 重複指定"));
            continue;
        }
        let Some(known) = known_key(name) else {
            problems.push(format!("{name} 不在可改的設定裡"));
            continue;
        };
        let Some(setting) = settings.iter().find(|setting| setting.known.key == known.key) else {
            problems.push(format!("{name}：Kobo 的設定檔裡沒有這個鍵，不會新增"));
            continue;
        };
        let current = match &setting.current {
            Ok(value) => *value,
            Err(reason) => {
                problems.push(format!("{name}：{reason}"));
                continue;
            }
        };
        match Value::parse(known.kind, text.trim()) {
            Err(reason) => problems.push(format!("{name}：{reason}")),
            Ok(value) if value == current => {}
            Ok(value) => edits.push((
                setting.entry.clone(),
                ConfChange { known, line: setting.entry.line, old: current.text(), new: value.text() },
            )),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    edits.sort_by_key(|(entry, _)| entry.value.start);
    let mut updated = Vec::with_capacity(conf.bytes.len());
    let mut copied = 0;
    for (entry, change) in &edits {
        updated.extend_from_slice(conf.bytes.get(copied..entry.value.start).unwrap_or_default());
        updated.extend_from_slice(change.new.as_bytes());
        copied = entry.value.end;
    }
    updated.extend_from_slice(conf.bytes.get(copied..).unwrap_or_default());
    let edited_lines: BTreeSet<usize> = edits.iter().map(|(entry, _)| entry.line).collect();
    if !only_lines_changed(&conf.bytes, &updated, &edited_lines) {
        return Err(vec!["內部錯誤：改動超出要改的行，沒有寫入".to_owned()]);
    }
    let changes = edits.into_iter().map(|(_, change)| change).collect();
    Ok(ConfPlan { path: conf.path.clone(), original: conf.bytes.clone(), updated, changes })
}

/// 動作清單；dry-run（將…）與完成後（已…）只差開頭的字
pub fn conf_plan_lines(plan: &ConfPlan, applied: bool) -> Vec<String> {
    let verb = if applied { "已" } else { "將" };
    if plan.changes.is_empty() {
        return vec!["設定沒有變化，不寫入。".to_owned()];
    }
    let mut lines: Vec<String> = plan
        .changes
        .iter()
        .map(|change| {
            let known = change.known;
            format!(
                "  {verb}改 [{}] {}（{}）：{} → {}",
                known.section.name(),
                known.key,
                known.label,
                change.old,
                change.new
            )
        })
        .collect();
    lines.extend(plan.warnings().iter().filter_map(|known| known.warning).map(|warning| format!("  ⚠ {warning}")));
    lines.push(EJECT_NOTICE.to_owned());
    lines
}

/// 寫入需要的外部條件；測試換掉備份位置、時間與故障注入
#[derive(Debug)]
pub struct ConfWriter {
    pub backup_directory: PathBuf,
    pub now: Timestamp,
    pub faults: Vec<FaultPoint>,
}

enum Failure {
    /// 裝置上的檔案沒動
    Untouched(Problem),
    /// 已動到裝置
    Touched(String),
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|error| format!("讀取 {}：{error}", path.display()))
}

impl ConfWriter {
    fn inject(&self, point: FaultPoint) -> Result<(), String> {
        if self.faults.contains(&point) { Err(format!("注入的故障：{}", point.name())) } else { Ok(()) }
    }

    /// 寫入成功時回傳備份位置
    pub fn write(&self, plan: &ConfPlan) -> Outcome<PathBuf> {
        // 計畫的欄位是公開的：寫入前自己再確認一次只動到要改的行，不靠呼叫端沒改過計畫
        let edited_lines: BTreeSet<usize> = plan.changes.iter().map(|change| change.line).collect();
        if !only_lines_changed(&plan.original, &plan.updated, &edited_lines) {
            return Err(Problem::Fatal(format!("內部錯誤：改動超出要改的行，沒有寫入。{UNCHANGED}")));
        }
        super::check_interrupted(&plan.path)?;
        if read(&plan.path).map_err(Problem::Fatal)? != plan.original {
            return Err(Problem::Refused(format!(
                "拒絕寫入：預覽之後 Kobo 上的設定檔被改過，為了不蓋掉那些變更而中止，請重新讀取後再試。{UNCHANGED}"
            )));
        }
        let directory = plan.path.parent().unwrap_or_else(|| Path::new("."));
        let needed = u64::try_from(plan.updated.len()).unwrap_or(u64::MAX).saturating_add(SPACE_HEADROOM_BYTES);
        let available = disk_usage(directory)?.free;
        if available < needed {
            return Err(Problem::Refused(format!(
                "拒絕寫入：Kobo 剩餘空間不足（需要 {}，只剩 {}），請先清出空間。{UNCHANGED}",
                format_size(needed),
                format_size(available)
            )));
        }
        let backup = self.backup(plan)?;
        match self.replace(plan) {
            Ok(()) => {
                rotate_backups(&self.backup_directory, BACKUPS_KEPT, CONF_NAMING);
                Ok(backup)
            }
            Err(Failure::Untouched(problem)) => {
                remove_backup(&BackupSet { main: backup, sidecars: Vec::new() });
                Err(problem)
            }
            Err(Failure::Touched(reason)) => Err(self.restore(plan, &backup, &reason)),
        }
    }

    fn backup(&self, plan: &ConfPlan) -> Outcome<PathBuf> {
        let failed = |error: String| Problem::Fatal(format!("備份設定檔失敗：{error}。{UNCHANGED}"));
        create_private_dir(&self.backup_directory).map_err(|error| failed(error.to_string()))?;
        let backup = backup_path(&self.backup_directory, self.now, CONF_NAMING);
        copy_private(&plan.path, &backup).map_err(|error| failed(error.to_string()))?;
        if read(&backup).map_err(failed)? != plan.original {
            remove_if_exists(&backup).unwrap_or_default();
            return Err(Problem::Refused(format!("拒絕寫入：備份時 Kobo 上的設定檔被改過。{UNCHANGED}")));
        }
        Ok(backup)
    }

    fn replace(&self, plan: &ConfPlan) -> Result<(), Failure> {
        let untouched =
            |reason: String| Failure::Untouched(Problem::Fatal(format!("寫入設定檔失敗：{reason}。{UNCHANGED}")));
        let work = tempfile::tempdir().map_err(|error| untouched(format!("建立暫存目錄：{error}")))?;
        let local = work.path().join(plan.path.file_name().unwrap_or_default());
        fs::write(&local, &plan.updated).map_err(|error| untouched(format!("寫入本機暫存檔：{error}")))?;
        if let Err(reason) = replace_with(&local, &plan.path, || self.inject(FaultPoint::BeforeRename)) {
            // FAT 上 rename 覆蓋不是原子的：確認檔案還是寫入前的樣子，才算沒動
            let intact = read(&plan.path).is_ok_and(|bytes| bytes == plan.original);
            return Err(if intact { untouched(reason) } else { Failure::Touched(reason) });
        }
        let verified = (|| -> Result<(), String> {
            self.inject(FaultPoint::AfterRename)?;
            self.inject(FaultPoint::Verify)?;
            if read(&plan.path)? == plan.updated {
                Ok(())
            } else {
                Err("重讀後的內容跟寫入的不同".to_owned())
            }
        })();
        verified.map_err(Failure::Touched)
    }

    /// 把備份換回裝置（同樣經暫存檔、fsync、rename），重讀比對
    fn restore(&self, plan: &ConfPlan, backup: &Path, reason: &str) -> Problem {
        let result = (|| -> Result<(), String> {
            self.inject(FaultPoint::Restore)?;
            replace_with(backup, &plan.path, || Ok(()))?;
            if read(&plan.path)? == plan.original {
                Ok(())
            } else {
                Err("還原後的內容跟備份不同".to_owned())
            }
        })();
        match result {
            Ok(()) => Problem::Restored(format!(
                "寫入設定檔失敗：{reason}。已從備份還原 Kobo 上的設定檔（備份在 {}）。",
                backup.display()
            )),
            Err(restore_error) => {
                remove_if_exists(&staging_path(&plan.path)).unwrap_or_default();
                Problem::RestoreFailed(format!(
                    "寫入設定檔失敗：{reason}。從備份還原也失敗：{restore_error}。Kobo 上的設定檔可能已損壞。\n\
                     請手動還原（照做前不要再執行任何寫入）：\n  1. cp '{}' '{}'\n  2. {EJECT_STEP}",
                    backup.display(),
                    plan.path.display()
                ))
            }
        }
    }
}

/// 寫入設定檔的唯一入口（CLI 與視窗共用）：成功時回傳備份位置
pub fn apply_conf(plan: &ConfPlan) -> Outcome<PathBuf> {
    require_migrated()?;
    let writer = ConfWriter {
        backup_directory: conf_backup_directory(&backup_directory()?),
        now: Timestamp::now(),
        faults: faults_from_environment(),
    };
    writer.write(plan)
}

/// 寫入後告訴使用者備份在哪
pub fn conf_backup_notice(backup: &Path) -> String {
    format!("已備份設定檔 → {}", backup.display())
}
