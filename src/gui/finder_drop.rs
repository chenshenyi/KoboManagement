//! 從 Finder 把檔案拖進視窗。
//!
//! Slint 1.19 沒有把 winit 的 `DroppedFile`／`HoveredFile` 交給 `.slint`，只能經 `unstable-winit-030` feature 的
//! `WinitWindowAccessor::on_winit_window_event` 拿到。這個 feature 的 API 不保證穩定（Slint 小版本也可能改名或拿掉），
//! 所以 winit 的用法只在這個檔案（`connect`）；升級 Slint 編不過時只要改這裡，修不動可以整段拿掉，「加入…」按鈕照常可用。
//!
//! winit 0.30 的 `DroppedFile` 不帶放下的位置，所以依目前的頁面與副檔名分流（`route`）：
//! 匯入頁收書（同「加入檔案…」的格式），字型與螢幕保護頁收字型與圖片，其他頁與不認得的副檔名提示不收。
//! 只收檔案：資料夾（含名稱像 `.epub` 的資料夾）與找不到的路徑提示不收。
//! 一次拖多個檔案時 winit 逐個送 `DroppedFile`；先收齊，下一輪事件迴圈再一起處理（也避開在 winit 的事件處理中改畫面）。
//! 同一次拖放有時分兩輪到：第二輪遇到第一輪開出的對話框（確認或「沒有加入」）時，關掉它、兩輪合併重算一次；
//! 遇到別的原因不能收（忙碌中、別的對話框、檢查模式）時，視窗頂端提示幾個檔案沒有加入與原因，不悄悄丟掉。

use std::cell::RefCell;
use std::mem;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};

use super::inspect;
use super::page_index;
use super::pages::import::{add_paths, book_formats, is_book};
use super::pages::managed::{MANAGED_PAGE, add_paths as add_managed};
use super::shell::Gui;
use super::view::shared;
use crate::cli::Tab;
use crate::gui::ui::DialogKind;
use crate::managed::Folder;

const OTHER_PAGE: &str = "這一頁不收檔案：書拖到「匯入」頁，字型與螢幕保護程式圖片拖到「字型與螢幕保護」頁。";
const MIXED_FOLDERS: &str = "字型和螢幕保護程式圖片請分開拖：一次只能加入一種。";

/// 拖進來的檔案要交給誰
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropTarget {
    Import(Vec<PathBuf>),
    Managed(Folder, Vec<PathBuf>),
    /// 整批不收（原因）
    Refused(String),
}

/// 分流結果：收的檔案交給誰，以及不收的檔案（提示用）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routed {
    pub target: DropTarget,
    pub refused: Vec<PathBuf>,
    /// 不是檔案的（資料夾或找不到）
    pub folders: Vec<PathBuf>,
}

