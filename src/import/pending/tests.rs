//! 匯入時暫存的書籍資料：存取、檢查、對已匯入的書算出改動（用假 Kobo 的資料庫）。

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;

use jiff::Timestamp;
use rusqlite::Connection;

use super::*;
use crate::edits::metadata::record::{query_records, query_series_ids};
use crate::fixtures::make_library;

const SCHEMA: &str = include_str!("../../../tests/kobo-fixture/schema.sql");
const DATA: &str = include_str!("../../../tests/kobo-fixture/data.sql");
const MANUAL: &str = "file:///mnt/onboard/Books/測試手冊.pdf";
const NOT_YET: &str = "file:///mnt/onboard/Books/還沒匯入.epub";

/// 測試裡的「現在」：記下的時間（2026-11-25）之後一天
fn now() -> Timestamp {
    "2026-11-26T00:00:00Z".parse().unwrap()
}

fn records() -> (Vec<BookRecord>, BTreeMap<String, String>) {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection.execute_batch(DATA).unwrap();
    (query_records(&connection).unwrap(), query_series_ids(&connection).unwrap())
}

fn info(title: &str) -> BookInfo {
    BookInfo {
        title: Some(title.to_owned()),
        author: Some("作者甲".to_owned()),
        shelves: vec!["新書櫃".to_owned()],
        ..BookInfo::default()
    }
}

fn pending(device: Option<&str>, entries: &[(&str, BookInfo)]) -> PendingFile {
    PendingFile {
        version: FORMAT_VERSION,
        books: entries
            .iter()
            .map(|(content_id, info)| {
                (
                    (*content_id).to_owned(),
                    PendingBook {
                        info: info.clone(),
                        device: device.map(str::to_owned),
                        imported: "2026-11-25T00:00:00Z".to_owned(),
                    },
                )
            })
            .collect(),
    }
}

#[test]
fn info_checks_and_lines() {
    assert!(BookInfo::default().is_empty());
    assert!(!info("標題").is_empty());
    let broken = BookInfo {
        language: Some("不是語言代碼!!".to_owned()),
        series_number: Some("2".to_owned()),
        shelves: vec!["  ".to_owned()],
        ..BookInfo::default()
    };
    let problems = broken.problems();
    assert!(problems.iter().any(|problem| problem.contains("系列")), "{problems:?}");
    assert!(problems.iter().any(|problem| problem.contains("書櫃名稱")), "{problems:?}");
    assert!(problems.len() >= 3, "語言格式也要擋：{problems:?}");
    let described = BookInfo { description: Some("第一行\n第二行".to_owned()), ..info("標題") }.lines();
    assert_eq!(described, ["標題：標題", "作者：作者甲", "簡介：第一行…", "書櫃：新書櫃"]);
}

#[test]
fn store_round_trips_privately_and_remembers() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state/kobo-management/pending-imports.json");
    assert_eq!(load(&path).unwrap(), PendingFile::default(), "沒有檔案是空的");
    remember(&path, vec![(MANUAL.to_owned(), info("新標題")), (NOT_YET.to_owned(), BookInfo::default())], Some("N1"))
        .unwrap();
    let file = load(&path).unwrap();
    assert_eq!(file.books.keys().collect::<Vec<_>>(), [MANUAL], "空的資料不記");
    assert_eq!(file.books[MANUAL].device.as_deref(), Some("N1"));
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!sidecar(&path, WRITING_SUFFIX).exists());
    assert_eq!(forget(&path, &[MANUAL.to_owned()]), None);
    assert!(load(&path).unwrap().books.is_empty());
    fs::write(&path, "not json").unwrap();
    assert!(load(&path).is_err_and(|reason| reason.contains("讀不懂")), "讀不懂時不當成空的（免得蓋掉）");
}

#[test]
fn content_id_follows_the_kobo_path() {
    let volume = Path::new("/Volumes/KOBOeReader");
    assert_eq!(
        content_id_of(volume, &volume.join("Books/小說/書.kepub.epub")).as_deref(),
        Some("file:///mnt/onboard/Books/小說/書.kepub.epub")
    );
    assert_eq!(content_id_of(volume, Path::new("/tmp/書.epub")), None);
}

#[test]
fn plan_applies_imported_books_and_waits_for_the_rest() {
    let (records, series_ids) = records();
    let library = make_library(&[MANUAL], &[], &[]);
    let file = pending(Some("N1"), &[(MANUAL, info("新標題")), (NOT_YET, info("還沒"))]);
    let plan = plan_pending(&file, &records, &series_ids, &library, Some("N1"), now());
    assert_eq!(plan.applied, [MANUAL]);
    assert_eq!(plan.waiting, ["Books/還沒匯入.epub"]);
    assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
    assert!(plan.metadata.has_changes());
    assert!(plan.shelf_actions.contains(&ShelfAction::Create { name: "新書櫃".to_owned(), revive: false }));
    assert!(
        plan.shelf_actions.contains(&ShelfAction::Add { shelf: "新書櫃".to_owned(), content_id: MANUAL.to_owned() })
    );
    let notes = pending_notes(&plan);
    assert_eq!(notes, [OVERWRITE_NOTE, "還沒被 Kobo 匯入，書籍資料先留著：Books/還沒匯入.epub"]);
}

