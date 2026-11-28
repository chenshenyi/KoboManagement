//! 把筆記頁的狀態寫到畫面（`Notes` global）：篩選選項、清單、摘要，與書庫側欄選了一本時這本書的標註與手寫頁。

use slint::ModelRc;

use super::deleting::{Scope, shown};
use super::markups::markup_rows;
use super::{Choice, NoteLine, NotesSession, NotesView, dictionary_choices, empty_state, kind_choices, note_line};
use crate::device::notes::export::ExportFormat;
use crate::device::notes::words::WordItem;
use crate::device::notes::{NoteFilter, NoteItem};
use crate::device::reading::kobo_time;
use crate::gui::shell::State;
use crate::gui::table::filters;
use crate::gui::ui::{FilterChoice, NoteChip, NoteRow, Notes, WordRow};
use crate::gui::view::{count, model, shared, string_model};

const NOTES_WHAT: &str = "書籤與標註";
const WORDS_WHAT: &str = "生字";
const NOTES_HINT: &str = "在 Kobo 上折角、畫線或加筆記後，退出 USB 再接上，按「重新讀取」。";
const WORDS_HINT: &str = "在 Kobo 上查字典時把單字加入生字本（My Words）後，退出 USB 再接上，按「重新讀取」。";
const MARKUPS_WHAT: &str = "手寫註解";
const MARKUPS_HINT: &str = "在 Kobo 上用觸控筆在頁面上手寫後，退出 USB 再接上，按「重新讀取」。";
const NO_BOOK_NOTES: &str = "這本書沒有書籤或標註。";

fn chips(choices: Vec<Choice>) -> ModelRc<NoteChip> {
    model(
        choices
            .into_iter()
            .map(|choice| NoteChip {
                key: shared(&choice.key),
                label: shared(&choice.label),
                count: count(choice.count),
                active: choice.active,
            })
            .collect(),
    )
}

/// 書櫃勾選清單（同書庫表格篩選浮層的元件）
fn shelf_rows(choices: Vec<filters::Choice>) -> ModelRc<FilterChoice> {
    model(
        choices
            .into_iter()
            .map(|choice| FilterChoice {
                value: shared(&choice.value),
                label: shared(choice.label()),
                books: count(choice.books),
                checked: choice.checked,
            })
            .collect(),
    )
}

fn note_rows(lines: impl IntoIterator<Item = NoteLine>, session: &NotesSession, scope: Scope) -> ModelRc<NoteRow> {
    model(
        lines
            .into_iter()
            .map(|line| NoteRow {
                checked: session.checks.is_checked(scope, &line.id),
                id: shared(&line.id),
                locked: shared(&line.locked),
                book: shared(&line.book),
                kind: shared(&line.kind),
                location: shared(&line.location),
                text: shared(&line.text),
                note: shared(&line.note),
                created: shared(&line.created),
            })
            .collect(),
    )
}

fn word_row(item: &WordItem) -> WordRow {
    WordRow {
        word: shared(&item.word),
        book: shared(&item.book_title),
        dictionary: shared(item.dictionary_label()),
        created: shared(&kobo_time(&item.created)),
    }
}

/// 書庫頁選了一本時這本書的 `ContentID`
pub fn single_book(state: &State) -> Option<&str> {
    let mut selected = state.selected.iter();
    match (selected.next(), selected.next()) {
        (Some(book), None) => Some(book),
        _ => None,
    }
}

