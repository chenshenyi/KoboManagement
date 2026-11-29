//! 表格的事件（排序、欄位選單、雙擊）與寫到畫面。欄位設定一變就存回本機設定檔（`gui::settings`）。
//! 篩選會讓書消失，經書庫頁的離開提示（`pages::library::leave`）。

use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use slint::{Model, ModelRc};

use super::arrange::{arrange, visible_focus};
use super::columns::{ColumnLayout, ColumnOffset, TableColumn, column_offsets};
use super::filters::{
    ColumnFilter, Comparison, FilterKind, active_filter_count, all_choices, choices, filter_kind, is_filtering,
    split_filter, toggle_choice,
};
use super::{TableState, table_books};
use crate::device::library::Library;
use crate::gui::pages::library::leave::{Leave, request};
use crate::gui::settings::Section;
use crate::gui::shell::Gui;
use crate::gui::sidebar::meta::Metadata;
use crate::gui::ui::{AppState, FilterChoice, TableColumnChoice, TableColumnItem, TableRow};
use crate::gui::view::{count, model, shared, string_model};

fn save(gui: &Gui) {
    gui.save_settings(Section::Table);
}

/// 改欄位設定（`change` 回傳有沒有變），有變才存檔
fn change_layout(gui: &Gui, key: &str, change: impl FnOnce(&mut ColumnLayout, TableColumn) -> bool) {
    let Some(column) = TableColumn::from_key(key) else { return };
    let changed = change(&mut gui.state.borrow_mut().table.layout, column);
    if changed {
        save(gui);
    }
    gui.refresh();
}

pub fn sort(gui: &Gui, key: &str) {
    change_layout(gui, key, |layout, column| {
        layout.click_sort(column);
        true
    });
}

/// 顯示或隱藏一欄：重新顯示的欄若還留著篩選字，篩選又會生效、可能讓正在編輯的書消失，所以經書庫頁的離開提示
pub fn toggle_column(gui: &Rc<Gui>, key: &str) {
    let Some(column) = TableColumn::from_key(key) else { return };
    let mut layout = gui.state.borrow().table.layout.clone();
    if layout.toggle(column) {
        request(gui, Leave::TableLayout(layout));
    }
}

pub fn move_column(gui: &Gui, key: &str, earlier: bool) {
    change_layout(gui, key, |layout, column| layout.move_column(column, earlier));
}

/// 欄位選單拖曳排序：放到插入點 `slot`（沿用 [`ColumnLayout::move_column`]）
pub fn move_column_to(gui: &Gui, key: &str, slot: i32) {
    let Ok(slot) = usize::try_from(slot) else { return };
    change_layout(gui, key, |layout, column| layout.move_column_to(column, slot));
}

/// 恢復預設的欄位：同 [`toggle_column`]，顯示的欄會變，經離開提示
pub fn reset_columns(gui: &Rc<Gui>) {
    request(gui, Leave::TableLayout(ColumnLayout::default()));
}

/// 雙擊：兩下點擊已經只選了這本；只接受畫面上看得到、而且就是目前唯一選取的書
/// （有未儲存的修改、點擊被離開提示擋下時不動作）。回傳是否接受（畫面接著把焦點移到側欄的欄位）
pub fn activate(gui: &Gui, id: &str) -> bool {
    let shown = gui.globals().get_table_rows().iter().any(|row| row.id == id);
    let mut state = gui.state.borrow_mut();
    let only = state.selected.len() == 1 && state.selected.contains(id);
    if !shown || !only || state.dialog.visible {
        return false;
    }
    state.table.focused = Some(id.to_owned());
    drop(state);
    gui.refresh();
    true
}

/// 「顯示 N 本」；欄位篩選掉一些時寫出篩選前的本數
pub fn table_summary(shown: usize, candidates: usize) -> String {
    if shown == candidates {
        format!("顯示 {shown} 本")
    } else {
        format!("欄位篩選後顯示 {shown}／{candidates} 本")
    }
}

