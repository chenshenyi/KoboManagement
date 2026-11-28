use std::fs;

use rusqlite::Connection;

use super::*;
use crate::device::notes::{Notebook, query_notebook};

const SCHEMA: &str = include_str!("../../../tests/kobo-fixture/schema.sql");
const DATA: &str = include_str!("../../../tests/kobo-fixture/data.sql");
const STAMP: &str = "20261128-101500";
const MARKUP_INSERT: &str = "insert into Bookmark (BookmarkID, VolumeID, ContentID, StartContainerPath, \
    StartContainerChildIndex, StartOffset, EndContainerPath, EndContainerChildIndex, EndOffset, Hidden, Type) values \
    ('markup-1', 'file:///mnt/onboard/.kobo/google_drive/雲端講義.pdf', 'x', '', 0, 0, '', 0, 0, 'false', 'markup')";

fn fixture() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection.execute_batch(DATA).unwrap();
    connection.execute(MARKUP_INSERT, []).unwrap();
    connection
}

fn notebook(connection: &Connection) -> Notebook {
    query_notebook(connection).unwrap()
}

fn bookmark_ids(connection: &Connection) -> Vec<String> {
    let mut statement = connection.prepare("select BookmarkID from Bookmark order by BookmarkID").unwrap();
    statement.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
}

fn word_texts(connection: &Connection) -> Vec<String> {
    let mut statement = connection.prepare("select Text from WordList order by Text").unwrap();
    statement.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
}

fn select_notes<'a>(notebook: &'a Notebook, ids: &[&str]) -> Vec<&'a NoteItem> {
    notebook.notes.items.iter().filter(|item| ids.contains(&item.bookmark_id.as_str())).collect()
}

fn run(
    connection: &mut Connection,
    deletion: &Deletion,
    recheck: Option<&Recheck<'_>>,
    folder: &Path,
) -> Result<PathBuf, String> {
    let transaction = connection.transaction().map_err(|error| error.to_string())?;
    let staged =
        delete_in_transaction(&transaction, deletion, recheck, folder, STAMP).map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(staged.settle())
}

#[test]
fn store_books_and_markups_are_skipped_with_reasons() {
    let connection = fixture();
    let notebook = notebook(&connection);
    let all: Vec<&NoteItem> = notebook.notes.items.iter().collect();
    let deletion = plan_note_deletion(all);
    let mut kept: Vec<&str> = deletion.notes.iter().map(|item| item.bookmark_id.as_str()).collect();
    kept.sort_unstable();
    assert_eq!(kept, ["bookmark-1", "bookmark-2", "bookmark-3", "bookmark-5"], "隱藏的 bookmark-4 不列出、不刪");
    let skipped: Vec<(&str, SkipReason)> =
        deletion.skipped.iter().map(|skipped| (skipped.item.bookmark_id.as_str(), skipped.reason)).collect();
    assert!(skipped.contains(&("bookmark-6", SkipReason::Store)), "{skipped:?}");
    assert!(skipped.contains(&("markup-1", SkipReason::Markup)), "{skipped:?}");
    let lines = deletion_lines(&deletion, false).join("\n");
    assert!(lines.contains("刪除書籤與標註：4 則（略過 2 則）"), "{lines}");
    assert!(lines.contains(SkipReason::Store.label()) && lines.contains(SkipReason::Markup.label()), "{lines}");
}

#[test]
fn only_unusable_selection_is_refused() {
    let connection = fixture();
    let notebook = notebook(&connection);
    let deletion = plan_note_deletion(select_notes(&notebook, &["bookmark-6", "markup-1"]));
    let problem = require_deletable(&deletion).unwrap_err();
    assert!(matches!(problem, Problem::Refused(_)), "{problem:?}");
    assert!(problem.message().contains("書城書"), "{}", problem.message());
    assert!(matches!(require_deletable(&Deletion::default()), Err(Problem::Usage(_))));
}

