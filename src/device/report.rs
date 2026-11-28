//! 把書庫狀態排成要印出的文字行（純函式）。

use std::cmp::Ordering;
use std::collections::HashSet;
use std::iter;

use unicode_width::UnicodeWidthStr;

use crate::device::layout::{book_stem, posix_name, relative_path, title_matches_file};
use crate::device::library::{Book, Library, READ_STATUS_FINISHED, READ_STATUS_READING, READ_STATUS_UNREAD};
use crate::device::natural::natural_order;
use crate::maintenance::JunkCount;

/// 狀態欄的顯示寬度（最長的標籤「閱讀中」佔 6 格），不足的以全形空白補齊、剩一格再補半形空白
const STATUS_WIDTH: usize = 6;
const FULL_WIDTH_SPACE: char = '\u{3000}';
const FULL_WIDTH_SPACE_WIDTH: usize = 2;
/// 垃圾桶裡只有 `._*`、`.DS_Store`（Finder 看起來是空的）
pub const HIDDEN_ONLY: &str = "只有系統隱藏檔";
const DRIVE_HINT: &str = "在 Kobo 的 Google Drive 裡點選才會下載";
const SIZE_STEP: f64 = 1024.0;
const SMALLER_UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
const LARGEST_UNIT: &str = "TB";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskUsage {
    pub total: u64,
    pub used: u64,
    pub free: u64,
}

pub const fn read_status_label(status: i64) -> &'static str {
    match status {
        READ_STATUS_UNREAD => "未讀",
        READ_STATUS_READING => "閱讀中",
        READ_STATUS_FINISHED => "已讀完",
        _ => "?",
    }
}

/// 閱讀狀態標籤補到同樣的顯示寬度，讓後面的欄位對齊
pub fn status_cell(status: i64) -> String {
    let label = read_status_label(status);
    let missing = STATUS_WIDTH.saturating_sub(label.width());
    let full_width: String = iter::repeat_n(FULL_WIDTH_SPACE, missing.div_euclid(FULL_WIDTH_SPACE_WIDTH)).collect();
    let half_width = " ".repeat(missing.rem_euclid(FULL_WIDTH_SPACE_WIDTH));
    format!("{label}{full_width}{half_width}")
}

/// 同 Python 版：小於 1024 的單位取整數，最大單位（TB）留一位小數
pub fn format_size(size: u64) -> String {
    #[expect(clippy::cast_precision_loss, clippy::as_conversions, reason = "顯示用的約略大小")]
    let mut value = size as f64;
    for unit in SMALLER_UNITS {
        if value < SIZE_STEP {
            return format!("{value:.0}{unit}");
        }
        value /= SIZE_STEP;
    }
    format!("{value:.1}{LARGEST_UNIT}")
}

pub fn is_sideloaded(book: &Book) -> bool {
    relative_path(&book.content_id).is_some()
}

pub fn book_lines(library: &Library) -> Vec<String> {
    let mut sideloaded: Vec<(&str, &Book)> =
        library.books.iter().filter_map(|book| Some((relative_path(&book.content_id)?, book))).collect();
    // 列出的是相對路徑，依路徑自然排序：同資料夾的書排在一起，資料夾內跟 books 一樣依檔名
    sideloaded.sort_by(|(left, _), (right, _)| natural_order(left, right));
    let store: Vec<&Book> = library.books.iter().filter(|book| !is_sideloaded(book)).collect();
    let mut lines = vec![format!("== 側載書籍 {} 本", sideloaded.len())];
    lines.extend(sideloaded.iter().map(|(relative, book)| {
        format!("  [{}] {:>3}%  {relative}", status_cell(book.read_status), book.percent_read)
    }));
    let not_downloaded = store.iter().filter(|book| !book.downloaded).count();
    lines.push(format!("\n== Kobo 書城書籍 {} 本（{not_downloaded} 本未下載）", store.len()));
    lines.extend(store.iter().map(|book| format!("  {}", book.title)));
    lines
}

