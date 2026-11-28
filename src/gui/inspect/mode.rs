//! 檢查模式的進出：進入前關掉所有彈出層、記住焦點，離開後把焦點還給原本的元件。
//!
//! 彈出層（下拉選單、右鍵選單、表格的篩選浮層）畫在整個視窗之上、覆蓋層蓋不住，所以進入時先全部關掉。
//! 這兩件事 Slint 沒有公開的 API，用的是 `i_slint_core` 的 `WindowInner`（版本固定，見 Cargo.toml）。

use std::cell::RefCell;
use std::fmt;

use i_slint_core::input::FocusReason;
use i_slint_core::item_tree::{ItemRc, ItemWeak};
use i_slint_core::window::WindowInner;
use slint::ComponentHandle;

use super::super::ui::{AppWindow, Inspector};

/// 進入檢查模式前有焦點的元件
#[derive(Default)]
pub struct SavedFocus(RefCell<ItemWeak>);

impl fmt::Debug for SavedFocus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SavedFocus")
    }
}

/// 檢查模式開著；寫入與改草稿的入口開著時不動作
pub fn is_active(window: &AppWindow) -> bool {
    window.global::<Inspector<'_>>().get_active()
}

/// 進入：關掉彈出層、記住焦點，再蓋上覆蓋層（覆蓋層會拿走焦點來攔按鍵）
pub fn enter(window: &AppWindow, saved: &SavedFocus) {
    let inner = WindowInner::from_pub(window.window());
    inner.close_all_popups();
    *saved.0.borrow_mut() = inner.focus_item.borrow().clone();
    window.global::<Inspector<'_>>().set_active(true);
}

/// 離開：拿掉覆蓋層，焦點還給進入前的元件（它還在畫面上才還）
pub fn leave(window: &AppWindow, saved: &SavedFocus) {
    window.global::<Inspector<'_>>().set_active(false);
    let previous = saved.0.take().upgrade();
    if let Some(item) = previous.filter(ItemRc::is_visible) {
        WindowInner::from_pub(window.window()).set_focus_item(&item, true, FocusReason::Programmatic);
    }
}

/// 用 Slint 的測試後端開真的視窗
#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::rc::Rc;

    use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery};
    use slint::platform::{PointerEventButton, WindowEvent};
    use slint::{ComponentHandle, LogicalSize, SharedString};

    use super::{SavedFocus, enter, leave};
    use crate::fixtures::{NOVEL_EPUB, make_library, make_record};
    use crate::gui::connect;
    use crate::gui::nav::NavPage;
    use crate::gui::shell::{Gui, Pending};
    use crate::gui::sidebar::Draft;
    use crate::gui::sidebar::meta::Metadata;
    use crate::gui::ui::{AppState, AppWindow, ImportInfo, Inspector, SidebarMeta};
    use crate::gui::view::string_model;
    use crate::import::converters::TextEncoding;

    /// 匯入頁：有編碼下拉選單；右邊選了一本書，有書籍資料的輸入框
    fn import_page() -> AppWindow {
        let window = AppWindow::new().expect("建立視窗");
        window.window().set_size(LogicalSize::new(1080.0, 760.0));
        let state = window.global::<AppState<'_>>();
        state.set_page(NavPage::Import.index());
        state.set_encodings(string_model(TextEncoding::ALL.map(TextEncoding::name)));
        window.global::<ImportInfo<'_>>().set_count(1);
        window
    }

    fn first_with_role(window: &AppWindow, role: AccessibleRole) -> ElementHandle {
        ElementQuery::from_root(window)
            .match_descendants()
            .match_accessible_role(role)
            .find_first()
            .unwrap_or_else(|| panic!("找不到 {role:?}"))
    }

    fn type_key(window: &AppWindow, text: &str) {
        let text = SharedString::from(text);
        window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.window().dispatch_event(WindowEvent::KeyReleased { text });
    }

    #[test]
    fn entering_closes_popups_and_leaving_gives_the_focus_back() {
        i_slint_backend_testing::init_no_event_loop();
        let window = import_page();
        let saved = SavedFocus::default();
        // 下拉選單打開時，選項（最後一個編碼）多出現在彈出層裡；進入檢查模式後彈出層關掉
        let option = TextEncoding::ALL.map(TextEncoding::name).into_iter().last().expect("有編碼");
        let count = || ElementHandle::find_by_accessible_label(&window, option).count();
        let closed = count();
        first_with_role(&window, AccessibleRole::Combobox).mock_single_click(PointerEventButton::Left);
        assert!(count() > closed, "下拉選單沒有打開");
        enter(&window, &saved);
        assert_eq!(count(), closed, "進入檢查模式後下拉選單還開著");
        leave(&window, &saved);

        // 輸入框有焦點時進出檢查模式：模式中打字進不去，離開後焦點回到輸入框
        let field = first_with_role(&window, AccessibleRole::TextInput);
        field.mock_single_click(PointerEventButton::Left);
        enter(&window, &saved);
        type_key(&window, "甲");
        leave(&window, &saved);
        type_key(&window, "乙");
        let value = field.accessible_value().unwrap_or_default();
        assert!(!value.contains('甲'), "檢查模式中打的字進了輸入框：{value}");
        assert!(value.contains('乙'), "離開後焦點沒有回到輸入框：{value}");
    }

    #[test]
    fn write_entries_do_nothing_while_inspecting() {
        i_slint_backend_testing::init_no_event_loop();
        let gui = Rc::new(Gui::new(AppWindow::new().expect("建立視窗"), PathBuf::new()));
        {
            let mut state = gui.state.borrow_mut();
            state.library = Some((PathBuf::new(), make_library(&[NOVEL_EPUB], &[], &[])));
            state.metadata = Metadata::new(vec![make_record(NOVEL_EPUB, &[])], BTreeMap::new());
            state.selected.insert(NOVEL_EPUB.to_owned());
        }
        connect(&gui, &gui.globals());
        for inspecting in [true, false] {
            gui.window().global::<Inspector<'_>>().set_active(inspecting);
            gui.state.borrow_mut().pending = Some(Pending::ResetSettings);
            // 確認對話框的確認、側欄改欄位（草稿）
            gui.globals().invoke_dialog_confirm();
            gui.window().global::<SidebarMeta<'_>>().invoke_edited("author".into(), "新作者".into());
            let state = gui.state.borrow();
            assert_eq!(state.pending.is_some(), inspecting, "檢查模式 {inspecting}：確認");
            assert_eq!(state.draft == Draft::default(), inspecting, "檢查模式 {inspecting}：草稿");
        }
    }
}
