//! 書庫側欄的「管理書櫃」：新增、改名、刪除（同命令列的 `shelf`）。管理動作自己確認、一個交易一份備份，
//! 不併進側欄的「儲存」；有未儲存的草稿時先走離開提示（`Leave::ShelfAdmin`）。
//! 寫入成功後，畫面上用到舊名稱的地方跟著改：表格書櫃欄勾選的書櫃、匯入頁還沒匯入的書櫃（暫存的匯入資料由
//! `apply_shelf_admin` 處理）；`ui.json` 不存書櫃名稱。

use std::path::Path;
use std::rc::Rc;

use super::leave::{Leave, request as leave_request};
use crate::device::database::backup_notice;
use crate::edits::shelving::manage::ShelfEdit;
use crate::gui::shell::{Gui, Pending, State};
use crate::gui::table::columns::TableColumn;
use crate::gui::table::filters::ColumnFilter;
use crate::gui::ui::DialogKind;
use crate::import::pending::retarget::{ShelfAdmin, apply_shelf_admin, plan_shelf_admin, shelf_admin_lines};

use super::super::WRITTEN_NOTICE;

pub fn request(gui: &Rc<Gui>, edit: ShelfEdit) {
    leave_request(gui, Leave::ShelfAdmin(edit));
}

const fn wording(edit: &ShelfEdit) -> (&'static str, &'static str) {
    match edit {
        ShelfEdit::Create(_) => ("確定新增書櫃？", "新增"),
        ShelfEdit::Rename { .. } => ("確定改書櫃名稱？", "改名"),
        ShelfEdit::Delete(_) => ("確定刪除書櫃？", "刪除"),
    }
}

/// 命令列的縮排在對話框裡拿掉
fn trimmed(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().map(|line| line.trim().to_owned()).collect()
}

/// 草稿已存或放棄之後：算計畫、確認
pub fn confirm(gui: &Gui, edit: &ShelfEdit) {
    let Some((database, library)) = gui.require_library() else { return };
    let volume = gui.state.borrow().volume.clone();
    match plan_shelf_admin(&volume, &library, edit) {
        Err(problem) => gui.show_error(problem.message()),
        Ok(admin) => {
            let (title, button) = wording(&admin.plan.edit);
            let destructive = matches!(admin.plan.edit, ShelfEdit::Delete(_));
            let lines = trimmed(shelf_admin_lines(&admin, false));
            gui.confirm(title, lines, button, destructive, Pending::ShelfAdmin { database, admin: Box::new(admin) });
        }
    }
}

/// 畫面上用到舊名稱的地方跟著改名，刪除時拿掉：表格書櫃欄勾選的書櫃、匯入頁還沒匯入的書。
/// 刪除後書櫃欄一個值都沒勾的話拿掉篩選（不然清單變空）
fn follow(state: &mut State, edit: &ShelfEdit) {
    let Some(old) = edit.old_name() else { return };
    let new = match edit {
        ShelfEdit::Rename { to, .. } => Some(to.as_str()),
        ShelfEdit::Create(_) | ShelfEdit::Delete(_) => None,
    };
    if let Some(ColumnFilter::Choices(checked)) = state.table.filters.get_mut(&TableColumn::Shelves)
        && checked.remove(old)
    {
        checked.extend(new.map(str::to_owned));
        if checked.is_empty() {
            state.table.filters.remove(&TableColumn::Shelves);
        }
    }
    state.import_draft.retarget_shelf(old, new);
}

pub fn apply(gui: &Gui, database: &Path, admin: &ShelfAdmin) {
    match apply_shelf_admin(database, admin) {
        Err(problem) => gui.show_error(problem.message()),
        Ok((backup, note)) => {
            follow(&mut gui.state.borrow_mut(), &admin.plan.edit);
            gui.reload();
            let mut lines = trimmed(shelf_admin_lines(admin, true));
            lines.extend([String::new(), backup_notice(&backup), WRITTEN_NOTICE.to_owned()]);
            lines.extend(note);
            gui.show(DialogKind::Info, "書櫃已更新", lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn rename_follows_the_shelf_filter_and_delete_drops_it() {
        let mut state = State::new(PathBuf::new());
        let checked = |names: &[&str]| ColumnFilter::Choices(names.iter().map(|name| (*name).to_owned()).collect());
        state.table.filters.insert(TableColumn::Shelves, checked(&["小說", ""]));
        follow(&mut state, &ShelfEdit::Rename { from: "小說".to_owned(), to: "長篇".to_owned() });
        assert_eq!(state.table.filters.get(&TableColumn::Shelves), Some(&checked(&["長篇", ""])));
        follow(&mut state, &ShelfEdit::Delete("長篇".to_owned()));
        assert_eq!(state.table.filters.get(&TableColumn::Shelves), Some(&checked(&[""])), "還有勾「（空）」");
        state.table.filters.insert(TableColumn::Shelves, checked(&["舊櫃"]));
        follow(&mut state, &ShelfEdit::Delete("舊櫃".to_owned()));
        assert!(!state.table.filters.contains_key(&TableColumn::Shelves), "一個都沒勾時拿掉篩選");
    }
}
