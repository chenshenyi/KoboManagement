//! 整理：依資料夾歸櫃、清除殘留與本地快取；跟 CLI 的 shelve、clean 用同一組函式。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::WRITTEN_NOTICE;
use crate::device::database::backup_notice;
use crate::device::report::{HIDDEN_ONLY, format_size};
use crate::edits::shelving::{ShelfAction, describe_shelf_action};
use crate::gui::shell::{Details, Gui, Pending};
use crate::gui::survey::junk_label;
use crate::gui::ui::DialogKind;
use jiff::Timestamp;

use crate::device::info::device_serial;
use crate::device::library::Library;
use crate::import::pending::listing::{ClearScope, Context, clear_lines, pending_lines, plan_clear, remove_books};
use crate::import::pending::shelve::{ShelvePlan, apply_shelve as write_shelve, plan_shelve, shelve_plan_lines};
use crate::import::pending::{PendingFile, load, pending_notes, pending_path};
use crate::maintenance::junk::JunkKind;
use crate::maintenance::{CleanPlan, apply_clean};

fn shelve_lines(actions: &[ShelfAction], apply: bool) -> Vec<String> {
    let names = HashMap::new();
    actions.iter().map(|action| describe_shelf_action(action, apply, &names).trim().to_owned()).collect()
}

/// 畫面上的歸櫃預覽
pub fn shelve_preview(actions: &[ShelfAction]) -> Vec<String> {
    shelve_lines(actions, false)
}

fn trimmed(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().map(|line| line.trim().to_owned()).collect()
}

/// 「歸櫃」：同 CLI 的 `shelve`，資料夾歸櫃加上匯入時暫存、Kobo 已匯入的書的書籍資料與書櫃
pub fn run_shelve(gui: &Gui) {
    let Some((database, library)) = gui.require_library() else { return };
    let volume = gui.state.borrow().volume.clone();
    match plan_shelve(&volume, &database, &library) {
        Err(problem) => gui.show_error(problem.message()),
        Ok(plan) if plan.is_empty() => {
            let mut lines = vec!["書櫃已是最新狀態。".to_owned()];
            lines.extend(pending_notes(&plan.pending));
            gui.show(DialogKind::Info, "不需要變更", lines);
        }
        Ok(plan) => {
            let lines = trimmed(shelve_plan_lines(&plan, false));
            gui.confirm("確定歸櫃？", lines, "歸櫃", false, Pending::Shelve { database, plan: Box::new(plan) });
        }
    }
}

pub fn apply_shelve(gui: &Gui, database: &Path, plan: &ShelvePlan) {
    match write_shelve(database, plan) {
        Err(problem) => gui.show_error(problem.message()),
        Ok((backup, note)) => {
            gui.reload();
            let mut lines = trimmed(shelve_plan_lines(plan, true));
            lines.extend([String::new(), backup_notice(&backup), WRITTEN_NOTICE.to_owned()]);
            lines.extend(note);
            gui.show(DialogKind::Info, "歸櫃完成", lines);
        }
    }
}

/// 畫面上的清理預覽：同一份計畫，用白話依類型彙總（命令列逐檔列出技術名稱）
pub fn clean_preview(plan: &CleanPlan, missing_markers: usize) -> Vec<String> {
    let mut lines: Vec<String> = plan
        .counts()
        .into_iter()
        .map(|count| {
            let amount = if count.hidden_only() { HIDDEN_ONLY.to_owned() } else { format!("{} 項", count.count) };
            format!("{}：{amount}，{}", junk_label(count.kind), format_size(count.size))
        })
        .collect();
    if !plan.junk.is_empty() {
        lines.extend(plan.total_line());
    }
    if missing_markers > 0 {
        lines.push("讓 Mac 不再替 Kobo 建立搜尋索引（之後不會再產生 Spotlight 索引）".to_owned());
    }
    let cache = &plan.cache;
    if !cache.is_empty() {
        lines.extend([
            String::new(),
            "Kobo 上顯示「未下載」的紀錄（只刪 Kobo 上的紀錄，雲端上的檔案不受影響；雲端還有的話，下次同步可能再出現）"
                .to_owned(),
        ]);
    }
    if !cache.drive_paths.is_empty() {
        lines.push(format!("Google Drive 清單裡還沒下載的 {} 個檔案：", cache.drive_paths.len()));
        lines.extend(cache.drive_paths.iter().map(|path| format!("  {}", path.strip_prefix('/').unwrap_or(path))));
    }
    if !cache.store_books.is_empty() {
        lines.push(format!("書城裡還沒下載的 {} 本書（連同封面）：", cache.store_books.len()));
        lines.extend(cache.store_books.iter().map(|book| format!("  {}", book.title)));
    }
    lines
}

