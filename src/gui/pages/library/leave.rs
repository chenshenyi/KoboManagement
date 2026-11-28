//! 離開正在編輯的書之前先問：有未儲存的修改時，換選取、換篩選或搜尋讓已選的書消失、重新讀取（含斷線重連）、
//! 換頁、退出 Kobo、批次改標題的「套用」（寫入後會重新讀取，草稿會作廢）都先跳出「儲存／放棄修改／取消」；沒有修改時直接做。
//! 裝置設定頁的草稿也一樣：重新讀取（含斷線後重連）、退出 Kobo 會讓它作廢或沒有地方寫，先問要不要放棄（要寫入請回裝置設定頁）。

use std::collections::BTreeSet;
use std::rc::Rc;

use super::{LIBRARY_PAGE, apply, planned, preview_lines, prune_hidden_selection, shelf_admin, shown_ids, visible_ids};
use crate::edits::shelving::manage::ShelfEdit;
use crate::gui::batch_rename::actions::confirm_apply;
use crate::gui::pages::eject;
use crate::gui::rows::library::{ShelfView, hides_selected};
use crate::gui::settings::Section;
use crate::gui::shell::{Gui, Pending, State};
use crate::gui::sidebar::Draft;
use crate::gui::table::columns::{ColumnLayout, TableColumn};
use crate::gui::table::filters::{ColumnFilter, Filters};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leave {
    /// 點書：只選這本
    Pick(String),
    /// 勾選框：加入或移出選取
    Toggle(String),
    /// 表格勾選欄標題的勾選框：選取目前書單上的書（true）或取消選取它們；被篩掉的已選書不動
    SelectVisible(bool),
    View(ShelfView),
    Search(String),
    /// 表格某一欄的篩選字
    TableFilter(TableColumn, Option<ColumnFilter>),
    /// 表格顯示的欄位變了（顯示隱藏的欄、恢復預設）：那一欄保留的篩選字會重新生效
    TableLayout(ColumnLayout),
    Reload,
    /// 側欄的「退出」：退出後草稿就沒有地方寫了
    Eject,
    Page(i32),
    /// 清除所有篩選：已選／未選、搜尋與表格的欄位篩選（含隱藏的欄保留的篩選字）。
    /// 表格上方與側欄「這本不在目前的清單裡」的「清除篩選」都是這個；只會讓更多書出現，不用先問
    ClearFilters,
    /// 多選側欄「批次改標題」的「套用」：寫入成功後會重新讀取書庫，書櫃分頁的草稿會作廢
    BatchApply,
    /// 「管理書櫃」的新增、改名、刪除：寫入後重新讀取，草稿會作廢
    ShelfAdmin(ShelfEdit),
}

const PROMPT_TITLE: &str = "要儲存修改嗎？";
const CONF_PROMPT_TITLE: &str = "要放棄裝置設定的修改嗎？";
const CONF_PROMPT_HINT: &str = "要保留這些修改，請按「取消」，回「裝置設定」頁按「預覽並寫入…」。";

/// 裝置設定頁有沒寫入的修改，而且這個動作會讓它作廢（重新讀取、斷線）或沒有地方寫（退出）
fn conf_prompt_needed(state: &State, leave: &Leave) -> bool {
    !state.device_conf.drafts.is_empty() && matches!(leave, Leave::Reload | Leave::Eject)
}

fn conf_prompt_lines(state: &State) -> Vec<String> {
    let mut lines = vec!["裝置設定頁還沒寫入的修改：".to_owned()];
    lines.extend(state.device_conf.drafts.iter().map(|(key, text)| format!("  {key} → {text}")));
    lines.extend([String::new(), CONF_PROMPT_HINT.to_owned()]);
    lines
}

/// 有修改且這個動作會換掉正在編輯的書時先問，否則直接做
pub fn request(gui: &Rc<Gui>, leave: Leave) {
    let conf_lines = {
        let state = gui.state.borrow();
        conf_prompt_needed(&state, &leave).then(|| conf_prompt_lines(&state))
    };
    if let Some(lines) = conf_lines {
        return gui.confirm(CONF_PROMPT_TITLE, lines, "放棄修改並繼續", true, Pending::LeaveConf(leave));
    }
    if needs_prompt(gui, &leave) {
        // 等使用者決定前，篩選框維持原本的字（跟搜尋框一樣）
        if matches!(leave, Leave::TableFilter(..)) {
            let globals = gui.globals();
            globals.set_table_filter_reset(globals.get_table_filter_reset().wrapping_add(1));
        }
        let mut lines = vec!["還沒儲存的修改：".to_owned()];
        lines.extend(preview_lines(gui));
        gui.ask_save(PROMPT_TITLE, lines, Pending::Leave(leave));
    } else {
        perform(gui, leave);
    }
}

