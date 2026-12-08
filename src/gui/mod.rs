//! Slint 視窗，跟 CLI 共用同一套邏輯（計畫 → 確認 → 執行）。
//!
//! 畫面在 ui/*.slint；`shell` 是狀態與共用動作、`view` 把狀態寫到畫面、`pages` 是各頁的事件，
//! 只做輸入、確認與呼叫跟 CLI 相同的函式。轉檔在背景執行緒跑，完成後經 `background-finished` 回到 UI 執行緒。

mod batch_rename;
mod cover;
mod finder_drop;
mod inspect;
mod nav;
mod notes;
mod pages;
mod rows;
mod settings;
mod shell;
mod sidebar;
mod survey;
mod table;
mod ui;
mod view;

use std::path::Path;
use std::rc::Rc;

use slint::{ComponentHandle, DataTransfer, SharedString};

use crate::cli::Tab;
use crate::edits::shelving::manage::ShelfEdit;
use crate::import::converters::TextEncoding;
use crate::paths::migration::{Locations, migrate};
use crate::problem::{Outcome, Problem};
use nav::NavPage;
use pages::library::leave::{Leave, request};
use pages::library::{self as library, shelf_admin};
use pages::managed;
use pages::{confirm_pending, device_conf, discard_pending, import, overview, tidy};
use rows::library::ShelfView;
use shell::Gui;
use sidebar::meta::BatchMode;
use sidebar::{SidebarMode, SidebarTab};
use table::columns::TableColumn;
use table::filters::ColumnFilter;
use ui::{
    AppState, AppWindow, BatchRename, DeviceConf, DialogKind, ImportInfo, Notes, PlatoLibrary, SidebarCover,
    SidebarMeta,
};
use view::string_model;

/// 導覽列的位置（`AppState.page`）；`rename`、`shelves` 是舊的兩頁，現在開到書庫頁
const fn page_index(tab: Tab) -> i32 {
    match tab {
        Tab::Overview => NavPage::Overview,
        Tab::Import => NavPage::Import,
        Tab::Library | Tab::Rename | Tab::Shelves => NavPage::Library,
        Tab::Tidy => NavPage::Tidy,
        Tab::Fonts => NavPage::Managed,
        Tab::Settings => NavPage::Settings,
        Tab::Notes => NavPage::Notes,
        Tab::Plato => NavPage::Plato,
    }
    .index()
}

/// 舊的「改標題」「書櫃」頁對到書庫頁側欄的分頁
const fn sidebar_tab(tab: Tab) -> Option<SidebarTab> {
    match tab {
        Tab::Rename => Some(SidebarTab::Info),
        Tab::Shelves => Some(SidebarTab::Shelves),
        Tab::Overview
        | Tab::Import
        | Tab::Library
        | Tab::Tidy
        | Tab::Fonts
        | Tab::Settings
        | Tab::Notes
        | Tab::Plato => None,
    }
}

/// 把 Slint 的 callback 接到 Rust（`on!(gui, globals, on_x, |gui, 參數: 型別| 動作)`）。
///
/// 規則：視窗的入口一律經這個巨集接，檢查模式（`inspect`）開著時一律不動作——覆蓋層攔得住點擊，
/// 但輔助功能的動作會直接呼叫 callback。例外只有檢查模式自己的開關（`inspect::connect`）與
/// 背景工作完成（`background-finished`）；`tests::callbacks_go_through_the_guard` 擋直接呼叫 `.on_…`。
macro_rules! on {
    ($gui:expr, $globals:expr, $method:ident, |$name:ident $(, $argument:ident : $type:ty)*| $body:expr) => {{
        let $name = Rc::clone($gui);
        $globals.$method(move |$($argument: $type),*| {
            if inspect::is_active($name.window()) { Default::default() } else { $body }
        });
    }};
}