/// 沒刪除的書櫃，照名稱的 [`natural_order`]（跟書名同一套：英文、數字在前，中文照筆畫）
pub fn live_shelves(library: &Library) -> Vec<&str> {
    let mut names: Vec<&str> =
        library.shelves.iter().filter(|(_, deleted)| !**deleted).map(|(name, _)| name.as_str()).collect();
    names.sort_by(|left, right| natural_order(left, right));
    names
}

/// 這本書目前所在的書櫃（不含已刪除的書櫃）
pub fn book_shelves<'a>(library: &'a Library, content_id: &str) -> Vec<&'a str> {
    live_shelves(library)
        .into_iter()
        .filter(|name| library.memberships.contains(&((*name).to_owned(), content_id.to_owned())))
        .collect()
}

/// 書櫃裡、書庫中還有的書
pub fn shelf_members<'a>(library: &'a Library, shelf: &str) -> Vec<&'a Book> {
    library
        .memberships
        .iter()
        .filter(|(name, _)| name == shelf)
        .filter_map(|(_, content_id)| library.books.iter().find(|book| &book.content_id == content_id))
        .collect()
}

pub fn unshelved_books(library: &Library) -> Vec<&Book> {
    let shelved: HashSet<&str> = live_shelves(library)
        .into_iter()
        .flat_map(|shelf| shelf_members(library, shelf))
        .map(|book| book.content_id.as_str())
        .collect();
    let mut books: Vec<&Book> =
        library.books.iter().filter(|book| !shelved.contains(book.content_id.as_str())).collect();
    books.sort_by(|left, right| compare_books(left, right));
    books
}

/// books 列表的順序：依顯示名稱（[`book_name`]）以 [`natural_order`] 排序，跟 shelves 相同
pub fn compare_books(left: &Book, right: &Book) -> Ordering {
    natural_order(book_name(left), book_name(right))
}

pub fn book_name(book: &Book) -> &str {
    relative_path(&book.content_id).map_or(book.title.as_str(), posix_name)
}

pub fn book_entry(book: &Book) -> String {
    let note = match relative_path(&book.content_id) {
        None => store_note(book).to_owned(),
        // Kobo 書庫顯示的是標題；跟檔名不同時一併列出（跟視窗書庫頁的「標題跟檔名不同」用同一個比對）
        Some(relative) if title_matches_file(&book.title, book_stem(relative)) => String::new(),
        Some(_) => format!("（標題：{}）", book.title),
    };
    format!(
        "    [{}] {:>3}%  {:<5}  {}{note}",
        status_cell(book.read_status),
        book.percent_read,
        book.format,
        book_name(book)
    )
}

const fn store_note(book: &Book) -> &'static str {
    if book.downloaded { "（書城）" } else { "（書城，未下載）" }
}

/// 書櫃成員的顯示名稱：側載書用檔名；書城書的 `ContentID` 是 UUID，改用標題加註記
fn member_name(library: &Library, content_id: &str) -> String {
    let store_book = relative_path(content_id)
        .is_none()
        .then(|| library.books.iter().find(|book| book.content_id == content_id))
        .flatten();
    store_book.map_or_else(|| posix_name(content_id).to_owned(), |book| format!("{}{}", book.title, store_note(book)))
}

pub fn shelf_lines(library: &Library) -> Vec<String> {
    let mut lines = vec!["\n== 書櫃".to_owned()];
    for name in live_shelves(library) {
        let count = shelf_members(library, name).len();
        let note = if count == 0 { "  ← 空書櫃" } else { "" };
        lines.push(format!("  {name}（{count} 本）{note}"));
    }
    lines.push(format!("  未分類（{} 本，執行 books 查看）", unshelved_books(library).len()));
    lines
}

pub fn pending_drive_paths(library: &Library) -> Vec<&str> {
    library
        .drive_items
        .iter()
        .filter(|item| !item.downloaded)
        .map(|item| item.path.strip_prefix('/').unwrap_or(&item.path))
        .collect()
}

