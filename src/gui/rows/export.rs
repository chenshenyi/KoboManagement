//! 書庫匯出 CSV（純函式）：表格目前的欄位、排序與篩選，寫原始值（位元組、數字、UTC 的 ISO 8601 時間），
//! 給試算表再算。CSV 的寫法（引號、防公式、存檔加 BOM）沿用筆記匯出（`device::notes::export`）。
//! 視窗的「匯出…」與 CLI 的 `books --csv`（[`default_library_csv`]：預設欄位與預設順序）都用 [`library_csv`]。

use std::collections::HashSet;
use std::iter;

use crate::device::library::Library;
use crate::device::notes::export::csv_table;
use crate::device::report::read_status_label;
use crate::gui::sidebar::meta::Metadata;
use crate::gui::table::arrange::arrange;
use crate::gui::table::columns::{ColumnLayout, TableColumn};
use crate::gui::table::filters::Filters;
use crate::gui::table::{TableBook, table_books};

/// 一本書在多個書櫃時，書櫃名稱之間
const SHELF_SEPARATOR: &str = "; ";
/// 預設的檔名
pub const EXPORT_FILE: &str = "Kobo 書庫.csv";

/// 標題列：值換成原始值的欄註明單位
fn header(column: TableColumn) -> String {
    let unit = match column {
        TableColumn::Progress => "（%）",
        TableColumn::Size => "（位元組）",
        TableColumn::Added | TableColumn::LastRead => "（UTC）",
        TableColumn::TimeSpent => "（秒）",
        TableColumn::Title
        | TableColumn::File
        | TableColumn::Folder
        | TableColumn::Format
        | TableColumn::Source
        | TableColumn::Status
        | TableColumn::Shelves
        | TableColumn::Author
        | TableColumn::Publisher
        | TableColumn::Language
        | TableColumn::Series
        | TableColumn::SeriesNumber
        | TableColumn::Isbn
        | TableColumn::TitleDiffers => "",
    };
    format!("{}{unit}", column.label())
}

/// 一格的原始值：進度、大小、累計閱讀時間是數字，時間是 UTC 的 ISO 8601（讀不懂的照 Kobo 記的原樣），
/// 書櫃以「; 」分隔；其他欄同表格顯示的文字。沒有值的格留空：沒有大小、時間，累計閱讀時間是 0（表格顯示「0 小時」）；
/// 進度一定有值（未讀是 0）
fn raw_cell(book: &TableBook, column: TableColumn) -> String {
    match column {
        TableColumn::Progress => book.percent.to_string(),
        TableColumn::Status => read_status_label(book.read_status).to_owned(),
        TableColumn::Shelves => book.shelves.join(SHELF_SEPARATOR),
        TableColumn::Size => book.size.map_or_else(String::new, |size| size.to_string()),
        TableColumn::Added => book.added.map_or_else(|| book.added_text.clone(), |time| time.to_string()),
        TableColumn::LastRead => book.last_read.map_or_else(|| book.last_read_text.clone(), |time| time.to_string()),
        TableColumn::TimeSpent if book.time_spent > 0 => book.time_spent.to_string(),
        TableColumn::TimeSpent => String::new(),
        TableColumn::Title
        | TableColumn::File
        | TableColumn::Folder
        | TableColumn::Format
        | TableColumn::Source
        | TableColumn::Author
        | TableColumn::Publisher
        | TableColumn::Language
        | TableColumn::Series
        | TableColumn::SeriesNumber
        | TableColumn::Isbn
        | TableColumn::TitleDiffers => book.cell(column),
    }
}

/// `candidates`（已選／未選、搜尋之後的書）經表格的欄位篩選與排序，依 `layout` 顯示中的欄寫成 CSV（不含 BOM）；
/// 回傳本數與內容
pub fn library_csv(
    books: Vec<TableBook>,
    candidates: &HashSet<&str>,
    layout: &ColumnLayout,
    filters: &Filters,
) -> (usize, String) {
    let shown = arrange(books, candidates, layout, filters);
    let columns = layout.visible();
    let rows = shown.iter().map(|book| columns.iter().map(|column| raw_cell(book, *column)).collect::<Vec<_>>());
    let text = csv_table(iter::once(columns.iter().map(|column| header(*column)).collect()).chain(rows));
    (shown.len(), text)
}