#[test]
fn other_devices_are_left_alone_and_bad_data_is_skipped() {
    let (records, series_ids) = records();
    let library = make_library(&[MANUAL], &[], &[]);
    let other = pending(Some("N2"), &[(MANUAL, info("新標題"))]);
    let plan = plan_pending(&other, &records, &series_ids, &library, Some("N1"), now());
    assert_eq!((plan.applied.len(), plan.waiting.len()), (0, 0), "別台 Kobo 匯入的不碰");
    assert_eq!(plan.other_devices, ["Books/測試手冊.pdf"], "但要提示");
    assert!(pending_notes(&plan).iter().any(|note| note.contains("別台 Kobo")), "{:?}", pending_notes(&plan));
    let broken = pending(None, &[(MANUAL, BookInfo { language: Some("??".to_owned()), ..BookInfo::default() })]);
    let skipped = plan_pending(&broken, &records, &series_ids, &library, Some("N1"), now());
    assert_eq!(skipped.applied, Vec::<String>::new());
    assert_eq!(skipped.skipped.len(), 1, "{:?}", skipped.skipped);
}

#[test]
fn old_waiting_books_are_flagged_and_can_be_cleared() {
    let (records, series_ids) = records();
    let library = make_library(&[MANUAL], &[], &[]);
    let mut file = pending(Some("N1"), &[(MANUAL, info("新標題")), (NOT_YET, info("還沒"))]);
    let later: Timestamp = "2027-01-10T00:00:00Z".parse().unwrap();
    let plan = plan_pending(&file, &records, &series_ids, &library, Some("N1"), later);
    assert_eq!(plan.stale, ["Books/還沒匯入.epub"], "已匯入的照寫，只有還在等的算太舊");
    assert_eq!(plan.applied, [MANUAL]);
    let notes = pending_notes(&plan);
    assert!(notes.iter().any(|note| note.starts_with("記下超過 30 天")), "{notes:?}");
    assert!(notes.contains(&CLEAR_HOW.to_owned()), "{notes:?}");

    // 已經匯入（資料庫有）只是還沒歸櫃的：不算太舊，標「可以歸櫃」，--stale 不清
    let on_kobo = BTreeSet::from([MANUAL.to_owned()]);
    let context = listing::Context { device: Some("N1"), on_kobo: Some(&on_kobo), now: later };
    assert_eq!(listing::plan_clear(&file, listing::ClearScope::Stale, &context), [NOT_YET], "只清還沒被匯入的");
    let lines = listing::pending_lines(&file, &context);
    assert!(lines.iter().any(|line| line.contains("測試手冊.pdf（記下於 2026-11-25，可以歸櫃）")), "{lines:?}");
    assert!(
        lines.iter().any(|line| line.contains("還沒匯入.epub（記下於 2026-11-25，超過 30 天還沒被 Kobo 匯入）")),
        "{lines:?}"
    );
    // Kobo 沒接上：不知道匯入了沒，不標太舊
    let unknown = listing::Context { on_kobo: None, ..context };
    assert_eq!(listing::plan_clear(&file, listing::ClearScope::Stale, &unknown), Vec::<String>::new());

    file.books.get_mut(MANUAL).unwrap().device = Some("N2".to_owned());
    let recent = listing::Context { now: now(), ..context };
    let stale = listing::plan_clear(&file, listing::ClearScope::Stale, &recent);
    assert_eq!(stale, [MANUAL], "別台的也算（就算資料庫裡有同路徑的書）");
    assert_eq!(listing::plan_clear(&file, listing::ClearScope::All, &recent).len(), 2);
    let listed = listing::pending_lines(&file, &recent);
    assert!(listed.iter().any(|line| line.contains("測試手冊.pdf（記下於 2026-11-25，別台 Kobo）")), "{listed:?}");
    assert_eq!(listing::clear_lines(&stale, false)[1], "  Books/測試手冊.pdf");

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pending-imports.json");
    save(&path, &file).unwrap();
    remove_books(&path, &stale).unwrap();
    assert_eq!(load(&path).unwrap().books.keys().collect::<Vec<_>>(), [NOT_YET]);
}

#[test]
fn retarget_renames_or_drops_the_old_shelf_on_this_device_only() {
    use crate::edits::shelving::manage::ShelfEdit;
    let shelf_only = BookInfo { shelves: vec!["新書櫃".to_owned()], ..BookInfo::default() };
    let mut file = pending(Some("N1"), &[(MANUAL, info("手冊")), (NOT_YET, shelf_only)]);
    let mut other = pending(Some("N2"), &[(MANUAL, info("手冊"))]);
    let rename = ShelfEdit::Rename { from: "新書櫃".to_owned(), to: "長篇".to_owned() };
    assert_eq!(retarget::retarget(&mut other, &rename, Some("N1")), 0, "別台 Kobo 的不動");
    assert_eq!(retarget::retarget(&mut file.clone(), &ShelfEdit::Create("新書櫃".to_owned()), Some("N1")), 0);
    let mut renamed = file.clone();
    assert_eq!(retarget::retarget(&mut renamed, &rename, Some("N1")), 2);
    assert!(renamed.books.values().all(|book| book.info.shelves == ["長篇"]));
    assert_eq!(retarget::retarget(&mut file, &ShelfEdit::Delete("新書櫃".to_owned()), Some("N1")), 2);
    assert_eq!(file.books.keys().collect::<Vec<_>>(), [MANUAL], "只指定了書櫃的書整筆拿掉");
    assert!(file.books.values().all(|book| book.info.shelves.is_empty()));
}
