use std::collections::BTreeSet;
use std::fs;

use rusqlite::Connection;

use super::export::{
    ExportFormat, anki_field, anki_skipped, notes_anki, notes_csv, notes_markdown, save_export, spreadsheet_safe,
    words_anki, words_csv, words_markdown,
};
use super::words::{WordFilter, query_words};
use super::*;

const SCHEMA: &str = include_str!("../../../tests/kobo-fixture/schema.sql");
const DATA: &str = include_str!("../../../tests/kobo-fixture/data.sql");
const NOVEL: &str = "file:///mnt/onboard/Books/小說/星河旅人.kepub.epub";
const DRIVE: &str = "file:///mnt/onboard/.kobo/google_drive/雲端講義.pdf";
const STORE: &str = "11111111-1111-4111-8111-111111111111";

fn fixture() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection.execute_batch(DATA).unwrap();
    connection
}

fn fixture_notebook() -> Notebook {
    query_notebook(&fixture()).unwrap()
}

#[test]
fn fixture_notes_sorted_by_book_title_then_chapter_and_skip_hidden() {
    let notebook = fixture_notebook();
    assert_eq!(notebook.notes.missing, None);
    let listed: Vec<(&str, AnnotationKind)> =
        notebook.notes.items.iter().map(|item| (item.book_id.as_str(), item.annotation.kind)).collect();
    // 書名自然排序：星河旅人、雲端講義、書城書（書名依 data.sql）；同一本依章節順序，隱藏的 bookmark-4 不列
    let mut books: Vec<&str> = listed.iter().map(|(book, _)| *book).collect();
    books.dedup();
    assert_eq!(books.len(), 3, "{listed:?}");
    let novel: Vec<AnnotationKind> = listed.iter().filter(|(book, _)| *book == NOVEL).map(|(_, kind)| *kind).collect();
    assert_eq!(novel, [AnnotationKind::DogEar, AnnotationKind::Highlight, AnnotationKind::Note]);
    let first = notebook.notes.items.iter().find(|item| item.book_id == NOVEL).unwrap();
    assert_eq!(first.author, "林小雨");
    assert_eq!(first.annotation.chapter, "第一章 啟航");
    assert!(notebook.notes.items.iter().all(|item| item.annotation.text != "已刪掉的畫線"));
}

#[test]
fn fixture_words_newest_first_with_book_titles() {
    let words = fixture_notebook().words;
    assert_eq!(words.missing, None);
    let listed: Vec<(&str, &str, &str)> = words
        .items
        .iter()
        .map(|item| (item.word.as_str(), item.book_title.as_str(), item.dictionary_label()))
        .collect();
    assert_eq!(
        listed,
        [
            ("航標", "星河旅人", "未記錄"),
            ("serendipity", "星河旅人", "en"),
            ("ephemeral", "已刪除.epub", "en"),
            ("lighthouse", "", "en"),
        ]
    );
}

#[test]
fn missing_tables_and_columns_give_empty_lists_with_reason() {
    let connection = fixture();
    connection.execute_batch("drop table Bookmark; drop table WordList;").unwrap();
    let notebook = query_notebook(&connection).unwrap();
    assert!(notebook.notes.items.is_empty() && notebook.words.items.is_empty());
    assert!(notebook.notes.missing.as_deref().unwrap().contains("沒有 Bookmark 表"));
    assert!(notebook.words.missing.as_deref().unwrap().contains("沒有 WordList 表"));

    // 欄位比韌體 4.38 少：只有必要欄位也能列出，缺的當成空值
    connection
        .execute_batch(
            "create table Bookmark (BookmarkID TEXT, VolumeID TEXT, Text TEXT);
             insert into Bookmark values ('b', 'file:///mnt/onboard/Books/小說/星河旅人.kepub.epub', '一段字');
             create table WordList (Text TEXT);
             insert into WordList values ('word');",
        )
        .unwrap();
    let partial = query_notebook(&connection).unwrap();
    let item = &partial.notes.items[0];
    assert_eq!((item.book_title.as_str(), item.annotation.kind), ("星河旅人", AnnotationKind::Highlight));
    assert_eq!(item.annotation.chapter_percent, None);
    assert_eq!(partial.words.items[0].word, "word");
    assert_eq!(partial.words.items[0].book_id, "");

    // 缺必要欄位：沒辦法對到書
    connection.execute_batch("drop table Bookmark; create table Bookmark (Text TEXT);").unwrap();
    let notes = query_notes(&connection).unwrap();
    assert!(notes.missing.as_deref().unwrap().contains("沒有 VolumeID 欄"), "{notes:?}");
    connection.execute_batch("drop table WordList; create table WordList (VolumeId TEXT);").unwrap();
    assert!(query_words(&connection).unwrap().missing.as_deref().unwrap().contains("沒有 Text 欄"));
}