pub fn refresh_notes(state: &State, globals: &Notes<'_>) {
    let session = &state.notes;
    let notebook = session.notebook.clone().unwrap_or_default();
    globals.set_view(session.view.index());
    globals.set_views(string_model([
        format!("標註 {}", notebook.notes.items.len()),
        format!("生字本 {}", notebook.words.items.len()),
        format!("手寫 {}", session.pages.len()),
    ]));
    globals.set_formats(string_model(ExportFormat::ALL.map(ExportFormat::label)));
    globals.set_search(shared(session.search()));
    globals.set_shelves(shelf_rows(session.shelf_choices()));
    globals.set_shelf_filtering(session.shelf_filter.is_some());
    globals.set_shelf_summary(shared(&session.shelf_summary()));
    let (empty, summary) = match session.view {
        NotesView::Annotations => {
            let items = &notebook.notes.items;
            let shown = session.shown_notes();
            globals.set_kinds(chips(kind_choices(&session.notes_in_shelves(), &session.notes)));
            globals.set_notes(note_rows(shown.iter().map(|item| note_line(item)), session, Scope::Page));
            globals.set_checked_count(count(session.checks.checked_in(Scope::Page, shown.clone()).len()));
            globals.set_all_checked(session.checks.all_checked(Scope::Page, &shown));
            let empty = empty_state(notebook.notes.missing.as_deref(), items.len(), NOTES_WHAT, NOTES_HINT);
            (empty, format!("顯示 {}／{} 則", shown.len(), items.len()))
        }
        NotesView::Words => {
            let items = &notebook.words.items;
            let shown = session.shown_words();
            globals.set_kinds(chips(dictionary_choices(&session.words_in_shelves(), &session.words)));
            globals.set_words(model(shown.iter().map(|item| word_row(item)).collect()));
            let empty = empty_state(notebook.words.missing.as_deref(), items.len(), WORDS_WHAT, WORDS_HINT);
            (empty, format!("顯示 {}／{} 個", shown.len(), items.len()))
        }
        NotesView::Markups => refresh_markups(state, globals, notebook.notes.missing.as_deref()),
    };
    let (empty_title, empty_message) = match (&session.problem, empty) {
        (Some(problem), _) => ("讀不到筆記".to_owned(), problem.clone()),
        (None, Some(empty)) => empty,
        (None, None) => (String::new(), String::new()),
    };
    globals.set_empty_title(shared(&empty_title));
    globals.set_empty_message(shared(&empty_message));
    globals.set_summary(shared(&summary));
    refresh_book(state, globals, &notebook.notes.items);
}

/// 「手寫」清單；回傳空清單的說明與摘要
fn refresh_markups(state: &State, globals: &Notes<'_>, missing: Option<&str>) -> (Option<(String, String)>, String) {
    let session = &state.notes;
    let entries = &session.pages;
    globals.set_kinds(chips(Vec::new()));
    globals.set_markups(markup_rows(entries, |entry| session.shows_page(entry)));
    let shown = entries.iter().filter(|entry| session.shows_page(entry)).count();
    let empty = empty_state(missing, entries.len(), MARKUPS_WHAT, MARKUPS_HINT);
    (empty, format!("顯示 {shown}／{} 頁", entries.len()))
}

fn refresh_book(state: &State, globals: &Notes<'_>, items: &[NoteItem]) {
    let book = single_book(state);
    let lines: Vec<NoteLine> = items.iter().filter(|item| Some(item.book_id.as_str()) == book).map(note_line).collect();
    let summary =
        if lines.is_empty() { NO_BOOK_NOTES.to_owned() } else { format!("{} 則書籤與標註", lines.len()) };
    globals.set_book_summary(shared(&summary));
    globals.set_book_notes(note_rows(lines, &state.notes, Scope::Book));
    let in_book = shown(&state.notes, Scope::Book, book);
    globals.set_book_checked_count(count(state.notes.checks.checked_in(Scope::Book, in_book.clone()).len()));
    globals.set_book_all_checked(state.notes.checks.all_checked(Scope::Book, &in_book));
    let filter = NoteFilter { book: book.map(str::to_owned), ..NoteFilter::default() };
    let markups = if book.is_some() {
        markup_rows(&state.notes.pages, |entry| filter.matches(&entry.page.item))
    } else {
        model(Vec::new())
    };
    globals.set_book_markups(markups);
}