impl Routed {
    /// 不收的檔案的說明（沒有就是空的）
    pub fn refused_lines(&self) -> Vec<String> {
        let accepted = match &self.target {
            DropTarget::Import(_) => format!("這一頁收 {}", book_formats()),
            DropTarget::Managed(..) => {
                format!("這一頁收 {}、{}", Folder::Fonts.suffix_list(), Folder::Screensaver.suffix_list())
            }
            DropTarget::Refused(_) => return Vec::new(),
        };
        let mut lines = Vec::new();
        if !self.refused.is_empty() {
            lines.push(format!("不認得的格式，沒有加入：{}（{accepted}）", names(&self.refused)));
        }
        if !self.folders.is_empty() {
            lines.push(folders_line(&self.folders));
        }
        if !lines.is_empty() {
            lines.insert(0, String::new());
        }
        lines
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn names(paths: &[PathBuf]) -> String {
    paths.iter().map(|path| file_name(path)).collect::<Vec<_>>().join("、")
}

fn folders_line(folders: &[PathBuf]) -> String {
    format!("不是檔案（資料夾或找不到），沒有加入：{}（只收檔案）", names(folders))
}

/// 依目前的頁面（`AppState.page`）與副檔名分流；`is_file` 判斷是不是檔案（資料夾不收）
pub fn route(page: i32, paths: &[PathBuf], is_file: impl Fn(&Path) -> bool) -> Routed {
    let (files, folders): (Vec<PathBuf>, Vec<PathBuf>) = paths.iter().cloned().partition(|path| is_file(path));
    if files.is_empty() && !folders.is_empty() {
        return Routed {
            target: DropTarget::Refused(folders_line(&folders)),
            refused: Vec::new(),
            folders: Vec::new(),
        };
    }
    Routed { folders, ..route_files(page, &files) }
}

fn route_files(page: i32, paths: &[PathBuf]) -> Routed {
    if page == page_index(Tab::Import) {
        let (books, refused): (Vec<PathBuf>, Vec<PathBuf>) = paths.iter().cloned().partition(|path| is_book(path));
        let target = if books.is_empty() {
            DropTarget::Refused(format!("沒有可以匯入的書：匯入頁收 {}。", book_formats()))
        } else {
            DropTarget::Import(books)
        };
        return Routed { target, refused, folders: Vec::new() };
    }
    if page != MANAGED_PAGE {
        return Routed { target: DropTarget::Refused(OTHER_PAGE.to_owned()), refused: Vec::new(), folders: Vec::new() };
    }
    let accepts = |folder: Folder| move |path: &&PathBuf| folder.accepts(&file_name(path));
    let fonts: Vec<PathBuf> = paths.iter().filter(accepts(Folder::Fonts)).cloned().collect();
    let pictures: Vec<PathBuf> = paths.iter().filter(accepts(Folder::Screensaver)).cloned().collect();
    let refused: Vec<PathBuf> =
        paths.iter().filter(|path| !fonts.contains(path) && !pictures.contains(path)).cloned().collect();
    let target = match (fonts.is_empty(), pictures.is_empty()) {
        (false, false) => DropTarget::Refused(MIXED_FOLDERS.to_owned()),
        (false, true) => DropTarget::Managed(Folder::Fonts, fonts),
        (true, false) => DropTarget::Managed(Folder::Screensaver, pictures),
        (true, true) => DropTarget::Refused(format!(
            "沒有可以加入的檔案：字型收 {}，螢幕保護程式圖片收 {}。",
            Folder::Fonts.suffix_list(),
            Folder::Screensaver.suffix_list()
        )),
    };
    Routed { target, refused, folders: Vec::new() }
}

/// 拖到視窗上方還沒放開時的提示
pub const fn hover_hint(page: i32) -> &'static str {
    if page == page_index(Tab::Import) {
        "放開就加入要匯入的書"
    } else if page == MANAGED_PAGE {
        "放開就加入字型或螢幕保護程式圖片"
    } else {
        "這一頁不收檔案"
    }
}

/// 現在不能收的原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    Busy,
    Dialog,
    Inspecting,
}

impl Blocked {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Busy => "正在處理上一個工作，完成後再拖一次",
            Self::Dialog => "先完成或關掉目前的對話框",
            Self::Inspecting => "檢查模式中，先按 ⌘⇧I 或 Esc 離開",
        }
    }
}

fn blocked(gui: &Gui) -> Option<Blocked> {
    let state = gui.state.borrow();
    if inspect::is_active(gui.window()) {
        Some(Blocked::Inspecting)
    } else if state.busy.is_some() {
        Some(Blocked::Busy)
    } else if state.dialog.visible {
        Some(Blocked::Dialog)
    } else {
        None
    }
}

/// 上一次拖放開出的對話框（標題與內容認得出是不是還開著同一個）與那次的檔案
#[derive(Debug, Clone, Default)]
pub struct DropSession {
    opened: Option<(String, Vec<String>, Vec<PathBuf>)>,
}

impl DropSession {
    fn still_open(&self, gui: &Gui) -> Option<Vec<PathBuf>> {
        let (title, lines, paths) = self.opened.as_ref()?;
        let state = gui.state.borrow();
        (state.dialog.visible && state.dialog.title == *title && state.dialog.lines == *lines).then(|| paths.clone())
    }
}

/// 放開後：能收就交給匯入頁或字型與螢幕保護頁跟「加入…」相同的流程；
/// 遇到自己上一輪開出的對話框就合併重算；其他原因提示沒有加入
pub fn receive(gui: &Gui, session: &mut DropSession, paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let mut all = match blocked(gui) {
        None => Vec::new(),
        Some(Blocked::Dialog) if let Some(previous) = session.still_open(gui) => {
            gui.close_dialog();
            previous
        }
        Some(reason) => {
            gui.globals().set_drop_notice(shared(&format!("{} 個檔案沒有加入：{}", paths.len(), reason.reason())));
            return;
        }
    };
    for path in paths {
        if !all.contains(&path) {
            all.push(path);
        }
    }
    deliver(gui, &all);
    let state = gui.state.borrow();
    session.opened = state.dialog.visible.then(|| (state.dialog.title.clone(), state.dialog.lines.clone(), all));
}

