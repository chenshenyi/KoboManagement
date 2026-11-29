//! 把批次改標題的狀態寫到畫面（`BatchRename` global）；沒開啟時不計算。

use slint::SharedString;

use super::state::{BatchInputs, BatchMode, apply_state, batch_order, plan_preview, table_order};
use crate::device::layout::relative_path;
use crate::edits::batch::BatchPlan;
use crate::gui::pages::library::target_ids;
use crate::gui::rows::changes::batch_preview;
use crate::gui::shell::State;
use crate::gui::sidebar::{SidebarMode, SidebarTab};
use crate::gui::ui::{BatchRename, OrderRow};
use crate::gui::view::{change_rows, model, shared, string_model};

const STORE_DETAIL: &str = "Kobo 書城";
const MISSING_TITLE: &str = "（書庫裡已經沒有這本）";
const NOT_CONNECTED: &str = "Kobo 沒有連線，接上後按「重新讀取」";

/// 畫面上的輸入
pub fn inputs(globals: &BatchRename<'_>) -> BatchInputs {
    BatchInputs {
        mode: BatchMode::from_index(globals.get_mode()),
        template: globals.get_template().to_string(),
        start: globals.get_start().to_string(),
        find: globals.get_find().to_string(),
        replacement: globals.get_replacement().to_string(),
        leading_only: globals.get_leading_only(),
        prefix: globals.get_prefix().to_string(),
    }
}

/// 書的順序：側欄的選取依表格目前的排序，手動微調過就用微調後的（見 [`batch_order`]）
pub fn current_order(state: &State) -> Vec<String> {
    let Some((_, library)) = &state.library else { return Vec::new() };
    let table = table_order(library, &state.metadata, &state.selected, state.table.layout.sort);
    batch_order(state.batch.adjusted.as_deref(), &table)
}

/// 書庫頁多選側欄停在「批次改標題」分頁
pub fn is_open(state: &State) -> bool {
    let mode = SidebarMode::of(target_ids(state).len());
    mode == SidebarMode::Multiple && mode.current_tab(state.sidebar_settings.tab(mode)) == Some(SidebarTab::BatchRename)
}

/// 目前的書庫、順序與輸入算出的計畫；Kobo 沒接上時只有一個問題
pub fn current_plan(state: &State, globals: &BatchRename<'_>) -> BatchPlan {
    match &state.library {
        Some((_, library)) => plan_preview(library, &current_order(state), &inputs(globals)),
        None => BatchPlan { problems: vec![NOT_CONNECTED.to_owned()], ..BatchPlan::default() },
    }
}

/// 套用完成的說明
pub fn applied_text(plan: &BatchPlan) -> String {
    format!(
        "已改 {} 本的標題。可以存對照表（CSV），之後用命令列 rename-batch --from-csv 對照表 --reverse 復原。",
        plan.changes().count()
    )
}

pub fn refresh(state: &State, globals: &BatchRename<'_>) {
    let session = &state.batch;
    let open = is_open(state);
    globals.set_open(open);
    globals.set_adjusted(session.adjusted.is_some());
    if !open {
        return;
    }
    let library = state.library.as_ref().map(|(_, library)| library);
    let order: Vec<OrderRow> = current_order(state)
        .iter()
        .map(|id| {
            let book = library.and_then(|library| library.books.iter().find(|book| book.content_id == *id));
            OrderRow {
                id: shared(id),
                title: shared(book.map_or(MISSING_TITLE, |book| book.title.as_str())),
                detail: shared(relative_path(id).unwrap_or(STORE_DETAIL)),
            }
        })
        .collect();
    globals.set_order(model(order));
    let plan = current_plan(state, globals);
    let preview = batch_preview(&plan);
    globals.set_preview_rows(change_rows(&preview.items));
    globals.set_problems(string_model(&preview.problems));
    globals.set_warnings(string_model(&preview.warnings));
    globals.set_summary(shared(&preview.summary));
    let apply = apply_state(&plan, globals.get_allow_duplicates());
    globals.set_apply_label(shared(&apply.label));
    globals.set_apply_enabled(apply.enabled);
    globals.set_apply_reason(shared(&apply.reason));
    globals.set_applied_text(
        session.applied.as_ref().map_or_else(SharedString::new, |applied| shared(&applied_text(applied))),
    );
}

