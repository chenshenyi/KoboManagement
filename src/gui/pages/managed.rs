//! 字型與螢幕保護：加入（檔案對話框選檔）與移除（移回 Mac）；跟 CLI 的 fonts、screensaver 用同一組函式。
//! 確認對話框就是 CLI 的 `--keep-both`：同名而內容不同時另存新名稱，對話框寫明不會覆蓋。
//! 螢幕保護程式圖片另有縮圖、點一張在右邊大圖預覽與改檔名（同 CLI 的 `screensaver rename`）。
//! 縮圖與預覽只在這台電腦的記憶體裡做，不寫到 Kobo。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use image::imageops::thumbnail;
use rfd::FileDialog;
use slint::Image;

use crate::covers::rendering::load_source;
use crate::covers::{Size, fit_within};
use crate::device::layout::posix_stem;
use crate::gui::cover::view::to_slint;
use crate::gui::nav::NavPage;
use crate::gui::shell::{Gui, Pending};
use crate::gui::ui::DialogKind;
use crate::managed::adding::{AddPlan, add_plan_lines, apply_add, plan_add};
use crate::managed::removing::{RemovePlan, apply_remove, plan_remove, removal_destination, remove_plan_lines};
use crate::managed::renaming::{RenamePlan, apply_rename, plan_rename, rename_lines};
use crate::managed::{Folder, written_notice};

/// 「字型與螢幕保護」頁在畫面上的編號（`app.slint` 的 `AppState.page`）
pub const MANAGED_PAGE: i32 = NavPage::Managed.index();
/// 清單上的縮圖與右邊的預覽：等比例放進這兩個框
const THUMBNAIL_BOUNDS: Size = Size { width: 48, height: 64 };
const PREVIEW_BOUNDS: Size = Size { width: 300, height: 400 };
const REMOUNTED_NOTICE: &str = "Kobo 在讀取之後重新連線過，檔案的位置可能已經不準。請先按左下角的「重新讀取」再改名。";

/// 一張圖片的縮圖與預覽；解不開時兩個都沒有
type Pictures = Option<(Image, Image)>;

/// 螢幕保護程式圖片的選取與縮圖快取（同一個檔案、同樣大小只解碼一次）
#[derive(Debug, Default)]
pub struct ScreensaverSession {
    /// 右邊預覽的那張（檔名）
    pub selected: Option<String>,
    pictures: RefCell<HashMap<(PathBuf, u64), Pictures>>,
}

impl ScreensaverSession {
    pub fn pictures(&self, path: &Path, size: u64) -> Pictures {
        let key = (path.to_path_buf(), size);
        if let Some(cached) = self.pictures.borrow().get(&key) {
            return cached.clone();
        }
        let decoded = load_source(path).ok().map(|source| {
            let scaled = |bounds: Size| {
                let fitted = fit_within(source.size, bounds);
                to_slint(&thumbnail(source.pixels(), fitted.width, fitted.height))
            };
            (scaled(THUMBNAIL_BOUNDS), scaled(PREVIEW_BOUNDS))
        });
        self.pictures.borrow_mut().insert(key, decoded.clone());
        decoded
    }
}

/// 改名輸入框的預設值：目前的檔名去掉副檔名
pub fn selected_stem(name: &str) -> String {
    posix_stem(name).to_owned()
}

/// 點一張圖片：右邊預覽它（再點一次收起來）
pub fn select(gui: &Gui, name: &str) {
    {
        let mut state = gui.state.borrow_mut();
        let selected = &mut state.screensaver.selected;
        *selected = if selected.as_deref() == Some(name) { None } else { Some(name.to_owned()) };
    }
    gui.refresh();
}

