//! 書籍資料：用假 Kobo 的資料庫（tests/kobo-fixture）測讀取、規劃、預覽與交易內的寫入。

use std::collections::BTreeMap;

use rusqlite::Connection;
use rusqlite::types::Value;

use super::info::{Origin, file_info, reading_stats};
use super::record::{BookRecord, Column, query_records, query_series_ids};
use super::writing::{execute_metadata, metadata_lines, preview_rows, summary};
use super::*;
use crate::edits::EditError;

const SCHEMA: &str = include_str!("../../../tests/kobo-fixture/schema.sql");
const DATA: &str = include_str!("../../../tests/kobo-fixture/data.sql");
const MANUAL: &str = "file:///mnt/onboard/Books/測試手冊.pdf";
const READING: &str = "file:///mnt/onboard/Books/小說/星河旅人.kepub.epub";
const FOGGY: &str = "file:///mnt/onboard/Books/小說/霧港來信.epub";
const SERIES_2: &str = "file:///mnt/onboard/Books/系列/第2冊.epub";
const STORE: &str = "11111111-1111-4111-8111-111111111111";

fn fixture() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection.execute_batch(DATA).unwrap();
    connection
}

struct Fixture {
    connection: Connection,
    records: Vec<BookRecord>,
    series_ids: BTreeMap<String, String>,
}

impl Fixture {
    fn new() -> Self {
        let connection = fixture();
        let records = query_records(&connection).unwrap();
        let series_ids = query_series_ids(&connection).unwrap();
        Self { connection, records, series_ids }
    }

    fn record(&self, content_id: &str) -> &BookRecord {
        self.records.iter().find(|record| record.content_id == content_id).unwrap()
    }

    fn plan(&self, content_ids: &[&str], edit: &MetaEdit) -> MetaPlan {
        let records: Vec<&BookRecord> = content_ids.iter().map(|content_id| self.record(content_id)).collect();
        plan_metadata(&records, edit, &self.series_ids, &[])
    }

    fn apply(&mut self, plan: &MetaPlan) -> Result<(), EditError> {
        let transaction = self.connection.transaction()?;
        execute_metadata(&transaction, plan)?;
        Ok(transaction.commit()?)
    }

    fn value(&self, content_id: &str, column: &str) -> Value {
        self.connection
            .query_row(&format!("select {column} from content where ContentID = ?"), [content_id], |row| row.get(0))
            .unwrap()
    }
}

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

fn columns(book: &BookChange) -> Vec<Column> {
    book.changes.iter().map(|change| change.column).collect()
}

fn set(value: &str) -> FieldEdit {
    FieldEdit::Set(value.to_owned())
}

#[test]
fn reads_records_and_series_ids() {
    let fixture = Fixture::new();
    let manual = fixture.record(MANUAL);
    assert_eq!(manual.text(Column::Attribution), "Draft Author");
    assert_eq!(manual.chapters_with_attribution, 1);
    assert_eq!(fixture.record(READING).chapters_with_attribution, 0, "章節列的作者是 NULL 不算");
    assert!(!fixture.record("22222222-2222-4222-8222-222222222222").downloaded);
    assert_eq!(fixture.series_ids, BTreeMap::from([("星際".to_owned(), "series-0001".to_owned())]));
}

#[test]
fn author_change_includes_chapters_and_clears_kana() {
    let mut fixture = Fixture::new();
    let plan = fixture.plan(&[MANUAL], &MetaEdit { attribution: set(" 王大明 "), ..MetaEdit::default() });
    assert_eq!(plan.problems, Vec::<String>::new());
    let book = &plan.books[0];
    assert_eq!(columns(book), [Column::Attribution, Column::AttributionKana]);
    assert_eq!(book.changes[0].new, text("王大明"));
    assert_eq!(book.changes[0].note.as_deref(), Some("連同 1 個章節列"));
    assert_eq!(book.changes[1].new, Value::Null);
    assert!(book.changes[1].note.as_deref().unwrap().contains("一併清空"));
    fixture.apply(&plan).unwrap();
    assert_eq!(fixture.value(MANUAL, "Attribution"), text("王大明"));
    assert_eq!(fixture.value(&format!("{MANUAL}#chapter-1"), "Attribution"), text("王大明"));
    assert_eq!(fixture.value(MANUAL, "attributionKana"), Value::Null);
    assert_eq!(fixture.value(MANUAL, "titleKana"), text("まにゅある"), "沒改標題，標題讀音保留");
}

#[test]
fn title_change_clears_title_kana_only_when_present() {
    let fixture = Fixture::new();
    let edit = MetaEdit { title: set("新手冊"), ..MetaEdit::default() };
    assert_eq!(columns(&fixture.plan(&[MANUAL], &edit).books[0]), [Column::Title, Column::TitleKana]);
    assert_eq!(columns(&fixture.plan(&[READING], &edit).books[0]), [Column::Title]);
}

