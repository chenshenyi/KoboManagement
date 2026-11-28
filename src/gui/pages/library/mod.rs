//! 書庫頁：左邊書單的篩選與選取、右邊側欄的編輯（書籍資料、已讀／未讀、書櫃、多本的批次編輯）。
//! 側欄的改動先留在草稿，按「儲存」預覽後一次寫入（一個交易、一份備份）；離開前的提示在 `leave`。

pub mod leave;
pub mod shelf_admin;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rfd::FileDialog;

use crate::device::database::backup_notice;
use crate::device::library::Library;
use crate::device::notes::export::{ExportFormat, save_export};
use crate::edits::changes::{Changes, apply_changes, change_lines};
use crate::edits::metadata::record::BookRecord;
use crate::edits::metadata::{Field, MetaPlan, ReadAction};
use crate::edits::shelving::ShelfAction;
use crate::gui::nav::NavPage;
use crate::gui::rows::changes::metadata_preview;
use crate::gui::rows::export::{EXPORT_FILE, library_csv};
use crate::gui::rows::library::{ShelfView, prune_selection, selected_ids, single_hidden, visible_rows};
use crate::gui::settings::Section;
use crate::gui::shell::{Gui, Pending, State};
use crate::gui::sidebar::meta::{BATCH_FIELDS, BatchMode, original_text, read_action_effective, records, shared_value};
use crate::gui::sidebar::shelves::ShelfOperation;
use crate::gui::sidebar::{Draft, SidebarMode, SidebarTab, Target};
use crate::gui::table::arrange::arrange;
use crate::gui::table::columns::ColumnLayout;
use crate::gui::table::filters::Filters;
use crate::gui::table::table_books;
use crate::gui::ui::DialogKind;

use super::WRITTEN_NOTICE;

/// 書庫頁在導覽列的位置（`AppState.page`）
pub const LIBRARY_PAGE: i32 = NavPage::Library.index();

/// 只選一本而它被篩掉時，側欄與儲存的說明
const LOCKED_NOTICE: &str = "看不見的書不能在這裡修改。清除篩選、讓它回到清單後再編輯。";

const EXPORT_TITLE: &str = "匯出書庫";
const NOTHING_TO_EXPORT: &str = "目前清單上沒有書可以匯出；換個篩選或關鍵字試試。";

/// 移出後會被「整理」頁的依資料夾歸櫃加回去的提醒
const RESHELVE_WARNING: &str = "這些書放在同名的書櫃資料夾裡，之後在「整理」頁依資料夾歸櫃時會再加回去：";

/// 書單上會有的書，依表格順序：已選／未選、搜尋，再經表格的欄位篩選與排序（換篩選或顯示的欄位前先用這個算會不會讓書消失；
/// 隱藏的欄的篩選字保留但不生效，欄位重新顯示時又會生效）
pub fn shown_ids(
    state: &State,
    view: ShelfView,
    search: &str,
    layout: &ColumnLayout,
    filters: &Filters,
) -> Vec<String> {
    let Some((_, library)) = &state.library else { return Vec::new() };
    let rows = visible_rows(library, view, search, &state.selected);
    let candidates: HashSet<&str> = rows.iter().map(|row| row.content_id.as_str()).collect();
    arrange(table_books(library, &state.metadata), &candidates, layout, filters)
        .into_iter()
        .map(|book| book.content_id)
        .collect()
}

/// 表格上方的「匯出…」：目前顯示的欄位、排序與篩選（同 `shown_ids`）寫成 CSV，存檔規則同筆記匯出
/// （不能存到 Kobo、加 BOM；存檔視窗選了取代就是明確要覆寫）
pub fn export_csv(gui: &Gui) {
    let (volume, count, text) = {
        let state = gui.state.borrow();
        let Some((_, library)) = &state.library else { return };
        let rows = visible_rows(library, state.view, &state.search, &state.selected);
        let candidates: HashSet<&str> = rows.iter().map(|row| row.content_id.as_str()).collect();
        let books = table_books(library, &state.metadata);
        let (count, text) = library_csv(books, &candidates, &state.table.layout, &state.table.filters);
        (state.volume.clone(), count, text)
    };
    if count == 0 {
        return gui.show_error(NOTHING_TO_EXPORT);
    }
    let format = ExportFormat::Csv;
    let Some(output) = FileDialog::new()
        .set_title(EXPORT_TITLE)
        .set_file_name(EXPORT_FILE)
        .add_filter(format.filter_name(), &[format.extension()])
        .save_file()
    else {
        return;
    };
    match save_export(&volume, &output, format, &text, true) {
        Ok(()) => gui.show(
            DialogKind::Info,
            "已匯出",
            vec![format!("{count} 本書（目前顯示的欄位與順序），存在："), output.display().to_string()],
        ),
        Err(problem) => gui.show_error(problem.message()),
    }
}