/// 依書櫃列出每一本書，沒有書櫃的列在「未分類」
pub fn bookshelf_lines(library: &Library, unshelved_only: bool) -> Vec<String> {
    let mut lines = Vec::new();
    if !unshelved_only {
        for name in live_shelves(library) {
            let mut members = shelf_members(library, name);
            members.sort_by(|left, right| compare_books(left, right));
            lines.push(format!("■ {name}（{} 本）", members.len()));
            lines.extend(members.into_iter().map(book_entry));
        }
    }
    let unshelved = unshelved_books(library);
    lines.push(format!("■ 未分類（{} 本）", unshelved.len()));
    lines.extend(unshelved.into_iter().map(book_entry));
    let pending = pending_drive_paths(library);
    if !pending.is_empty() && !unshelved_only {
        lines.push(format!("\n== Google Drive 上還沒下載到 Kobo 的檔案 {} 個（{DRIVE_HINT}）", pending.len()));
        lines.extend(pending.iter().map(|path| format!("    {path}")));
    }
    lines
}

/// 垃圾桶算裡面的項目（[`JunkCount`]）；只有系統隱藏檔時不寫「0 項」
pub fn junk_summary_lines(counts: &[JunkCount]) -> Vec<String> {
    let total = counts.iter().map(|count| count.size).sum();
    let mut lines = vec![format!("\n== 可清除殘留（共 {}，執行 clean 查看細節）", format_size(total))];
    lines.extend(counts.iter().map(|count| {
        let amount = if count.hidden_only() { HIDDEN_ONLY.to_owned() } else { format!("{} 項", count.count) };
        format!("  {}: {amount}，{}", count.kind.label(), format_size(count.size))
    }));
    lines
}

pub fn report_lines(library: &Library, usage: DiskUsage, junk: &[JunkCount], unindexed: &[String]) -> Vec<String> {
    let mut lines = vec![format!(
        "== 容量：已用 {} / {}，剩餘 {}\n",
        format_size(usage.used),
        format_size(usage.total),
        format_size(usage.free)
    )];
    lines.extend(book_lines(library));
    let pending = pending_drive_paths(library);
    if !pending.is_empty() {
        lines.push(format!("\n== Google Drive 上還沒下載到 Kobo 的檔案 {} 個（執行 books 查看）", pending.len()));
    }
    lines.extend(shelf_lines(library));
    if !unindexed.is_empty() {
        lines.push("\n== 尚未被 Kobo 匯入的檔案（退出 USB 後會自動匯入）".to_owned());
        lines.extend(unindexed.iter().map(|relative| format!("  {relative}")));
    }
    lines.extend(junk_summary_lines(junk));
    lines
}

