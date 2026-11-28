//! 筆記頁的事件：切換清單、篩選、匯出（macOS 存檔視窗；跟 CLI 的 `notes`／`words --output` 同一組函式，不能存到 Kobo），
//! 以及刪除（勾選、確認框；寫入跟 CLI 的 `delete-notes`／`delete-words` 同一個函式）。

use std::path::Path;

use rfd::FileDialog;

use super::NotesView;
use super::deleting::{Scope, checked_deletion, confirm_title, dialog_lines, note_deletion, shown, word_deletion};
use super::view::single_book;
use crate::device::database::{EJECT_NOTICE, backup_notice};
use crate::device::notes::export::{ExportFormat, anki_skipped, notes_text, save_export, words_text};
use crate::device::notes::{NoteFilter, NoteItem, filter_notes};
use crate::edits::notes::{Deletion, apply_deletion, require_deletable, saved_notice};
use crate::gui::shell::{Gui, Pending};
use crate::gui::ui::DialogKind;

const SAVE_TITLE: &str = "匯出筆記";
const NOTES_FILE: &str = "Kobo 筆記";
const WORDS_FILE: &str = "Kobo 生字本";
const ANKI_SUFFIX: &str = "（Anki）";
const DELETE_TEXT: &str = "刪除";
const SAVED_ONLY_FOR_REFERENCE: &str = "另存的內容只供參考，沒有加回去的功能；要還原請用這次的資料庫備份。";
const NOTHING_TO_EXPORT: &str = "沒有可以匯出的項目（Anki 檔只收有原文的畫線與筆記）。";

pub fn pick_view(gui: &Gui, index: i32) {
    gui.state.borrow_mut().notes.view = NotesView::from_index(index);
    gui.refresh();
}

/// 書櫃勾選清單：搜尋、勾或取消一個書櫃、全選或全不選
pub fn search_shelves(gui: &Gui, text: &str) {
    text.clone_into(&mut gui.state.borrow_mut().notes.shelf_search);
    gui.refresh();
}

pub fn toggle_shelf(gui: &Gui, shelf: &str, checked: bool) {
    gui.state.borrow_mut().notes.toggle_shelf(shelf, checked);
    gui.refresh();
}

pub fn check_all_shelves(gui: &Gui, checked: bool) {
    gui.state.borrow_mut().notes.check_all_shelves(checked);
    gui.refresh();
}

pub fn toggle_kind(gui: &Gui, key: &str) {
    gui.state.borrow_mut().notes.toggle_kind(key);
    gui.refresh();
}

pub fn search(gui: &Gui, text: &str) {
    gui.state.borrow_mut().notes.set_search(text);
    gui.refresh();
}

const fn format_of(index: i32) -> ExportFormat {
    match index {
        1 => ExportFormat::Csv,
        2 => ExportFormat::Anki,
        _ => ExportFormat::Markdown,
    }
}

/// 檔名（不含副檔名）裡不能有「/」「:」
fn file_name(stem: &str, format: ExportFormat) -> String {
    let stem: String =
        stem.chars().map(|character| if matches!(character, '/' | ':') { '_' } else { character }).collect();
    let suffix = if format == ExportFormat::Anki { ANKI_SUFFIX } else { "" };
    format!("{stem}{suffix}.{}", format.extension())
}

/// 存檔視窗選好位置後寫出；macOS 的存檔視窗選到既有的檔案時會先問要不要取代，選了取代就是明確要覆寫
fn save(gui: &Gui, format: ExportFormat, default_name: &str, text: &str, summary: String) {
    let volume = gui.state.borrow().volume.clone();
    let Some(output) = FileDialog::new()
        .set_title(SAVE_TITLE)
        .set_file_name(default_name)
        .add_filter(format.filter_name(), &[format.extension()])
        .save_file()
    else {
        return;
    };
    match save_export(&volume, &output, format, text, true) {
        Ok(()) => gui.show(DialogKind::Info, "已匯出", vec![summary, output.display().to_string()]),
        Err(problem) => gui.show_error(problem.message()),
    }
}

fn anki_note(format: ExportFormat, skipped: usize) -> String {
    if format == ExportFormat::Anki && skipped > 0 {
        format!("；{skipped} 則沒有原文（例：折角），Anki 檔略過")
    } else {
        String::new()
    }
}

/// 會寫進檔案的則數：Anki 檔略過沒有原文的
fn exported(format: ExportFormat, items: &[&NoteItem]) -> usize {
    if format == ExportFormat::Anki { items.len() - anki_skipped(items) } else { items.len() }
}

