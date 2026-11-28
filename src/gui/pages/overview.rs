//! 匯出閱讀紀錄（跟 CLI 的 `reading-log --output` 同一個函式，只讀不寫 Kobo；按鈕在筆記頁）與總覽的
//! 「在 Finder 顯示備份資料夾」。

use std::process::Command;

use rfd::FileDialog;

use crate::device::reading::export_reading_log;
use crate::gui::shell::Gui;
use crate::gui::ui::DialogKind;
use crate::paths::{backups_dir, create_private_dir, display};

/// 用 macOS 的 `open` 在 Finder 開資料夾（不經 shell）
const OPEN_COMMAND: &str = "/usr/bin/open";

/// 「在 Finder 顯示備份資料夾」：還沒有備份時先建好資料夾再開
pub fn open_backups(gui: &Gui) {
    let opened = backups_dir().map_err(|problem| problem.message().to_owned()).and_then(|directory| {
        create_private_dir(&directory).map_err(|error| format!("建立 {}：{error}", display(&directory)))?;
        let status =
            Command::new(OPEN_COMMAND).arg(&directory).status().map_err(|error| format!("無法執行 open：{error}"))?;
        if status.success() { Ok(()) } else { Err(format!("open {} 失敗（{status}）", display(&directory))) }
    });
    if let Err(reason) = opened {
        gui.show_error(&format!("打不開備份資料夾\n{reason}"));
    }
}

const SAVE_TITLE: &str = "匯出閱讀紀錄";
const DEFAULT_FILE_NAME: &str = "Kobo 閱讀紀錄.md";
const MARKDOWN_FILTER: &str = "Markdown";
const MARKDOWN_EXTENSIONS: [&str; 1] = ["md"];

pub fn export(gui: &Gui) {
    let volume = gui.state.borrow().volume.clone();
    let Some(output) = FileDialog::new()
        .set_title(SAVE_TITLE)
        .set_file_name(DEFAULT_FILE_NAME)
        .add_filter(MARKDOWN_FILTER, &MARKDOWN_EXTENSIONS)
        .save_file()
    else {
        return;
    };
    match export_reading_log(&volume, &output) {
        Ok(log) => gui.show(
            DialogKind::Info,
            "已匯出閱讀紀錄",
            vec![format!("{} 本書的閱讀時間、進度與書籤，存在：", log.entries.len()), output.display().to_string()],
        ),
        Err(problem) => gui.show_error(problem.message()),
    }
}