/// 依書櫃列出成員的顯示名稱，同一書櫃內以 [`natural_order`] 排序
pub fn membership_lines(library: &Library) -> Vec<String> {
    let mut lines = Vec::new();
    for name in live_shelves(library) {
        lines.push(format!("■ {name}"));
        let mut members: Vec<String> = library
            .memberships
            .iter()
            .filter(|(shelf, _)| shelf == name)
            .map(|(_, content_id)| member_name(library, content_id))
            .collect();
        members.sort_by(|left, right| natural_order(left, right));
        lines.extend(members.iter().map(|member| format!("    {member}")));
    }
    lines
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::device::library::{BookFormat, DriveItem};
    use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_book, memberships, shelves, titled};
    use crate::maintenance::junk::JunkKind;

    const OTHER_STORE_ID: &str = "9d0c5c1e-6f2a-4b8e-9a51-3f7e2d1c0b4a";

    #[test]
    fn format_size_units() {
        for (size, expected) in [(0, "0B"), (1023, "1023B"), (2048, "2KB"), (52 * 1024 * 1024, "52MB")] {
            assert_eq!(format_size(size), expected);
        }
    }

    #[test]
    fn report_marks_empty_shelf_and_counts_junk() {
        let library = Library {
            books: vec![make_book(TOUR_PDF), Book { downloaded: false, ..titled(STORE_ID, "茶道全書") }],
            shelves: shelves(&[("美術社", false), ("教材", false), ("已刪除", true)]),
            memberships: memberships(&[("美術社", TOUR_PDF)]),
            drive_items: Vec::new(),
        };
        let junk = [
            JunkCount { kind: JunkKind::Trash, count: 0, size: 2048 },
            JunkCount { kind: JunkKind::AppleDouble, count: 1, size: 4096 },
        ];
        let usage = DiskUsage { total: 4096, used: 2048, free: 2048 };
        let lines = report_lines(&library, usage, &junk, &["Books/new.epub".to_owned()]);
        for expected in [
            "  教材（0 本）  ← 空書櫃",
            "  美術社（1 本）",
            "  未分類（1 本，執行 books 查看）",
            "\n== Kobo 書城書籍 1 本（1 本未下載）",
            "  Books/new.epub",
            "\n== 可清除殘留（共 6KB，執行 clean 查看細節）",
            "  Finder 垃圾桶: 只有系統隱藏檔，2KB",
            "  AppleDouble: 1 項，4KB",
        ] {
            assert!(lines.iter().any(|line| line == expected), "缺少 {expected:?}：{lines:#?}");
        }
        assert!(!lines.join("\n").contains("已刪除"));
    }

    fn bookshelf_library() -> Library {
        Library {
            books: vec![
                make_book(TOUR_PDF),
                Book { format: BookFormat::Kepub, ..make_book(NOVEL_EPUB) },
                Book { downloaded: false, format: BookFormat::Other, ..titled(STORE_ID, "茶道全書") },
            ],
            shelves: shelves(&[("美術社", false), ("已刪除", true)]),
            memberships: memberships(&[("美術社", TOUR_PDF), ("已刪除", NOVEL_EPUB)]),
            drive_items: vec![
                DriveItem { path: "/春演-山谷之歌.pdf".to_owned(), downloaded: true },
                DriveItem { path: "/DS01/夢境.pdf".to_owned(), downloaded: false },
            ],
        }
    }

    #[test]
    fn groups_by_shelf_with_unshelved_last() {
        assert_eq!(
            bookshelf_lines(&bookshelf_library(), false),
            [
                "■ 美術社（1 本）",
                "    [未讀\u{3000}]   0%  PDF    春演-山谷之歌.pdf",
                "■ 未分類（2 本）",
                "    [未讀\u{3000}]   0%  KEPUB  書海奇航.kepub.epub",
                "    [未讀\u{3000}]   0%  OTHER  茶道全書（書城，未下載）",
                "\n== Google Drive 上還沒下載到 Kobo 的檔案 1 個（在 Kobo 的 Google Drive 裡點選才會下載）",
                "    DS01/夢境.pdf",
            ]
        );
    }

    #[test]
    fn entry_shows_title_when_different_from_file_name() {
        assert_eq!(
            book_entry(&titled(TOUR_PDF, "Arcadia")),
            "    [未讀\u{3000}]   0%  PDF    春演-山谷之歌.pdf（標題：Arcadia）"
        );
        // 只差在空白或連字號不算不同（跟視窗書庫頁的「標題跟檔名不同」同一個比對）
        for title in ["春演-山谷之歌", "春演 山谷之歌", "春演山谷之歌"] {
            assert_eq!(
                book_entry(&titled(TOUR_PDF, title)),
                "    [未讀\u{3000}]   0%  PDF    春演-山谷之歌.pdf",
                "{title}"
            );
        }
    }

    #[test]
    fn status_cell_pads_to_display_width() {
        for (status, expected) in [
            (READ_STATUS_UNREAD, "未讀\u{3000}"),
            (READ_STATUS_READING, "閱讀中"),
            (READ_STATUS_FINISHED, "已讀完"),
            (-1, "?\u{3000}\u{3000} "),
        ] {
            let cell = status_cell(status);
            assert_eq!(cell, expected, "狀態 {status}");
            assert_eq!(cell.width(), STATUS_WIDTH, "狀態 {status}");
        }
    }

    #[test]
    fn report_aligns_status_column() {
        let library = Library {
            books: vec![make_book(TOUR_PDF), Book { read_status: READ_STATUS_READING, ..make_book(NOVEL_EPUB) }],
            ..bookshelf_library()
        };
        let lines = book_lines(&library);
        assert_eq!(lines[1], "  [未讀\u{3000}]   0%  .kobo/google_drive/春演-山谷之歌.pdf");
        assert_eq!(lines[2], "  [閱讀中]   0%  Books/小說/書海奇航.kepub.epub");
    }

    #[test]
    fn report_sorts_sideloaded_paths_naturally() {
        let series = |name: &str| format!("file:///mnt/onboard/Books/系列/{name}.epub");
        let library = Library {
            books: ["第10冊", "第2冊", "Zebra", "apple"]
                .map(|name| make_book(&series(name)))
                .into_iter()
                .chain([make_book(TOUR_PDF)])
                .collect(),
            ..bookshelf_library()
        };
        let paths: Vec<String> = book_lines(&library)
            .into_iter()
            .skip(1)
            .take(5)
            .map(|line| line.split("%  ").nth(1).unwrap().to_owned())
            .collect();
        assert_eq!(
            paths,
            [
                ".kobo/google_drive/春演-山谷之歌.pdf",
                "Books/系列/apple.epub",
                "Books/系列/Zebra.epub",
                "Books/系列/第2冊.epub",
                "Books/系列/第10冊.epub"
            ]
        );
    }

    #[test]
    fn memberships_show_store_titles() {
        let library = Library {
            books: vec![
                make_book(TOUR_PDF),
                titled(STORE_ID, "茶道全書"),
                Book { downloaded: false, ..titled(OTHER_STORE_ID, "夢境") },
            ],
            shelves: shelves(&[("美術社", false)]),
            memberships: memberships(&[("美術社", TOUR_PDF), ("美術社", STORE_ID), ("美術社", OTHER_STORE_ID)]),
            drive_items: Vec::new(),
        };
        assert_eq!(
            membership_lines(&library),
            ["■ 美術社", "    春演-山谷之歌.pdf", "    茶道全書（書城）", "    夢境（書城，未下載）"]
        );
    }

    #[test]
    fn memberships_sorted_naturally_by_display_name() {
        let volume = |number: u32| format!("file:///mnt/onboard/Books/第{number}冊.epub");
        let library = Library {
            books: [10, 2, 1].map(|number| make_book(&volume(number))).into(),
            shelves: shelves(&[("系列", false)]),
            memberships: memberships(&[("系列", &volume(10)), ("系列", &volume(2)), ("系列", &volume(1))]),
            drive_items: Vec::new(),
        };
        assert_eq!(membership_lines(&library), ["■ 系列", "    第1冊.epub", "    第2冊.epub", "    第10冊.epub"]);
    }

    #[test]
    fn books_sorted_naturally_by_display_name() {
        let library = Library {
            books: vec![
                make_book("file:///mnt/onboard/Books/第10冊.epub"),
                titled(STORE_ID, "Zebra"),
                make_book("file:///mnt/onboard/Books/apple.epub"),
                make_book("file:///mnt/onboard/Books/第2冊.epub"),
            ],
            ..bookshelf_library()
        };
        let names: Vec<&str> = unshelved_books(&library).into_iter().map(book_name).collect();
        assert_eq!(names, ["apple.epub", "Zebra", "第2冊.epub", "第10冊.epub"]);
    }

    #[test]
    fn unshelved_only() {
        let lines = bookshelf_lines(&bookshelf_library(), true);
        assert_eq!(lines[0], "■ 未分類（2 本）");
        assert!(!lines.join("\n").contains("美術社"));
        assert!(!lines.join("\n").contains("Google Drive"));
    }
}