/// 「改名…」：Kobo 重新連線過先擋；算出計畫後確認
pub fn rename(gui: &Gui, new_name: &str) {
    let Some(_) = gui.require_library() else { return };
    let (volume, selected, remounted) = {
        let state = gui.state.borrow();
        let remounted = state.survey.as_ref().is_some_and(|survey| survey.clean.volume_changed(&state.volume));
        (state.volume.clone(), state.screensaver.selected.clone(), remounted)
    };
    let Some(name) = selected else { return };
    if remounted {
        return gui.show(DialogKind::Info, "請先重新讀取", vec![REMOUNTED_NOTICE.to_owned()]);
    }
    match plan_rename(&volume, Folder::Screensaver, &name, new_name) {
        Err(problem) => gui.show_error(problem.message()),
        Ok(plan) => {
            let lines = trimmed(rename_lines(&plan, false));
            gui.confirm("確定改檔名？", lines, "改名", false, Pending::ScreensaverRename { plan });
        }
    }
}

pub fn apply_rename_plan(gui: &Gui, plan: &RenamePlan) {
    let volume = gui.state.borrow().volume.clone();
    let result = apply_rename(&volume, plan);
    if result.is_ok() {
        gui.state.borrow_mut().screensaver.selected = Some(plan.to.clone());
    }
    gui.reload();
    match result {
        Err(problem) => gui.show_error(problem.message()),
        Ok(messages) => {
            let mut lines = trimmed(rename_lines(plan, true));
            lines.extend(messages);
            lines.extend([String::new(), written_notice(plan.folder).to_owned()]);
            gui.show(DialogKind::Info, "已改檔名", lines);
        }
    }
}

/// 畫面上 0 是字型、1 是螢幕保護程式圖片
pub const fn folder_of(index: i32) -> Folder {
    if index == 0 { Folder::Fonts } else { Folder::Screensaver }
}

fn trimmed(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().map(|line| line.trim().to_owned()).collect()
}

/// 確認對話框的內容：動作清單，有同名檔時再說明另存新名稱、不覆蓋
pub fn add_confirmation(plan: &AddPlan) -> (&'static str, Vec<String>) {
    let mut lines = trimmed(add_plan_lines(plan, false));
    let collisions = plan.collisions();
    if collisions.is_empty() {
        return ("確定加入？", lines);
    }
    lines.extend([
        String::new(),
        format!("Kobo 上已經有內容不同的 {}：不會覆蓋，加入的檔案會另存成上面寫的新名稱。", collisions.join("、")),
    ]);
    ("有同名的檔案，確定另存新名稱？", lines)
}

pub fn add(gui: &Gui, folder: Folder) {
    let Some(_) = gui.require_library() else { return };
    let extensions: Vec<&str> = folder.suffixes().iter().map(|suffix| suffix.trim_start_matches('.')).collect();
    let Some(files) = FileDialog::new()
        .set_title(format!("加入{}", folder.label()))
        .add_filter(folder.label(), &extensions)
        .pick_files()
    else {
        return;
    };
    add_paths(gui, folder, &files, Vec::new());
}

/// 對選好（或從 Finder 拖進來）的檔案算出計畫、先確認；notes 接在對話框內容後面（例：沒收的檔案）
pub fn add_paths(gui: &Gui, folder: Folder, files: &[PathBuf], notes: Vec<String>) {
    let Some(_) = gui.require_library() else { return };
    let volume = gui.state.borrow().volume.clone();
    match plan_add(&volume, folder, files) {
        Err(problem) => gui.show_error(problem.message()),
        Ok(plan) if plan.copy_count() == 0 => {
            let mut lines = trimmed(add_plan_lines(&plan, false));
            lines.extend(notes);
            gui.show(DialogKind::Info, "不需要加入", lines);
        }
        Ok(plan) => {
            let (title, mut lines) = add_confirmation(&plan);
            lines.extend(notes);
            gui.confirm(title, lines, "加入", false, Pending::ManagedAdd { plan });
        }
    }
}