/// 字型與螢幕保護頁
fn connect_managed(gui: &Rc<Gui>, globals: &AppState<'_>) {
    on!(gui, globals, on_add_managed, |gui, folder: i32| managed::add(&gui, managed::folder_of(folder)));
    on!(gui, globals, on_remove_managed, |gui, folder: i32, name: SharedString| managed::remove(
        &gui,
        managed::folder_of(folder),
        &name
    ));
    on!(gui, globals, on_select_screensaver, |gui, name: SharedString| managed::select(&gui, &name));
    on!(gui, globals, on_rename_screensaver, |gui, name: SharedString| managed::rename(&gui, &name));
}

/// 整理頁
fn connect_tidy(gui: &Rc<Gui>, globals: &AppState<'_>) {
    on!(gui, globals, on_run_shelve, |gui| tidy::run_shelve(&gui));
    on!(gui, globals, on_run_clean, |gui| tidy::run_clean(&gui));
    on!(gui, globals, on_check_volume, |gui| tidy::check_volume(&gui));
    on!(gui, globals, on_clear_pending, |gui, stale_only: bool| tidy::clear_pending(&gui, stale_only));
}

/// Plato 書庫頁
fn connect_plato(gui: &Rc<Gui>, globals: &PlatoLibrary<'_>) {
    use pages::plato;
    on!(gui, globals, on_toggle, |gui, id: SharedString| plato::toggle(&gui, &id));
    on!(gui, globals, on_select_pdfs, |gui| plato::select_pdfs(&gui));
    on!(gui, globals, on_clear_selection, |gui| plato::clear_selection(&gui));
    on!(gui, globals, on_optimize, |gui| plato::optimize(&gui));
    on!(gui, globals, on_delete, |gui| plato::delete(&gui));
}

/// 總覽與筆記頁的匯出、在 Finder 顯示備份資料夾（只讀，不寫 Kobo）
fn connect_overview(gui: &Rc<Gui>, globals: &AppState<'_>) {
    on!(gui, globals, on_export_reading_log, |gui| overview::export(&gui));
    on!(gui, globals, on_open_backups, |gui| overview::open_backups(&gui));
}

/// 書庫側欄的「管理書櫃」：新增、改名、刪除（各自確認、各自寫入）
fn connect_shelf_admin(gui: &Rc<Gui>, globals: &AppState<'_>) {
    on!(gui, globals, on_shelf_create, |gui, name: SharedString| shelf_admin::request(
        &gui,
        ShelfEdit::Create(name.into())
    ));
    on!(gui, globals, on_shelf_rename, |gui, from: SharedString, to: SharedString| shelf_admin::request(
        &gui,
        ShelfEdit::Rename { from: from.into(), to: to.into() }
    ));
    on!(gui, globals, on_shelf_delete, |gui, name: SharedString| shelf_admin::request(
        &gui,
        ShelfEdit::Delete(name.into())
    ));
}

/// 表格勾選清單的篩選：打開浮層、搜尋、勾或取消一個值、全選或全不選
fn connect_table_filters(gui: &Rc<Gui>, globals: &AppState<'_>) {
    on!(gui, globals, on_table_filter_open, |gui, key: SharedString| table::events::open_choices(&gui, &key));
    on!(gui, globals, on_table_filter_search, |gui, text: SharedString| table::events::search_choices(&gui, &text));
    on!(gui, globals, on_table_filter_choice, |gui, key: SharedString, value: SharedString, checked: bool| {
        table::events::change_choices(&gui, &key, Some(&value), checked);
    });
    on!(gui, globals, on_table_filter_all, |gui, key: SharedString, checked: bool| {
        table::events::change_choices(&gui, &key, None, checked);
    });
    on!(gui, globals, on_table_export, |gui| library::export_csv(&gui));
}