#[test]
fn note_filter_by_book_kind_and_text() {
    let notebook = fixture_notebook();
    let items = &notebook.notes.items;
    let count = |filter: &NoteFilter| filter_notes(items, filter).len();
    assert_eq!(count(&NoteFilter::default()), 5);
    assert_eq!(count(&NoteFilter { book: Some(NOVEL.to_owned()), ..NoteFilter::default() }), 3);
    let highlights = BTreeSet::from([AnnotationKind::Highlight]);
    assert_eq!(count(&NoteFilter { kinds: highlights.clone(), ..NoteFilter::default() }), 2);
    let both = NoteFilter { book: Some(STORE.to_owned()), kinds: highlights, text: String::new() };
    assert_eq!(count(&both), 1);
    // 文字不分大小寫、比對筆記、章節與書名
    for (text, expected) in [("重點", 1), ("星港", 2), ("雲端", 1), ("  ", 5), ("沒有這段", 0)] {
        let filter = NoteFilter { text: text.to_owned(), ..NoteFilter::default() };
        assert_eq!(count(&filter), expected, "搜尋「{text}」");
    }
}

#[test]
fn word_filter_by_book_dictionary_and_text() {
    let words = fixture_notebook().words.items;
    let count = |filter: &WordFilter| filter_words(&words, filter).len();
    assert_eq!(count(&WordFilter { book: Some(NOVEL.to_owned()), ..WordFilter::default() }), 2);
    assert_eq!(count(&WordFilter { dictionary: Some("en".to_owned()), ..WordFilter::default() }), 3);
    assert_eq!(count(&WordFilter { dictionary: Some("未記錄".to_owned()), ..WordFilter::default() }), 1);
    assert_eq!(count(&WordFilter { text: "LIGHT".to_owned(), ..WordFilter::default() }), 1);
}

#[test]
fn markdown_groups_by_book_and_escapes() {
    let notebook = fixture_notebook();
    let items: Vec<&NoteItem> = notebook.notes.items.iter().collect();
    let text = notes_markdown(&items, None);
    assert!(text.starts_with("# Kobo 筆記\n\n- 共 5 則：折角 2、畫線 2、筆記 1\n"), "{text}");
    assert_eq!(text.matches("\n## ").count(), 3, "{text}");
    assert!(text.contains("## 星河旅人\n\n- 作者：林小雨\n\n1. **折角**"), "{text}");
    assert!(text.contains("   - 筆記：\\*重點\\*：對照 \\[附錄\\] 的 \\#3 航線"), "{text}");
    assert!(text.ends_with('\n'));
    let empty = notes_markdown(&[], Some("這台 Kobo 的資料庫沒有 Bookmark 表"));
    assert!(empty.contains("- 共 0 則\n") && empty.contains("沒有 Bookmark 表"), "{empty}");
    assert!(notes_markdown(&[], None).contains("沒有符合的書籤或標註。"));
}

#[test]
fn csv_quotes_and_uses_crlf() {
    let notebook = fixture_notebook();
    let novel: Vec<&NoteItem> = notebook.notes.items.iter().filter(|item| item.book_id == NOVEL).collect();
    let text = notes_csv(&novel);
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!(lines[0], "書名,作者,類型,章節,章節位置,原文,筆記,建立時間,ContentID");
    // 畫線原文有換行：整欄加引號，換行留在欄位裡
    assert!(text.contains("\"港口的燈一盞盞亮起，\n像是替遠行的人送別。\""), "{text}");
    assert!(lines[1].starts_with("星河旅人,林小雨,折角,第一章 啟航,40%,她把地圖摺好"), "{text}");
    assert!(text.ends_with("\r\n"));
    let words = fixture_notebook().words.items;
    let word_refs: Vec<_> = words.iter().collect();
    assert!(words_csv(&word_refs).starts_with("單字,來源書,字典,加入時間,ContentID\r\n航標,星河旅人,,"));
    // 公式開頭的欄位加單引號；含逗號時單引號在引號裡面
    for (field, expected) in [("=1+1", "'=1+1"), ("+886", "'+886"), ("-x", "'-x"), ("@a", "'@a"), ("a=b", "a=b")] {
        assert_eq!(spreadsheet_safe(field), expected, "{field}");
    }
    let mut formula = (*novel[0]).clone();
    formula.annotation.text = "=HYPERLINK(\"x\",1)".to_owned();
    assert!(notes_csv(&[&formula]).contains(",\"'=HYPERLINK(\"\"x\"\",1)\","), "{}", notes_csv(&[&formula]));
}

