//! 匯入書籍：選檔、指定書籍資料（右邊，`import_meta`）、預覽、確認後在背景轉檔與複製。

use std::path::{Path, PathBuf};
use std::rc::Rc;

use rfd::FileDialog;

use super::import_meta::{ImportDraft, InfoField};
use crate::device::report::live_shelves;
use crate::gui::shell::{Gui, Pending, ResultPanel};
use crate::gui::ui::{DialogKind, ResultKind};
use crate::import::converters::TextEncoding;
use crate::import::{IMPORT_NEXT_STEP, ImportExtras, ImportPlan, execute_import, import_plan_lines, prepare_import};

const BOOK_EXTENSIONS: [&str; 9] = ["epub", "kepub", "pdf", "txt", "cbz", "cbr", "mobi", "html", "rtf"];
const PICKER_TITLE: &str = "選擇要匯入的書";
const PICKER_FILTER: &str = "電子書與文字檔";
const COVER_EXTENSIONS: [&str; 3] = ["jpg", "jpeg", "png"];
const COVER_PICKER_TITLE: &str = "選擇封面圖片（放進 txt 轉出的 epub）";
const COVER_PICKER_FILTER: &str = "JPEG、PNG 圖片";

/// 匯入分頁的輸入
#[derive(Debug)]
struct Inputs {
    files: Vec<PathBuf>,
    volume: PathBuf,
    encoding: TextEncoding,
    extras: ImportExtras,
}

fn set_result(gui: &Gui, kind: ResultKind, title: &str, lines: Vec<String>) {
    gui.state.borrow_mut().import_result = Some(ResultPanel { kind, title: title.to_owned(), lines });
}

pub fn add_files(gui: &Gui) {
    let chosen = FileDialog::new()
        .set_title(PICKER_TITLE)
        .add_filter(PICKER_FILTER, &BOOK_EXTENSIONS)
        .pick_files()
        .unwrap_or_default();
    add_paths(gui, chosen);
}

/// 副檔名（不分大小寫）是匯入頁收的格式（「加入檔案…」的篩選、從 Finder 拖進來的檔案）
pub fn is_book(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| BOOK_EXTENSIONS.iter().any(|book| book.eq_ignore_ascii_case(extension)))
}

/// 「、」連起來的格式清單（提示不收的檔案時用）
pub fn book_formats() -> String {
    BOOK_EXTENSIONS.join("、")
}

/// 加進清單（已經在清單裡的略過）
pub fn add_paths(gui: &Gui, chosen: Vec<PathBuf>) {
    let mut state = gui.state.borrow_mut();
    for path in chosen {
        if !state.files.contains(&path) {
            state.files.push(path);
        }
    }
    state.import_result = None;
    drop(state);
    gui.refresh();
}

pub fn remove_file(gui: &Gui, path: &str) {
    let mut state = gui.state.borrow_mut();
    state.files.retain(|file| file.display().to_string() != path);
    let files = state.files.clone();
    state.import_draft.keep_only(&files);
    state.import_result = None;
    drop(state);
    gui.refresh();
}

pub fn clear_files(gui: &Gui) {
    let mut state = gui.state.borrow_mut();
    state.files.clear();
    state.import_draft = ImportDraft::default();
    state.import_result = None;
    drop(state);
    gui.refresh();
}

/// 改右邊的書籍資料（套到選取的每一本）；改完重畫清單上的「有資料」
fn change_draft(gui: &Gui, change: impl FnOnce(&mut ImportDraft)) {
    let mut state = gui.state.borrow_mut();
    change(&mut state.import_draft);
    state.import_result = None;
    drop(state);
    gui.refresh();
}

pub fn toggle_file(gui: &Gui, path: &str) {
    change_draft(gui, |draft| draft.toggle(Path::new(path)));
}

pub fn edit_info(gui: &Gui, key: &str, text: &str) {
    if let Some(field) = InfoField::from_key(key) {
        change_draft(gui, |draft| draft.edit(field, text));
    }
}

/// 加入了回傳 true（畫面清空輸入框）；名稱要再確認或不能用時提示在輸入框底下
pub fn add_shelf(gui: &Gui, name: &str) -> bool {
    let existing: Vec<String> = gui
        .state
        .borrow()
        .library
        .as_ref()
        .map_or_default(|(_, library)| live_shelves(library).into_iter().map(str::to_owned).collect());
    let mut added = false;
    change_draft(gui, |draft| added = draft.add_shelf(name, &existing));
    added
}

pub fn remove_shelf(gui: &Gui, name: &str) {
    change_draft(gui, |draft| draft.remove_shelf(name));
}

/// 選 txt 的封面；圖片讀不讀得懂在預覽時檢查（跟 CLI 的 `--cover` 同一套）
pub fn choose_cover(gui: &Gui) {
    let picked =
        FileDialog::new().set_title(COVER_PICKER_TITLE).add_filter(COVER_PICKER_FILTER, &COVER_EXTENSIONS).pick_file();
    if let Some(cover) = picked {
        change_draft(gui, |draft| draft.set_cover(&cover));
    }
}

pub fn clear_cover(gui: &Gui) {
    change_draft(gui, ImportDraft::clear_cover);
}