/// 確認清除時列出 Finder 垃圾桶裡每一項的名稱（跟 CLI 逐項清單同一份 `plan.trash`），放在 `lines`（[`clean_preview`]）
/// 的垃圾桶那一行下面；垃圾桶是空的就不列
pub fn trash_details(plan: &CleanPlan, lines: &[String]) -> Option<Details> {
    let trash_label = junk_label(JunkKind::Trash);
    let position = lines.iter().position(|line| line.starts_with(trash_label)).map_or(0, |index| index + 1);
    (!plan.trash.is_empty()).then(|| {
        let items = plan.trash.iter().map(|entry| format!("{}  {}", entry.name(), format_size(entry.size))).collect();
        Details::new(format!("列出這 {} 項", plan.trash.len()), items, position)
    })
}

/// Kobo 在掃描之後重新連線過時，提示要先重新讀取（整理頁定期呼叫，只改這一個欄位）
const NEEDS_RELOAD: &str = "Kobo 在讀取之後重新連線過，清單可能已經不準。請先按左下角的「重新讀取」再清除。";

pub fn check_volume(gui: &Gui) {
    let needs_reload = {
        let state = gui.state.borrow();
        state.survey.as_ref().is_some_and(|survey| survey.clean.volume_changed(&state.volume))
    };
    gui.globals().set_clean_needs_reload(needs_reload);
}

pub fn run_clean(gui: &Gui) {
    let Some((database, _)) = gui.require_library() else { return };
    let Some((plan, markers)) =
        gui.state.borrow().survey.as_ref().map(|survey| (survey.clean.clone(), survey.missing_markers))
    else {
        return;
    };
    if plan.volume_changed(&gui.state.borrow().volume) {
        check_volume(gui);
        return gui.show(DialogKind::Info, "請先重新讀取", vec![NEEDS_RELOAD.to_owned()]);
    }
    let lines = clean_preview(&plan, markers);
    let details = trash_details(&plan, &lines);
    gui.confirm_with_details("確定清除？", lines, details, "清除", true, Pending::Clean { database, plan });
}

