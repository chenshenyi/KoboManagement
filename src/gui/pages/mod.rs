//! 各頁的事件處理（自由函式，接 `&Gui`），以及按下確認後執行對應的待辦動作。

pub mod device_conf;
pub mod eject;
pub mod import;
pub mod import_meta;
pub mod library;
pub mod managed;
pub mod overview;
pub mod plato;
pub mod tidy;

use std::rc::Rc;

use super::batch_rename;
use super::cover;
use super::notes;
use super::shell::{Gui, Pending};

/// 寫入成功後的提醒（安全退出 USB）
const WRITTEN_NOTICE: &str = "退出 USB 後即可在 Kobo 上看到。";

pub fn confirm_pending(gui: &Rc<Gui>) {
    match gui.take_pending() {
        Some(Pending::Import { plan, encoding }) => import::execute(gui, plan, encoding),
        Some(Pending::Save { database, library, changes }) => {
            library::apply(gui, &database, &library, &changes);
        }
        Some(Pending::Leave(leave)) => library::leave::save_and_leave(gui, leave),
        Some(Pending::LeaveConf(leave)) => library::leave::discard_conf_and_leave(gui, leave),
        Some(Pending::ResetSettings) => gui.reset_settings(),
        Some(Pending::BatchRename { database, plan, allow_duplicates }) => {
            batch_rename::actions::execute(gui, &database, plan, allow_duplicates);
        }
        Some(Pending::SaveBatchTable) => batch_rename::actions::save_table(gui),
        Some(Pending::CoverSet { plan }) => cover::actions::execute(gui, *plan),
        Some(Pending::CoverRestore { plan }) => cover::actions::execute_restore(gui, plan),
        Some(Pending::BookRestore { plan }) => cover::actions::execute_book_restore(gui, plan),
        Some(Pending::Shelve { database, plan }) => tidy::apply_shelve(gui, &database, &plan),
        Some(Pending::Clean { database, plan }) => tidy::apply_clean_in_background(gui, database, plan),
        Some(Pending::ForgetImports { content_ids }) => tidy::apply_clear_pending(gui, &content_ids),
        Some(Pending::ManagedAdd { plan }) => managed::apply_add_plan(gui, &plan),
        Some(Pending::ManagedRemove { plan }) => managed::apply_remove_plan(gui, &plan),
        Some(Pending::ScreensaverRename { plan }) => managed::apply_rename_plan(gui, &plan),
        Some(Pending::Eject) => eject::run(gui),
        Some(Pending::ConfWarning { plan }) => device_conf::confirm_warning(gui, plan),
        Some(Pending::ConfWrite { plan }) => device_conf::apply(gui, &plan),
        Some(Pending::ShelfAdmin { database, admin }) => library::shelf_admin::apply(gui, &database, &admin),
        Some(Pending::PlatoOptimize { library, plan }) => plato::apply_optimize(gui, library, plan),
        Some(Pending::PlatoDelete { library, plan }) => plato::apply_delete(gui, &library, &plan),
        Some(Pending::DeleteNotes { database, deletion }) => {
            notes::actions::apply_deletion_confirmed(gui, &database, &deletion);
        }
        None => {}
    }
}

/// 對話框的「放棄修改」（只有離開前的提示有這個按鈕）
pub fn discard_pending(gui: &Rc<Gui>) {
    if let Some(Pending::Leave(leave)) = gui.take_pending() {
        library::leave::discard_and_leave(gui, leave);
    }
}

/// 版面測試：Slint 的測試後端是單執行緒的（`init_no_event_loop`），各頁的版面檢查都放在同一個測試
#[cfg(test)]
mod tests {
    use i_slint_backend_testing::{ElementHandle, ElementQuery};
    use slint::{ComponentHandle, LogicalSize, SharedString};

    use std::collections::{BTreeSet, HashSet};

    use super::library;
    use crate::fixtures::{NOVEL_EPUB, make_library};
    use crate::gui::nav::NavPage;
    use crate::gui::sidebar::meta::Metadata;
    use crate::gui::table::TableState;
    use crate::gui::table::columns::{ColumnLayout, ColumnSetting, TableColumn};
    use crate::gui::table::events::refresh_table;
    use crate::gui::ui::{AppState, AppWindow, NoteRow, Notes, PlatoBookRow, PlatoLibrary, SidebarTabItem};
    use crate::gui::view::{model, string_model};
    use crate::import::converters::TextEncoding;