/// 目前書單上的書
pub fn visible_ids(state: &State) -> Vec<String> {
    shown_ids(state, state.view, &state.search, &state.table.layout, &state.table.filters)
}

/// 側欄編輯的書：已選且還在書庫裡的，依書單（全部）的順序
pub fn target_ids(state: &State) -> Vec<String> {
    state.library.as_ref().map_or_default(|(_, library)| selected_ids(library, &state.selected))
}

/// 只選一本而它被篩掉：側欄不能編輯（見 [`single_hidden`]）
pub fn editing_locked(state: &State) -> bool {
    let visible = visible_ids(state);
    single_hidden(&target_ids(state), &visible.iter().map(String::as_str).collect::<Vec<_>>())
}

/// 選取跟著書庫整理（見 [`prune_selection`]）；選取變了草稿就作廢
pub fn prune_hidden_selection(gui: &Gui) {
    let mut state = gui.state.borrow_mut();
    let pruned = state.library.as_ref().map_or_default(|(_, library)| prune_selection(library, &state.selected));
    if pruned != state.selected {
        state.selected = pruned;
        state.draft = Draft::default();
    }
}

/// 點分頁：單本、多本各記一個（存到 ui.json），之後選回同樣的呈現時回到這裡
pub fn select_tab(gui: &Gui, key: &str) {
    let Some(tab) = SidebarTab::from_key(key) else { return };
    let mode = SidebarMode::of(target_ids(&gui.state.borrow()).len());
    if mode.tabs().contains(&tab) {
        gui.state.borrow_mut().sidebar_settings.set_tab(mode, tab);
        gui.save_settings(Section::Sidebar);
    }
    gui.refresh();
}

/// 只選一本時的書籍資料
fn single_record<'a>(state: &'a State, targets: &[String]) -> Option<&'a BookRecord> {
    match targets {
        [content_id] => state.metadata.records.get(content_id),
        _ => None,
    }
}

/// 改草稿；看不見的書不能改（見 [`editing_locked`]）
fn edit_draft(gui: &Gui, edit: impl FnOnce(&mut State, &[String])) {
    if !editing_locked(&gui.state.borrow()) {
        let mut state = gui.state.borrow_mut();
        let targets = target_ids(&state);
        edit(&mut state, &targets);
    }
    gui.refresh();
}

/// 單本「資訊」分頁的輸入框變了（`key` 是 [`Field::key`]）
pub fn edit_field(gui: &Gui, key: &str, text: &str) {
    let Ok(field) = Field::from_key(key) else { return };
    edit_draft(gui, |state, targets| {
        if let Some(original) = single_record(state, targets).map(|record| original_text(record, field)) {
            state.draft.meta.edit_field(field, &original, text);
        }
    });
}

/// 多本「批次編輯」分頁某一欄的不改／設定／清空（`mode` 見 [`BatchMode::from_index`]），或「設定」的字變了
pub fn edit_batch(gui: &Gui, key: &str, mode: BatchMode, text: Option<&str>) {
    let Ok(field) = Field::from_key(key) else { return };
    if !BATCH_FIELDS.contains(&field) {
        return;
    }
    edit_draft(gui, |state, targets| {
        let State { metadata, library: Some((_, library)), draft, .. } = state else { return };
        let target = Target { library, metadata, selected: targets };
        let Ok(records) = records(&target) else { return };
        let current = shared_value(&records, field);
        match text {
            Some(text) => draft.meta.edit_batch_text(field, text, current),
            None => draft.meta.set_batch_mode(field, mode, current),
        }
    });
}

/// 單本「閱讀」分頁的「標為已讀」（0）、「標為未讀」（1）：放進草稿，再按一次取消
pub fn read_action(gui: &Gui, index: i32) {
    let action = if index == 0 { ReadAction::MarkRead } else { ReadAction::MarkUnread };
    edit_draft(gui, |state, targets| {
        if let Some(effective) = single_record(state, targets).map(|record| read_action_effective(record, action)) {
            state.draft.meta.toggle_read_action(action, effective);
        }
    });
}

