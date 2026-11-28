//! 檢查模式：點到的元件資訊複製到剪貼簿。
//!
//! 模式的開關與攔截在 `ui/components/inspector.slint`（最上層的 `InspectOverlay` 吃掉所有點擊與按鍵，
//! 底下的元件收不到，所以不會觸發任何動作）；這裡只依點擊座標找出元件、排成文字（`report`）、放進剪貼簿。
//! 元件的型別名稱與 id 來自 Slint 的除錯資訊（`build.rs` 一律開啟）。

mod mode;
mod report;

use std::io::Write as _;
use std::ops::ControlFlow;
use std::process::{Command, Stdio};
use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot as _};
use slint::{ComponentHandle, Model as _};

use super::pages::library::LIBRARY_PAGE;
use super::shell::Gui;
use super::ui::{AppState, AppWindow, Inspector};
use mode::SavedFocus;
pub use mode::is_active;
use report::{Context, Element, Rect, Role, chain_at, report_text};

/// 檢查模式的覆蓋層；元素樹裡它之後的都是它自己的子元素，不算在畫面上
const OVERLAY_TYPE: &str = "InspectOverlay";

/// macOS 內建的剪貼簿指令；寫完整路徑，不受 PATH 影響
const PBCOPY: &str = "/usr/bin/pbcopy";

const COPIED_NOTICE: &str = "已複製這個元件的資訊（含它上面的文字）";

pub fn connect(gui: &Rc<Gui>) {
    let saved = Rc::new(SavedFocus::default());
    let inspector = gui.window().global::<Inspector<'_>>();
    let (toggler, toggle_focus) = (Rc::clone(gui), Rc::clone(&saved));
    inspector.on_toggle(move || {
        if is_active(toggler.window()) {
            mode::leave(toggler.window(), &toggle_focus);
        } else {
            mode::enter(toggler.window(), &toggle_focus);
        }
    });
    let (canceller, cancel_focus) = (Rc::clone(gui), Rc::clone(&saved));
    inspector.on_cancel(move || mode::leave(canceller.window(), &cancel_focus));
    let picker = Rc::clone(gui);
    inspector.on_picked(move |x, y| pick(&picker, &saved, x, y));
}

/// 點了 (x, y)：離開檢查模式、複製資訊、顯示結果
fn pick(gui: &Gui, saved: &SavedFocus, x: f32, y: f32) {
    let text = describe(gui, x, y);
    mode::leave(gui.window(), saved);
    let inspector = gui.window().global::<Inspector<'_>>();
    let notice =
        copy_to_clipboard(&text).map_or_else(|reason| format!("複製失敗：{reason}"), |()| COPIED_NOTICE.to_owned());
    inspector.set_notice(notice.into());
}

fn describe(gui: &Gui, x: f32, y: f32) -> String {
    let window = gui.window();
    let mut context = window_context(window, x, y);
    context.selected = gui.state.borrow().selected.len();
    report_text(&context, &chain(window, x, y))
}

fn window_context(window: &AppWindow, x: f32, y: f32) -> Context {
    let state = window.global::<AppState<'_>>();
    let page = state.get_page();
    let tab_key = state.get_sidebar_tab();
    let sidebar_tab = (page == LIBRARY_PAGE && state.get_sidebar_mode() != 0)
        .then(|| state.get_sidebar_tabs().iter().find(|tab| tab.key == tab_key).map(|tab| tab.label.to_string()))
        .flatten();
    let size = window.window().size().to_logical(window.window().scale_factor());
    Context {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: option_env!("KOBO_GIT_COMMIT").map(str::to_owned),
        page,
        sidebar_tab,
        selected: 0,
        window_width: size.width,
        window_height: size.height,
        dark: window.global::<Inspector<'_>>().get_dark(),
        x,
        y,
    }
}

/// 點 (x, y) 上由外到內的元素
fn chain(window: &AppWindow, x: f32, y: f32) -> Vec<Element> {
    let handles = handles(window);
    let elements: Vec<Element> = handles.iter().map(element).collect();
    let is_ancestor = |outer: usize, inner: usize| {
        let (Some(outer), Some(inner)) = (handles.get(outer), elements.get(inner)) else { return false };
        is_descendant_of(outer, inner)
    };
    chain_at(&elements, x, y, is_ancestor)
}