/// 清單上方的排序說明：沒有依欄排序時是預設順序的說明（`default_hint`）
pub fn sort_hint(layout: &ColumnLayout, default_hint: &str) -> String {
    layout.sort.map_or_else(
        || format!("{default_hint}點欄位標題可依該欄排序。"),
        |sort| {
            let (order, next) =
                if sort.descending { ("降冪", "回到依檔名排序") } else { ("升冪", "改成降冪") };
            format!("依「{}」{order}排序（再點一次{next}），值相同的照檔名排序。", sort.column.label())
        },
    )
}

/// 只在內容變了才更新：篩選輸入框所在的列整個重建的話，打字打到一半會失去焦點
fn sync_rows<T: Clone + PartialEq + 'static>(current: &ModelRc<T>, items: Vec<T>, replace: impl FnOnce(ModelRc<T>)) {
    if current.row_count() != items.len() {
        return replace(model(items));
    }
    for (index, item) in items.into_iter().enumerate() {
        if current.row_data(index).as_ref() != Some(&item) {
            current.set_row_data(index, item);
        }
    }
}

/// 表格標題的一欄：寬度與位置、排序、篩選的方式與目前的篩選
fn column_item(table: &TableState, column: TableColumn, offset: &ColumnOffset) -> TableColumnItem {
    let filter = table.filters.get(&column);
    let query = match filter {
        Some(ColumnFilter::Text(text)) => text.as_str(),
        Some(ColumnFilter::Choices(_)) | None => "",
    };
    let (comparison, value) = split_filter(column, query);
    let (kind, unit) = match filter_kind(column) {
        FilterKind::Text => (0, ""),
        FilterKind::Numeric(unit) => (1, unit.hint()),
        FilterKind::Choices => (2, ""),
    };
    let sort = match table.layout.sort {
        Some(sort) if sort.column == column => {
            if sort.descending {
                2
            } else {
                1
            }
        }
        _ => 0,
    };
    TableColumnItem {
        key: shared(column.key()),
        label: shared(column.label()),
        width: column.width().pixels,
        stretch: column.width().stretch,
        rigid: column.width().rigid,
        fixed_before: offset.shrinking,
        rigid_before: offset.rigid,
        stretch_before: offset.stretching,
        sort,
        filter_kind: kind,
        unit: shared(unit),
        multi_value: column == TableColumn::Shelves,
        filter_op: match comparison {
            Comparison::Contains => 0,
            Comparison::AtLeast => 1,
            Comparison::AtMost => 2,
        },
        filter_value: shared(value),
        filtering: is_filtering(column, filter),
    }
}

fn refresh_columns(table: &TableState, globals: &AppState<'_>) {
    let visible = table.layout.visible();
    let offsets = column_offsets(&visible);
    let items: Vec<TableColumnItem> =
        visible.iter().zip(&offsets).map(|(column, offset)| column_item(table, *column, offset)).collect();
    sync_rows(&globals.get_table_columns(), items, |items| globals.set_table_columns(items));
    let total = offsets.last().copied().unwrap_or_default();
    globals.set_table_fixed_total(total.shrinking);
    globals.set_table_rigid_total(total.rigid);
    globals.set_table_stretch_count(total.stretching);
    let choices: Vec<TableColumnChoice> = table
        .layout
        .columns
        .iter()
        .map(|setting| TableColumnChoice {
            key: shared(setting.column.key()),
            label: shared(setting.column.label()),
            visible: setting.visible,
        })
        .collect();
    sync_rows(&globals.get_table_column_choices(), choices, |choices| globals.set_table_column_choices(choices));
    globals.set_table_filtered(active_filter_count(&table.layout, &table.filters) > 0);
}

