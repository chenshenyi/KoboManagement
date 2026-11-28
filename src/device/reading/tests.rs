use std::fs;
use std::path::PathBuf;

use rusqlite::Connection;

use super::markdown::{format_duration, inline_text, reading_log_lines, reading_log_text};
use super::*;

const SCHEMA: &str = include_str!("../../../tests/kobo-fixture/schema.sql");
const DATA: &str = include_str!("../../../tests/kobo-fixture/data.sql");
const NOVEL: &str = "file:///mnt/onboard/Books/小說/星河旅人.kepub.epub";
const ESSAY: &str = "file:///mnt/onboard/Books/散文/山居筆記.pdf";
const DRIVE: &str = "file:///mnt/onboard/.kobo/google_drive/雲端講義.pdf";
const STORE: &str = "11111111-1111-4111-8111-111111111111";

fn fixture_log() -> ReadingLog {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection.execute_batch(DATA).unwrap();
    query_reading_log(&connection).unwrap()
}

fn activity(content_id: &str, title: &str, last_read: &str) -> BookActivity {
    BookActivity {
        content_id: content_id.to_owned(),
        title: title.to_owned(),
        author: String::new(),
        percent_read: 0,
        read_status: READ_STATUS_UNREAD,
        seconds: 0,
        last_read: last_read.to_owned(),
    }
}

fn annotation(kind: AnnotationKind, text: &str) -> Annotation {
    Annotation {
        kind,
        chapter: String::new(),
        chapter_percent: None,
        text: text.to_owned(),
        note: String::new(),
        created: String::new(),
    }
}

#[test]
fn fixture_lists_active_books_most_recent_first() {
    let log = fixture_log();
    let ids: Vec<&str> = log.entries.iter().map(|entry| entry.book.content_id.as_str()).collect();
    assert_eq!(ids, [NOVEL, ESSAY, DRIVE, STORE]);
    // 13 本書（ContentType 6）扣掉 4 本有紀錄的
    assert_eq!(log.untouched, 9);
    assert_eq!(log.total_seconds(), 7530 + 3600);
}

#[test]
fn fixture_annotations_follow_chapter_order_and_skip_hidden() {
    let log = fixture_log();
    let novel = &log.entries[0];
    assert_eq!(novel.book.author, "林小雨");
    let summary: Vec<(AnnotationKind, &str, Option<i64>)> =
        novel.annotations.iter().map(|item| (item.kind, item.chapter.as_str(), item.chapter_percent)).collect();
    assert_eq!(
        summary,
        [
            (AnnotationKind::DogEar, "第一章 啟航", Some(40)),
            (AnnotationKind::Highlight, "第二章 星港", Some(25)),
            (AnnotationKind::Note, "第二章 星港", Some(60)),
        ]
    );
    // 折角沒有 Text，用前後文
    assert_eq!(novel.annotations[0].text, "她把地圖摺好，收進外套口袋");
    assert!(log.entries.iter().flat_map(|entry| &entry.annotations).all(|item| item.text != "已刪掉的畫線"));
    // 對不到章節列：沒有章節名稱，只有位置
    assert_eq!(
        (log.entries[2].annotations[0].chapter.as_str(), log.entries[2].annotations[0].chapter_percent),
        ("", Some(50))
    );
}

#[test]
fn aggregate_keeps_untouched_out_and_unread_dates_last() {
    let books = vec![
        activity("file:///mnt/onboard/b.epub", "第10冊", ""),
        activity("file:///mnt/onboard/c.epub", "沒讀", ""),
        activity("file:///mnt/onboard/d.epub", "第2冊", ""),
        activity("file:///mnt/onboard/a.epub", "舊", "2026-01-01T00:00:00Z"),
        activity("file:///mnt/onboard/e.epub", "新", "2026-05-01T00:00:00.000"),
    ];
    let annotations = vec![
        ("file:///mnt/onboard/b.epub".to_owned(), annotation(AnnotationKind::DogEar, "")),
        ("file:///mnt/onboard/d.epub".to_owned(), annotation(AnnotationKind::DogEar, "")),
        // 書已不在書庫的標註不列
        ("file:///mnt/onboard/gone.epub".to_owned(), annotation(AnnotationKind::Highlight, "x")),
    ];
    let log = aggregate(books, annotations);
    let names: Vec<&str> = log.entries.iter().map(ReadingEntry::name).collect();
    assert_eq!(names, ["新", "舊", "第2冊", "第10冊"]);
    assert_eq!(log.untouched, 1);
    assert_eq!(log.count(AnnotationKind::Highlight), 0);
}

#[test]
fn annotation_kind_from_row() {
    for (kind, text, note, expected) in [
        ("dogear", "", "", AnnotationKind::DogEar),
        ("highlight", "文字", "", AnnotationKind::Highlight),
        ("note", "文字", "想法", AnnotationKind::Note),
        ("markup", "", "", AnnotationKind::Markup),
        ("", "", "想法", AnnotationKind::Note),
        ("", "文字", "", AnnotationKind::Highlight),
        ("", "", "", AnnotationKind::DogEar),
        ("future", "", "", AnnotationKind::Other),
    ] {
        assert_eq!(AnnotationKind::from_row(kind, text, note), expected, "{kind:?} {text:?} {note:?}");
    }
}