/// CLI 的 `books --csv`：全部的書、表格的預設欄位與預設順序（沒有書籍資料，預設欄位也用不到）
pub fn default_library_csv(library: &Library) -> String {
    let candidates: HashSet<&str> = library.books.iter().map(|book| book.content_id.as_str()).collect();
    let books = table_books(library, &Metadata::default());
    library_csv(books, &candidates, &ColumnLayout::default(), &Filters::new()).1
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rusqlite::types::Value;

    use super::*;
    use crate::device::library::Book;
    use crate::edits::metadata::record::Column;
    use crate::fixtures::{STORE_ID, make_book, make_record, memberships, shelves, text, titled};
    use crate::gui::table::columns::SortKey;
    use crate::gui::table::filters::ColumnFilter;

    const NOVEL: &str = "file:///mnt/onboard/Books/小說/第2冊.epub";
    const FORMULA: &str = "file:///mnt/onboard/=SUM(A1).epub";

    fn library() -> Library {
        Library {
            books: vec![
                Book { percent_read: 37, read_status: 1, ..titled(NOVEL, "星河, \"上\"") },
                make_book(FORMULA),
                titled(STORE_ID, "茶道全書"),
            ],
            shelves: shelves(&[("小說", false), ("輕小說", false)]),
            memberships: memberships(&[("輕小說", NOVEL), ("小說", NOVEL)]),
            drive_items: Vec::new(),
        }
    }

    fn metadata() -> Metadata {
        let mut metadata = Metadata::new(
            vec![make_record(
                NOVEL,
                &[
                    (Column::DateCreated, text("2026-01-02T23:30:00Z")),
                    (Column::DateLastRead, text("2026-03-02T21:15:00.000")),
                    (Column::TimeSpentReading, Value::Integer(7_500)),
                ],
            )],
            BTreeMap::new(),
        );
        metadata.file_sizes.insert(NOVEL.to_owned(), 2048);
        metadata
    }

    fn export(layout: &ColumnLayout, filters: &Filters) -> (usize, Vec<String>) {
        let books = table_books(&library(), &metadata());
        let ids: Vec<String> = books.iter().map(|book| book.content_id.clone()).collect();
        let candidates: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let (count, text) = library_csv(books, &candidates, layout, filters);
        assert!(text.ends_with("\r\n"), "CRLF 換行：{text:?}");
        (count, text.split("\r\n").filter(|line| !line.is_empty()).map(str::to_owned).collect())
    }

    #[test]
    fn default_layout_exports_the_default_columns_in_the_default_order() {
        let (count, lines) = export(&ColumnLayout::default(), &Filters::new());
        assert_eq!(count, 3);
        assert_eq!(
            lines,
            [
                "標題,檔名,狀態,進度（%）,書櫃",
                // 公式字元開頭的格前加單引號；逗號、引號照 RFC 4180
                "'=SUM(A1),'=SUM(A1).epub,未讀,0,",
                // 預設順序同 books：側載書看檔名（第 11 畫），書城書看標題（脈 10 畫）
                "茶道全書,,未讀,0,",
                "\"星河, \"\"上\"\"\",第2冊.epub,閱讀中,37,小說; 輕小說",
            ]
        );
    }

    #[test]
    fn visible_columns_sort_and_filters_are_followed_with_raw_values() {
        let mut layout = ColumnLayout::default();
        for column in [TableColumn::File, TableColumn::Status, TableColumn::Shelves] {
            assert!(layout.toggle(column));
        }
        for column in [TableColumn::Size, TableColumn::Added, TableColumn::LastRead, TableColumn::TimeSpent] {
            assert!(layout.toggle(column));
        }
        layout.sort = Some(SortKey { column: TableColumn::Progress, descending: true });
        let (_, lines) = export(&layout, &Filters::new());
        assert_eq!(
            lines,
            [
                "標題,進度（%）,大小（位元組）,加入日期（UTC）,最後閱讀（UTC）,累計閱讀時間（秒）",
                "\"星河, \"\"上\"\"\",37,2048,2026-01-02T23:30:00Z,2026-03-02T21:15:00Z,7500",
                "'=SUM(A1),0,,,,",
                "茶道全書,0,,,,",
            ],
            "進度降冪、值相同的照預設順序；時間沒有時區的當成 UTC；沒有大小、時間、閱讀時間的格留空"
        );
        let filters = Filters::from([(TableColumn::Title, ColumnFilter::Text("茶道".to_owned()))]);
        let (count, filtered) = export(&layout, &filters);
        assert_eq!((count, filtered.len()), (1, 2), "篩掉的書不匯出：{filtered:?}");
        assert!(filtered[1].starts_with("茶道全書,"), "{filtered:?}");
    }

    #[test]
    fn candidates_limit_the_export() {
        let books = table_books(&library(), &metadata());
        let candidates: HashSet<&str> = iter::once(STORE_ID).collect();
        let (count, text) = library_csv(books, &candidates, &ColumnLayout::default(), &Filters::new());
        assert_eq!((count, text.as_str()), (1, "標題,檔名,狀態,進度（%）,書櫃\r\n茶道全書,,未讀,0,\r\n"));
    }
}