#[test]
fn anki_escapes_html_and_skips_items_without_text() {
    for (input, expected) in [
        ("a<b>&\"c\"", "a&lt;b&gt;&amp;&quot;c&quot;"),
        ("一行\r\n兩行\n三行", "一行<br>兩行<br>三行"),
        ("tab\there", "tab here"),
        ("  前後空白 ", "前後空白"),
        ("#標題 #標籤", "&#35;標題 #標籤"),
    ] {
        assert_eq!(anki_field(input), expected, "{input:?}");
    }
    let notebook = fixture_notebook();
    let items: Vec<&NoteItem> = notebook.notes.items.iter().collect();
    let text = notes_anki(&items);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(&lines[..3], ["#separator:tab", "#html:true", "#tags column:3"]);
    // 雲端講義的折角沒有原文也沒有前後文：略過；星河旅人的折角有前後文，收進去
    assert_eq!(anki_skipped(&items), 1);
    assert_eq!(lines.len(), 3 + 4, "{text}");
    let note = lines.iter().find(|line| line.starts_with("航線圖\t")).unwrap();
    assert_eq!(*note, "航線圖\t*重點*：對照 [附錄] 的 #3 航線<br><br><small>星河旅人 · 第二章 星港</small>\tkobo 筆記");
    let words = fixture_notebook().words.items;
    let word_refs: Vec<_> = words.iter().collect();
    let words_text = words_anki(&word_refs);
    assert!(words_text.contains("\nserendipity\t星河旅人\tkobo 生字 en\n"), "{words_text}");
    assert!(words_text.contains("\nlighthouse\t\tkobo 生字 en\n"), "{words_text}");
}

#[test]
fn words_markdown_table() {
    let words = fixture_notebook().words.items;
    let refs: Vec<_> = words.iter().collect();
    let text = words_markdown(&refs, None);
    assert!(text.contains("| 單字 | 來源書 | 字典 | 加入時間 |\n| --- | --- | --- | --- |\n| 航標 | 星河旅人 | 未記錄 | 2026-03-04 08:00 |"));
    assert!(words_markdown(&[], Some("沒有 WordList 表")).contains("沒有 WordList 表"));
}

#[test]
fn save_refuses_device_and_existing_file() {
    let volume = tempfile::tempdir().unwrap();
    let refused =
        save_export(volume.path(), &volume.path().join("筆記.md"), ExportFormat::Markdown, "x", true).unwrap_err();
    assert!(refused.message().contains("不能存到 Kobo"), "{}", refused.message());
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("筆記.md");
    save_export(volume.path(), &path, ExportFormat::Markdown, "first", false).unwrap();
    let existing = save_export(volume.path(), &path, ExportFormat::Markdown, "second", false).unwrap_err();
    assert!(existing.message().contains("檔案已經存在"), "{}", existing.message());
    assert_eq!(fs::read_to_string(&path).unwrap(), "first");
    save_export(volume.path(), &path, ExportFormat::Markdown, "second", true).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "second");
    // CSV 檔才加 BOM（Excel 才認得 UTF-8）；印到 stdout 的內容不含
    let csv = folder.path().join("筆記.csv");
    save_export(volume.path(), &csv, ExportFormat::Csv, "a,b\r\n", false).unwrap();
    assert_eq!(fs::read_to_string(&csv).unwrap(), "\u{feff}a,b\r\n");
}

#[test]
fn display_title_falls_back_to_file_name_or_id() {
    assert_eq!(display_title(DRIVE, ""), "雲端講義.pdf");
    assert_eq!(display_title(STORE, " "), STORE);
    assert_eq!(display_title(NOVEL, "星河旅人"), "星河旅人");
    assert_eq!(ExportFormat::ALL.map(ExportFormat::extension), ["md", "csv", "txt"]);
}
