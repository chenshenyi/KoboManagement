use std::fs;

use image::{Rgb, RgbImage};
use rusqlite::Connection;

use std::collections::BTreeMap;

use super::*;
use crate::device::notes::markups::MARKUPS_RELATIVE;
use crate::device::notes::query_notebook;
use crate::fixtures::make_library;
use crate::gui::table::filters::EMPTY_CHOICE;

const SCHEMA: &str = include_str!("../../../tests/kobo-fixture/schema.sql");
const DATA: &str = include_str!("../../../tests/kobo-fixture/data.sql");
const NOVEL: &str = "file:///mnt/onboard/Books/小說/星河旅人.kepub.epub";

fn session() -> NotesSession {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection.execute_batch(DATA).unwrap();
    NotesSession { notebook: Some(query_notebook(&connection).unwrap()), ..NotesSession::default() }
}

fn active(choices: &[Choice]) -> Vec<&str> {
    choices.iter().filter(|choice| choice.active).map(|choice| choice.label.as_str()).collect()
}

/// 星河旅人在「小說」「輕小說」兩個書櫃，其他書沒有書櫃（未分類）
fn shelved() -> NotesSession {
    let shelves = BTreeMap::from([(NOVEL.to_owned(), vec!["小說".to_owned(), "輕小說".to_owned()])]);
    NotesSession { shelves, ..session() }
}

fn listed(choices: &[filters::Choice]) -> Vec<(&str, usize, bool)> {
    choices.iter().map(|choice| (choice.label(), choice.books, choice.checked)).collect()
}

#[test]
fn shelf_filter_lists_shelves_with_empty_and_narrows_the_list() {
    let mut session = shelved();
    assert_eq!(session.shelf_summary(), "全部書櫃");
    // 標註在 3 本書：星河旅人在兩個書櫃，另外兩本未分類
    assert_eq!(listed(&session.shelf_choices()), [("小說", 1, true), ("輕小說", 1, true), (EMPTY_CHOICE, 2, true)]);
    session.toggle_shelf("", false);
    assert_eq!(session.shelf_summary(), "2／3 個書櫃");
    assert!(session.shown_notes().iter().all(|item| item.book_id == NOVEL));
    assert_eq!(session.shown_notes().len(), 3);
    // 類型的數量是勾選的書櫃裡的
    let kinds: Vec<(String, usize)> = kind_choices(&session.notes_in_shelves(), &session.notes)
        .into_iter()
        .map(|choice| (choice.label, choice.count))
        .collect();
    let expected = [("全部", 3), ("折角", 1), ("畫線", 1), ("筆記", 1)].map(|(label, n)| (label.to_owned(), n));
    assert_eq!(kinds, expected);
    // 一本書在好幾個書櫃：有任一個勾選的就顯示
    session.toggle_shelf("小說", false);
    assert_eq!(session.shown_notes().len(), 3, "還勾著輕小說");
    session.toggle_shelf("輕小說", false);
    assert_eq!(session.shown_notes().len(), 0);
    session.check_all_shelves(true);
    assert_eq!((session.shelf_filter.clone(), session.shown_notes().len()), (None, 5), "全選是沒有篩選");
    session.check_all_shelves(false);
    assert_eq!(session.shown_notes().len(), 0, "全不選");
    session.check_all_shelves(true);
    session.toggle_shelf("", false);
    session.toggle_shelf("", true);
    assert_eq!(session.shelf_filter, None, "全部勾回來就是沒有篩選");
    session.shelf_search = "輕".to_owned();
    assert_eq!(listed(&session.shelf_choices()), [("輕小說", 1, true)], "搜尋書櫃");
}

