//! 唯讀的書籍表格：欄位選擇（顯示、順序）、點標題排序、依欄位篩選。
//!
//! 欄位與設定在 `columns`、排序篩選在 `arrange`（都是純函式）、本機設定檔的「表格」區段在 `settings`，
//! 視窗的事件與寫到畫面在 `events`。表格不做編輯；選取是書庫頁的 `State::selected`。

pub mod arrange;
pub mod columns;
pub mod details;
pub mod events;
pub mod filters;
pub mod settings;

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::device::layout::{book_stem, posix_name, relative_path, title_matches_file};
use crate::device::library::{Book, Library};
use crate::device::reading::markdown::format_duration;
use crate::device::report::{book_name, book_shelves, format_size, read_status_label};
use crate::edits::metadata::record::{BookRecord, Column};
use crate::gui::sidebar::meta::Metadata;
use columns::{ColumnLayout, TableColumn};
use details::{DATE_FORMAT, MINUTE_FORMAT, local_time, parse_kobo_time};
use filters::Filters;

/// Kobo 從 Google Drive 下載的書所在的資料夾（相對於磁碟根目錄）
const DRIVE_FOLDER: &str = ".kobo/google_drive";
/// 沒讀過的書的累計閱讀時間
const ZERO_HOURS: &str = "0 小時";
/// 書櫃欄裡書櫃名稱之間
const SHELF_SEPARATOR: &str = "、";

/// 書從哪裡來
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Sideloaded,
    Drive,
    Store,
}

impl Source {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sideloaded => "側載",
            Self::Drive => "Google Drive",
            Self::Store => "書城",
        }
    }
}

/// 表格的一列（一本書）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableBook {
    pub content_id: String,
    pub title: String,
    /// 預設順序用的名稱（[`book_name`]：側載書是檔名，書城書是標題）
    pub sort_name: String,
    /// 檔名；書城書沒有檔案，是空的
    pub file: String,
    /// 所在資料夾（相對於 Kobo 磁碟根目錄）；書城書是空的
    pub folder: String,
    pub format: &'static str,
    pub source: Source,
    pub read_status: i64,
    pub percent: i64,
    pub shelves: Vec<String>,
    pub author: String,
    pub publisher: String,
    pub language: String,
    pub series: String,
    pub series_number: String,
    pub isbn: String,
    /// Kobo 上實際檔案的大小；書城書、讀不到的是 None
    pub size: Option<u64>,
    /// 加入日期（`DateCreated`）：排序用的時間與顯示的本地日期
    pub added: Option<Timestamp>,
    pub added_text: String,
    /// 最後閱讀（`DateLastRead`）
    pub last_read: Option<Timestamp>,
    pub last_read_text: String,
    /// 累計閱讀時間（秒）
    pub time_spent: i64,
    /// 側載書的標題跟檔名不同（[`title_matches_file`]）；書城書沒有檔名，是 None
    pub differs: Option<bool>,
}

/// 書籍資料裡一欄的文字（沒有這本的資料時是空的）
fn text_of(record: Option<&BookRecord>, column: Column) -> String {
    record.map_or_else(String::new, |record| record.text(column).trim().to_owned())
}

impl TableBook {
    pub fn new(library: &Library, book: &Book, metadata: &Metadata, zone: &TimeZone) -> Self {
        let relative = relative_path(&book.content_id);
        let folder = relative.map_or("", |relative| {
            relative.strip_suffix(posix_name(relative)).unwrap_or_default().trim_end_matches('/')
        });
        let source = match relative {
            None => Source::Store,
            Some(_) if folder == DRIVE_FOLDER || folder.starts_with(&format!("{DRIVE_FOLDER}/")) => Source::Drive,
            Some(_) => Source::Sideloaded,
        };
        Self {
            content_id: book.content_id.clone(),
            title: book.title.clone(),
            sort_name: book_name(book).to_owned(),
            file: relative.map_or_else(String::new, |relative| posix_name(relative).to_owned()),
            folder: folder.to_owned(),
            format: book.format.label(),
            source,
            read_status: book.read_status,
            percent: book.percent_read,
            shelves: book_shelves(library, &book.content_id).into_iter().map(str::to_owned).collect(),
            ..Self::details(book, metadata, zone)
        }
    }

