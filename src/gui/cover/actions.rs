//! 書封區塊的事件：選圖片（背景解碼、縮成預覽）、套用（背景產生三種尺寸 → 確認 → 寫入）、還原原封面。
//! 都是 CLI `cover set`／`cover restore`（勾選改寫書檔時是 `--book-file`）的同一組函式。寫入在背景執行，完成後清掉畫面上快取的封面狀態，重讀一次。
//! 只選一本而它被篩掉、或 Kobo 在讀取後重新連線過時，先擋下（[`write_blocked`]）。

use std::path::PathBuf;
use std::rc::Rc;

use rfd::FileDialog;

use super::view::{selected_status, to_slint};
use super::{Chosen, write_blocked};
use crate::covers::CacheKind;
use crate::covers::book::{BookRestorePlan, apply_book_restore, book_restore_lines, plan_book_restore};
use crate::covers::rendering::{ACCEPTED_LABEL, load_source, resized};
use crate::covers::writing::{
    CoverPlan, RestorePlan, apply_cover, apply_restore, books_backup_base, cover_plan_lines, covers_backup_root,
    covers_backup_root_for_writing, plan_cover, plan_restore, restore_lines,
};
use crate::device::database::EJECT_NOTICE;
use crate::gui::pages::library::editing_locked;
use crate::gui::shell::{Gui, Pending};
use crate::gui::ui::DialogKind;

const IMAGE_EXTENSIONS: [&str; 3] = ["jpg", "jpeg", "png"];
const WRITTEN_NOTICE: &str = "退出 USB 後在 Kobo 的書庫查看。";

fn written_lines(mut lines: Vec<String>) -> Vec<String> {
    lines.extend([String::new(), format!("{WRITTEN_NOTICE}{EJECT_NOTICE}")]);
    lines
}

/// 擋下時跳出說明並回傳 true
fn blocked(gui: &Gui) -> bool {
    let reason = {
        let state = gui.state.borrow();
        let remounted = state.survey.as_ref().is_some_and(|survey| survey.clean.volume_changed(&state.volume));
        write_blocked(editing_locked(&state), remounted)
    };
    reason.is_some_and(|(title, notice)| {
        gui.show(DialogKind::Info, title, vec![notice.to_owned()]);
        true
    })
}

/// 寫入結束（成功或失敗）：Kobo 上的快取可能變了，畫面上的狀態重讀
fn forget_shown(gui: &Gui) {
    gui.state.borrow().cover.shown.forget();
}

/// 「選圖片…」：選好後在背景解碼、縮成書庫清單的尺寸當預覽
pub fn choose(gui: &Rc<Gui>) {
    if blocked(gui) {
        return;
    }
    let Some(status) = selected_status(&gui.state.borrow()) else { return };
    if status.refusal.is_some() {
        return;
    }
    let Some(path) =
        FileDialog::new().set_title("選新的封面圖片").add_filter(ACCEPTED_LABEL, &IMAGE_EXTENSIONS).pick_file()
    else {
        return;
    };
    let content_id = status.book.content_id;
    gui.spawn(
        "讀取圖片…",
        move || load_source(&path).map(|source| (path, source.size, resized(&source, CacheKind::LibraryFull))),
        move |gui, loaded| match loaded {
            Err(reason) => gui.show_error(&reason),
            Ok((picked, size, pixels)) => {
                let preview = to_slint(&pixels);
                gui.state.borrow_mut().cover.chosen = Some(Chosen { content_id, path: picked, size, preview });
            }
        },
    );
}

/// 「同時改寫書檔裡的封面」：只記住勾選時選的那本
pub fn set_rewrite_book(gui: &Gui, checked: bool) {
    let content_id = selected_status(&gui.state.borrow()).map(|status| status.book.content_id);
    gui.state.borrow_mut().cover.rewrite_book = content_id.filter(|_| checked);
    gui.refresh();
}

fn rewrite_requested(gui: &Gui, content_id: &str) -> bool {
    gui.state.borrow().cover.rewrite_book.as_deref() == Some(content_id)
}

/// 「取消」：不換了
pub fn clear(gui: &Gui) {
    gui.state.borrow_mut().cover.chosen = None;
    gui.refresh();
}

fn chosen_path(gui: &Gui, content_id: &str) -> Option<PathBuf> {
    let state = gui.state.borrow();
    state.cover.chosen.as_ref().filter(|chosen| chosen.content_id == content_id).map(|chosen| chosen.path.clone())
}