#[test]
fn shelf_filter_is_shared_by_words_and_markups_lists() {
    let mut session = shelved();
    session.toggle_shelf("", false);
    session.view = NotesView::Words;
    // 沒記錄書的生字算未分類
    let words: Vec<&str> = session.shown_words().iter().map(|item| item.word.as_str()).collect();
    assert_eq!(words, ["航標", "serendipity"]);
    assert_eq!(active(&dictionary_choices(&session.words_in_shelves(), &session.words)), ["全部"]);
    assert_eq!(dictionary_choices(&session.words_in_shelves(), &session.words)[0].count, 2);
    // 生字本的書櫃清單數的是生字本裡的書（星河旅人、已刪除的書、沒記錄書）
    assert_eq!(listed(&session.shelf_choices()), [("小說", 1, true), ("輕小說", 1, true), (EMPTY_CHOICE, 2, false)]);
}

#[test]
fn reload_drops_shelf_filters_that_check_every_shelf() {
    let mut session = shelved();
    session.shelf_filter = Some(["小說", "輕小說", "", "已經沒有的書櫃"].map(str::to_owned).into());
    session.drop_missing_choices();
    assert_eq!(session.shelf_filter, None, "目前所有書櫃都勾了：拿掉");
    session.shelf_filter = Some(["小說".to_owned()].into());
    session.drop_missing_choices();
    assert!(session.shelf_filter.is_some(), "還有沒勾的書櫃：保留");
}

#[test]
fn shelf_map_skips_deleted_shelves() {
    let trip = "file:///mnt/onboard/Books/旅行/遠方.epub";
    let library = make_library(
        &[NOVEL, trip],
        &[("小說", false), ("輕小說", false), ("舊櫃", true)],
        &[("輕小說", NOVEL), ("小說", NOVEL), ("舊櫃", trip)],
    );
    let expected = BTreeMap::from([(NOVEL.to_owned(), vec!["小說".to_owned(), "輕小說".to_owned()])]);
    assert_eq!(shelf_map(&library), expected);
}

#[test]
fn kinds_are_multi_select_and_dictionaries_single() {
    let mut session = session();
    let items = session.notebook.clone().unwrap().notes.items;
    let items: Vec<&NoteItem> = items.iter().collect();
    let highlight = kind_key(AnnotationKind::Highlight);
    let note = kind_key(AnnotationKind::Note);
    session.toggle_kind(&highlight);
    session.toggle_kind(&note);
    assert_eq!(active(&kind_choices(&items, &session.notes)), ["畫線", "筆記"]);
    session.toggle_kind(&highlight);
    assert_eq!(active(&kind_choices(&items, &session.notes)), ["筆記"]);
    session.toggle_kind(ALL_KEY);
    assert_eq!(active(&kind_choices(&items, &session.notes)), ["全部"]);

    session.view = NotesView::Words;
    let words = session.notebook.clone().unwrap().words.items;
    let words: Vec<&WordItem> = words.iter().collect();
    session.toggle_kind("en");
    session.toggle_kind("未記錄");
    assert_eq!(active(&dictionary_choices(&words, &session.words)), ["未記錄"]);
    session.toggle_kind("未記錄");
    assert_eq!(active(&dictionary_choices(&words, &session.words)), ["全部"]);
}

#[test]
fn search_follows_current_view() {
    let mut session = session();
    session.set_search("星港");
    session.view = NotesView::Words;
    assert_eq!(session.search(), "");
    session.set_search("light");
    assert_eq!((session.notes.text.as_str(), session.words.text.as_str()), ("星港", "light"));
}

#[test]
fn reload_drops_choices_that_disappeared() {
    let mut session = shelved();
    session.toggle_shelf("", false);
    session.view = NotesView::Words;
    session.toggle_kind("en");
    let volume = tempfile::tempdir().unwrap();
    // 斷線：資料清空，選的字典與書櫃回到全部
    session.load(volume.path(), None);
    assert_eq!((session.notebook.clone(), session.problem.clone()), (None, None));
    assert_eq!((session.words.dictionary.clone(), session.shelf_filter.clone()), (None, None));
    assert!(session.shelves.is_empty());
    // 接上但讀不到（沒有資料庫）：說明原因
    session.load(volume.path(), Some(&make_library(&[NOVEL], &[], &[])));
    assert!(session.problem.is_some());
}