    /// 書籍資料、大小與時間的欄（其餘欄位由 [`Self::new`] 填）
    fn details(book: &Book, metadata: &Metadata, zone: &TimeZone) -> Self {
        let record = metadata.records.get(&book.content_id);
        let raw_added = text_of(record, Column::DateCreated);
        let raw_last_read = text_of(record, Column::DateLastRead);
        let (added, last_read) = (parse_kobo_time(&raw_added), parse_kobo_time(&raw_last_read));
        Self {
            content_id: String::new(),
            title: String::new(),
            sort_name: String::new(),
            file: String::new(),
            folder: String::new(),
            format: "",
            source: Source::Store,
            read_status: 0,
            percent: 0,
            shelves: Vec::new(),
            author: text_of(record, Column::Attribution),
            publisher: text_of(record, Column::Publisher),
            language: text_of(record, Column::Language),
            series: text_of(record, Column::Series),
            series_number: text_of(record, Column::SeriesNumber),
            isbn: text_of(record, Column::Isbn),
            size: metadata.file_sizes.get(&book.content_id).copied(),
            added_text: local_time(&raw_added, added, zone, DATE_FORMAT),
            added,
            last_read_text: local_time(&raw_last_read, last_read, zone, MINUTE_FORMAT),
            last_read,
            time_spent: record.map_or(0, |record| record.integer(Column::TimeSpentReading)),
            differs: relative_path(&book.content_id)
                .map(|relative| !title_matches_file(&book.title, book_stem(relative))),
        }
    }

    /// 這一格顯示的文字（也是篩選比對的對象）
    pub fn cell(&self, column: TableColumn) -> String {
        match column {
            TableColumn::Title => self.title.clone(),
            TableColumn::File => self.file.clone(),
            TableColumn::Folder => self.folder.clone(),
            TableColumn::Format => self.format.to_owned(),
            TableColumn::Source => self.source.label().to_owned(),
            TableColumn::Status => read_status_label(self.read_status).to_owned(),
            TableColumn::Progress if self.percent > 0 => format!("{}%", self.percent),
            TableColumn::TimeSpent if self.time_spent > 0 => format_duration(self.time_spent),
            // 累計閱讀時間 0 就是 0 小時：Kobo 的 `TimeSpentReading` 沒讀過也是 0，分不出「沒有紀錄」，所以顯示 0、照數值排序，「至多 N 小時」的篩選也包含這些書，不當成沒有值
            TableColumn::TimeSpent => ZERO_HOURS.to_owned(),
            TableColumn::Progress => String::new(),
            TableColumn::Shelves => self.shelves.join(SHELF_SEPARATOR),
            TableColumn::Author => self.author.clone(),
            TableColumn::Publisher => self.publisher.clone(),
            TableColumn::Language => self.language.clone(),
            TableColumn::Series => self.series.clone(),
            TableColumn::SeriesNumber => self.series_number.clone(),
            TableColumn::Isbn => self.isbn.clone(),
            TableColumn::Size => self.size.map_or_else(String::new, format_size),
            TableColumn::Added => self.added_text.clone(),
            TableColumn::LastRead => self.last_read_text.clone(),
            TableColumn::TitleDiffers => {
                self.differs.map_or_else(String::new, |differs| if differs { "是" } else { "否" }.to_owned())
            }
        }
    }
}

/// 時間用這台 Mac 的時區顯示
pub fn table_books(library: &Library, metadata: &Metadata) -> Vec<TableBook> {
    let zone = TimeZone::system();
    library.books.iter().map(|book| TableBook::new(library, book, metadata, &zone)).collect()
}

