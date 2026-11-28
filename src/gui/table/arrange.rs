//! 表格的排序與套用篩選（純函式；篩選本身在 `filters`）。

use std::cmp::Ordering;
use std::collections::HashSet;

use jiff::Timestamp;

use super::TableBook;
use super::columns::{ColumnLayout, SortKey, TableColumn};
use super::details::compare_series_numbers;
use super::filters::{Filters, passes_filters};
use crate::device::natural::natural_order;

/// 依某一欄比較（兩格都有值時）：進度、大小、累計閱讀時間照數值，狀態照未讀 → 閱讀中 → 已讀完，時間照先後，
/// 系列先比名稱再比集數的數值，其他照 [`natural_order`]（數字照數值比、不分大小寫）
fn compare_column(left: &TableBook, right: &TableBook, column: TableColumn) -> Ordering {
    match column {
        TableColumn::Progress => left.percent.cmp(&right.percent),
        TableColumn::Status => left.read_status.cmp(&right.read_status),
        TableColumn::Size => left.size.cmp(&right.size),
        TableColumn::TimeSpent => left.time_spent.cmp(&right.time_spent),
        TableColumn::Added => compare_times(left.added, right.added, &left.added_text, &right.added_text),
        TableColumn::LastRead => {
            compare_times(left.last_read, right.last_read, &left.last_read_text, &right.last_read_text)
        }
        TableColumn::Series => natural_order(&left.series, &right.series)
            .then_with(|| compare_series_numbers(&left.series_number, &right.series_number)),
        TableColumn::SeriesNumber => compare_series_numbers(&left.series_number, &right.series_number),
        TableColumn::Title
        | TableColumn::File
        | TableColumn::Folder
        | TableColumn::Format
        | TableColumn::Source
        | TableColumn::Shelves
        | TableColumn::Author
        | TableColumn::Publisher
        | TableColumn::Language
        | TableColumn::Isbn
        | TableColumn::TitleDiffers => natural_order(&left.cell(column), &right.cell(column)),
    }
}

/// 讀得懂的時間照先後，讀不懂的排在後面、彼此照文字
fn compare_times(left: Option<Timestamp>, right: Option<Timestamp>, left_text: &str, right_text: &str) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => left_text.cmp(right_text),
    }
}

/// 沒有值的格：升冪、降冪都排在最後。進度、狀態與累計閱讀時間一定有值（0% 是未讀、0 小時是沒讀過）
fn is_blank(book: &TableBook, column: TableColumn) -> bool {
    !matches!(column, TableColumn::Progress | TableColumn::Status | TableColumn::TimeSpent)
        && book.cell(column).is_empty()
}

/// 預設順序：跟 CLI 的 books 相同（[`compare_books`]）；最後以 `ContentID` 定序，結果才穩定
///
/// [`compare_books`]: crate::device::report::compare_books
fn compare_default(left: &TableBook, right: &TableBook) -> Ordering {
    natural_order(&left.sort_name, &right.sort_name).then_with(|| left.content_id.cmp(&right.content_id))
}

/// 排序：只有排序的欄分升降冪，沒有值的格一律排在最後，值相同的照預設順序（升降冪都一樣），沒有排序時照預設順序
pub fn sort_books(books: &mut [TableBook], sort: Option<SortKey>) {
    books.sort_by(|left, right| {
        let primary =
            sort.map_or(Ordering::Equal, |key| match (is_blank(left, key.column), is_blank(right, key.column)) {
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (true, true) => Ordering::Equal,
                (false, false) => {
                    let ordering = compare_column(left, right, key.column);
                    if key.descending { ordering.reverse() } else { ordering }
                }
            });
        primary.then_with(|| compare_default(left, right))
    });
}

/// `candidates`（書庫頁的已選／未選、搜尋之後還在的書）再經欄位篩選、排序，就是表格顯示的列
pub fn arrange(
    books: Vec<TableBook>,
    candidates: &HashSet<&str>,
    layout: &ColumnLayout,
    filters: &Filters,
) -> Vec<TableBook> {
    let mut shown: Vec<TableBook> = books
        .into_iter()
        .filter(|book| candidates.contains(book.content_id.as_str()) && passes_filters(book, layout, filters))
        .collect();
    sort_books(&mut shown, layout.sort);
    shown
}