    /// 書庫頁的表格：一本書、全部欄位都顯示
    fn show_every_table_column(state: &AppState<'_>) {
        let layout = ColumnLayout {
            columns: TableColumn::ALL.map(|column| ColumnSetting { column, visible: true }).to_vec(),
            sort: None,
        };
        let table = TableState { layout, ..TableState::default() };
        let library = make_library(&[NOVEL_EPUB], &[], &[]);
        let candidates = HashSet::from([NOVEL_EPUB]);
        refresh_table(&table, &BTreeSet::new(), Some(&library), &Metadata::default(), &candidates, state);
    }

    /// 最小視窗（app.slint 的 min-width／min-height）與預設大小
    const SIZES: [(f32, f32); 2] = [(860.0, 620.0), (1080.0, 760.0)];

    /// 頁面內距（28px，視窗矮時 18px）
    const PAGE_PADDING: f32 = 28.5;

    /// 表格一列的高度（`book_table.slint`）
    const TABLE_ROW_HEIGHT: f32 = 34.0;
    const LIBRARY_SEARCH: &str = "搜尋檔名或標題";
    const LIBRARY_SIDEBAR: &str = "書庫側欄";

    /// 這個無障礙標籤的元件右緣；拿來量的元件都靠頁面最右邊
    fn right_edge(window: &AppWindow, label: &str) -> f32 {
        let element = ElementHandle::find_by_accessible_label(window, label)
            .next()
            .unwrap_or_else(|| panic!("找不到「{label}」"));
        element.absolute_position().x + element.size().width
    }

    /// 量頁面內容右緣的方法
    type Edge = fn(&AppWindow) -> f32;

    /// 書庫頁的搜尋框右緣（跟書單一樣寬，不伸到側欄上方）
    fn search_edge(window: &AppWindow) -> f32 {
        let field = text_field(window, LIBRARY_SEARCH);
        field.absolute_position().x + field.size().width
    }

    /// 這個提示文字的輸入框
    fn text_field(window: &AppWindow, placeholder: &'static str) -> ElementHandle {
        ElementQuery::from_root(window)
            .match_descendants()
            .match_predicate(move |element| {
                element.accessible_placeholder_text().is_some_and(|text| text == placeholder)
            })
            .find_first()
            .unwrap_or_else(|| panic!("找不到「{placeholder}」輸入框"))
    }

    /// 開在第 `page` 頁的視窗：接上或沒接
    fn page_window(page: i32, (width, height): (f32, f32), connected: bool) -> AppWindow {
        let window = AppWindow::new().expect("建立視窗");
        window.window().set_size(LogicalSize::new(width, height));
        let state = window.global::<AppState<'_>>();
        state.set_page(page);
        // 跟 open_window 一樣填入編碼選項，匯入頁的下拉選單才跟實際 app 同寬
        state.set_encodings(string_model(TextEncoding::ALL.map(TextEncoding::name)));
        // 書庫頁的側欄選了一本、停在書櫃分頁
        state.set_sidebar_mode(1);
        state.set_sidebar_tab(SharedString::from("shelves"));
        state.set_sidebar_tabs(model(vec![SidebarTabItem {
            key: SharedString::from("shelves"),
            label: SharedString::from("書櫃"),
            dirty: false,
        }]));
        if connected {
            state.set_connected(true);
        }
        window
    }