/// 開著的勾選清單浮層：整個書庫裡這一欄出現的值、本數與勾了沒有（浮層裡的搜尋字只留名稱包含它的）
fn refresh_choices(table: &TableState, library: Option<&Library>, metadata: &Metadata, globals: &AppState<'_>) {
    let items: Vec<FilterChoice> = match (table.choosing, library) {
        (Some(column), Some(library)) => {
            choices(&table_books(library, metadata), column, table.filters.get(&column), &table.choice_search)
                .into_iter()
                .map(|choice| FilterChoice {
                    label: shared(choice.label()),
                    value: shared(&choice.value),
                    books: count(choice.books),
                    checked: choice.checked,
                })
                .collect()
        }
        _ => Vec::new(),
    };
    sync_rows(&globals.get_table_filter_choices(), items, |items| globals.set_table_filter_choices(items));
}

/// 打開勾選清單浮層（換一欄時清掉浮層的搜尋字）
pub fn open_choices(gui: &Gui, key: &str) {
    let column = TableColumn::from_key(key);
    {
        let mut state = gui.state.borrow_mut();
        if state.table.choosing != column {
            state.table.choice_search.clear();
        }
        state.table.choosing = column;
    }
    gui.refresh();
}

pub fn search_choices(gui: &Gui, text: &str) {
    text.clone_into(&mut gui.state.borrow_mut().table.choice_search);
    gui.refresh();
}

/// 勾或取消一個值、全選或全不選：會讓書消失，經離開提示
pub fn change_choices(gui: &Rc<Gui>, key: &str, value: Option<&str>, checked: bool) {
    let Some(column) = TableColumn::from_key(key) else { return };
    let filter = {
        let state = gui.state.borrow();
        let Some((_, library)) = &state.library else { return };
        let current = state.table.filters.get(&column);
        match value {
            None => all_choices(checked),
            Some(value) => {
                let all: Vec<String> = choices(&table_books(library, &state.metadata), column, None, "")
                    .into_iter()
                    .map(|choice| choice.value)
                    .collect();
                toggle_choice(current, &all, value, checked)
            }
        }
    };
    request(gui, Leave::TableFilter(column, filter));
}