#[test]
fn title_change_leaves_chapter_book_title_alone() {
    let mut fixture = Fixture::new();
    let chapter = format!("{MANUAL}#chapter-1");
    let before = fixture.value(&chapter, "BookTitle");
    let plan = fixture.plan(&[MANUAL], &MetaEdit { title: set("新手冊"), ..MetaEdit::default() });
    fixture.apply(&plan).unwrap();
    assert_eq!(fixture.value(MANUAL, "Title"), text("新手冊"));
    assert_eq!(fixture.value(&chapter, "BookTitle"), before, "章節列的 BookTitle 不動");
}

#[test]
fn every_first_level_field_is_written() {
    let mut fixture = Fixture::new();
    let edit = MetaEdit {
        title: set("霧港"),
        attribution: set("甲"),
        publisher: set("乙出版"),
        description: set("第一行\r\n第二行"),
        language: set("zh_tw"),
        isbn: set("978-986-479-628-1"),
        ..MetaEdit::default()
    };
    let plan = fixture.plan(&[FOGGY], &edit);
    fixture.apply(&plan).unwrap();
    for (column, expected) in [
        ("Title", "霧港"),
        ("Attribution", "甲"),
        ("Publisher", "乙出版"),
        ("Description", "第一行\n第二行"),
        ("Language", "zh-TW"),
        ("ISBN", "9789864796281"),
    ] {
        assert_eq!(fixture.value(FOGGY, column), text(expected), "{column}");
    }
}

#[test]
fn clearing_sets_null_and_empty_is_unchanged() {
    let mut fixture = Fixture::new();
    let edit =
        MetaEdit { publisher: FieldEdit::Clear, language: set("  "), isbn: FieldEdit::Clear, ..MetaEdit::default() };
    let plan = fixture.plan(&[MANUAL, FOGGY], &MetaEdit { isbn: FieldEdit::Keep, ..edit });
    assert_eq!(columns(&plan.books[0]), [Column::Publisher, Column::Language]);
    assert!(plan.books[1].changes.is_empty(), "本來就是空的不算變更");
    fixture.apply(&plan).unwrap();
    assert_eq!(fixture.value(MANUAL, "Publisher"), Value::Null);
    assert_eq!(fixture.value(MANUAL, "Language"), Value::Null);
}

#[test]
fn format_problems_listed_together() {
    let fixture = Fixture::new();
    let edit = MetaEdit {
        title: FieldEdit::Clear,
        language: set("中文"),
        isbn: set("978-986-479-628-5"),
        series: SeriesEdit::Set { name: "x".to_owned(), number: Some("第一集".to_owned()) },
        ..MetaEdit::default()
    };
    let plan = fixture.plan(&[FOGGY], &edit);
    assert_eq!(plan.problems.len(), 4, "{:?}", plan.problems);
    assert!(plan.books[0].changes.is_empty(), "格式不對時什麼都不改");
    assert!(edit.validated().is_err());
}

#[test]
fn store_books_are_read_only() {
    let fixture = Fixture::new();
    for edit in [
        MetaEdit { attribution: set("甲"), ..MetaEdit::default() },
        MetaEdit { read_action: Some(ReadAction::MarkRead), ..MetaEdit::default() },
    ] {
        let plan = fixture.plan(&[FOGGY, STORE], &edit);
        assert!(plan.problems.iter().any(|problem| problem.contains("書城")), "{:?}", plan.problems);
        assert_eq!(plan.books.len(), 1);
    }
}

#[test]
fn multiple_books_only_batchable_fields() {
    let fixture = Fixture::new();
    for edit in [
        MetaEdit { title: set("甲"), ..MetaEdit::default() },
        MetaEdit { description: set("甲"), ..MetaEdit::default() },
        MetaEdit { isbn: FieldEdit::Clear, ..MetaEdit::default() },
        MetaEdit {
            series: SeriesEdit::Set { name: "甲".to_owned(), number: Some("1".to_owned()) },
            ..MetaEdit::default()
        },
    ] {
        let plan = fixture.plan(&[MANUAL, FOGGY], &edit);
        assert!(plan.problems.iter().any(|problem| problem.contains("只能一次改一本")), "{edit:?}");
    }
    let batch = MetaEdit {
        attribution: set("甲"),
        publisher: FieldEdit::Clear,
        language: set("en"),
        series: SeriesEdit::Set { name: "甲".to_owned(), number: None },
        ..MetaEdit::default()
    };
    assert_eq!(fixture.plan(&[MANUAL, FOGGY], &batch).problems, Vec::<String>::new());
    let duplicated = fixture.plan(&[MANUAL, MANUAL], &batch);
    assert!(duplicated.problems.iter().any(|problem| problem.contains("重複列出")));
}