#[test]
fn deletes_only_selected_rows_and_saves_them_first() {
    let mut connection = fixture();
    let notebook = notebook(&connection);
    let mut deletion = plan_note_deletion(select_notes(&notebook, &["bookmark-1", "bookmark-3"]));
    deletion.words = notebook.words.items.iter().filter(|item| item.word == "航標").cloned().collect();
    let folder = tempfile::tempdir().unwrap();
    let saved = run(&mut connection, &deletion, None, folder.path()).unwrap();
    assert_eq!(bookmark_ids(&connection), ["bookmark-2", "bookmark-4", "bookmark-5", "bookmark-6", "markup-1"]);
    assert_eq!(word_texts(&connection), ["ephemeral", "lighthouse", "serendipity"]);
    assert_eq!(saved, folder.path().join(format!("{STAMP}.json")));
    let json: serde_json::Value = serde_json::from_str(&fs::read_to_string(&saved).unwrap()).unwrap();
    let ids: Vec<&str> =
        json["Bookmark"].as_array().unwrap().iter().map(|row| row["BookmarkID"].as_str().unwrap()).collect();
    assert_eq!(ids, ["bookmark-1", "bookmark-3"]);
    assert_eq!(json["Bookmark"][1]["Annotation"], "*重點*：對照 [附錄] 的 #3 航線");
    assert_eq!(json["WordList"][0]["Text"], "航標");
    // 同一秒再存一次不覆蓋
    let second = save_rows(folder.path(), STAMP, &SavedRows::default()).unwrap();
    assert!(folder.path().join(format!("{STAMP}-2.json.partial")).exists(), "定案前是暫存檔");
    assert_eq!(second.settle(), folder.path().join(format!("{STAMP}-2.json")));
    // 寫入失敗時刪掉暫存檔，不留下沒真的刪掉的內容
    let third = save_rows(folder.path(), STAMP, &SavedRows::default()).unwrap();
    third.discard();
    let names: Vec<String> =
        fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn any_changed_row_aborts_the_whole_batch() {
    for (label, tamper) in [
        ("改了原文", "update Bookmark set Text = '別的' where BookmarkID = 'bookmark-3'"),
        ("改了筆記", "update Bookmark set Annotation = null where BookmarkID = 'bookmark-3'"),
        ("隱藏了", "update Bookmark set Hidden = 'true' where BookmarkID = 'bookmark-3'"),
        ("刪掉了", "delete from Bookmark where BookmarkID = 'bookmark-3'"),
        ("生字不在了", "delete from WordList where Text = '航標'"),
    ] {
        let mut connection = fixture();
        let notebook = notebook(&connection);
        let mut deletion = plan_note_deletion(select_notes(&notebook, &["bookmark-1", "bookmark-3"]));
        deletion.words = notebook.words.items.iter().filter(|item| item.word == "航標").cloned().collect();
        connection.execute(tamper, []).unwrap();
        let before = (bookmark_ids(&connection), word_texts(&connection));
        let folder = tempfile::tempdir().unwrap();
        let error = run(&mut connection, &deletion, None, folder.path()).unwrap_err();
        assert!(error.contains("整批沒有刪除"), "{label}：{error}");
        assert_eq!((bookmark_ids(&connection), word_texts(&connection)), before, "{label}");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0, "{label}：不符時不另存");
    }
}

/// 交易內用同一套篩選（這裡是 `BookmarkID` 清單）重算
fn replan_ids(connection: &Connection, ids: &[&str]) -> Result<Deletion, String> {
    let notebook = query_notebook(connection).map_err(|error| error.to_string())?;
    Ok(plan_note_deletion(select_notes(&notebook, ids)))
}

#[test]
fn fingerprint_must_match_inside_transaction() {
    let mut connection = fixture();
    let notebook = notebook(&connection);
    let deletion = plan_note_deletion(select_notes(&notebook, &["bookmark-1"]));
    let code = fingerprint(&deletion);
    assert_eq!(code.len(), FINGERPRINT_LENGTH);
    let other = plan_note_deletion(select_notes(&notebook, &["bookmark-1", "bookmark-2"]));
    assert_ne!(fingerprint(&other), code);
    let folder = tempfile::tempdir().unwrap();
    let wider = |current: &Connection| replan_ids(current, &["bookmark-1", "bookmark-2"]);
    let error =
        run(&mut connection, &other, Some(&Recheck { code: &code, replan: &wider }), folder.path()).unwrap_err();
    assert!(error.contains("確認碼"), "{error}");
    // 交易內重算的範圍變了（例：預覽後多了一則符合篩選的）也不寫
    let widened =
        run(&mut connection, &deletion, Some(&Recheck { code: &code, replan: &wider }), folder.path()).unwrap_err();
    assert!(widened.contains("交易內重算"), "{widened}");
    assert_eq!(bookmark_ids(&connection).len(), 7);
    let same = |current: &Connection| replan_ids(current, &["bookmark-1"]);
    run(&mut connection, &deletion, Some(&Recheck { code: &code, replan: &same }), folder.path()).unwrap();
    assert_eq!(bookmark_ids(&connection).len(), 6);
}

#[test]
fn excerpt_keeps_first_line_and_marks_cuts() {
    for (text, expected) in [
        ("短句", "短句"),
        ("第一行\n第二行", "第一行…"),
        (&"字".repeat(EXCERPT_CHARS + 1), &format!("{}…", "字".repeat(EXCERPT_CHARS))),
        ("  ", ""),
    ] {
        assert_eq!(excerpt(text), expected, "{text}");
    }
}