/// 雙擊交給側欄的書：只有目前看得到的才算，被篩掉的不能當成要改的對象
pub fn visible_focus<'a>(focused: Option<&'a str>, shown: &[TableBook]) -> Option<&'a str> {
    focused.filter(|id| shown.iter().any(|book| book.content_id == *id))
}

#[cfg(test)]
mod tests {
    use std::iter;

    use std::collections::BTreeMap;

    use super::*;
    use crate::device::library::{Book, Library};
    use crate::edits::metadata::record::Column;
    use crate::fixtures::{STORE_ID, make_book, make_record, memberships, shelves, text, titled};
    use crate::gui::sidebar::meta::Metadata;
    use crate::gui::table::filters::ColumnFilter;
    use crate::gui::table::table_books;

    const SECOND: &str = "file:///mnt/onboard/Books/甲/第2冊.epub";
    const TENTH: &str = "file:///mnt/onboard/Books/乙/第10冊.epub";
    const LOWER: &str = "file:///mnt/onboard/b.epub";

    fn library() -> Library {
        Library {
            books: vec![
                Book { percent_read: 80, read_status: 1, ..titled(TENTH, "Zeta") },
                Book { read_status: 2, percent_read: 100, ..titled(SECOND, "alpha") },
                titled(STORE_ID, "第3冊"),
                Book { percent_read: 5, read_status: 1, ..make_book(LOWER) },
            ],
            shelves: shelves(&[("小說", false)]),
            memberships: memberships(&[("小說", SECOND), ("小說", TENTH)]),
            drive_items: Vec::new(),
        }
    }

    /// 書籍資料：Zeta、alpha 在同一個系列（集數 10、2），b 有大小與加入日期；第3冊（書城）什麼都沒有
    fn metadata() -> Metadata {
        let mut metadata = Metadata::new(
            vec![
                make_record(TENTH, &[(Column::Series, text("星際")), (Column::SeriesNumber, text("10"))]),
                make_record(SECOND, &[(Column::Series, text("星際")), (Column::SeriesNumber, text("2"))]),
                make_record(
                    LOWER,
                    &[(Column::Series, text("Alpha")), (Column::DateCreated, text("2026-01-02T00:00:00Z"))],
                ),
            ],
            BTreeMap::new(),
        );
        metadata.file_sizes = BTreeMap::from([(LOWER.to_owned(), 900), (TENTH.to_owned(), 20_000)]);
        metadata
    }

    fn all_ids(books: &[TableBook]) -> HashSet<&str> {
        books.iter().map(|book| book.content_id.as_str()).collect()
    }

    fn shown(layout: &ColumnLayout, filters: &[(TableColumn, &str)]) -> Vec<String> {
        let books = table_books(&library(), &metadata());
        let candidates = all_ids(&books);
        let filters =
            filters.iter().map(|(column, query)| (*column, ColumnFilter::Text((*query).to_owned()))).collect();
        arrange(table_books(&library(), &metadata()), &candidates, layout, &filters)
            .into_iter()
            .map(|book| book.sort_name)
            .collect()
    }

    fn sorted(column: TableColumn, descending: bool) -> ColumnLayout {
        ColumnLayout { sort: Some(SortKey { column, descending }), ..ColumnLayout::default() }
    }

    #[test]
    fn default_order_matches_the_books_command() {
        // 側載書看檔名（不看資料夾）、書城書看標題，數字照數值比、不分大小寫、英文在中文前面
        assert_eq!(shown(&ColumnLayout::default(), &[]), ["b.epub", "第2冊.epub", "第3冊", "第10冊.epub"]);
    }