/// 整棵元素樹（前序），到檢查模式的覆蓋層為止
fn handles(window: &AppWindow) -> Vec<ElementHandle> {
    let mut found = Vec::new();
    window.root_element().visit_descendants(|handle| {
        if handle.type_name().is_some_and(|name| name == OVERLAY_TYPE) {
            return ControlFlow::Break(());
        }
        found.push(handle);
        ControlFlow::Continue(())
    });
    found
}

/// `wanted` 是不是 `outer` 底下的元素；`ElementHandle` 不能比較，用位置、大小與其他屬性都相同來認
fn is_descendant_of(outer: &ElementHandle, wanted: &Element) -> bool {
    outer
        .visit_descendants(|handle| {
            if rect(&handle) == wanted.rect && element(&handle) == *wanted {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .is_some()
}

fn rect(handle: &ElementHandle) -> Rect {
    let (position, size) = (handle.absolute_position(), handle.size());
    Rect { x: position.x, y: position.y, width: size.width, height: size.height }
}

fn element(handle: &ElementHandle) -> Element {
    Element {
        type_name: handle.type_name().map_or_default(String::from),
        id: handle.id().map_or_default(String::from),
        role: handle.accessible_role().map_or(Role::Other, role),
        label: handle.accessible_label().map(String::from),
        value: handle.accessible_value().map(String::from),
        enabled: handle.accessible_enabled(),
        rect: rect(handle),
    }
}

const fn role(role: AccessibleRole) -> Role {
    match role {
        AccessibleRole::Button => Role::Control("按鈕"),
        AccessibleRole::Checkbox => Role::Control("勾選框"),
        AccessibleRole::Combobox => Role::Control("下拉選單"),
        AccessibleRole::Slider => Role::Control("滑桿"),
        AccessibleRole::Spinbox => Role::Control("數字框"),
        AccessibleRole::Tab => Role::Control("分頁"),
        AccessibleRole::TextInput => Role::Control("輸入框"),
        AccessibleRole::Switch => Role::Control("開關"),
        AccessibleRole::ListItem => Role::Control("清單項目"),
        AccessibleRole::RadioButton => Role::Control("單選按鈕"),
        AccessibleRole::Text => Role::Text,
        AccessibleRole::Image => Role::Image,
        AccessibleRole::None
        | AccessibleRole::Groupbox
        | AccessibleRole::List
        | AccessibleRole::TabList
        | AccessibleRole::TabPanel
        | AccessibleRole::Table
        | AccessibleRole::Tree
        | AccessibleRole::ProgressIndicator
        | AccessibleRole::RadioGroup
        | AccessibleRole::WindowTitleBar
        | AccessibleRole::Banner
        | AccessibleRole::Complementary
        | AccessibleRole::ContentInfo
        | AccessibleRole::Form
        | AccessibleRole::Main
        | AccessibleRole::Navigation
        | AccessibleRole::Region
        | AccessibleRole::Search
        | _ => Role::Other,
    }
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    let mut child =
        Command::new(PBCOPY).stdin(Stdio::piped()).spawn().map_err(|error| format!("無法執行 {PBCOPY}：{error}"))?;
    child
        .stdin
        .take()
        .ok_or_else(|| format!("{PBCOPY} 沒有輸入管道"))?
        .write_all(text.as_bytes())
        .map_err(|error| format!("寫入 {PBCOPY} 失敗：{error}"))?;
    let status = child.wait().map_err(|error| format!("等待 {PBCOPY} 失敗：{error}"))?;
    if status.success() { Ok(()) } else { Err(format!("{PBCOPY} 結束碼 {status}")) }
}

/// 用 Slint 的測試後端點真的視窗：檢查模式中按鈕不會收到點擊
#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use i_slint_backend_testing::ElementHandle;
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::{ComponentHandle, LogicalSize, SharedString};

    use super::{chain, window_context};
    use crate::gui::ui::{AppState, AppWindow, DialogKind, Inspector};

    fn button(window: &AppWindow, label: &str) -> ElementHandle {
        ElementHandle::find_by_accessible_label(window, label)
            .find(|element| element.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
            .unwrap_or_else(|| panic!("找不到「{label}」按鈕"))
    }

    #[test]
    fn clicks_in_inspect_mode_never_reach_the_buttons_and_report_the_point() {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().expect("建立視窗");
        window.window().set_size(LogicalSize::new(1080.0, 760.0));
        let state = window.global::<AppState<'_>>();
        let inspector = window.global::<Inspector<'_>>();
        let actions = Rc::new(RefCell::new(Vec::new()));
        let recorder = |name: &'static str| {
            let log = Rc::clone(&actions);
            move || log.borrow_mut().push(name)
        };
        state.on_reload(recorder("reload"));
        state.on_dialog_confirm(recorder("dialog-confirm"));
        let page_log = recorder("go-to-page");
        state.on_go_to_page(move |_| page_log());
        let picked = Rc::new(Cell::new(None));
        let picked_log = Rc::clone(&picked);
        inspector.on_picked(move |x, y| picked_log.set(Some((x, y))));

        // 對照：一般模式點「重新讀取」會觸發
        button(&window, "重新讀取").mock_single_click(PointerEventButton::Left);
        assert_eq!(*actions.borrow(), ["reload"]);
        actions.borrow_mut().clear();

        // 檢查模式：側欄按鈕、導覽分頁、對話框的確認按鈕都收不到，改成回報座標
        state.set_dialog_visible(true);
        state.set_dialog_kind(DialogKind::Confirm);
        state.set_dialog_confirm_text(SharedString::from("儲存"));
        for label in ["重新讀取", "儲存"] {
            inspector.set_active(true);
            let target = button(&window, label);
            target.mock_single_click(PointerEventButton::Left);
            let (x, y) = picked.take().unwrap_or_else(|| panic!("點「{label}」沒有回報座標"));
            let (position, size) = (target.absolute_position(), target.size());
            assert!(
                x >= position.x && x <= position.x + size.width && y >= position.y && y <= position.y + size.height,
                "「{label}」回報的座標 ({x}, {y}) 不在按鈕上"
            );
        }
        state.set_dialog_visible(false);
        let tab = ElementHandle::find_by_accessible_label(&window, "書庫").next().expect("找不到書庫分頁");
        tab.mock_single_click(PointerEventButton::Left);
        assert!(actions.borrow().is_empty(), "檢查模式中觸發了 {:?}", actions.borrow());
        assert!(picked.take().is_some());

        // Esc 要求離開；模式中按 Enter、空白鍵也不會觸發什麼
        let cancelled = Rc::new(Cell::new(false));
        let cancel_log = Rc::clone(&cancelled);
        inspector.on_cancel(move || cancel_log.set(true));
        for key in [Key::Return, Key::Space, Key::Escape] {
            let text = SharedString::from(key);
            window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.window().dispatch_event(WindowEvent::KeyReleased { text });
        }
        assert!(cancelled.get(), "Esc 沒有要求離開");
        assert!(actions.borrow().is_empty(), "按鍵觸發了 {:?}", actions.borrow());
    }

    #[test]
    fn the_point_is_traced_back_through_the_real_element_tree() {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().expect("建立視窗");
        window.window().set_size(LogicalSize::new(1080.0, 760.0));
        window.global::<Inspector<'_>>().set_active(true);
        let target = button(&window, "重新讀取");
        let (x, y) = (target.absolute_position().x + 10.0, target.absolute_position().y + 10.0);
        let text = super::report_text(&window_context(&window, x, y), &chain(&window, x, y));
        assert!(
            text.contains(
                "元件：ActionButton（按鈕）\n路徑：AppWindow > Sidebar > ActionButton\n文字：重新讀取\n狀態：可用\n"
            ),
            "{text}"
        );
        assert!(text.contains("頁面：總覽／沒有選書\n"), "{text}");
        assert!(text.ends_with("視窗：1080 × 760，淺色"), "{text}");
    }
}
