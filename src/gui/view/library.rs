//! 書庫頁寫到畫面：左邊的表格（`gui::table`）、右邊的側欄（摘要、單本、多本）。

use std::collections::HashSet;

use super::sidebar::refresh_meta;
use super::{count, model, shared};
use crate::device::library::Library;
use crate::device::report::live_shelves;
use crate::gui::pages::library::target_ids;
use crate::gui::rows::library::{SHELF_SORT_HINT, ShelfView, check_state, selection_text, single_hidden, visible_rows};
use crate::gui::shell::State;
use crate::gui::sidebar::shelves::{Membership, Pending, shelf_tags};
use crate::gui::sidebar::{SidebarMode, SidebarTab, Target};
use crate::gui::table::events::{refresh_table, sort_hint};
use crate::gui::ui::{AppState, FigureItem, ShelfAdminItem, SidebarMeta, SidebarShelf, SidebarTabItem};

/// 側欄的呈現（`AppState.sidebar-mode`）
const fn mode_index(mode: SidebarMode) -> i32 {
    match mode {
        SidebarMode::Summary => 0,
        SidebarMode::Single => 1,
        SidebarMode::Multiple => 2,
    }
}

pub fn refresh_library(state: &State, globals: &AppState<'_>, meta: &SidebarMeta<'_>) {
    globals.set_library_sort_hint(shared(&sort_hint(&state.table.layout, SHELF_SORT_HINT)));
    globals.set_library_search(shared(&state.search));
    let Some((_, library)) = &state.library else {
        refresh_table(&state.table, &state.selected, None, &state.metadata, &HashSet::new(), globals);
        globals.set_library_selected_count(0);
        globals.set_admin_shelves(model(Vec::new()));
        globals.set_library_check_state(0);
        globals.set_library_selection_text(shared(""));
        globals.set_sidebar_mode(mode_index(SidebarMode::Summary));
        globals.set_sidebar_tabs(model(Vec::new()));
        globals.set_sidebar_summary(model(Vec::new()));
        globals.set_sidebar_dirty(false);
        return;
    };
    globals.set_admin_shelves(model(admin_shelves(library)));
    let shown = refresh_list(state, library, globals);
    refresh_sidebar(state, library, &shown, globals);
    refresh_meta(state, &target_ids(state), meta);
}

/// 表格；回傳表格上的書，依表格的順序（側欄、批次動作的編號照這個順序）
fn refresh_list(state: &State, library: &Library, globals: &AppState<'_>) -> Vec<String> {
    let selected = &state.selected;
    let view = state.view;
    globals.set_library_view(shared(view.key()));
    let rows = visible_rows(library, view, &state.search, selected);
    let candidates: HashSet<&str> = rows.iter().map(|row| row.content_id.as_str()).collect();
    let shown = refresh_table(&state.table, selected, Some(library), &state.metadata, &candidates, globals);
    // 表格上方的「清除篩選」清掉所有篩選：搜尋、勾選欄的篩選有選時也可以按（清單因此變空時仍顯示表格，才按得到）
    globals.set_table_filtered(globals.get_table_filtered() || !state.search.is_empty() || view != ShelfView::All);
    shown
}

/// 「管理書櫃」：Kobo 上的書櫃（依名稱）與裡面有幾本書
fn admin_shelves(library: &Library) -> Vec<ShelfAdminItem> {
    live_shelves(library)
        .into_iter()
        .map(|name| ShelfAdminItem {
            name: shared(name),
            books: count(library.memberships.iter().filter(|(shelf, _)| shelf == name).count()),
        })
        .collect()
}

fn refresh_sidebar(state: &State, library: &Library, shown: &[String], globals: &AppState<'_>) {
    let targets = target_ids(state);
    let visible: Vec<&str> = shown.iter().map(String::as_str).collect();
    globals.set_library_selected_count(count(targets.len()));
    globals.set_library_check_state(check_state(&state.selected, &visible).index());
    globals.set_library_selection_text(shared(&selection_text(&targets, &visible)));
    let mode = SidebarMode::of(targets.len());
    globals.set_sidebar_mode(mode_index(mode));
    let draft = &state.draft;
    let current = mode.current_tab(state.sidebar_settings.tab(mode));
    globals.set_sidebar_tab(shared(current.map_or("", SidebarTab::key)));
    globals.set_sidebar_tabs(model(
        mode.tabs()
            .iter()
            .map(|tab| SidebarTabItem {
                key: shared(tab.key()),
                label: shared(tab.label()),
                dirty: draft.tab_dirty(*tab),
            })
            .collect(),
    ));
    globals.set_sidebar_dirty(draft.is_dirty());
    globals.set_sidebar_target_hidden(single_hidden(&targets, &visible));
    globals.set_sidebar_summary(model(summary(library, visible.len())));
    refresh_single(state, library, &targets, globals);
    refresh_shelves(state, library, &targets, globals);
}

/// 選一本時的標頭（標題、檔案，「用檔名當標題」的檔名）
fn refresh_single(state: &State, library: &Library, targets: &[String], globals: &AppState<'_>) {
    if let [content_id] = targets
        && let Some(row) = visible_rows(library, ShelfView::All, "", &state.selected)
            .into_iter()
            .find(|row| &row.content_id == content_id)
    {
        globals.set_sidebar_book_title(shared(&row.title));
        globals.set_sidebar_book_file(shared(row.relative.as_deref().unwrap_or(if row.pending {
            "Kobo 書城（未下載）"
        } else {
            "Kobo 書城"
        })));
        globals.set_sidebar_file_stem(shared(row.stem().unwrap_or_default()));
    }
}

/// 「書櫃」分頁的 tag：全部在、部分在（n/總數）、都不在，與草稿狀態
fn refresh_shelves(state: &State, library: &Library, targets: &[String], globals: &AppState<'_>) {
    let target = Target { library, metadata: &state.metadata, selected: targets };
    let tags = shelf_tags(&target, &state.draft.shelves);
    globals.set_sidebar_new_shelf_hint(shared(&state.draft.shelves.notice()));
    globals.set_sidebar_any_partial(tags.iter().any(|tag| tag.membership == Membership::Partial));
    globals.set_sidebar_shelves(model(
        tags.into_iter()
            .map(|tag| SidebarShelf {
                count: shared(&if tag.membership == Membership::Partial {
                    format!("{}/{}", tag.books, targets.len())
                } else {
                    String::new()
                }),
                name: shared(&tag.name),
                all: tag.membership == Membership::All,
                partial: tag.membership == Membership::Partial,
                pending: shared(tag.pending.map_or("", Pending::label)),
                removing: tag.pending == Some(Pending::Removing),
            })
            .collect(),
    ));
}

/// 沒選書時的書庫摘要
fn summary(library: &Library, visible: usize) -> Vec<FigureItem> {
    let figure = |value: usize, label: &str| FigureItem { value: shared(&value.to_string()), label: shared(label) };
    vec![
        figure(library.books.len(), "本書"),
        figure(live_shelves(library).len(), "個書櫃"),
        figure(visible, "本在目前的清單"),
    ]
}