/// 拖曳排序：用測試後端的 `mock_drag` 拖一列（按住、拖過門檻、放開），確認放下時交給 Rust 的是（從第幾本, 插入點）
#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use i_slint_backend_testing::ElementHandle;
    use slint::platform::PointerEventButton;
    use slint::{ComponentHandle, DataTransfer, LogicalPosition, LogicalSize, SharedString};

    use crate::gui::nav::NavPage;

    use crate::gui::ui::{AppState, AppWindow, BatchRename, OrderRow, SidebarTabItem};
    use crate::gui::view::model;

    fn row(title: &str) -> OrderRow {
        OrderRow {
            id: SharedString::from(title),
            title: SharedString::from(title),
            detail: SharedString::from("Books"),
        }
    }

    #[test]
    fn dragging_a_row_reports_source_and_insertion_point() {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().unwrap();
        window.window().set_size(LogicalSize::new(1080.0, 1400.0));
        let state = window.global::<AppState<'_>>();
        state.set_connected(true);
        state.set_page(NavPage::Library.index());
        state.set_sidebar_mode(2);
        state.set_sidebar_tab(SharedString::from("batch-rename"));
        state.set_sidebar_tabs(model(vec![SidebarTabItem {
            key: SharedString::from("batch-rename"),
            label: SharedString::from("批次改標題"),
            dirty: false,
        }]));
        let batch = window.global::<BatchRename<'_>>();
        batch.set_open(true);
        batch.set_order(model(vec![row("甲書"), row("乙書"), row("丙書")]));
        let mut payload = DataTransfer::default();
        payload.set_plain_text(SharedString::from("排序"));
        batch.set_drag_payload(payload);
        let moves = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&moves);
        batch.on_move_book_to(move |from, slot| recorded.borrow_mut().push((from, slot)));

        // 落點用每列的「往後移」按鈕定位：按鈕固定大小、垂直置中在 48px 的列裡，
        // 不像標題文字的高度跟位置會隨機器上的字型（CI 與本機不同）改變
        let find = |label: &str| ElementHandle::find_by_accessible_label(&window, label).next().unwrap();
        let row_center = |number: usize| {
            let button = find(&format!("第 {number} 本往後移"));
            button.absolute_position().y + button.size().height / 2.0
        };
        let x = find("丙書").absolute_position().x + 4.0;
        let row_height = 48.0;
        assert!((row_center(2) - row_center(1) - row_height).abs() < 0.5, "每列 48px");
        let quarter_row = row_height / 4.0;
        {
            use slint::platform::WindowEvent;
            for t in ["甲書","乙書","丙書","第 1 本往後移","第 3 本往後移","批次改標題"] {
                let h = find(t);
                eprintln!("DBG {t} pos={:?} size={:?}", h.absolute_position(), h.size());
            }
            eprintln!("DBG win={:?} sf={} mocked={}", window.window().size(), window.window().scale_factor(), i_slint_backend_testing::get_mocked_time());
            let source = find("甲書");
            let start = LogicalPosition::new(source.absolute_position().x + source.size().width / 2.0, source.absolute_position().y + source.size().height / 2.0);
            let end = LogicalPosition::new(x, row_center(3) + quarter_row);
            let w = window.window();
            w.dispatch_event(WindowEvent::PointerMoved { position: start });
            w.dispatch_event(WindowEvent::PointerPressed { position: start, button: PointerEventButton::Left });
            for step in 1..=30 {
                let t = step as f32 / 30.0;
                let pos = LogicalPosition::new(start.x + (end.x - start.x) * t, start.y + (end.y - start.y) * t);
                i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(16));
                w.dispatch_event(WindowEvent::PointerMoved { position: pos });
                eprintln!("DBG step {step} pos={pos:?} drag_from={}", batch.get_drag_from());
            }
            w.dispatch_event(WindowEvent::PointerReleased { position: end, button: PointerEventButton::Left });
            eprintln!("DBG released moves={:?} drag_from={}", moves.borrow(), batch.get_drag_from());
            moves.borrow_mut().clear();
        }
        find("甲書").mock_drag(LogicalPosition::new(x, row_center(3) + quarter_row), PointerEventButton::Left);
        assert_eq!(*moves.borrow(), [(0, 3)], "甲書拖到丙書下半部：插在最後");
        assert_eq!(batch.get_drag_from(), -1, "放下後清掉正在拖的列");

        moves.borrow_mut().clear();
        find("丙書").mock_drag(LogicalPosition::new(x, row_center(1) - quarter_row), PointerEventButton::Left);
        assert_eq!(*moves.borrow(), [(2, 0)], "丙書拖到甲書上半部：插在最前");
    }
}