    #[test]
    fn each_column_sorts_both_ways() {
        for (column, ascending) in [
            // 標題：自然排序、不分大小寫、英文在中文前面
            (TableColumn::Title, ["alpha", "b", "Zeta", "第3冊"]),
            // 進度照數值：0 < 5 < 80 < 100
            (TableColumn::Progress, ["第3冊", "b", "Zeta", "alpha"]),
            // 狀態：未讀 → 閱讀中（兩本照預設順序）→ 已讀完
            (TableColumn::Status, ["第3冊", "b", "Zeta", "alpha"]),
        ] {
            let names = |descending| -> Vec<String> {
                let books = table_books(&library(), &metadata());
                let candidates = all_ids(&books);
                arrange(books.clone(), &candidates, &sorted(column, descending), &Filters::new())
                    .into_iter()
                    .map(|book| book.title)
                    .collect()
            };
            assert_eq!(names(false), ascending, "{column:?} 升冪");
            let mut descending = names(true);
            if column == TableColumn::Status {
                // 值相同的（兩本閱讀中）在降冪時仍照預設順序
                assert_eq!(descending, ["alpha", "b", "Zeta", "第3冊"], "{column:?} 降冪");
            } else {
                descending.reverse();
                assert_eq!(descending, ascending, "{column:?} 降冪");
            }
        }
    }

    #[test]
    fn empty_cells_sort_last_both_ways() {
        assert_eq!(shown(&sorted(TableColumn::Shelves, false), &[]), ["第2冊.epub", "第10冊.epub", "b.epub", "第3冊"]);
        assert_eq!(
            shown(&sorted(TableColumn::File, false), &[]),
            ["b.epub", "第2冊.epub", "第10冊.epub", "第3冊"],
            "書城書沒有檔名"
        );
        assert_eq!(
            shown(&sorted(TableColumn::File, true), &[]),
            ["第10冊.epub", "第2冊.epub", "b.epub", "第3冊"],
            "降冪時沒有值的也在最後"
        );
        assert_eq!(shown(&sorted(TableColumn::Added, true), &[]), ["b.epub", "第2冊.epub", "第3冊", "第10冊.epub"]);
    }

    #[test]
    fn series_sorts_by_name_then_number_and_size_by_value() {
        // 系列：Alpha 在星際之前（英文在中文前面）；同一個系列照集數的數值（2 < 10），沒有系列的書城書最後
        assert_eq!(shown(&sorted(TableColumn::Series, false), &[]), ["b.epub", "第2冊.epub", "第10冊.epub", "第3冊"]);
        assert_eq!(shown(&sorted(TableColumn::Series, true), &[]), ["第10冊.epub", "第2冊.epub", "b.epub", "第3冊"]);
        assert_eq!(
            shown(&sorted(TableColumn::SeriesNumber, false), &[]),
            ["第2冊.epub", "第10冊.epub", "b.epub", "第3冊"]
        );
        // 大小照位元組數：900 < 20000，沒有大小的照預設順序排在最後
        assert_eq!(shown(&sorted(TableColumn::Size, true), &[]), ["第10冊.epub", "b.epub", "第2冊.epub", "第3冊"]);
    }

    #[test]
    fn only_candidates_are_shown() {
        let books = table_books(&library(), &metadata());
        let candidates: HashSet<&str> = [STORE_ID, LOWER].into_iter().collect();
        let names: Vec<String> = arrange(books, &candidates, &ColumnLayout::default(), &Filters::new())
            .into_iter()
            .map(|book| book.sort_name)
            .collect();
        assert_eq!(names, ["b.epub", "第3冊"]);
    }

    #[test]
    fn focus_is_dropped_when_the_book_is_filtered_out() {
        let books = table_books(&library(), &metadata());
        let candidates = all_ids(&books);
        let filters = iter::once((TableColumn::Title, ColumnFilter::Text("alpha".to_owned()))).collect();
        let shown = arrange(books.clone(), &candidates, &ColumnLayout::default(), &filters);
        assert_eq!(visible_focus(Some(SECOND), &shown), Some(SECOND));
        assert_eq!(visible_focus(Some(TENTH), &shown), None, "被篩掉的書不能當成目標");
        assert_eq!(visible_focus(None, &shown), None);
    }
}