/// 書櫃分頁的 tag：全部加入、全部移出、清空（`ShelfOperation::from_index`），只改草稿
pub fn shelf_operation(gui: &Gui, index: i32, shelf: &str) {
    edit_draft(gui, |state, targets| {
        let State { library: Some((_, library)), metadata, draft, .. } = state else { return };
        draft.shelves.apply(&Target { library, metadata, selected: targets }, ShelfOperation::from_index(index), shelf);
    });
}

/// 新增書櫃輸入框按 Enter：名稱可以用就加入草稿並回傳 true（畫面清掉輸入框）；
/// 不能用或跟既有書櫃只差大小寫、空白時，原因留在草稿裡顯示在輸入框底下，回傳 false
pub fn new_shelf(gui: &Gui, typed: &str) -> bool {
    let mut added = false;
    edit_draft(gui, |state, targets| {
        let State { library: Some((_, library)), metadata, draft, .. } = state else { return };
        added = draft.shelves.enter_new(&Target { library, metadata, selected: targets }, typed);
    });
    added
}

/// 新增書櫃輸入框的字改了：清掉上次按 Enter 的提示
pub fn new_shelf_edited(gui: &Gui) {
    edit_draft(gui, |state, _| state.draft.shelves.clear_notice());
}

/// 草稿要寫入的改動；沒有 Kobo 時跳出提示並回傳 None
fn planned(gui: &Gui) -> Option<(PathBuf, Library, Result<Changes, String>)> {
    let (database, library) = gui.require_library()?;
    let state = gui.state.borrow();
    let targets = selected_ids(&library, &state.selected);
    let changes = Target { library: &library, metadata: &state.metadata, selected: &targets }.changes(&state.draft);
    drop(state);
    Some((database, library, changes))
}

/// 草稿的預覽：要寫入的動作，或為什麼不能寫
pub fn preview_lines(gui: &Gui) -> Vec<String> {
    let state = gui.state.borrow();
    let Some((_, library)) = &state.library else { return Vec::new() };
    let targets = selected_ids(library, &state.selected);
    let target = Target { library, metadata: &state.metadata, selected: &targets };
    match target.changes(&state.draft) {
        Ok(changes) => change_lines(library, &changes, false, RESHELVE_WARNING),
        Err(message) => vec![message],
    }
}

/// 「儲存」：書籍資料的「舊值 → 新值」與書櫃動作，確認後寫入
pub fn save(gui: &Gui) {
    if editing_locked(&gui.state.borrow()) {
        return gui.show(DialogKind::Info, "這本不在目前的清單裡", vec![LOCKED_NOTICE.to_owned()]);
    }
    let Some((database, library, changes)) = planned(gui) else { return };
    let changes = match changes {
        Ok(changes) => changes,
        Err(message) => return gui.show_error(&message),
    };
    if changes.is_empty() {
        return gui.show(DialogKind::Info, "不需要變更", vec!["沒有要儲存的修改。".to_owned()]);
    }
    let preview = metadata_preview(&changes.metadata);
    let lines =
        change_lines(&library, &Changes { metadata: MetaPlan::default(), ..changes.clone() }, false, RESHELVE_WARNING);
    let removes = changes.shelf_actions.iter().any(|action| matches!(action, ShelfAction::Remove { .. }));
    gui.confirm_with_preview("確定儲存修改？", preview, lines, removes, Pending::Save { database, library, changes });
}

/// 「放棄」：丟掉草稿
pub fn discard(gui: &Gui) {
    gui.state.borrow_mut().draft = Draft::default();
    gui.refresh();
}

/// 寫入；成功時重新讀取（草稿清掉）並回傳 true，失敗時草稿留著可以再試
pub fn apply(gui: &Gui, database: &Path, library: &Library, changes: &Changes) -> bool {
    match apply_changes(database, changes) {
        Err(problem) => {
            gui.show_error(problem.message());
            false
        }
        Ok(backup) => {
            gui.reload();
            let mut lines = change_lines(library, changes, true, RESHELVE_WARNING);
            lines.extend([String::new(), backup_notice(&backup), WRITTEN_NOTICE.to_owned()]);
            gui.show(DialogKind::Info, "已儲存", lines);
            true
        }
    }
}
