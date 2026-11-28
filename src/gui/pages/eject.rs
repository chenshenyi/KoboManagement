//! 側欄的「退出」：在背景跑跟 `kobo eject` 相同的 `device::eject::eject`。
//! 有未儲存的修改時先走離開提示（`Leave::Eject`）；背景工作（匯入轉檔、清除）進行中按鈕停用，這裡再擋一次；
//! 有上次寫入中斷的暫存檔時多一道確認。成功後介面切到未連線，側欄顯示「已退出，可以拔掉 USB」。

use std::rc::Rc;

use super::library::prune_hidden_selection;
use crate::device::eject::{EJECTED_NOTICE, eject, interrupted_leftovers, interrupted_lines};
use crate::gui::shell::{Gui, Pending};
use crate::gui::sidebar::Draft;
use crate::gui::sidebar::meta::Metadata;

const BUSY_TEXT: &str = "正在退出 Kobo…";
const FAILED_TITLE: &str = "無法退出 Kobo";

/// 按下「退出」（離開提示之後）：背景工作進行中拒絕；有中斷的暫存檔先確認
pub fn start(gui: &Rc<Gui>) {
    let state = gui.state.borrow();
    if let Some(busy) = state.busy.clone() {
        drop(state);
        return gui.show_error(&format!("{FAILED_TITLE}\n{busy}完成後再退出。"));
    }
    let leftovers = interrupted_leftovers(&state.volume);
    let warning = (!leftovers.is_empty()).then(|| interrupted_lines(&state.volume, &leftovers));
    drop(state);
    match warning {
        Some(lines) => gui.confirm("要照樣退出 Kobo 嗎？", lines, "照樣退出", true, Pending::Eject),
        None => run(gui),
    }
}

/// 在背景退出；成功時切到未連線狀態，失敗時顯示 diskutil 的原因
pub fn run(gui: &Rc<Gui>) {
    let volume = gui.state.borrow().volume.clone();
    gui.spawn(
        BUSY_TEXT,
        move || eject(&volume),
        |gui, result| match result {
            Ok(_) => disconnect(gui),
            Err(problem) => gui.show_error(&format!("{FAILED_TITLE}\n{}", problem.message())),
        },
    );
}

fn disconnect(gui: &Gui) {
    {
        let mut state = gui.state.borrow_mut();
        state.library = None;
        state.metadata = Metadata::default();
        state.survey = None;
        EJECTED_NOTICE.clone_into(&mut state.status);
        state.blocked = false;
        state.draft = Draft::default();
    }
    prune_hidden_selection(gui);
    gui.refresh();
}
