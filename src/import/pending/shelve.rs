//! 歸櫃（CLI 的 `shelve`、視窗「整理」頁的「歸櫃」）：依 `Books/<書櫃>/` 資料夾加入書櫃，
//! 再加上匯入時暫存、Kobo 已經匯入的書的書籍資料與書櫃，同一個交易寫進資料庫。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use jiff::Timestamp;

use super::{OVERWRITE_NOTE, PendingPlan, add_unique, forget, load, pending_notes, pending_path, plan_pending};
use crate::device::info::device_serial;
use crate::device::library::Library;
use crate::edits::changes::{Changes, apply_changes};
use crate::edits::metadata::info::read_records;
use crate::edits::metadata::writing::metadata_lines;
use crate::edits::shelving::{describe_shelf_action, plan_shelving};
use crate::problem::{Outcome, Problem};

#[derive(Debug, Clone, PartialEq)]
pub struct ShelvePlan {
    pub changes: Changes,
    pub pending: PendingPlan,
    pending_path: PathBuf,
}

impl ShelvePlan {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// 資料夾歸櫃＋暫存的書籍資料；有暫存的資料時才讀資料庫的書籍欄位
pub fn plan_shelve(volume: &Path, database: &Path, library: &Library) -> Outcome<ShelvePlan> {
    let pending_path = pending_path()?;
    let file = load(&pending_path).map_err(Problem::Fatal)?;
    let pending = if file.books.is_empty() {
        PendingPlan::default()
    } else {
        let (records, series_ids) = read_records(database)?;
        plan_pending(&file, &records, &series_ids, library, device_serial(volume).as_deref(), Timestamp::now())
    };
    let mut shelf_actions = plan_shelving(library);
    add_unique(&mut shelf_actions, pending.shelf_actions.clone());
    Ok(ShelvePlan { changes: Changes { metadata: pending.metadata.clone(), shelf_actions }, pending, pending_path })
}

/// 動作清單：書籍資料（同 `edit-meta`）在前、書櫃在後，最後是會蓋回的提醒（確認前）、還在等的、略過的
pub fn shelve_plan_lines(plan: &ShelvePlan, apply: bool) -> Vec<String> {
    let mut lines =
        if plan.changes.metadata.has_changes() { metadata_lines(&plan.changes.metadata, apply) } else { Vec::new() };
    let names = HashMap::new();
    lines.extend(plan.changes.shelf_actions.iter().map(|action| describe_shelf_action(action, apply, &names)));
    lines.extend(pending_notes(&plan.pending).into_iter().filter(|note| !apply || note != OVERWRITE_NOTE));
    lines
}

/// 一個交易寫進資料庫；成功後把寫過的書從暫存刪掉。回傳備份位置與暫存檔沒更新成功時的說明
pub fn apply_shelve(database: &Path, plan: &ShelvePlan) -> Outcome<(PathBuf, Option<String>)> {
    let backup = apply_changes(database, &plan.changes)?;
    Ok((backup, forget(&plan.pending_path, &plan.pending.applied)))
}