/// 停止索引（mdutil）與刪檔可能要一點時間，在背景跑
pub fn apply_clean_in_background(gui: &Rc<Gui>, database: PathBuf, plan: CleanPlan) {
    let volume = gui.state.borrow().volume.clone();
    gui.spawn(
        "正在清除…",
        move || {
            let mut messages = Vec::new();
            let result = apply_clean(&volume, &database, &plan, &mut |line| messages.push(line));
            (messages, result)
        },
        |gui, (messages, result)| {
            gui.reload();
            match result {
                Ok(()) => gui.show(DialogKind::Info, "清除完成", messages),
                Err(problem) => {
                    let mut lines = messages;
                    lines.extend([String::new(), problem.message().to_owned()]);
                    gui.show(DialogKind::Error, "清除失敗", lines);
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::fixtures::{STORE_ID, titled};
    use crate::gui::shell::DETAILS_COLLAPSE_OVER;
    use crate::maintenance::cache::CachePlan;
    use crate::maintenance::junk::{JunkItem, JunkKind};
    use crate::maintenance::trash::TrashEntry;

    #[test]
    fn clean_preview_groups_junk_in_plain_words() {
        let plan = CleanPlan {
            junk: vec![
                JunkItem { kind: JunkKind::AppleDouble, path: PathBuf::from("/v/._a"), size: 1024 },
                JunkItem { kind: JunkKind::AppleDouble, path: PathBuf::from("/v/._b"), size: 1024 },
            ],
            trash: Vec::new(),
            cache: CachePlan {
                drive_paths: vec!["/待下載/遠方.epub".to_owned()],
                store_books: vec![titled(STORE_ID, "示範")],
            },
            covers: Vec::new(),
            volume_device: None,
        };
        let lines = clean_preview(&plan, 1);
        assert_eq!(
            lines[..3],
            [
                "Mac 附加的隱藏檔：2 項，2KB",
                "共 2 項，2KB",
                "讓 Mac 不再替 Kobo 建立搜尋索引（之後不會再產生 Spotlight 索引）"
            ]
        );
        assert!(lines.iter().all(|line| !line.contains("._") && !line.contains("AppleDouble")), "{lines:?}");
        assert!(lines.contains(&"  待下載/遠方.epub".to_owned()));
        assert!(lines.contains(&"  示範".to_owned()));
        let empty = CleanPlan {
            trash: Vec::new(),
            junk: Vec::new(),
            cache: CachePlan { drive_paths: Vec::new(), store_books: Vec::new() },
            covers: Vec::new(),
            volume_device: None,
        };
        assert_eq!(clean_preview(&empty, 0), Vec::<String>::new());
    }

    #[test]
    fn trash_details_list_every_entry_and_collapse_when_long() {
        let entry =
            |name: &str| TrashEntry { path: PathBuf::from("/v/.Trashes/501").join(name), size: 1024, identity: None };
        let plan = |count: usize| CleanPlan {
            junk: vec![JunkItem { kind: JunkKind::Trash, path: PathBuf::from("/v/.Trashes/501"), size: 1024 }],
            trash: (1..=count).map(|index| entry(&format!("書{index}.pdf"))).collect(),
            cache: CachePlan { drive_paths: Vec::new(), store_books: Vec::new() },
            covers: Vec::new(),
            volume_device: None,
        };
        let details = |count: usize| {
            let plan = plan(count);
            trash_details(&plan, &clean_preview(&plan, 0))
        };
        assert_eq!(details(0), None);
        let short = details(DETAILS_COLLAPSE_OVER).unwrap();
        assert_eq!(short.title, "列出這 10 項");
        assert_eq!(short.items[0], "書1.pdf  1KB");
        assert!(short.expanded);
        // 插在「Finder 垃圾桶裡的檔案：10 項」那一行下面
        assert_eq!(short.position, 1);
        assert_eq!(clean_preview(&plan(DETAILS_COLLAPSE_OVER), 0)[0], "Finder 垃圾桶裡的檔案：10 項，1KB");
        let long = details(DETAILS_COLLAPSE_OVER + 1).unwrap();
        assert_eq!(long.items.len(), 11);
        assert!(!long.expanded);
    }

    #[test]
    fn trash_with_only_hidden_files_is_not_one_item_and_has_no_details() {
        let plan = CleanPlan {
            junk: vec![JunkItem { kind: JunkKind::Trash, path: PathBuf::from("/v/.Trashes/501"), size: 4096 }],
            trash: Vec::new(),
            cache: CachePlan { drive_paths: Vec::new(), store_books: Vec::new() },
            covers: Vec::new(),
            volume_device: None,
        };
        let lines = clean_preview(&plan, 0);
        assert_eq!(lines, ["Finder 垃圾桶裡的檔案：只有系統隱藏檔，4KB"]);
        assert_eq!(trash_details(&plan, &lines), None);
    }
}

/// 整理頁「暫存的匯入資料」：暫存檔（讀不懂時是原因）、目前接上的 Kobo 序號（標出別台的）、
/// 資料庫裡的書（標出可以歸櫃的；Kobo 沒接上時是 None）
#[derive(Debug, Clone)]
pub struct PendingImports {
    file: Result<PendingFile, String>,
    device: Option<String>,
    on_kobo: Option<BTreeSet<String>>,
}

impl Default for PendingImports {
    fn default() -> Self {
        Self { file: Ok(PendingFile::default()), device: None, on_kobo: None }
    }
}

impl PendingImports {
    pub fn load(volume: &Path, library: Option<&Library>) -> Self {
        let file = pending_path().map_err(|problem| problem.message().to_owned()).and_then(|path| load(&path));
        let on_kobo = library.map(|library| library.books.iter().map(|book| book.content_id.clone()).collect());
        Self { file, device: device_serial(volume), on_kobo }
    }

    fn context(&self) -> Context<'_> {
        Context { device: self.device.as_deref(), on_kobo: self.on_kobo.as_ref(), now: Timestamp::now() }
    }

    /// 畫面上的清單（不含標題列）；讀不懂時是原因
    pub fn lines(&self) -> Vec<String> {
        match &self.file {
            Err(reason) => vec![reason.clone()],
            Ok(file) if file.books.is_empty() => Vec::new(),
            Ok(file) => {
                pending_lines(file, &self.context()).into_iter().skip(1).map(|line| line.trim().to_owned()).collect()
            }
        }
    }

    /// 可以清掉的本數（全部、太舊或別台的）
    pub fn counts(&self) -> (usize, usize) {
        self.file.as_ref().map_or((0, 0), |file| {
            let context = self.context();
            (plan_clear(file, ClearScope::All, &context).len(), plan_clear(file, ClearScope::Stale, &context).len())
        })
    }
}

/// 「清除…」：先列出會清掉的，確認後才改暫存檔（不動 Kobo）
pub fn clear_pending(gui: &Gui, stale_only: bool) {
    let content_ids = {
        let state = gui.state.borrow();
        let pending = &state.pending_imports;
        let Ok(file) = &pending.file else { return };
        let scope = if stale_only { ClearScope::Stale } else { ClearScope::All };
        plan_clear(file, scope, &pending.context())
    };
    if content_ids.is_empty() {
        return;
    }
    let lines = trimmed(clear_lines(&content_ids, false));
    gui.confirm("確定清除暫存的匯入資料？", lines, "清除", true, Pending::ForgetImports { content_ids });
}

pub fn apply_clear_pending(gui: &Gui, content_ids: &[String]) {
    let result = pending_path()
        .map_err(|problem| problem.message().to_owned())
        .and_then(|path| remove_books(&path, content_ids));
    let mut state = gui.state.borrow_mut();
    state.pending_imports = PendingImports::load(&state.volume, state.library.as_ref().map(|(_, library)| library));
    drop(state);
    match result {
        Err(reason) => gui.show_error(&format!("清除暫存的匯入資料失敗\n{reason}")),
        Ok(()) => gui.show(DialogKind::Info, "已清除", trimmed(clear_lines(content_ids, true))),
    }
}