pub fn apply_add_plan(gui: &Gui, plan: &AddPlan) {
    let volume = gui.state.borrow().volume.clone();
    let result = apply_add(&volume, plan);
    gui.reload();
    match result {
        Err(problem) => gui.show_error(problem.message()),
        Ok(messages) => {
            let mut lines = trimmed(add_plan_lines(plan, true));
            lines.extend(messages);
            lines.extend([String::new(), written_notice(plan.folder).to_owned()]);
            gui.show(DialogKind::Info, "加入完成", lines);
        }
    }
}

pub fn remove(gui: &Gui, folder: Folder, name: &str) {
    let Some(_) = gui.require_library() else { return };
    let volume = gui.state.borrow().volume.clone();
    let plan = removal_destination(folder)
        .and_then(|destination| plan_remove(&volume, folder, &[name.to_owned()], destination));
    match plan {
        Err(problem) => gui.show_error(problem.message()),
        Ok(plan) => {
            let lines = trimmed(remove_plan_lines(&plan, false));
            gui.confirm("確定移除？", lines, "移除", true, Pending::ManagedRemove { plan });
        }
    }
}

pub fn apply_remove_plan(gui: &Gui, plan: &RemovePlan) {
    let volume = gui.state.borrow().volume.clone();
    let result = apply_remove(&volume, plan);
    gui.reload();
    match result {
        Err(problem) => gui.show_error(problem.message()),
        Ok(messages) => {
            let mut lines = trimmed(remove_plan_lines(plan, true));
            lines.extend(messages);
            lines.extend([String::new(), written_notice(plan.folder).to_owned()]);
            gui.show(DialogKind::Info, "已移回 Mac", lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use image::{Rgb, RgbImage};

    use super::*;
    use crate::managed::Details;
    use crate::managed::adding::{AddAction, AddKind};

    fn action(name: &str, kind: AddKind) -> AddAction {
        AddAction {
            source: PathBuf::from("/in").join(name),
            name: name.to_owned(),
            kind,
            size: 1024,
            details: Details::Image(None),
        }
    }

    #[test]
    fn collisions_are_spelled_out_before_confirming() {
        let plain = AddPlan {
            folder: Folder::Screensaver,
            directory: PathBuf::new(),
            actions: vec![action("a.png", AddKind::Copy)],
        };
        assert_eq!(add_confirmation(&plain).0, "確定加入？");
        let clash = AddPlan {
            folder: Folder::Screensaver,
            directory: PathBuf::new(),
            actions: vec![action("b (2).png", AddKind::KeepBoth { existing: "b.png".to_owned() })],
        };
        let (title, lines) = add_confirmation(&clash);
        assert_eq!(title, "有同名的檔案，確定另存新名稱？");
        assert!(lines.last().is_some_and(|line| line.contains("b.png") && line.contains("不會覆蓋")), "{lines:?}");
        assert!(lines[0].starts_with("將複製"), "{lines:?}");
    }

    #[test]
    fn pictures_are_decoded_once_and_only_on_this_computer() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("夜空.png");
        RgbImage::from_pixel(600, 800, Rgb([10, 20, 30])).save(&path).unwrap();
        let session = ScreensaverSession::default();
        let size = fs::metadata(&path).unwrap().len();
        let (small, large) = session.pictures(&path, size).unwrap();
        assert_eq!((small.size().width, small.size().height), (48, 64));
        assert_eq!((large.size().width, large.size().height), (300, 400));
        fs::remove_file(&path).unwrap();
        assert!(session.pictures(&path, size).is_some(), "同一個檔案、同樣大小用快取");
        let broken = directory.path().join("壞掉.png");
        fs::write(&broken, b"not an image").unwrap();
        assert!(session.pictures(&broken, 12).is_none());
        let names: Vec<_> = fs::read_dir(directory.path()).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(names.len(), 1, "不寫任何縮圖檔：{names:?}");
        assert_eq!(selected_stem("夜空.v2.png"), "夜空.v2");
    }

    #[test]
    fn folder_indexes_match_the_page() {
        assert_eq!((folder_of(0), folder_of(1)), (Folder::Fonts, Folder::Screensaver));
    }
}