fn deliver(gui: &Gui, paths: &[PathBuf]) {
    let routed = route(gui.globals().get_page(), paths, Path::is_file);
    let notes = routed.refused_lines();
    match routed.target {
        DropTarget::Refused(reason) => gui.show(DialogKind::Info, "沒有加入", vec![reason]),
        DropTarget::Import(books) => {
            add_paths(gui, books);
            if !notes.is_empty() {
                gui.show(DialogKind::Info, "有些檔案沒有加入", notes.into_iter().skip(1).collect());
            }
        }
        DropTarget::Managed(folder, files) => add_managed(gui, folder, &files, notes),
    }
}

/// 拖到上方還沒放開時的提示：這一頁收什麼，或現在為什麼不能加入
fn hint(gui: &Gui, session: &DropSession) -> String {
    match blocked(gui) {
        Some(Blocked::Dialog) if session.still_open(gui).is_some() => "放開就跟剛才拖進來的一起重新列出".to_owned(),
        Some(reason) => format!("現在不能加入：{}", reason.reason()),
        None => hover_hint(gui.globals().get_page()).to_owned(),
    }
}

/// 接上 winit 的拖放事件（只在 winit 後端有作用；測試後端是空操作）
pub fn connect(gui: &Rc<Gui>) {
    let dropped: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    let session: Rc<RefCell<DropSession>> = Rc::default();
    let weak = Rc::downgrade(gui);
    gui.window().window().on_winit_window_event(move |_, event| {
        let Some(window) = weak.upgrade() else { return EventResult::Propagate };
        // winit 的視窗事件很多，只看拖放的三種
        if matches!(event, WindowEvent::HoveredFile(_)) {
            window.globals().set_drop_hint(shared(&hint(&window, &session.borrow())));
        } else if matches!(event, WindowEvent::HoveredFileCancelled) {
            window.globals().set_drop_hint(shared(""));
        } else if let WindowEvent::DroppedFile(path) = event {
            window.globals().set_drop_hint(shared(""));
            let first = dropped.borrow().is_empty();
            dropped.borrow_mut().push(path.clone());
            if first {
                let batch = Rc::clone(&dropped);
                let later = Rc::downgrade(&window);
                let shared_session = Rc::clone(&session);
                slint::Timer::single_shot(Duration::ZERO, move || {
                    let paths = mem::take(&mut *batch.borrow_mut());
                    if let Some(target) = later.upgrade() {
                        receive(&target, &mut shared_session.borrow_mut(), paths);
                    }
                });
            }
        }
        EventResult::Propagate
    });
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::gui::ui::AppWindow;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|name| PathBuf::from(format!("/in/{name}"))).collect()
    }

    const fn any_file(_: &Path) -> bool {
        true
    }

    #[test]
    fn import_page_takes_books_and_names_the_rest() {
        let routed = route(page_index(Tab::Import), &paths(&["甲.EPUB", "乙.txt", "圖.png"]), any_file);
        assert_eq!(routed.target, DropTarget::Import(paths(&["甲.EPUB", "乙.txt"])));
        assert_eq!(routed.refused, paths(&["圖.png"]));
        let lines = routed.refused_lines();
        assert!(lines.iter().any(|line| line.contains("圖.png") && line.contains("epub")), "{lines:?}");
        let nothing = route(page_index(Tab::Import), &paths(&["字.ttf"]), any_file);
        assert!(matches!(nothing.target, DropTarget::Refused(reason) if reason.contains("沒有可以匯入的書")));
    }

    #[test]
    fn managed_page_splits_by_extension() {
        let fonts = route(MANAGED_PAGE, &paths(&["字.ttf", "書.epub"]), any_file);
        assert_eq!(fonts.target, DropTarget::Managed(Folder::Fonts, paths(&["字.ttf"])));
        assert_eq!(fonts.refused, paths(&["書.epub"]));
        let pictures = route(MANAGED_PAGE, &paths(&["待機.PNG"]), any_file);
        assert_eq!(pictures.target, DropTarget::Managed(Folder::Screensaver, paths(&["待機.PNG"])));
        assert_eq!(pictures.refused_lines(), Vec::<String>::new());
        let mixed = route(MANAGED_PAGE, &paths(&["字.otf", "待機.jpg"]), any_file);
        assert_eq!(mixed.target, DropTarget::Refused(MIXED_FOLDERS.to_owned()));
        let hidden = route(MANAGED_PAGE, &paths(&["._字.ttf"]), any_file);
        assert!(matches!(hidden.target, DropTarget::Refused(_)), "隱藏檔不收");
    }

    #[test]
    fn folders_are_refused_even_when_named_like_books() {
        let folder = |path: &Path| !path.ends_with("夾.epub");
        let routed = route(page_index(Tab::Import), &paths(&["甲.epub", "夾.epub"]), folder);
        assert_eq!(routed.target, DropTarget::Import(paths(&["甲.epub"])));
        let lines = routed.refused_lines();
        assert!(lines.iter().any(|line| line.contains("不是檔案") && line.contains("夾.epub")), "{lines:?}");
        let only = route(MANAGED_PAGE, &paths(&["夾.epub"]), folder);
        assert!(matches!(only.target, DropTarget::Refused(reason) if reason.contains("只收檔案")), "整批都是資料夾");
    }

    struct Window {
        gui: Rc<Gui>,
        directory: tempfile::TempDir,
    }

    impl Window {
        fn new() -> Self {
            i_slint_backend_testing::init_no_event_loop();
            let directory = tempfile::tempdir().unwrap();
            fs::create_dir_all(directory.path().join("夾.epub")).unwrap();
            for name in ["甲.txt", "圖.png", "乙.epub", "丙.epub"] {
                fs::write(directory.path().join(name), "x").unwrap();
            }
            let window = AppWindow::new().unwrap();
            let gui = Rc::new(Gui::new(window, directory.path().join("KOBOeReader")));
            gui.globals().set_page(page_index(Tab::Import));
            Self { gui, directory }
        }

        fn paths(&self, names: &[&str]) -> Vec<PathBuf> {
            names.iter().map(|name| self.directory.path().join(name)).collect()
        }

        fn dialog_text(&self) -> String {
            let state = self.gui.state.borrow();
            format!("{}：{}", state.dialog.title, state.dialog.lines.join("／"))
        }
    }

    /// 同一次拖放分兩輪到：第二輪遇到第一輪開出的對話框，合併重算，不丟掉
    #[test]
    fn a_second_batch_joins_the_dialog_the_first_one_opened() {
        let window = Window::new();
        let mut session = DropSession::default();
        receive(&window.gui, &mut session, window.paths(&["甲.txt", "圖.png"]));
        assert!(window.dialog_text().contains("圖.png"), "{}", window.dialog_text());
        receive(&window.gui, &mut session, window.paths(&["乙.epub", "夾.epub"]));
        assert_eq!(window.gui.state.borrow().files, window.paths(&["甲.txt", "乙.epub"]));
        let text = window.dialog_text();
        assert!(text.contains("圖.png") && text.contains("夾.epub"), "合併後一起列出：{text}");
        assert_eq!(window.gui.globals().get_drop_notice(), "");
    }

    /// 別的原因不能收：視窗頂端寫出幾個檔案沒有加入與原因
    #[test]
    fn blocked_drops_say_why() {
        let window = Window::new();
        let mut session = DropSession::default();
        window.gui.show(DialogKind::Info, "別的對話框", Vec::new());
        receive(&window.gui, &mut session, window.paths(&["乙.epub", "丙.epub"]));
        assert_eq!(window.gui.globals().get_drop_notice(), "2 個檔案沒有加入：先完成或關掉目前的對話框");
        assert_eq!(window.gui.state.borrow().files, Vec::<PathBuf>::new());
        window.gui.close_dialog();
        window.gui.state.borrow_mut().busy = Some("匯入中".to_owned());
        receive(&window.gui, &mut session, window.paths(&["乙.epub"]));
        assert_eq!(window.gui.globals().get_drop_notice(), "1 個檔案沒有加入：正在處理上一個工作，完成後再拖一次");
        assert_eq!(Blocked::Inspecting.reason(), "檢查模式中，先按 ⌘⇧I 或 Esc 離開");
    }

    #[test]
    fn other_pages_refuse() {
        for tab in [Tab::Overview, Tab::Library, Tab::Tidy, Tab::Settings, Tab::Notes] {
            let routed = route(page_index(tab), &paths(&["甲.epub"]), any_file);
            assert_eq!(routed.target, DropTarget::Refused(OTHER_PAGE.to_owned()), "{tab:?}");
            assert_eq!(hover_hint(page_index(tab)), "這一頁不收檔案", "{tab:?}");
        }
    }
}