    /// 書庫頁：側欄從頁面頂端到底部；搜尋框只到書單的右緣，不伸到側欄上方
    #[test]
    fn library_sidebar_spans_the_page_height() {
        i_slint_backend_testing::init_no_event_loop();
        for size in SIZES {
            let window = page_window(library::LIBRARY_PAGE, size, true);
            let sidebar = ElementHandle::find_by_accessible_label(&window, LIBRARY_SIDEBAR).next().expect("找不到側欄");
            let (top, left) = (sidebar.absolute_position().y, sidebar.absolute_position().x);
            let case = format!("{size:?}");
            // 測試後端的選單列佔在視窗上方（macOS 上是系統選單列），所以比的是搜尋框：側欄比它高出頁面的上邊距
            let field = text_field(&window, LIBRARY_SEARCH);
            let search_top = field.absolute_position().y;
            assert!(top + 14.0 <= search_top, "{case}：側欄上緣 {top}、搜尋框上緣 {search_top}");
            let bottom = top + sidebar.size().height;
            assert!((bottom - size.1).abs() < 0.5, "{case}：側欄下緣 {bottom}");
            let search = search_edge(&window);
            assert!(search <= left, "{case}：搜尋框右緣 {search}、側欄左緣 {left}");
        }
    }

    /// 匯入頁：txt 編碼的下拉選單跟「加入檔案…」在同一列
    #[test]
    fn import_encoding_sits_beside_add_files() {
        i_slint_backend_testing::init_no_event_loop();
        let window = page_window(NavPage::Import.index(), SIZES[0], true);
        let middle = |label: &str| {
            let element = ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("找不到「{label}」"));
            element.absolute_position().y + element.size().height / 2.0
        };
        let (encoding, add) = (middle("txt 編碼"), middle("加入檔案…"));
        assert!((encoding - add).abs() < 2.0, "編碼 {encoding}、加入檔案 {add}");
    }

    /// 接上與沒接 Kobo 時頁面一樣寬（Slint 1.19 空的 `FlexboxLayout` 最大寬度是 0，曾把整頁壓到約 270px 寬）
    #[test]
    fn pages_fill_window_connected_or_not() {
        i_slint_backend_testing::init_no_event_loop();
        // （頁碼, 頁面內容的右緣）：書庫頁的側欄貼著視窗右緣、匯入頁的「匯入」在最下排最右邊
        let pages: [(i32, Edge); 2] = [
            (library::LIBRARY_PAGE, |window| right_edge(window, LIBRARY_SIDEBAR)),
            (NavPage::Import.index(), |window| right_edge(window, "匯入")),
        ];
        for (page, page_edge) in pages {
            for size in SIZES {
                let full_edge = page_edge(&page_window(page, size, true));
                let edge = page_edge(&page_window(page, size, false));
                let case = format!("第 {page} 頁 {size:?}");
                assert!((full_edge - edge).abs() < 0.5, "{case}：接上 {full_edge}、沒接 {edge}");
                assert!(size.0 - edge <= PAGE_PADDING, "{case}：右緣 {edge}");
            }
        }
        // 表格顯示全部欄位時，最小視窗下欄位一起縮小，不把頁面撐寬；最後一欄的篩選框也在頁面內
        for size in SIZES {
            let window = page_window(library::LIBRARY_PAGE, size, true);
            let without_table = search_edge(&window);
            show_every_table_column(&window.global::<AppState<'_>>());
            let case = format!("表格全部欄位 {size:?}");
            let edge = search_edge(&window);
            assert!((edge - without_table).abs() < 0.5, "{case}：沒有表格 {without_table}、有表格 {edge}");
            let last_filter = right_edge(&window, "篩選資料夾");
            assert!(last_filter <= edge, "{case}：最後一欄的篩選框右緣 {last_filter}");
            // 表格的列區（篩選框底下到頁面底部）：預設大小至少放得下 12 列，最小視窗至少 5 列
            let filter = ElementHandle::find_by_accessible_label(&window, "篩選標題").next().expect("找不到篩選框");
            let rows_top = filter.absolute_position().y + filter.size().height;
            let rows_height = size.1 - PAGE_PADDING - rows_top;
            let wanted = if size == SIZES[1] { 12.0 } else { 5.0 };
            // 預設的欄位、預設大小：書名欄拿到剩下的寬度，至少 150（下限 160 扣掉換算誤差）
            let defaults = TableState::default();
            let library = make_library(&[NOVEL_EPUB], &[], &[]);
            refresh_table(
                &defaults,
                &BTreeSet::new(),
                Some(&library),
                &Metadata::default(),
                &HashSet::from([NOVEL_EPUB]),
                &window.global::<AppState<'_>>(),
            );
            let title = ElementHandle::find_by_accessible_label(&window, "標題").next().expect("找不到書名欄");
            // 最小視窗放不下所有欄位的寬度：書名欄至少拿一半的可用寬度（其餘欄縮小）
            let wanted_title = if size == SIZES[1] { 150.0 } else { 90.0 };
            assert!(title.size().width >= wanted_title, "{case}：書名欄只有 {}", title.size().width);
            assert!(rows_height >= wanted * TABLE_ROW_HEIGHT, "{case}：列區高 {rows_height}，放不下 {wanted} 列");
        }
    }

    /// 筆記頁：勾選列（全選、刪除勾選的）與每則的「刪除…」都在視窗內；書城書的卡片寫出不能刪的原因、沒有「刪除…」
    #[test]
    fn notes_delete_controls_fit_the_window() {
        i_slint_backend_testing::init_no_event_loop();
        let row = |id: &str, locked: &str| NoteRow {
            id: SharedString::from(id),
            locked: SharedString::from(locked),
            checked: true,
            book: SharedString::from("很長很長的書名".repeat(6)),
            kind: SharedString::from("畫線"),
            location: SharedString::from("第二章 星港，章節 25%"),
            text: SharedString::from("港口的燈一盞盞亮起，像是替遠行的人送別。".repeat(4)),
            note: SharedString::new(),
            created: SharedString::from("2026-03-01 10:00"),
        };
        for size in SIZES {
            let window = page_window(NavPage::Notes.index(), size, true);
            let notes = window.global::<Notes<'_>>();
            notes.set_notes(model(vec![row("bookmark-1", ""), row("bookmark-6", "書城書的標註會跟帳號同步，不刪")]));
            notes.set_checked_count(2);
            let case = format!("{size:?}");
            for label in ["全選目前篩選", "刪除勾選的 2 則…", "刪除…"] {
                let edge = right_edge(&window, label);
                assert!(edge <= size.0 - PAGE_PADDING + 1.0, "{case}：「{label}」右緣 {edge}");
            }
            // 書城書那則沒有「刪除…」、寫出原因：兩則都能刪時「刪除…」比較多
            let buttons = || ElementHandle::find_by_accessible_label(&window, "刪除…").count();
            let one_deletable = buttons();
            let reason = ElementHandle::find_by_accessible_label(&window, "書城書的標註會跟帳號同步，不刪").next();
            assert!(reason.is_some(), "{case}：書城書的卡片應寫出不能刪的原因");
            notes.set_notes(model(vec![row("bookmark-1", ""), row("bookmark-2", "")]));
            assert!(buttons() > one_deletable, "{case}：書城書不應有「刪除…」（{one_deletable}／{}）", buttons());
        }
    }

    /// Plato 書庫頁：書名很長時，勾選與最佳化、刪除的按鈕仍在視窗內，每列的格式標記也在
    #[test]
    fn plato_library_controls_fit_the_window() {
        i_slint_backend_testing::init_no_event_loop();
        let row = |id: &str, kind: &str| PlatoBookRow {
            id: SharedString::from(id),
            title: SharedString::from("很長很長的書名".repeat(8)),
            detail: SharedString::from("作者 · Books/很長的資料夾名稱/很長的檔名.pdf"),
            kind: SharedString::from(kind),
            size: SharedString::from("12.3 MB"),
            status: SharedString::from("閱讀中 42%"),
            pdf: kind == "PDF",
            selected: true,
        };
        for size in SIZES {
            let window = page_window(NavPage::Plato.index(), size, true);
            let library = window.global::<PlatoLibrary<'_>>();
            library.set_available(true);
            library.set_summary(SharedString::from("2 本，PDF 1 本"));
            library.set_rows(model(vec![row("A", "PDF"), row("B", "EPUB")]));
            library.set_selected_count(2);
            library.set_selected_pdf_count(1);
            let case = format!("{size:?}");
            for label in ["選取所有 PDF", "刪除…", "最佳化 1 個 PDF…", "EPUB"] {
                let edge = right_edge(&window, label);
                assert!(edge <= size.0 - PAGE_PADDING + 1.0, "{case}：「{label}」右緣 {edge}");
            }
        }
    }
}