/// 表格的狀態：欄位設定（存在本機）、各欄的篩選字、雙擊交給側欄的書（只在本次執行）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableState {
    pub layout: ColumnLayout,
    pub filters: Filters,
    pub focused: Option<String>,
    /// 開著勾選清單浮層的欄與浮層裡的搜尋字（只在本次執行）
    pub choosing: Option<TableColumn>,
    pub choice_search: String,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use rusqlite::types::Value;

    use crate::fixtures::{
        NOVEL_EPUB, STORE_ID, TOUR_PDF, make_book, make_library, make_record, memberships, shelves, text, titled,
    };

    #[test]
    fn cells_describe_each_kind_of_book() {
        let library = Library {
            books: vec![
                Book { percent_read: 37, read_status: 1, ..make_book(NOVEL_EPUB) },
                make_book(TOUR_PDF),
                titled(STORE_ID, "茶道全書"),
                make_book("file:///mnt/onboard/根目錄.epub"),
            ],
            shelves: shelves(&[("小說", false), ("輕小說", false)]),
            memberships: memberships(&[("輕小說", NOVEL_EPUB), ("小說", NOVEL_EPUB)]),
            drive_items: Vec::new(),
        };
        let books = table_books(&library, &Metadata::default());
        let cells = |book: &TableBook| -> Vec<String> {
            TableColumn::ALL.iter().take(8).map(|column| book.cell(*column)).collect()
        };
        // 欄位順序：標題、檔名、狀態、進度、書櫃、格式、來源、資料夾
        assert_eq!(
            cells(&books[0]),
            ["書海奇航", "書海奇航.kepub.epub", "閱讀中", "37%", "小說、輕小說", "KEPUB", "側載", "Books/小說"]
        );
        assert_eq!(
            cells(&books[1]),
            ["春演-山谷之歌", "春演-山谷之歌.pdf", "未讀", "", "", "PDF", "Google Drive", ".kobo/google_drive"]
        );
        assert_eq!(cells(&books[2]), ["茶道全書", "", "未讀", "", "", "EPUB", "書城", ""]);
        assert_eq!(books[2].sort_name, "茶道全書");
        assert_eq!(books[3].folder, "");
        assert_eq!(books[3].source, Source::Sideloaded);
    }

    #[test]
    fn detail_cells_come_from_the_metadata_and_the_files() {
        let library = make_library(&[NOVEL_EPUB, STORE_ID], &[], &[]);
        let mut metadata = Metadata::new(
            vec![make_record(
                NOVEL_EPUB,
                &[
                    (Column::Attribution, text("作者甲")),
                    (Column::Publisher, text("出版社乙")),
                    (Column::Language, text("zh-TW")),
                    (Column::Series, text("星際")),
                    (Column::SeriesNumber, text("1.5")),
                    (Column::Isbn, text("urn:uuid:1234")),
                    (Column::DateCreated, text("2026-01-02T23:30:00Z")),
                    (Column::DateLastRead, text("2026-03-02T21:15:00.000")),
                    (Column::TimeSpentReading, Value::Integer(7_500)),
                ],
            )],
            BTreeMap::new(),
        );
        metadata.file_sizes.insert(NOVEL_EPUB.to_owned(), 2048);
        let zone = TimeZone::get("Asia/Taipei").unwrap();
        let details = [
            TableColumn::Author,
            TableColumn::Publisher,
            TableColumn::Language,
            TableColumn::Series,
            TableColumn::SeriesNumber,
            TableColumn::Isbn,
            TableColumn::Size,
            TableColumn::Added,
            TableColumn::LastRead,
            TableColumn::TimeSpent,
        ];
        let cells = |content_id: &str| -> Vec<String> {
            let book = library.books.iter().find(|book| book.content_id == content_id).unwrap();
            let row = TableBook::new(&library, book, &metadata, &zone);
            details.iter().map(|column| row.cell(*column)).collect()
        };
        // 時間換成本地時區（台北 +8）：加入日期跨到隔天
        assert_eq!(
            cells(NOVEL_EPUB),
            [
                "作者甲",
                "出版社乙",
                "zh-TW",
                "星際",
                "1.5",
                "urn:uuid:1234",
                "2KB",
                "2026-01-03",
                "2026-03-03 05:15",
                "2 小時 5 分鐘",
            ]
        );
        let store = cells(STORE_ID);
        assert_eq!(store.last().map(String::as_str), Some("0 小時"), "沒讀過是 0 小時");
        assert!(store.iter().rev().skip(1).all(String::is_empty), "沒有書籍資料、沒有檔案的其他格是空的");
    }
}