/// 筆記頁「匯出 …」：目前清單與篩選的結果
pub fn export(gui: &Gui, index: i32) {
    let format = format_of(index);
    let state = gui.state.borrow();
    let session = &state.notes;
    let notebook = session.notebook.clone().unwrap_or_default();
    let (stem, text, total, summary) = match session.view {
        NotesView::Annotations => {
            let items = session.shown_notes();
            let text = notes_text(format, &items, notebook.notes.missing.as_deref());
            let summary = format!("{} 則書籤與標註{}，存在：", items.len(), anki_note(format, anki_skipped(&items)));
            (NOTES_FILE, text, exported(format, &items), summary)
        }
        NotesView::Words => {
            let items = session.shown_words();
            let text = words_text(format, &items, notebook.words.missing.as_deref());
            (WORDS_FILE, text, items.len(), format!("{} 個生字，存在：", items.len()))
        }
        // 手寫頁匯出 PNG／PDF（`markups`），沒有文字格式
        NotesView::Markups => return,
    };
    drop(state);
    if total == 0 {
        return gui.show_error(NOTHING_TO_EXPORT);
    }
    save(gui, format, &file_name(stem, format), &text, summary);
}

/// 書庫側欄「筆記」分頁的匯出：這本書的全部標註
pub fn export_book(gui: &Gui, index: i32) {
    let format = format_of(index);
    let state = gui.state.borrow();
    let Some(book) = single_book(&state).map(str::to_owned) else { return };
    let notebook = state.notes.notebook.clone().unwrap_or_default();
    drop(state);
    let filter = NoteFilter { book: Some(book), ..NoteFilter::default() };
    let items = filter_notes(&notebook.notes.items, &filter);
    let Some(title) = items.first().map(|item| item.book_title.clone()) else { return };
    if exported(format, &items) == 0 {
        return gui.show_error(NOTHING_TO_EXPORT);
    }
    let text = notes_text(format, &items, None);
    let summary =
        format!("「{title}」的 {} 則書籤與標註{}，存在：", items.len(), anki_note(format, anki_skipped(&items)));
    save(gui, format, &file_name(&format!("{title} 筆記"), format), &text, summary);
}

fn book_of(gui: &Gui, scope: Scope) -> Option<String> {
    match scope {
        Scope::Page => None,
        Scope::Book => single_book(&gui.state.borrow()).map(str::to_owned),
    }
}

/// 勾選／取消一則
pub fn toggle_checked(gui: &Gui, scope: Scope, bookmark_id: &str) {
    gui.state.borrow_mut().notes.checks.toggle(scope, bookmark_id);
    gui.refresh();
}

/// 「全選目前篩選」／「取消全選」
pub fn toggle_all(gui: &Gui, scope: Scope) {
    let book = book_of(gui, scope);
    let mut state = gui.state.borrow_mut();
    let items: Vec<NoteItem> = shown(&state.notes, scope, book.as_deref()).into_iter().cloned().collect();
    state.notes.checks.toggle_all(scope, &items.iter().collect::<Vec<_>>());
    drop(state);
    gui.refresh();
}

/// 先說明要刪的與略過的，按「刪除」才寫入；全部都不能刪時只說明原因
fn confirm_deletion(gui: &Gui, deletion: Deletion) {
    let Some((database, _)) = gui.require_library() else { return };
    if let Err(problem) = require_deletable(&deletion) {
        return gui.show_error(problem.message());
    }
    let mut lines = dialog_lines(&deletion, false);
    match saved_notice(None) {
        Ok(notice) => lines.extend([String::new(), notice, SAVED_ONLY_FOR_REFERENCE.to_owned()]),
        Err(problem) => return gui.show_error(problem.message()),
    }
    let title = confirm_title(&deletion);
    gui.confirm(&title, lines, DELETE_TEXT, true, Pending::DeleteNotes { database, deletion: Box::new(deletion) });
}

/// 勾選的「刪除…」
pub fn delete_checked(gui: &Gui, scope: Scope) {
    let book = book_of(gui, scope);
    let deletion = checked_deletion(&gui.state.borrow().notes, scope, book.as_deref());
    confirm_deletion(gui, deletion);
}

/// 單則的「刪除…」
pub fn delete_note(gui: &Gui, bookmark_id: &str) {
    let deletion = note_deletion(&gui.state.borrow().notes, bookmark_id);
    confirm_deletion(gui, deletion);
}

/// 生字的「刪除…」：從整個生字本刪除
pub fn delete_word(gui: &Gui, word: &str) {
    let deletion = word_deletion(&gui.state.borrow().notes, word);
    confirm_deletion(gui, deletion);
}

/// 確認後寫入（跟 CLI 的 `delete-notes --apply` 同一個函式），成功後重新讀取
pub fn apply_deletion_confirmed(gui: &Gui, database: &Path, deletion: &Deletion) {
    let result = apply_deletion(database, deletion, None);
    if result.is_ok() {
        gui.state.borrow_mut().notes.checks.forget(deletion);
    }
    gui.reload();
    match result {
        Err(problem) => gui.show_error(problem.message()),
        Ok(deleted) => {
            let mut lines = dialog_lines(deletion, true);
            lines.extend([String::new()]);
            lines.extend(saved_notice(Some(&deleted)).ok());
            lines.extend([backup_notice(&deleted.backup), EJECT_NOTICE.to_owned()]);
            gui.show(DialogKind::Info, "已刪除", lines);
        }
    }
}