/// 把 `candidates`（書庫頁的已選／未選、搜尋之後的書）經欄位篩選、排序後寫到表格；回傳顯示的書，依表格順序
pub fn refresh_table(
    table: &TableState,
    selected: &BTreeSet<String>,
    library: Option<&Library>,
    metadata: &Metadata,
    candidates: &HashSet<&str>,
    globals: &AppState<'_>,
) -> Vec<String> {
    refresh_columns(table, globals);
    let shown = library
        .map_or_default(|library| arrange(table_books(library, metadata), candidates, &table.layout, &table.filters));
    let focused = visible_focus(table.focused.as_deref(), &shown);
    let visible = table.layout.visible();
    let rows: Vec<TableRow> = shown
        .iter()
        .map(|book| TableRow {
            id: shared(&book.content_id),
            cells: string_model(visible.iter().map(|column| book.cell(*column))),
            selected: selected.contains(&book.content_id),
            focused: focused == Some(book.content_id.as_str()),
        })
        .collect();
    // 列也就地更新：整個換掉 model 會重建每一列，雙擊的第一下（選取）之後第二下就落在新的列上，雙擊不會成立
    sync_rows(&globals.get_table_rows(), rows, |rows| globals.set_table_rows(rows));
    refresh_choices(table, library, metadata, globals);
    globals.set_table_summary(shared(&table_summary(shown.len(), candidates.len())));
    shown.into_iter().map(|book| book.content_id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_hint_follows_the_click_cycle() {
        let mut layout = ColumnLayout::default();
        assert_eq!(sort_hint(&layout, "依檔名排序。"), "依檔名排序。點欄位標題可依該欄排序。");
        layout.click_sort(TableColumn::Progress);
        assert_eq!(sort_hint(&layout, ""), "依「進度」升冪排序（再點一次改成降冪），值相同的照檔名排序。");
        layout.click_sort(TableColumn::Progress);
        assert_eq!(sort_hint(&layout, ""), "依「進度」降冪排序（再點一次回到依檔名排序），值相同的照檔名排序。");
    }

    #[test]
    fn summary_mentions_the_count_before_column_filters() {
        assert_eq!(table_summary(3, 3), "顯示 3 本");
        assert_eq!(table_summary(1, 3), "欄位篩選後顯示 1／3 本");
    }

    /// 欄位選單拖曳排序：用測試後端送滑鼠事件拖一欄，確認放下時交給 Rust 的是（欄位, 插入點）
    #[test]
    fn dragging_a_column_in_the_chooser_reports_key_and_insertion_point() {
        use std::cell::RefCell;

        use i_slint_backend_testing::{AccessibleRole, ElementHandle};
        use slint::platform::PointerEventButton;
        use slint::{ComponentHandle, DataTransfer, LogicalPosition, LogicalSize, SharedString};

        use crate::gui::nav::NavPage;
        use crate::gui::ui::{AppState, AppWindow, TableColumnChoice};
        use crate::gui::view::model;
        use crate::gui::view::testing::{center_y, hold_and_drag, settle};

        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().unwrap();
        window.window().set_size(LogicalSize::new(1080.0, 760.0));
        let state = window.global::<AppState<'_>>();
        state.set_connected(true);
        state.set_page(NavPage::Library.index());
        // 沒有書時只有篩選中才顯示表格（才看得到「欄位」按鈕）
        state.set_table_filtered(true);
        let choice = |label: &str| TableColumnChoice {
            key: SharedString::from(format!("{label}-key")),
            label: SharedString::from(label),
            visible: true,
        };
        state.set_table_column_choices(model(vec![choice("甲欄"), choice("乙欄"), choice("丙欄")]));
        let mut payload = DataTransfer::default();
        payload.set_plain_text(SharedString::from("排序"));
        state.set_drag_payload(payload);
        let moves = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&moves);
        state.on_table_move_column_to(move |key, slot| recorded.borrow_mut().push((key.to_string(), slot)));
        let find = |label: &str| ElementHandle::find_by_accessible_label(&window, label).next().unwrap();
        settle();
        let columns_button = ElementHandle::find_by_accessible_label(&window, "欄位")
            .find(|element| element.accessible_role() == Some(AccessibleRole::Button))
            .unwrap();
        columns_button.mock_single_click(PointerEventButton::Left);
        settle();

        // 浮層裡元素的 absolute_position 是相對於浮層的；浮層位置照 book_table.slint 的 chooser：
        // 右緣對齊「欄位」按鈕、寬 280px，在按鈕下方 4px（ui/components/book_table.slint 的 chooser，改了要一起改）
        let (button_position, button_size) = (columns_button.absolute_position(), columns_button.size());
        let popup_x = button_position.x + button_size.width - 280.0;
        let popup_y = button_position.y + button_size.height + 4.0;
        // 落點用每欄的「往後移」按鈕（固定大小、垂直置中在 30px 的列裡，列間距 2px）定位
        let row_center = |label: &str| popup_y + center_y(&find(&format!("{label}往後移")));
        let row_height = 30.0;
        assert!((row_center("乙欄") - row_center("甲欄") - row_height - 2.0).abs() < 0.5, "每欄 30px＋間距 2px");
        let quarter_row = row_height / 4.0;
        let x = popup_x + find("甲欄").absolute_position().x + 40.0;
        hold_and_drag(window.window(), LogicalPosition::new(x, row_center("甲欄")), row_center("丙欄") + quarter_row);
        assert_eq!(*moves.borrow(), [("甲欄-key".to_owned(), 3)], "甲欄拖到丙欄下半部：插在最後");

        moves.borrow_mut().clear();
        hold_and_drag(window.window(), LogicalPosition::new(x, row_center("丙欄")), row_center("甲欄") - quarter_row);
        assert_eq!(*moves.borrow(), [("丙欄-key".to_owned(), 0)], "丙欄拖到甲欄上半部：插在最前");
    }
}