#[test]
fn series_set_reuses_existing_id_and_clear_resets_four_columns() {
    let mut fixture = Fixture::new();
    let join = MetaEdit {
        series: SeriesEdit::Set { name: "星際".to_owned(), number: Some("03".to_owned()) },
        ..MetaEdit::default()
    };
    let joined = fixture.plan(&[FOGGY], &join);
    assert_eq!(joined.warnings, [SERIES_NOTICE]);
    fixture.apply(&joined).unwrap();
    assert_eq!(fixture.value(FOGGY, "SeriesID"), text("series-0001"), "沿用同名系列的 ID");
    assert_eq!(fixture.value(FOGGY, "SeriesNumber"), text("3"));
    assert_eq!(fixture.value(FOGGY, "SeriesNumberFloat"), Value::Real(3.0));

    let fresh =
        MetaEdit { series: SeriesEdit::Set { name: "新系列".to_owned(), number: None }, ..MetaEdit::default() };
    let plan = fixture.plan(&[SERIES_2], &fresh);
    assert_eq!(columns(&plan.books[0]), [Column::Series, Column::SeriesId], "沒給集數時保留原本的集數");
    fixture.apply(&plan).unwrap();
    assert_eq!(fixture.value(SERIES_2, "SeriesID"), text("新系列"), "沒有同名系列時 ID 用名稱");
    assert_eq!(fixture.value(SERIES_2, "SeriesNumber"), text("2"));

    let records = query_records(&fixture.connection).unwrap();
    let record = records.iter().find(|record| record.content_id == SERIES_2).unwrap();
    let clear =
        plan_metadata(&[record], &MetaEdit { series: SeriesEdit::Clear, ..MetaEdit::default() }, &BTreeMap::new(), &[]);
    fixture.apply(&clear).unwrap();
    for column in ["Series", "SeriesID", "SeriesNumber"] {
        assert_eq!(fixture.value(SERIES_2, column), Value::Null, "{column}");
    }
    assert_eq!(fixture.value(SERIES_2, "SeriesNumberFloat"), Value::Real(0.0));
}

#[test]
fn read_actions_change_the_kobo_utilities_columns() {
    let mut fixture = Fixture::new();
    let unread =
        fixture.plan(&[READING], &MetaEdit { read_action: Some(ReadAction::MarkUnread), ..MetaEdit::default() });
    assert_eq!(unread.warnings, [READ_NOTICE]);
    assert_eq!(
        columns(&unread.books[0]),
        [
            Column::ReadStatus,
            Column::PercentRead,
            Column::DateLastRead,
            Column::ChapterIdBookmarked,
            Column::FirstTimeReading
        ]
    );
    fixture.apply(&unread).unwrap();
    for (column, expected) in [
        ("ReadStatus", Value::Integer(0)),
        ("___PercentRead", Value::Integer(0)),
        ("DateLastRead", Value::Null),
        ("ChapterIDBookmarked", Value::Null),
        ("FirstTimeReading", text("true")),
        ("TimeSpentReading", Value::Integer(7530)),
    ] {
        assert_eq!(fixture.value(READING, column), expected, "{column}");
    }
    let read = fixture.plan(&[FOGGY], &MetaEdit { read_action: Some(ReadAction::MarkRead), ..MetaEdit::default() });
    assert_eq!(columns(&read.books[0]), [Column::ReadStatus, Column::FirstTimeReading]);
    fixture.apply(&read).unwrap();
    assert_eq!(fixture.value(FOGGY, "ReadStatus"), Value::Integer(2));
    assert_eq!(fixture.value(FOGGY, "___PercentRead"), Value::Integer(0), "進度保留");
}

#[test]
fn stale_value_rejects_the_whole_transaction() {
    let mut fixture = Fixture::new();
    let edit = MetaEdit { publisher: set("新出版社"), ..MetaEdit::default() };
    let plan = fixture.plan(&[FOGGY, MANUAL], &edit);
    // 預覽之後只差大小寫也算被改過（Title 宣告成 NOCASE）
    fixture.connection.execute("update content set Title = 'manual draft' where ContentID = ?", [MANUAL]).unwrap();
    let title_plan = fixture.plan(&[MANUAL], &MetaEdit { title: set("新標題"), ..MetaEdit::default() });
    fixture.connection.execute("update content set Title = 'MANUAL DRAFT' where ContentID = ?", [MANUAL]).unwrap();
    let error = fixture.apply(&title_plan).unwrap_err().to_string();
    assert!(error.contains("預覽之後被改過"), "{error}");
    fixture.connection.execute("update content set Publisher = '別人改的' where ContentID = ?", [MANUAL]).unwrap();
    assert!(fixture.apply(&plan).is_err());
    assert_eq!(fixture.value(FOGGY, "Publisher"), Value::Null, "第一本也沒寫（同一個交易）");
}