#[test]
fn kobo_time_to_minutes() {
    for (raw, expected) in [
        ("2026-03-02T21:15:00Z", "2026-03-02 21:15"),
        ("2026-02-10T08:30:00.000", "2026-02-10 08:30"),
        ("2026-02-10", "2026-02-10"),
        ("", ""),
    ] {
        assert_eq!(kobo_time(raw), expected, "{raw}");
    }
}

#[test]
fn durations() {
    for (seconds, expected) in [
        (0, "沒有紀錄"),
        (-5, "沒有紀錄"),
        (59, "不到 1 分鐘"),
        (60, "1 分鐘"),
        (3600, "1 小時"),
        (7530, "2 小時 5 分鐘"),
    ] {
        assert_eq!(format_duration(seconds), expected, "{seconds}");
    }
}

#[test]
fn inline_text_escapes_markdown_and_joins_lines() {
    assert_eq!(inline_text("*重點*：對照 [附錄]\n的 #3 | a_b"), r"\*重點\*：對照 \[附錄\] 的 \#3 \| a\_b");
}

#[test]
fn markdown_for_fixture() {
    let expected = "\
# Kobo 閱讀紀錄

- 有閱讀紀錄的書：4 本（另有 9 本沒有閱讀紀錄，未列出）
- 累計閱讀時間：3 小時 5 分鐘
- 書籤與標註：折角 2、畫線 2、筆記 1
- 時間是 Kobo 記錄的 UTC 時間

## 星河旅人

- 作者：林小雨
- 檔案：Books/小說/星河旅人.kepub.epub
- 進度：45%（閱讀中）
- 累計閱讀時間：2 小時 5 分鐘
- 最後閱讀：2026-03-02 21:15

### 書籤與標註（3）

1. **折角** · 第一章 啟航，章節 40% · 2026-02-20 09:00
   - 原文：她把地圖摺好，收進外套口袋
2. **畫線** · 第二章 星港，章節 25% · 2026-03-01 10:00
   - 原文：港口的燈一盞盞亮起， 像是替遠行的人送別。
3. **筆記** · 第二章 星港，章節 60% · 2026-03-02 21:00
   - 原文：航線圖
   - 筆記：\\*重點\\*：對照 \\[附錄\\] 的 \\#3 航線

## 山居筆記

- 檔案：Books/散文/山居筆記.pdf
- 進度：100%（已讀完）
- 累計閱讀時間：1 小時
- 最後閱讀：2026-02-10 08:30

## 雲端講義

- 檔案：.kobo/google\\_drive/雲端講義.pdf
- 進度：30%（閱讀中）
- 累計閱讀時間：沒有紀錄
- 最後閱讀：2026-01-01 00:00

### 書籤與標註（1）

1. **折角** · 章節 50% · 2026-01-01 00:00

## 書城示範：已下載

- 來源：書城
- 進度：0%（未讀）
- 累計閱讀時間：沒有紀錄
- 最後閱讀：沒有紀錄

### 書籤與標註（1）

1. **畫線** · 章節 0% · 2026-01-15 12:00
   - 原文：書城書的一段畫線
";
    assert_eq!(reading_log_text(&fixture_log()), expected);
}

#[test]
fn markdown_without_records() {
    let log = ReadingLog { entries: Vec::new(), untouched: 0 };
    assert_eq!(
        reading_log_lines(&log)[2..],
        [
            "- 有閱讀紀錄的書：0 本",
            "- 累計閱讀時間：沒有紀錄",
            "- 書籤與標註：沒有",
            "- 時間是 Kobo 記錄的 UTC 時間",
            "",
            "沒有任何閱讀紀錄。"
        ]
    );
}

fn fixture_volume(root: &Path) -> PathBuf {
    let volume = root.join("KOBOeReader");
    fs::create_dir_all(volume.join(".kobo")).unwrap();
    let connection = Connection::open(volume.join(".kobo/KoboReader.sqlite")).unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection.execute_batch(DATA).unwrap();
    connection.close().unwrap();
    volume
}

#[test]
fn export_writes_file_and_leaves_volume_alone() {
    let root = tempfile::tempdir().unwrap();
    let volume = fixture_volume(root.path());
    let database = volume.join(".kobo/KoboReader.sqlite");
    let before = fs::read(&database).unwrap();
    let output = root.path().join("閱讀紀錄.md");
    let log = export_reading_log(&volume, &output).unwrap();
    assert_eq!(fs::read_to_string(&output).unwrap(), reading_log_text(&log));
    assert_eq!(fs::read(&database).unwrap(), before);
    let mut names: Vec<String> = fs::read_dir(volume.join(".kobo"))
        .unwrap()
        .map(|item| item.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["KoboReader.sqlite"]);
}

#[test]
fn export_refuses_output_on_device() {
    let root = tempfile::tempdir().unwrap();
    let volume = fixture_volume(root.path());
    for output in [volume.join("閱讀紀錄.md"), volume.join(".kobo/../閱讀紀錄.md")] {
        let problem = export_reading_log(&volume, &output).unwrap_err();
        assert!(matches!(problem, Problem::Usage(_)), "{output:?}");
        assert!(problem.message().contains("不能存到 Kobo 上"), "{output:?}");
        assert!(!output.exists(), "{output:?}");
    }
}