/// 對話框按「儲存」：寫入成功才繼續原本的動作
pub fn save_and_leave(gui: &Rc<Gui>, leave: Leave) {
    let Some((database, library, changes)) = planned(gui) else { return };
    match changes {
        Err(message) => gui.show_error(&message),
        Ok(changes) if changes.is_empty() => perform(gui, leave),
        Ok(changes) => {
            if apply(gui, &database, &library, &changes) && leave != Leave::Reload {
                perform(gui, leave);
            }
        }
    }
}

/// 裝置設定的離開提示按「放棄修改並繼續」：拿掉設定的草稿，再走書庫的離開提示
pub fn discard_conf_and_leave(gui: &Rc<Gui>, leave: Leave) {
    gui.state.borrow_mut().device_conf.discard();
    request(gui, leave);
}

/// 對話框按「放棄修改」
pub fn discard_and_leave(gui: &Rc<Gui>, leave: Leave) {
    gui.state.borrow_mut().draft = Draft::default();
    perform(gui, leave);
}

fn needs_prompt(gui: &Gui, leave: &Leave) -> bool {
    prompt_needed(&gui.state.borrow(), leave)
}

/// 有未儲存的修改、而且這個動作會換掉正在編輯的書或讓草稿作廢
fn prompt_needed(state: &State, leave: &Leave) -> bool {
    if !state.draft.is_dirty() {
        return false;
    }
    match leave {
        Leave::Pick(_) | Leave::Toggle(_) | Leave::SelectVisible(_) => {
            next_selection(state, leave, &visible_ids(state)) != state.selected
        }
        Leave::View(view) => hides(state, *view, &state.search, &state.table.filters),
        Leave::Search(query) => hides(state, state.view, query, &state.table.filters),
        Leave::TableFilter(column, filter) => {
            let mut filters = state.table.filters.clone();
            set_filter(&mut filters, *column, filter.clone());
            hides(state, state.view, &state.search, &filters)
        }
        Leave::ClearFilters => hides(state, ShelfView::All, "", &Filters::new()),
        Leave::TableLayout(layout) => layout_hides(state, layout),
        Leave::Reload | Leave::BatchApply | Leave::Eject | Leave::ShelfAdmin(_) => true,
        Leave::Page(page) => *page != LIBRARY_PAGE,
    }
}

/// 換成這個篩選、搜尋與欄位篩選後，原本看得到的已選書會不會消失
/// 換掉一欄的篩選；None 是拿掉
fn set_filter(filters: &mut Filters, column: TableColumn, filter: Option<ColumnFilter>) {
    match filter {
        Some(filter) => filters.insert(column, filter),
        None => filters.remove(&column),
    };
}

fn hides(state: &State, view: ShelfView, query: &str, filters: &Filters) -> bool {
    let before = visible_ids(state);
    let after = shown_ids(state, view, query, &state.table.layout, filters);
    hides_selected(&state.selected, &as_str(&before), &as_str(&after))
}

/// 換成這個欄位設定後，原本看得到的已選書會不會消失（重新顯示的欄有保留的篩選字時）
fn layout_hides(state: &State, layout: &ColumnLayout) -> bool {
    let before = visible_ids(state);
    let after = shown_ids(state, state.view, &state.search, layout, &state.table.filters);
    hides_selected(&state.selected, &as_str(&before), &as_str(&after))
}

fn as_str(ids: &[String]) -> Vec<&str> {
    ids.iter().map(String::as_str).collect()
}