fn inputs(gui: &Gui) -> Option<Inputs> {
    gui.require_library()?;
    let (files, volume, mut extras) = {
        let state = gui.state.borrow();
        (state.files.clone(), state.volume.clone(), state.import_draft.extras(&state.files))
    };
    extras.optimize_pdf = gui.globals().get_import_optimize_pdf();
    if files.is_empty() {
        gui.show(DialogKind::Info, "還沒有選擇檔案", vec!["先按「加入檔案…」選擇要匯入的書。".to_owned()]);
        return None;
    }
    let encoding = TextEncoding::from_name(gui.globals().get_import_encoding().as_str()).unwrap_or(TextEncoding::Auto);
    Some(Inputs { files, volume, encoding, extras })
}

/// confirm：算完計畫後直接問要不要匯入；否則只顯示預覽
pub fn prepare(gui: &Rc<Gui>, confirm: bool) {
    let Some(Inputs { files, volume, encoding, extras }) = inputs(gui) else { return };
    let work_volume = volume.clone();
    gui.spawn(
        "正在判斷編碼、轉換書名…",
        // 書櫃在右邊的書籍資料逐本指定（歸櫃時寫進資料庫），檔案一律放在 Books/ 底下；整批的 --shelf 只在命令列
        move || prepare_import(&files, &work_volume, None, encoding, extras),
        move |gui, prepared| match prepared {
            Err(problem) => gui.show_error(problem.message()),
            Ok(plan) => {
                let lines = import_plan_lines(&plan, &volume, false);
                set_result(gui, ResultKind::Preview, "預覽（尚未匯入）", lines.clone());
                if confirm {
                    gui.confirm("確定匯入？", lines, "匯入", false, Pending::Import { plan, encoding });
                }
            }
        },
    );
}

/// 作者在右邊的書籍資料逐本指定（`TxtOptions::author`），這裡沒有整批的作者
pub fn execute(gui: &Rc<Gui>, plan: ImportPlan, encoding: TextEncoding) {
    let volume = gui.state.borrow().volume.clone();
    let books = plan.actions.len();
    gui.spawn(
        &format!("正在匯入 {books} 本書…"),
        move || {
            let result = execute_import(&plan, "", encoding);
            (plan, result)
        },
        move |gui, (plan, result)| match result {
            Ok(()) => {
                let mut lines = import_plan_lines(&plan, &volume, true);
                lines.extend([String::new(), IMPORT_NEXT_STEP.to_owned()]);
                set_result(gui, ResultKind::Done, "匯入完成", lines);
                let mut state = gui.state.borrow_mut();
                state.files.clear();
                state.import_draft = ImportDraft::default();
            }
            Err(problem) => {
                let mut lines = import_plan_lines(&plan, &volume, false);
                lines.extend([String::new(), problem.message().to_owned()]);
                set_result(gui, ResultKind::Failed, "匯入失敗", lines);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use i_slint_backend_testing::{ElementHandle, ElementQuery};
    use slint::platform::{PointerEventButton, WindowEvent};
    use slint::{ComponentHandle, LogicalSize, SharedString};

    use super::*;
    use crate::gui::connect_import_info;
    use crate::gui::nav::NavPage;
    use crate::gui::ui::{AppWindow, ImportInfo};

    const HINT: &str = "（不填就用書檔裡的）";

    /// 右邊的輸入框依畫面順序：書名、作者、出版社、語言、系列、集數、簡介
    fn info_field(window: &AppWindow, index: usize) -> ElementHandle {
        ElementQuery::from_root(window)
            .match_descendants()
            .match_predicate(|element| element.accessible_placeholder_text().is_some_and(|text| text == HINT))
            .find_all()
            .into_iter()
            .nth(index)
            .expect("找不到書籍資料的輸入框")
    }

    fn type_text(window: &AppWindow, text: &str) {
        let text = SharedString::from(text);
        window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.window().dispatch_event(WindowEvent::KeyReleased { text });
    }

    /// 每打一個字都會整個 refresh（清單、右邊的欄位）；輸入框失焦的話第二個字就打不進去
    #[test]
    fn typing_in_the_sidebar_keeps_the_field_focused() {
        i_slint_backend_testing::init_no_event_loop();
        let window = AppWindow::new().expect("建立視窗");
        window.window().set_size(LogicalSize::new(1080.0, 760.0));
        let gui = Rc::new(Gui::new(window.clone_strong(), PathBuf::from("/Volumes/KOBOeReader")));
        let book = PathBuf::from("/in/甲.txt");
        {
            let mut state = gui.state.borrow_mut();
            state.files.push(book.clone());
            state.import_draft.toggle(&book);
        }
        gui.globals().set_page(NavPage::Import.index());
        connect_import_info(&gui, &window.global::<ImportInfo<'_>>());
        gui.refresh();

        for (index, typed) in [(1, ["金", "庸"]), (6, ["第", "一"])] {
            info_field(&window, index).mock_single_click(PointerEventButton::Left);
            for text in typed {
                type_text(&window, text);
            }
        }
        let state = gui.state.borrow();
        let info = state.import_draft.infos.get(&book).expect("有書籍資料");
        assert_eq!((info.author.as_deref(), info.description.as_deref()), (Some("金庸"), Some("第一")));
    }
}