/// 「套用」：在背景產生三種尺寸（跟 `cover set` 的預覽相同），再跳確認
pub fn apply(gui: &Rc<Gui>) {
    if blocked(gui) {
        return;
    }
    let Some(status) = selected_status(&gui.state.borrow()) else { return };
    let Some(path) = chosen_path(gui, &status.book.content_id) else { return };
    let volume = gui.state.borrow().volume.clone();
    let rewrite_book = rewrite_requested(gui, &status.book.content_id);
    gui.spawn(
        if rewrite_book { "產生封面與新書檔…" } else { "產生封面…" },
        move || plan_cover(&volume, status, &path, rewrite_book),
        |gui, planned| match planned {
            Err(problem) => gui.show_error(problem.message()),
            Ok(plan) => {
                let lines = cover_plan_lines(&plan, false);
                let (title, confirm) = if plan.book.is_some() {
                    ("確定換封面並改寫書檔？", "改寫書檔")
                } else {
                    ("確定換封面？", "套用")
                };
                gui.confirm(title, lines, confirm, plan.book.is_some(), Pending::CoverSet { plan: Box::new(plan) });
            }
        },
    );
}

/// 確認後寫入（背景執行）；成功後清掉選好的圖片
pub fn execute(gui: &Rc<Gui>, plan: CoverPlan) {
    let volume = gui.state.borrow().volume.clone();
    gui.spawn(
        "寫入封面…",
        move || {
            let written = covers_backup_root_for_writing().and_then(|root| apply_cover(&volume, &root, &plan));
            (plan, written)
        },
        |gui, (plan, written)| {
            forget_shown(gui);
            if let Err(problem) = written {
                return gui.show_error(problem.message());
            }
            let mut state = gui.state.borrow_mut();
            state.cover.chosen = None;
            state.cover.rewrite_book = None;
            drop(state);
            gui.show(DialogKind::Info, "已換封面", written_lines(cover_plan_lines(&plan, true)));
        },
    );
}

/// 「還原原封面」：列出會換回哪些檔案，確認後執行
pub fn restore(gui: &Gui) {
    if blocked(gui) {
        return;
    }
    let Some(status) = selected_status(&gui.state.borrow()) else { return };
    match plan_restore(status) {
        Err(problem) => gui.show_error(problem.message()),
        Ok(plan) => {
            let lines = restore_lines(&plan, false);
            gui.confirm("換回原封面？", lines, "還原", false, Pending::CoverRestore { plan });
        }
    }
}

/// 確認後換回備份（背景執行，同套用）
pub fn execute_restore(gui: &Rc<Gui>, plan: RestorePlan) {
    let volume = gui.state.borrow().volume.clone();
    gui.spawn(
        "還原封面…",
        move || {
            let restored = covers_backup_root_for_writing().and_then(|root| apply_restore(&volume, &root, &plan));
            (plan, restored)
        },
        |gui, (plan, restored)| {
            forget_shown(gui);
            if let Err(problem) = restored {
                return gui.show_error(problem.message());
            }
            gui.show(DialogKind::Info, "已換回原封面", written_lines(restore_lines(&plan, true)));
        },
    );
}

/// 「還原成最初的書檔」：在背景確認 Kobo 上的書仍是這個工具最近一次改寫的那份（要算整本書的雜湊），再跳確認
pub fn restore_book(gui: &Rc<Gui>) {
    if blocked(gui) {
        return;
    }
    let Some(status) = selected_status(&gui.state.borrow()) else { return };
    let volume = gui.state.borrow().volume.clone();
    gui.spawn(
        "確認書檔…",
        move || {
            covers_backup_root().and_then(|root| plan_book_restore(&volume, &books_backup_base(&root), &status.book))
        },
        |gui, planned| match planned {
            Err(problem) => gui.show_error(problem.message()),
            Ok(plan) => {
                let lines = book_restore_lines(&plan, false);
                gui.confirm("換回最初的書檔？", lines, "還原成最初的書檔", true, Pending::BookRestore { plan });
            }
        },
    );
}

/// 確認後換回原書檔（背景執行）
pub fn execute_book_restore(gui: &Rc<Gui>, plan: BookRestorePlan) {
    gui.spawn(
        "還原書檔…",
        move || {
            let restored = apply_book_restore(&plan);
            (plan, restored)
        },
        |gui, (plan, restored)| {
            forget_shown(gui);
            if let Err(problem) = restored {
                return gui.show_error(problem.message());
            }
            gui.show(DialogKind::Info, "已換回最初的書檔", written_lines(book_restore_lines(&plan, true)));
        },
    );
}