fn next_selection(state: &State, leave: &Leave, visible: &[String]) -> BTreeSet<String> {
    let mut selected = state.selected.clone();
    match leave {
        Leave::Pick(id) => selected = BTreeSet::from([id.clone()]),
        Leave::Toggle(id) => {
            if !selected.remove(id) {
                selected.insert(id.clone());
            }
        }
        Leave::SelectVisible(true) => selected.extend(visible.iter().cloned()),
        Leave::SelectVisible(false) => selected.retain(|id| !visible.contains(id)),
        Leave::View(_)
        | Leave::Search(_)
        | Leave::TableFilter(..)
        | Leave::ClearFilters
        | Leave::TableLayout(_)
        | Leave::Reload
        | Leave::Eject
        | Leave::Page(_)
        | Leave::BatchApply
        | Leave::ShelfAdmin(_) => {}
    }
    selected
}

fn clear_filters(state: &mut State) {
    state.view = ShelfView::All;
    state.search.clear();
    state.table.filters.clear();
}

fn perform(gui: &Rc<Gui>, leave: Leave) {
    match leave {
        Leave::Reload => return gui.reload(),
        Leave::Eject => return eject::start(gui),
        Leave::BatchApply => return confirm_apply(gui),
        Leave::ShelfAdmin(edit) => return shelf_admin::confirm(gui, &edit),
        Leave::Page(page) => gui.globals().set_page(page),
        Leave::View(view) => gui.state.borrow_mut().view = view,
        Leave::Search(query) => gui.state.borrow_mut().search = query,
        Leave::TableFilter(column, filter) => {
            set_filter(&mut gui.state.borrow_mut().table.filters, column, filter);
        }
        Leave::ClearFilters => clear_filters(&mut gui.state.borrow_mut()),
        Leave::TableLayout(layout) => {
            gui.state.borrow_mut().table.layout = layout;
            gui.save_settings(Section::Table);
        }
        Leave::Pick(_) | Leave::Toggle(_) | Leave::SelectVisible(_) => {
            let mut state = gui.state.borrow_mut();
            let selected = next_selection(&state, &leave, &visible_ids(&state));
            if selected != state.selected {
                state.selected = selected;
                state.draft = Draft::default();
            }
        }
    }
    prune_hidden_selection(gui);
    gui.refresh();
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::edits::metadata::Field;
    use crate::fixtures::{NOVEL_EPUB, TOUR_PDF, make_library};

    /// 選了一本書；「資料夾」欄隱藏著，但還留著篩選字 `google_drive`（只有 `TOUR_PDF` 在那個資料夾）
    fn state_with_hidden_folder_filter() -> State {
        let mut state = State::new(PathBuf::new());
        state.library = Some((PathBuf::new(), make_library(&[NOVEL_EPUB, TOUR_PDF], &[], &[])));
        state.selected = BTreeSet::from([NOVEL_EPUB.to_owned()]);
        let mut layout = ColumnLayout::default();
        if layout.is_visible(TableColumn::Folder) {
            layout.toggle(TableColumn::Folder);
        }
        state.table.layout = layout;
        state.table.filters.insert(TableColumn::Folder, choices(&[".kobo/google_drive"]));
        state
    }

    #[test]
    fn showing_a_column_with_a_kept_filter_can_hide_the_selected_book() {
        let state = state_with_hidden_folder_filter();
        assert_eq!(visible_ids(&state), [TOUR_PDF, NOVEL_EPUB], "隱藏的欄的篩選不生效");
        let mut shown = state.table.layout.clone();
        assert!(shown.toggle(TableColumn::Folder));
        // 重新顯示「資料夾」：篩選字又生效，選中的書會消失，要先問
        assert!(layout_hides(&state, &shown));
        // 恢復預設也一樣（預設不顯示資料夾時不會消失）
        let default = ColumnLayout::default();
        assert_eq!(layout_hides(&state, &default), default.is_visible(TableColumn::Folder));
        // 只是改順序、排序：不會讓書消失
        let mut moved = state.table.layout.clone();
        moved.move_column(TableColumn::Status, true);
        assert!(!layout_hides(&state, &moved));
    }

    #[test]
    fn batch_apply_asks_first_only_when_the_draft_has_changes() {
        let mut state = state_with_hidden_folder_filter();
        assert!(!prompt_needed(&state, &Leave::BatchApply), "沒有修改：直接套用");
        state.draft.meta.edit_field(Field::Title, "書海奇航", "新標題");
        // 套用成功後會重新讀取、草稿作廢，所以先問
        assert!(prompt_needed(&state, &Leave::BatchApply));
        assert!(prompt_needed(&state, &Leave::Reload));
        assert!(prompt_needed(&state, &Leave::Eject), "退出後草稿沒有地方寫");
        assert!(!prompt_needed(&state, &Leave::Page(LIBRARY_PAGE)));
    }

    #[test]
    fn device_settings_drafts_ask_before_reload_or_eject() {
        let mut state = state_with_hidden_folder_filter();
        assert!(!conf_prompt_needed(&state, &Leave::Eject), "沒有設定草稿");
        state.device_conf.drafts.insert("AutoOffMinutes", "30".to_owned());
        for leave in [Leave::Eject, Leave::Reload] {
            assert!(conf_prompt_needed(&state, &leave), "{leave:?}");
        }
        assert!(!conf_prompt_needed(&state, &Leave::Page(LIBRARY_PAGE)), "換頁不會讓設定草稿作廢");
        let lines = conf_prompt_lines(&state);
        assert_eq!(lines.get(1).map(String::as_str), Some("  AutoOffMinutes → 30"));
        assert!(lines.last().is_some_and(|line| line.contains("裝置設定")));
    }

    #[test]
    fn clearing_every_filter_never_needs_a_prompt() {
        let mut state = state_with_hidden_folder_filter();
        state.search = "時停".to_owned();
        state.draft.meta.edit_field(Field::Title, "書海奇航", "新標題");
        assert!(!prompt_needed(&state, &Leave::ClearFilters), "只會讓更多書出現");
    }

    /// 勾選清單的篩選：只勾這些值
    fn choices(values: &[&str]) -> ColumnFilter {
        ColumnFilter::Choices(values.iter().map(|value| (*value).to_owned()).collect())
    }

    /// 把已選的書藏起來的一種篩選
    type Hide = fn(&mut State);

    #[test]
    fn clear_filters_brings_back_a_book_hidden_by_any_kind_of_filter() {
        let mut layout = ColumnLayout::default();
        if !layout.is_visible(TableColumn::Folder) {
            layout.toggle(TableColumn::Folder);
        }
        let hiders: [(&str, Hide); 4] = [
            ("搜尋", |state| state.search = "山谷".to_owned()),
            ("書櫃", |state| {
                state.table.filters.insert(TableColumn::Shelves, choices(&["美術社"]));
            }),
            ("只看已選", |state| state.view = ShelfView::Unselected),
            ("欄位篩選", |state| {
                state.table.filters.insert(TableColumn::Folder, choices(&[".kobo/google_drive"]));
            }),
        ];
        for (kind, hide) in hiders {
            let mut state = State::new(PathBuf::new());
            let library = make_library(&[NOVEL_EPUB, TOUR_PDF], &[("美術社", false)], &[("美術社", TOUR_PDF)]);
            state.library = Some((PathBuf::new(), library));
            state.selected = BTreeSet::from([NOVEL_EPUB.to_owned()]);
            state.table.layout = layout.clone();
            hide(&mut state);
            assert!(!visible_ids(&state).contains(&NOVEL_EPUB.to_owned()), "{kind}：先被藏起來");
            clear_filters(&mut state);
            assert!(visible_ids(&state).contains(&NOVEL_EPUB.to_owned()), "{kind}：清除後回到清單");
        }
    }

    #[test]
    fn select_visible_keeps_selected_books_that_are_filtered_out() {
        let mut state = state_with_hidden_folder_filter();
        state.search = "山谷".to_owned();
        state.selected = BTreeSet::from([NOVEL_EPUB.to_owned()]);
        let visible = visible_ids(&state);
        assert_eq!(visible, [TOUR_PDF], "搜尋把已選的書篩掉");
        let all = next_selection(&state, &Leave::SelectVisible(true), &visible);
        assert_eq!(all, BTreeSet::from([NOVEL_EPUB.to_owned(), TOUR_PDF.to_owned()]));
        state.selected = all;
        let none = next_selection(&state, &Leave::SelectVisible(false), &visible);
        assert_eq!(none, BTreeSet::from([NOVEL_EPUB.to_owned()]), "只取消清單上的書");
    }

    #[test]
    fn showing_a_column_without_a_selected_book_affected_needs_no_prompt() {
        let mut state = state_with_hidden_folder_filter();
        state.selected = BTreeSet::from([TOUR_PDF.to_owned()]);
        let mut shown = state.table.layout.clone();
        assert!(shown.toggle(TableColumn::Folder));
        assert!(!layout_hides(&state, &shown));
    }
}