#[test]
fn lines_and_empty_states() {
    assert_eq!(location("第二章", Some(25)), "第二章，章節 25%");
    assert_eq!(location(" ", Some(25)), "章節 25%");
    assert_eq!(location("", None), "");
    assert_eq!(location("序", None), "序");
    let missing = empty_state(Some("沒有 WordList 表"), 0, "生字", "提示");
    assert_eq!(missing, Some(("讀不到生字".to_owned(), "沒有 WordList 表".to_owned())));
    assert_eq!(empty_state(None, 0, "生字", "提示"), Some(("Kobo 上還沒有生字".to_owned(), "提示".to_owned())));
    assert_eq!(empty_state(None, 3, "生字", "提示"), None);
    let session = session();
    let note = session.notebook.unwrap().notes.items.into_iter().find(|item| !item.annotation.note.is_empty()).unwrap();
    let line = note_line(&note);
    assert_eq!((line.kind.as_str(), line.location.as_str()), ("筆記", "第二章 星港，章節 60%"));
    assert_eq!(line.created, "2026-03-02 21:00");
}

#[test]
fn markups_view_has_its_own_search_and_previews_on_load() {
    // 合成樣本：一頁有頁面截圖與筆跡的手寫、一頁找不到檔案（加在星河旅人上）
    let volume = tempfile::tempdir().unwrap();
    let folder = volume.path().join(MARKUPS_RELATIVE);
    fs::create_dir_all(&folder).unwrap();
    RgbImage::from_pixel(960, 1280, Rgb([255, 255, 255])).save(folder.join("markup-1.jpg")).unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="128"><path d="M1 1 L90 120" stroke="black"/></svg>"#;
    fs::write(folder.join("markup-1.svg"), svg).unwrap();
    let mut items = session().notebook.unwrap().notes.items;
    let mut markup = items.iter().find(|item| item.book_id == NOVEL).unwrap().clone();
    markup.annotation.kind = AnnotationKind::Markup;
    markup.bookmark_id = "markup-1".to_owned();
    let mut missing = markup.clone();
    missing.bookmark_id = "markup-2".to_owned();
    items.extend([markup, missing]);
    let entries = load_entries(volume.path(), &items);
    assert_eq!(entries.len(), 2);
    // 預覽縮到寬 480、等比例
    assert_eq!(entries[0].preview.as_ref().unwrap().dimensions(), (480, 640));
    assert!(entries[1].preview.as_ref().unwrap_err().contains("找不到"));

    let mut session = NotesSession { pages: entries, ..shelved() };
    let shown = |notes: &NotesSession| notes.pages.iter().filter(|entry| notes.shows_page(entry)).count();
    assert_eq!(NotesView::from_index(2), NotesView::Markups);
    session.view = NotesView::Markups;
    session.set_search("沒有這段");
    session.toggle_kind(ALL_KEY);
    assert_eq!((session.markups.text.as_str(), session.notes.text.as_str()), ("沒有這段", ""));
    assert_eq!(shown(&session), 0);
    session.set_search("");
    assert_eq!(shown(&session), 2);
    // 手寫頁的書櫃清單只有星河旅人所在的書櫃；只勾未分類時都不顯示
    assert_eq!(listed(&session.shelf_choices()), [("小說", 1, true), ("輕小說", 1, true)]);
    session.toggle_shelf("小說", false);
    session.toggle_shelf("輕小說", false);
    assert_eq!(shown(&session), 0);
    // 斷線：手寫頁清空
    session.load(volume.path(), None);
    assert_eq!(session.pages.len(), 0);
}

mod deletion {
    use super::super::deleting::{
        Scope, checked_deletion, confirm_title, dialog_lines, note_deletion, shown, word_deletion,
    };
    use super::*;
    use crate::edits::notes::{Deletion, SkipReason, WHOLE_WORD_LIST, require_deletable};

    const STORE_NOTE: &str = "bookmark-6";

    fn ids(deletion: &Deletion) -> Vec<&str> {
        deletion.notes.iter().map(|item| item.bookmark_id.as_str()).collect()
    }

