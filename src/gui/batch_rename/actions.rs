//! 批次改標題的事件：輸入變了、上下微調、套用（確認後經 `apply_batch` 寫入）、存對照表。

use std::path::Path;
use std::rc::Rc;

use rfd::FileDialog;
use slint::ComponentHandle;

use super::state::{apply_state, move_item, move_item_to, preview_is_stale};
use super::view::{applied_text, current_order, current_plan};
use crate::device::database::backup_notice;
use crate::edits::batch::saving::save_table as save_table_file;
use crate::edits::batch::{BatchPlan, apply_batch, batch_lines};
use crate::gui::pages::library::leave::{Leave, request};
use crate::gui::shell::{Gui, Pending};
use crate::gui::ui::{BatchRename, DialogKind};

const WRITTEN_NOTICE: &str = "退出 USB 後即可在 Kobo 上看到。";
const RESTORE_NOTICE: &str = "要復原：先存對照表，再用命令列 rename-batch --from-csv 對照表 --reverse；完整復原（含所有欄位）是用上面的備份蓋回。";
const DUPLICATES_NOTICE: &str = "已勾選「允許同名」：改完會有同名的書（Kobo 允許，但書庫裡不好分辨）。";
const SAVE_REMINDER: &str =
    "要留對照表（之後用命令列復原）請現在存；關閉後也可以在側欄按「存對照表…」，改了輸入就不能再存這次的。";
const DRAFT_PENDING_MESSAGE: &str = "側欄還有沒儲存的修改，沒有寫入\n請先在「書櫃」分頁儲存或放棄，再重新套用。";
const STALE_MESSAGE: &str = "預覽之後書庫或設定變了，沒有寫入\n請再看一次預覽後重新套用。";
const SAVE_TITLE: &str = "存對照表";
const DEFAULT_FILE_NAME: &str = "批次改標題對照表.csv";
const CSV_FILTER: &str = "CSV";
const CSV_EXTENSIONS: [&str; 1] = ["csv"];

fn globals(gui: &Gui) -> BatchRename<'_> {
    gui.window().global::<BatchRename<'_>>()
}

/// 任何輸入變了（樣板、改法…）：剛套用完的結果已經不是畫面上這份預覽，清掉綠色的完成橫幅
pub fn changed(gui: &Gui) {
    gui.state.borrow_mut().batch.applied = None;
    gui.refresh();
}

/// 上下微調：從目前的順序（沒調過是表格的排序）移動，之後就用微調後的順序
pub fn move_book(gui: &Gui, index: i32, offset: i32) {
    let (Ok(index), Ok(offset)) = (usize::try_from(index), isize::try_from(offset)) else { return };
    let mut order = current_order(&gui.state.borrow());
    if move_item(&mut order, index, offset) {
        gui.state.borrow_mut().batch.adjusted = Some(order);
        gui.refresh();
    }
}

/// 拖曳排序：第 `from` 本放到插入點 `slot`（同上下微調，存成微調過的順序）
pub fn move_book_to(gui: &Gui, from: i32, slot: i32) {
    let (Ok(from), Ok(slot)) = (usize::try_from(from), usize::try_from(slot)) else { return };
    let mut order = current_order(&gui.state.borrow());
    if move_item_to(&mut order, from, slot) {
        gui.state.borrow_mut().batch.adjusted = Some(order);
        gui.refresh();
    }
}

/// 「依表格順序」：不再用微調過的順序，跟著表格目前的排序
pub fn reset_order(gui: &Gui) {
    gui.state.borrow_mut().batch.adjusted = None;
    gui.refresh();
}

/// 按下「套用」：寫入後會重新讀取書庫，側欄書櫃分頁還沒存的修改會作廢，所以先經離開提示（儲存／放棄修改／取消）
pub fn apply(gui: &Rc<Gui>) {
    request(gui, Leave::BatchApply);
}

/// 草稿已經處理過（沒有修改、存了或放棄了）：重算一次（跟畫面上的預覽相同），能套用時跳確認
pub fn confirm_apply(gui: &Gui) {
    let Some((database, _)) = gui.require_library() else { return };
    let globals = globals(gui);
    let allow_duplicates = globals.get_allow_duplicates();
    let plan = current_plan(&gui.state.borrow(), &globals);
    let ready = apply_state(&plan, allow_duplicates);
    if !ready.enabled {
        return gui.show(DialogKind::Info, "還不能套用", vec![ready.reason]);
    }
    let mut lines = batch_lines(&plan, false);
    if !plan.duplicates.is_empty() {
        lines.extend([String::new(), DUPLICATES_NOTICE.to_owned()]);
    }
    let pending = Pending::BatchRename { database, plan, allow_duplicates };
    gui.confirm("確定批次改標題？", lines, &ready.label, false, pending);
}

/// 確認後寫入：確認的計畫跟現在重算的不同就不寫；寫入時交易內再比一次每本的舊標題（同 CLI）
pub fn execute(gui: &Gui, database: &Path, plan: BatchPlan, allow_duplicates: bool) {
    let current = current_plan(&gui.state.borrow(), &globals(gui));
    if preview_is_stale(&plan, &current) {
        return gui.show_error(STALE_MESSAGE);
    }
    // 寫入後會重新讀取、草稿作廢；「套用」已先經離開提示，這裡再擋一次，絕不無聲丟掉修改
    if gui.state.borrow().draft.is_dirty() {
        return gui.show_error(DRAFT_PENDING_MESSAGE);
    }
    match apply_batch(database, &plan, allow_duplicates) {
        Err(problem) => gui.show_error(problem.message()),
        Ok(backup) => {
            let mut lines = batch_lines(&plan, true);
            lines.extend([String::new(), backup_notice(&backup), RESTORE_NOTICE.to_owned(), WRITTEN_NOTICE.to_owned()]);
            gui.state.borrow_mut().batch.applied = Some(plan);
            gui.reload();
            // 對照表是用命令列復原的依據：完成時直接提供，不用另外找按鈕
            lines.extend([String::new(), SAVE_REMINDER.to_owned()]);
            gui.confirm_or_close("標題已更新", lines, "存對照表…", "關閉", Pending::SaveBatchTable);
        }
    }
}

/// 把剛套用的計畫存成對照表（跟 CLI 的 --save-csv 同一個函式與格式，不能存到 Kobo）
pub fn save_table(gui: &Gui) {
    let state = gui.state.borrow();
    let (Some(plan), volume) = (state.batch.applied.clone(), state.volume.clone()) else { return };
    drop(state);
    let Some(path) = FileDialog::new()
        .set_title(SAVE_TITLE)
        .set_file_name(DEFAULT_FILE_NAME)
        .add_filter(CSV_FILTER, &CSV_EXTENSIONS)
        .save_file()
    else {
        return;
    };
    // macOS 的存檔視窗選到既有的檔案時會先問要不要取代；使用者選了取代就是明確要覆寫
    match save_table_file(&volume, &path, &plan.table_entries(), true) {
        Ok(()) => gui.show(
            DialogKind::Info,
            "已存對照表",
            vec![applied_text(&plan), String::new(), path.display().to_string()],
        ),
        Err(problem) => gui.show_error(problem.message()),
    }
}