#[test]
fn expectations_detect_outdated_values() {
    let fixture = Fixture::new();
    let edit = MetaEdit { attribution: set("甲"), ..MetaEdit::default() };
    let record = fixture.record(MANUAL);
    let matching = [Expectation::parse("author=Draft Author").unwrap(), Expectation::parse("isbn=").unwrap()];
    assert_eq!(plan_metadata(&[record], &edit, &fixture.series_ids, &matching).problems, Vec::<String>::new());
    let outdated = [Expectation::parse("author=別人").unwrap()];
    let problems = plan_metadata(&[record], &edit, &fixture.series_ids, &outdated).problems;
    assert!(problems[0].contains("已過期"), "{problems:?}");
    assert!(Expectation::parse("作者=甲").is_err_and(|error| error.contains("不認得")));
    assert!(Expectation::parse("author").is_err());
}

#[test]
fn lines_and_preview_rows() {
    let fixture = Fixture::new();
    let edit = MetaEdit { attribution: set("王大明"), ..MetaEdit::default() };
    let plan = fixture.plan(&[MANUAL, READING], &edit);
    assert_eq!(summary(&plan), "共 2 本，變更 2 本、3 個欄位");
    assert_eq!(
        metadata_lines(&plan, false),
        [
            "修改書籍資料：共 2 本，變更 2 本、3 個欄位",
            "  Manual Draft（Books/測試手冊.pdf）",
            "    將把作者「Draft Author」改成「王大明」［連同 1 個章節列］",
            "    將把作者讀音「どらふと」改成（空）［改作者時一併清空，舊的讀音不再對應］",
            "  星河旅人（Books/小說/星河旅人.kepub.epub）",
            "    將把作者「林小雨」改成「王大明」",
        ]
    );
    let rows = preview_rows(&plan);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        (rows[1].label.as_str(), rows[1].before.as_str(), rows[1].after.as_str()),
        ("作者讀音", "どらふと", "（空）")
    );
    assert_eq!(rows[0].detail, "Manual Draft（Books/測試手冊.pdf）");
    let untouched = fixture.plan(&[FOGGY], &MetaEdit { publisher: FieldEdit::Clear, ..MetaEdit::default() });
    assert_eq!(metadata_lines(&untouched, true)[1], "  不變 霧港 來信（Books/小說/霧港來信.epub）");
    assert!(!untouched.has_changes());
    let description = fixture.plan(&[FOGGY], &MetaEdit { description: set("甲\n乙"), ..MetaEdit::default() });
    assert_eq!(metadata_lines(&description, true)[2], "    已把簡介（空）改成「甲 ⏎ 乙」");
}

#[test]
fn reading_stats_and_file_info() {
    let fixture = Fixture::new();
    let stats = reading_stats(fixture.record(READING));
    assert_eq!((stats.status, stats.percent), ("閱讀中", 45));
    assert_eq!(stats.time_spent, "2 小時 5 分鐘");
    assert_eq!(stats.last_read, "2026-03-02 21:15");
    assert_eq!(stats.last_finished, "沒有紀錄");
    let manual = file_info(fixture.record(MANUAL));
    assert_eq!(manual.path.as_deref(), Some("Books/測試手冊.pdf"));
    assert_eq!(
        (manual.format, manual.size.as_str(), manual.date_created.as_str()),
        ("PDF", "50MB", "2026-01-05 10:20")
    );
    assert_eq!((manual.origin, manual.downloaded), (Origin::Sideloaded, true));
    let store = file_info(fixture.record(STORE));
    assert_eq!((store.path, store.origin, store.size.as_str()), (None, Origin::Store, "沒有紀錄"));
    assert_eq!(Origin::of("file:///mnt/onboard/.kobo/google_drive/雲端講義.pdf"), Origin::Drive);
}

#[test]
fn read_action_lines_use_readable_values() {
    let fixture = Fixture::new();
    let plan = fixture.plan(&[READING], &MetaEdit { read_action: Some(ReadAction::MarkUnread), ..MetaEdit::default() });
    assert_eq!(
        metadata_lines(&plan, false)[2..],
        [
            "    將把閱讀狀態「閱讀中」改成「未讀」",
            "    將把進度「45%」改成「0%」",
            "    將把最後閱讀「2026-03-02 21:15」改成（空）",
            "    將把閱讀位置「ch2.xhtml」改成（空）",
            "    將把首次閱讀「否」改成「是」",
            "提醒：",
            "  ！已讀／未讀照 Kobo Utilities 改的欄位組；Kobo 連網同步時可能改回伺服器上的閱讀狀態。",
        ]
    );
}