    #[test]
    fn select_all_checks_the_current_filter_and_skips_store_books_when_deleting() {
        let mut session = session();
        let items: Vec<NoteItem> = shown(&session, Scope::Page, None).into_iter().cloned().collect();
        let refs: Vec<&NoteItem> = items.iter().collect();
        session.checks.toggle_all(Scope::Page, &refs);
        assert!(session.checks.all_checked(Scope::Page, &refs));
        let deletion = checked_deletion(&session, Scope::Page, None);
        let mut kept = ids(&deletion);
        kept.sort_unstable();
        assert_eq!(kept, ["bookmark-1", "bookmark-2", "bookmark-3", "bookmark-5"], "隱藏的不列、書城書略過");
        assert_eq!(deletion.skipped.len(), 1);
        assert_eq!(
            (deletion.skipped[0].item.bookmark_id.as_str(), deletion.skipped[0].reason),
            (STORE_NOTE, SkipReason::Store)
        );
        let lines = dialog_lines(&deletion, false);
        assert!(lines.iter().any(|line| line.starts_with("略過") && line.contains("書城書")), "{lines:?}");
        assert_eq!(confirm_title(&deletion), "刪除 4 則書籤與標註？");
        // 再按一次是取消全選
        session.checks.toggle_all(Scope::Page, &refs);
        assert!(checked_deletion(&session, Scope::Page, None).is_empty());
    }

    #[test]
    fn only_checked_rows_inside_the_filter_count() {
        let mut session = session();
        session.checks.toggle(Scope::Page, "bookmark-1");
        session.checks.toggle(Scope::Page, "bookmark-5");
        session.set_search("星港");
        assert_eq!(ids(&checked_deletion(&session, Scope::Page, None)), ["bookmark-1"], "篩選掉的不刪");
        session.checks.toggle(Scope::Page, "bookmark-1");
        assert!(checked_deletion(&session, Scope::Page, None).is_empty(), "再點一次取消勾選");
        // 側欄的勾選跟筆記頁分開
        session.checks.toggle(Scope::Book, "bookmark-2");
        assert_eq!(ids(&checked_deletion(&session, Scope::Book, Some(NOVEL))), ["bookmark-2"]);
        assert!(checked_deletion(&session, Scope::Book, None).is_empty(), "沒選一本書時沒有側欄勾選");
    }

    #[test]
    fn store_only_selection_is_explained_without_confirming() {
        let session = session();
        let deletion = note_deletion(&session, STORE_NOTE);
        let problem = require_deletable(&deletion).unwrap_err();
        assert!(problem.message().contains("書城書的標註會跟帳號同步"), "{}", problem.message());
        let line = note_line(&deletion.skipped[0].item);
        assert_eq!(line.locked, SkipReason::Store.label(), "卡片上寫出不能刪的原因");
    }

    #[test]
    fn word_confirmation_says_whole_word_list() {
        let session = session();
        let deletion = word_deletion(&session, "航標");
        assert_eq!(deletion.words.len(), 1);
        assert_eq!(confirm_title(&deletion), "從整個生字本刪除「航標」？");
        assert!(dialog_lines(&deletion, false).iter().any(|line| line.contains(WHOLE_WORD_LIST)));
        assert!(word_deletion(&session, "沒有的字").is_empty());
    }

    #[test]
    fn reload_drops_checks_of_rows_that_are_gone() {
        let mut session = session();
        session.checks.toggle(Scope::Page, "bookmark-1");
        session.checks.toggle(Scope::Book, "gone");
        let items = session.notebook.clone().unwrap().notes.items;
        session.checks.retain_existing(&items);
        assert!(session.checks.is_checked(Scope::Page, "bookmark-1"));
        assert!(!session.checks.is_checked(Scope::Book, "gone"));
        let deletion = checked_deletion(&session, Scope::Page, None);
        session.checks.forget(&deletion);
        assert!(!session.checks.is_checked(Scope::Page, "bookmark-1"), "刪除後拿掉勾選");
    }
}