fn connect(gui: &Rc<Gui>, globals: &AppState<'_>) {
    on!(gui, globals, on_reload, |gui| request(&gui, Leave::Reload));
    on!(gui, globals, on_eject, |gui| request(&gui, Leave::Eject));
    on!(gui, globals, on_go_to_page, |gui, page: i32| request(&gui, Leave::Page(page)));
    connect_overview(gui, globals);
    connect_import(gui, globals);
    on!(gui, globals, on_library_set_view, |gui, key: SharedString| request(
        &gui,
        Leave::View(ShelfView::from_key(&key))
    ));
    on!(gui, globals, on_library_search_changed, |gui, query: SharedString| request(&gui, Leave::Search(query.into())));
    on!(gui, globals, on_library_pick, |gui, id: SharedString| request(&gui, Leave::Pick(id.into())));
    on!(gui, globals, on_library_toggle, |gui, id: SharedString| request(&gui, Leave::Toggle(id.into())));
    on!(gui, globals, on_library_select_visible, |gui, select: bool| request(&gui, Leave::SelectVisible(select)));
    on!(gui, globals, on_library_clear_filters, |gui| request(&gui, Leave::ClearFilters));
    on!(gui, globals, on_sidebar_select_tab, |gui, key: SharedString| library::select_tab(&gui, &key));
    on!(gui, globals, on_sidebar_shelf, |gui, operation: i32, shelf: SharedString| library::shelf_operation(
        &gui, operation, &shelf
    ));
    on!(gui, globals, on_sidebar_new_shelf, |gui, name: SharedString| library::new_shelf(&gui, &name));
    on!(gui, globals, on_sidebar_new_shelf_edited, |gui| library::new_shelf_edited(&gui));
    connect_shelf_admin(gui, globals);
    on!(gui, globals, on_table_sort, |gui, key: SharedString| table::events::sort(&gui, &key));
    on!(gui, globals, on_table_filter, |gui, key: SharedString, text: SharedString| {
        if let Some(column) = TableColumn::from_key(&key) {
            let filter = (!text.is_empty()).then(|| ColumnFilter::Text(text.into()));
            request(&gui, Leave::TableFilter(column, filter));
        }
    });
    on!(gui, globals, on_table_clear_filters, |gui| request(&gui, Leave::ClearFilters));
    connect_table_filters(gui, globals);
    on!(gui, globals, on_table_toggle_column, |gui, key: SharedString| table::events::toggle_column(&gui, &key));
    on!(gui, globals, on_table_move_column, |gui, key: SharedString, earlier: bool| table::events::move_column(
        &gui, &key, earlier
    ));
    on!(gui, globals, on_table_reset_columns, |gui| table::events::reset_columns(&gui));
    on!(gui, globals, on_table_move_column_to, |gui, key: SharedString, slot: i32| {
        table::events::move_column_to(&gui, &key, slot);
    });
    globals.set_drag_payload(drag_payload());
    on!(gui, globals, on_table_activate, |gui, id: SharedString| table::events::activate(&gui, &id));
    on!(gui, globals, on_sidebar_save, |gui| library::save(&gui));
    on!(gui, globals, on_sidebar_discard, |gui| library::discard(&gui));
    connect_tidy(gui, globals);
    on!(gui, globals, on_dialog_confirm, |gui| confirm_pending(&gui));
    on!(gui, globals, on_dialog_discard, |gui| discard_pending(&gui));
    on!(gui, globals, on_dialog_close, |gui| gui.close_dialog());
    on!(gui, globals, on_dialog_toggle_details, |gui| gui.toggle_details());
    // 背景工作完成不是使用者的操作，檢查模式中也要收尾
    let finisher = Rc::clone(gui);
    globals.on_background_finished(move || finisher.background_finished());
    connect_managed(gui, globals);
    connect_batch(gui, &gui.window().global::<BatchRename<'_>>());
    inspect::connect(gui);
    connect_meta(gui, &gui.window().global::<SidebarMeta<'_>>());
    connect_cover(gui, &gui.window().global::<SidebarCover<'_>>());
    connect_conf(gui, &gui.window().global::<DeviceConf<'_>>());
    connect_notes(gui, &gui.window().global::<Notes<'_>>());
    connect_import_info(gui, &gui.window().global::<ImportInfo<'_>>());
    connect_plato(gui, &gui.window().global::<PlatoLibrary<'_>>());
}

/// 匯入頁：清單與按鈕（右邊的書籍資料在 `connect_import_info`）
fn connect_import(gui: &Rc<Gui>, globals: &AppState<'_>) {
    on!(gui, globals, on_add_files, |gui| import::add_files(&gui));
    on!(gui, globals, on_remove_file, |gui, path: SharedString| import::remove_file(&gui, &path));
    on!(gui, globals, on_clear_files, |gui| import::clear_files(&gui));
    on!(gui, globals, on_toggle_file, |gui, path: SharedString| import::toggle_file(&gui, &path));
    on!(gui, globals, on_preview_import, |gui| import::prepare(&gui, false));
    on!(gui, globals, on_run_import, |gui| import::prepare(&gui, true));
}

fn connect_import_info(gui: &Rc<Gui>, globals: &ImportInfo<'_>) {
    on!(gui, globals, on_edited, |gui, key: SharedString, text: SharedString| import::edit_info(&gui, &key, &text));
    on!(gui, globals, on_add_shelf, |gui, name: SharedString| import::add_shelf(&gui, &name));
    on!(gui, globals, on_remove_shelf, |gui, name: SharedString| import::remove_shelf(&gui, &name));
    on!(gui, globals, on_choose_cover, |gui| import::choose_cover(&gui));
    on!(gui, globals, on_clear_cover, |gui| import::clear_cover(&gui));
}

fn connect_conf(gui: &Rc<Gui>, globals: &DeviceConf<'_>) {
    on!(gui, globals, on_edited, |gui, key: SharedString, text: SharedString| device_conf::edit(&gui, &key, &text));
    on!(gui, globals, on_discard, |gui| device_conf::discard(&gui));
    on!(gui, globals, on_write, |gui| device_conf::write(&gui));
}

fn connect_notes(gui: &Rc<Gui>, globals: &Notes<'_>) {
    use notes::actions;
    on!(gui, globals, on_pick_view, |gui, index: i32| actions::pick_view(&gui, index));
    on!(gui, globals, on_shelves_searched, |gui, text: SharedString| actions::search_shelves(&gui, &text));
    on!(gui, globals, on_shelf_toggled, |gui, shelf: SharedString, checked: bool| actions::toggle_shelf(
        &gui, &shelf, checked
    ));
    on!(gui, globals, on_all_shelves, |gui, checked: bool| actions::check_all_shelves(&gui, checked));
    on!(gui, globals, on_toggle_kind, |gui, key: SharedString| actions::toggle_kind(&gui, &key));
    on!(gui, globals, on_search_changed, |gui, text: SharedString| actions::search(&gui, &text));
    on!(gui, globals, on_export, |gui, format: i32| actions::export(&gui, format));
    on!(gui, globals, on_export_book, |gui, format: i32| actions::export_book(&gui, format));
    on!(gui, globals, on_export_markup_png, |gui, index: i32| notes::markups::export_page_png(&gui, index));
    on!(gui, globals, on_export_markups_png, |gui| notes::markups::export_pngs_filtered(&gui));
    on!(gui, globals, on_export_markups_pdf, |gui| notes::markups::export_pdf_filtered(&gui));
    on!(gui, globals, on_export_book_markups_pdf, |gui| notes::markups::export_pdf_book(&gui));
    on!(gui, globals, on_toggle_checked, |gui, id: SharedString, book: bool| actions::toggle_checked(
        &gui,
        scope(book),
        &id
    ));
    on!(gui, globals, on_toggle_all, |gui, book: bool| actions::toggle_all(&gui, scope(book)));
    on!(gui, globals, on_delete_checked, |gui, book: bool| actions::delete_checked(&gui, scope(book)));
    on!(gui, globals, on_delete_note, |gui, id: SharedString| actions::delete_note(&gui, &id));
    on!(gui, globals, on_delete_word, |gui, word: SharedString| actions::delete_word(&gui, &word));
}

/// 筆記的勾選：書庫側欄（true）或筆記頁
const fn scope(book: bool) -> notes::deleting::Scope {
    if book { notes::deleting::Scope::Book } else { notes::deleting::Scope::Page }
}

fn connect_meta(gui: &Rc<Gui>, globals: &SidebarMeta<'_>) {
    on!(gui, globals, on_edited, |gui, key: SharedString, text: SharedString| library::edit_field(&gui, &key, &text));
    on!(gui, globals, on_read_action, |gui, index: i32| library::read_action(&gui, index));
    on!(gui, globals, on_batch_mode, |gui, key: SharedString, mode: i32| library::edit_batch(
        &gui,
        &key,
        BatchMode::from_index(mode),
        None
    ));
    on!(gui, globals, on_batch_edited, |gui, key: SharedString, text: SharedString| library::edit_batch(
        &gui,
        &key,
        BatchMode::Set,
        Some(&text)
    ));
}

/// 清單內拖曳排序的內容：.slint 裡建不了 `data-transfer`，給一個固定的值（放下時看的是「從第幾列拖來」，不讀內容）
fn drag_payload() -> DataTransfer {
    let mut payload = DataTransfer::default();
    payload.set_plain_text(SharedString::from(DRAG_PAYLOAD_TEXT));
    payload
}

/// 拖曳內容的文字（只為了讓拖曳成立；拖到別的程式時就是這段字）
const DRAG_PAYLOAD_TEXT: &str = "Kobo 管理：清單排序";

fn connect_batch(gui: &Rc<Gui>, globals: &BatchRename<'_>) {
    use batch_rename::actions;
    on!(gui, globals, on_changed, |gui| actions::changed(&gui));
    on!(gui, globals, on_move_book, |gui, index: i32, offset: i32| actions::move_book(&gui, index, offset));
    on!(gui, globals, on_move_book_to, |gui, from: i32, slot: i32| actions::move_book_to(&gui, from, slot));
    globals.set_drag_payload(drag_payload());
    on!(gui, globals, on_reset_order, |gui| actions::reset_order(&gui));
    on!(gui, globals, on_apply, |gui| actions::apply(&gui));
    on!(gui, globals, on_save_table, |gui| actions::save_table(&gui));
}

fn connect_cover(gui: &Rc<Gui>, globals: &SidebarCover<'_>) {
    use cover::actions;
    on!(gui, globals, on_choose, |gui| actions::choose(&gui));
    on!(gui, globals, on_clear, |gui| actions::clear(&gui));
    on!(gui, globals, on_apply, |gui| actions::apply(&gui));
    on!(gui, globals, on_restore, |gui| actions::restore(&gui));
    on!(gui, globals, on_set_rewrite_book, |gui, checked: bool| actions::set_rewrite_book(&gui, checked));
    on!(gui, globals, on_restore_book, |gui| actions::restore_book(&gui));
}

pub fn open_window(volume: &Path, tab: Tab) -> Outcome {
    let app = AppWindow::new().map_err(|error| Problem::Fatal(format!("無法開啟視窗：{error}")))?;
    let gui = Rc::new(Gui::new(app, volume.to_owned()));
    // 舊位置的視窗設定要先複製過來，讀設定才讀得到
    let migrated =
        Locations::current().map_err(|problem| problem.message().to_owned()).and_then(|places| migrate(&places));
    gui.load_settings();
    let globals = gui.globals();
    globals.set_page(page_index(tab));
    if let Some(sidebar) = sidebar_tab(tab) {
        gui.state.borrow_mut().sidebar_settings.set_tab(SidebarMode::Single, sidebar);
    }
    globals.set_encodings(string_model(TextEncoding::ALL.map(TextEncoding::name)));
    connect(&gui, &globals);
    finder_drop::connect(&gui);
    gui.reload();
    match migrated {
        Ok(lines) if lines.is_empty() => {}
        Ok(lines) => gui.show(DialogKind::Info, "備份與設定換了位置", lines),
        Err(reason) => gui.show_error(&format!("從舊位置複製檔案失敗\n{reason}\n舊的都還在，下次開啟時再試。")),
    }
    gui.report_settings_problem();
    gui.window().run().map_err(|error| Problem::Fatal(format!("視窗執行失敗：{error}")))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery};
    use slint::ComponentHandle as _;

    use super::{NavPage, Tab, page_index};
    use crate::gui::ui::{AppState, AppWindow, Pages};

    /// 導覽列的分頁（有滑鼠說明的 tab）由上而下的名稱與選了沒有；同一個分頁的元件會查到好幾次，只留一個
    fn nav_items(window: &AppWindow) -> Vec<(String, bool)> {
        let mut items: Vec<ElementHandle> = ElementQuery::from_root(window)
            .match_descendants()
            .match_predicate(|element| {
                element.accessible_role() == Some(AccessibleRole::Tab)
                    && element.accessible_description().is_some_and(|hint| !hint.is_empty())
            })
            .find_all();
        items.sort_by(|upper, lower| upper.absolute_position().y.total_cmp(&lower.absolute_position().y));
        let mut labels: Vec<(String, bool)> = items
            .iter()
            .map(|element| {
                let label = element.accessible_label().unwrap_or_default().to_string();
                (label, element.accessible_item_selected() == Some(true))
            })
            .collect();
        labels.dedup_by(|later, earlier| later.0 == earlier.0);
        labels
    }

    /// 頁碼就是導覽列由上而下的位置；`gui --tab` 的每個值開到對的分頁（舊的 rename、shelves 開到書庫）
    #[test]
    fn page_numbers_follow_the_nav_order_and_tabs() {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().expect("建立視窗");
        let labels: Vec<String> = nav_items(&window).into_iter().map(|(label, _)| label).collect();
        assert_eq!(labels, NavPage::ALL.map(NavPage::name), "導覽列由上而下就是 NavPage::ALL 的名稱");
        let state = window.global::<AppState<'_>>();
        let selected = || -> Vec<String> {
            nav_items(&window).into_iter().filter(|(_, selected)| *selected).map(|(label, _)| label).collect()
        };
        for (page, expected) in (0..).zip(NavPage::ALL.map(NavPage::name)) {
            state.set_page(page);
            assert_eq!(selected(), [expected], "第 {page} 頁");
        }
        let tabs = [
            (Tab::Overview, "總覽"),
            (Tab::Import, "匯入書籍"),
            (Tab::Library, "書庫"),
            (Tab::Rename, "書庫"),
            (Tab::Shelves, "書庫"),
            (Tab::Notes, "筆記"),
            (Tab::Plato, "Plato 書庫"),
            (Tab::Tidy, "整理"),
            (Tab::Fonts, "字型與螢幕保護"),
            (Tab::Settings, "裝置設定"),
        ];
        for (tab, expected) in tabs {
            state.set_page(page_index(tab));
            assert_eq!(selected(), [expected], "--tab {tab:?}");
        }
    }

    /// 可以不經 `on!` 直接接的入口：背景工作完成（檢查模式中也要收尾）
    /// 背景工作完成不是使用者操作；Finder 拖檔是 winit 的事件（不是 Slint callback），放開後的處理自己檢查檢查模式
    /// （`finder_drop::blocked`）
    const ALLOWED: [&str; 2] = ["globals.on_background_finished(", ".window().on_winit_window_event("];

    /// `src/gui/` 底下 .rs 的正式程式碼（測試模組之前、不含 tests.rs），檢查模式自己的 `inspect/` 除外
    fn sources(folder: &Path, found: &mut Vec<(String, String)>) {
        for entry in fs::read_dir(folder).expect("讀資料夾").map(|entry| entry.expect("讀項目").path()) {
            if entry.is_dir() && entry.file_name().is_some_and(|name| name != "inspect") {
                sources(&entry, found);
            } else if entry.extension().is_some_and(|extension| extension == "rs")
                && entry.file_name().is_some_and(|name| name != "tests.rs")
            {
                let relative = entry.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap_or(&entry).display().to_string();
                let text = fs::read_to_string(&entry).expect("讀檔");
                // 測試模組（檔尾的 `mod tests {`、獨立的 tests.rs）自己接 callback 驗證畫面，不算視窗的入口
                let production = text.split("#[cfg(test)]\nmod tests {").next().unwrap_or_default().to_owned();
                found.push((relative, production));
            }
        }
    }

    /// 新的視窗入口（`globals.on_x(…)`）沒經 `on!` 接時，檢查模式擋不住它
    #[test]
    fn callbacks_go_through_the_guard() {
        let mut found = Vec::new();
        sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gui"), &mut found);
        let pattern = [".", "on_"].concat();
        let direct: Vec<String> = found
            .iter()
            .flat_map(|(path, text)| text.lines().map(move |line| (path, line.trim())))
            .filter(|(_, line)| line.contains(&pattern) && !line.starts_with("//"))
            .filter(|(_, line)| !ALLOWED.iter().any(|allowed| line.contains(allowed)))
            .map(|(path, line)| format!("{path}：{line}"))
            .collect();
        assert!(direct.is_empty(), "直接接的入口（改用 on!）：\n{}", direct.join("\n"));
        // 另外定義的 on! 巨集（例：`globals.$method(…)`）不含字面的 `.on_`，上面掃不到；共用的只能有一個
        let definition = ["macro_rules! ", "on "].concat();
        let defined: Vec<&str> = found
            .iter()
            .filter(|(_, text)| text.lines().any(|line| line.trim().starts_with(&definition)))
            .map(|(path, _)| path.as_str())
            .collect();
        assert_eq!(defined, ["src/gui/mod.rs"], "on! 巨集只能有 src/gui/mod.rs 那一個");
    }

    /// 畫面的 `Pages`（ui/state.slint）跟 Rust 的 `NavPage` 是同一份頁碼
    #[test]
    fn slint_page_numbers_match_nav_page() {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().expect("建立視窗");
        let pages = window.global::<Pages<'_>>();
        let slint = [
            (NavPage::Overview, pages.get_overview()),
            (NavPage::Import, pages.get_import()),
            (NavPage::Library, pages.get_library()),
            (NavPage::Notes, pages.get_notes()),
            (NavPage::Tidy, pages.get_tidy()),
            (NavPage::Managed, pages.get_managed()),
            (NavPage::Settings, pages.get_settings()),
        ];
        for (page, number) in slint {
            assert_eq!(number, page.index(), "{page:?}");
        }
    }

    /// 總覽「可清除的殘留」的「前往整理」開到整理頁
    #[test]
    fn overview_go_to_tidy_opens_the_tidy_page() {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().expect("建立視窗");
        let state = window.global::<AppState<'_>>();
        state.set_connected(true);
        state.set_page(NavPage::Overview.index());
        let weak = window.as_weak();
        state.on_go_to_page(move |page| {
            weak.upgrade().expect("視窗還在").global::<AppState<'_>>().set_page(page);
        });
        let button = ElementHandle::find_by_accessible_label(&window, "前往整理").next().expect("找不到「前往整理」");
        button.invoke_accessible_default_action();
        assert_eq!(state.get_page(), NavPage::Tidy.index());
    }
}
