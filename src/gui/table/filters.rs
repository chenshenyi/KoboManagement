//! 表格的欄位篩選（純函式）：
//! - 文字欄（標題、檔名、ISBN／識別碼：每本幾乎都不一樣）輸入要包含的文字（不分大小寫）。
//! - 數值欄（進度 %、大小 MB、累計閱讀時間 小時、加入日期與最後閱讀 `YYYY-MM-DD`）選至少／至多，預設至少；沒有值的書不算符合。
//! - 其他欄列出整個書庫裡這一欄出現的值（含「（空）」）勾選；書櫃一本有好幾個值，有任一個勾選的就顯示。
//!   存的是「勾了哪些」：全部勾起來就是沒有篩選；之後書庫多出來的值沒有勾、不顯示。
//!
//! 篩選的種類跟欄位不合（例：改成勾選清單的欄還留著文字篩選）時不生效。隱藏的欄的篩選保留但不生效。

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;

use super::TableBook;
use super::columns::{ColumnLayout, TableColumn};
use crate::device::natural::natural_order;
use crate::gui::rows::matches_search;

/// 「大小」欄篩選的 MB（跟 `format_size` 一樣以 1024 為單位）
const BYTES_PER_MEGABYTE: f64 = 1_048_576.0;
const SECONDS_PER_HOUR: f64 = 3_600.0;
/// 勾選清單裡空值的名稱
pub const EMPTY_CHOICE: &str = "（空）";

/// 數值欄篩選的單位
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Percent,
    Megabytes,
    Hours,
    /// `YYYY-MM-DD`（本地日期）
    Date,
}

impl Unit {
    /// 篩選浮層輸入框的提示
    pub const fn hint(self) -> &'static str {
        match self {
            Self::Percent => "百分比（0–100）",
            Self::Megabytes => "MB",
            Self::Hours => "小時",
            Self::Date => "日期（YYYY-MM-DD）",
        }
    }

    /// 輸入的值；可以帶單位（`50%`、`12MB`、`2小時`）
    fn parse(self, value: &str) -> Option<f64> {
        let value = value.trim();
        if self == Self::Date {
            return value.parse::<Date>().ok().map(date_number);
        }
        let suffixes: &[&str] = match self {
            Self::Percent => &["%"],
            Self::Megabytes => &["MB", "mb", "M", "m"],
            Self::Hours => &["小時", "h", "H"],
            Self::Date => &[],
        };
        let number = suffixes.iter().find_map(|suffix| value.strip_suffix(suffix)).unwrap_or(value);
        number.trim().parse::<f64>().ok().filter(|number| number.is_finite())
    }
}

/// 日期換成可以比大小的數字（20260102）
fn date_number(date: Date) -> f64 {
    f64::from(i32::from(date.year()) * 10_000 + i32::from(date.month()) * 100 + i32::from(date.day()))
}

/// 欄位篩選的方式：每本幾乎都不一樣的欄輸入要包含的文字；數值欄選至少／至多；其他欄列出出現的值勾選
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    Text,
    Numeric(Unit),
    Choices,
}

/// 這一欄篩選的方式
pub const fn filter_kind(column: TableColumn) -> FilterKind {
    match column {
        TableColumn::Title | TableColumn::File | TableColumn::Isbn => FilterKind::Text,
        TableColumn::Progress => FilterKind::Numeric(Unit::Percent),
        TableColumn::Size => FilterKind::Numeric(Unit::Megabytes),
        TableColumn::TimeSpent => FilterKind::Numeric(Unit::Hours),
        TableColumn::Added | TableColumn::LastRead => FilterKind::Numeric(Unit::Date),
        TableColumn::Folder
        | TableColumn::Format
        | TableColumn::Source
        | TableColumn::Status
        | TableColumn::Shelves
        | TableColumn::Author
        | TableColumn::Publisher
        | TableColumn::Language
        | TableColumn::Series
        | TableColumn::SeriesNumber
        | TableColumn::TitleDiffers => FilterKind::Choices,
    }
}

/// 一欄的篩選：文字欄、數值欄是輸入的字（數值欄帶 `>=`／`<=` 前綴），勾選清單是勾了哪些值（空值是空字串）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColumnFilter {
    Text(String),
    Choices(BTreeSet<String>),
}

pub type Filters = BTreeMap<TableColumn, ColumnFilter>;

/// 數值欄的比較方式（文字欄都是「包含」）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    Contains,
    AtLeast,
    AtMost,
}

impl Comparison {
    /// 篩選字的前綴：`>=50` 是至少 50、`<=50` 是至多 50（浮層的選項選的就是這個）
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Contains => "",
            Self::AtLeast => ">=",
            Self::AtMost => "<=",
        }
    }
}

/// 篩選字拆成比較方式與值：數值欄 `<=` 前綴是至多、其他（`>=` 或沒有前綴）是至少；其他欄都是包含
pub fn split_filter(column: TableColumn, query: &str) -> (Comparison, &str) {
    if !matches!(filter_kind(column), FilterKind::Numeric(_)) {
        return (Comparison::Contains, query);
    }
    query.strip_prefix(Comparison::AtMost.prefix()).map_or_else(
        || (Comparison::AtLeast, query.strip_prefix(Comparison::AtLeast.prefix()).unwrap_or(query)),
        |value| (Comparison::AtMost, value),
    )
}

/// 一欄生效中的篩選
enum Filter<'a> {
    Contains(&'a str),
    AtLeast(f64),
    AtMost(f64),
    Choices(&'a BTreeSet<String>),
}

/// 空白的篩選字、數值的值讀不懂、種類跟欄位不合時不生效
fn effective(column: TableColumn, filter: &ColumnFilter) -> Option<Filter<'_>> {
    match (filter_kind(column), filter) {
        (FilterKind::Choices, ColumnFilter::Choices(checked)) => Some(Filter::Choices(checked)),
        (FilterKind::Text, ColumnFilter::Text(query)) => {
            let query = query.trim();
            (!query.is_empty()).then_some(Filter::Contains(query))
        }
        (FilterKind::Numeric(unit), ColumnFilter::Text(query)) => {
            let (comparison, value) = split_filter(column, query);
            let bound = unit.parse(value)?;
            Some(if comparison == Comparison::AtMost { Filter::AtMost(bound) } else { Filter::AtLeast(bound) })
        }
        (FilterKind::Text | FilterKind::Numeric(_), ColumnFilter::Choices(_))
        | (FilterKind::Choices, ColumnFilter::Text(_)) => None,
    }
}

/// 數值欄比的值；沒有值的是 None（不符合任何數值篩選）
#[expect(clippy::cast_precision_loss, clippy::as_conversions, reason = "篩選用的約略數值")]
fn number_in(book: &TableBook, column: TableColumn) -> Option<f64> {
    match column {
        TableColumn::Progress => Some(book.percent as f64),
        TableColumn::Size => book.size.map(|size| size as f64 / BYTES_PER_MEGABYTE),
        TableColumn::TimeSpent => Some(book.time_spent as f64 / SECONDS_PER_HOUR),
        TableColumn::Added | TableColumn::LastRead => {
            book.cell(column).get(..10).and_then(|date| date.parse::<Date>().ok()).map(date_number)
        }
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
        | TableColumn::TitleDiffers => None,
    }
}

/// 勾選清單比的值：書櫃是這本所在的每個書櫃（沒有書櫃是空值），其他欄是格子的文字
pub fn choice_values(book: &TableBook, column: TableColumn) -> Vec<String> {
    if column == TableColumn::Shelves {
        if book.shelves.is_empty() { vec![String::new()] } else { book.shelves.clone() }
    } else {
        vec![book.cell(column)]
    }
}

fn passes(book: &TableBook, column: TableColumn, filter: &Filter<'_>) -> bool {
    match *filter {
        Filter::Contains(query) => matches_search(query, &[&book.cell(column)]),
        Filter::AtLeast(bound) => number_in(book, column).is_some_and(|number| number >= bound),
        Filter::AtMost(bound) => number_in(book, column).is_some_and(|number| number <= bound),
        Filter::Choices(checked) => choice_values(book, column).iter().any(|value| checked.contains(value)),
    }
}

fn active_filters<'a>(layout: &ColumnLayout, filters: &'a Filters) -> impl Iterator<Item = (TableColumn, Filter<'a>)> {
    filters
        .iter()
        .filter(|(column, _)| layout.is_visible(**column))
        .filter_map(|(column, filter)| Some((*column, effective(*column, filter)?)))
}

/// 每一欄生效中的篩選都要符合
pub fn passes_filters(book: &TableBook, layout: &ColumnLayout, filters: &Filters) -> bool {
    active_filters(layout, filters).all(|(column, filter)| passes(book, column, &filter))
}

/// 這一欄的篩選有沒有生效（欄位標題的漏斗變實心）
pub fn is_filtering(column: TableColumn, filter: Option<&ColumnFilter>) -> bool {
    filter.is_some_and(|filter| effective(column, filter).is_some())
}

/// 隱藏的欄的篩選不生效；畫面上「清除篩選」只看生效中的
pub fn active_filter_count(layout: &ColumnLayout, filters: &Filters) -> usize {
    active_filters(layout, filters).count()
}

/// 勾選清單的一個值：整個書庫裡有幾本、勾了沒有
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub books: usize,
    pub checked: bool,
}

impl Choice {
    pub fn label(&self) -> &str {
        if self.value.is_empty() { EMPTY_CHOICE } else { &self.value }
    }
}

/// 整個書庫裡這一欄出現的值（自然排序，空值放最後），`search` 只留名稱包含它的
pub fn choices(books: &[TableBook], column: TableColumn, current: Option<&ColumnFilter>, search: &str) -> Vec<Choice> {
    tally_choices(books.iter().map(|book| choice_values(book, column)), checked_set(current), search)
}

/// 每本書的值（一本可以有好幾個）數成勾選清單：自然排序、空值放最後；`checked` 是 None（沒有篩選）時全部算勾選
pub fn tally_choices(
    books: impl IntoIterator<Item = Vec<String>>,
    checked: Option<&BTreeSet<String>>,
    search: &str,
) -> Vec<Choice> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for values in books {
        let values: BTreeSet<String> = values.into_iter().collect();
        for value in values {
            *counts.entry(value).or_default() += 1;
        }
    }
    let mut list: Vec<Choice> = counts
        .into_iter()
        .map(|(value, count)| Choice { checked: checked.is_none_or(|set| set.contains(&value)), value, books: count })
        .filter(|choice| matches_search(search, &[choice.label()]))
        .collect();
    list.sort_by(|left, right| {
        left.value.is_empty().cmp(&right.value.is_empty()).then_with(|| natural_order(&left.value, &right.value))
    });
    list
}

/// 勾選清單勾了哪些；沒有篩選（或篩選不是勾選清單）時是 None
const fn checked_set(current: Option<&ColumnFilter>) -> Option<&BTreeSet<String>> {
    match current {
        Some(ColumnFilter::Choices(checked)) => Some(checked),
        Some(ColumnFilter::Text(_)) | None => None,
    }
}

/// 勾或取消一個值；`all` 是書庫裡這一欄出現的所有值。全部勾起來時是 None（沒有篩選）
pub fn toggle_choice(
    current: Option<&ColumnFilter>,
    all: &[String],
    value: &str,
    checked: bool,
) -> Option<ColumnFilter> {
    toggle_checked(checked_set(current), all, value, checked).map(ColumnFilter::Choices)
}

/// 勾或取消一個值（`current` 是 None 時從全部勾選開始）；全部勾起來時是 None
pub fn toggle_checked(
    current: Option<&BTreeSet<String>>,
    all: &[String],
    value: &str,
    checked: bool,
) -> Option<BTreeSet<String>> {
    let mut set: BTreeSet<String> = current.cloned().unwrap_or_else(|| all.iter().cloned().collect());
    if checked {
        set.insert(value.to_owned());
    } else {
        set.remove(value);
    }
    (!all.iter().all(|each| set.contains(each))).then_some(set)
}

/// 重新讀取書庫後：勾選清單已經勾了目前所有值的篩選拿掉，漏斗不會一直是實心、之後新出現的值也不會被默默擋掉
pub fn drop_complete_choices(filters: &mut Filters, books: &[TableBook]) {
    filters.retain(|column, filter| match filter {
        ColumnFilter::Choices(checked) if filter_kind(*column) == FilterKind::Choices => {
            !choices(books, *column, None, "").iter().all(|choice| checked.contains(&choice.value))
        }
        ColumnFilter::Choices(_) | ColumnFilter::Text(_) => true,
    });
}

/// 全選是沒有篩選；全不選是一個值都沒勾（清單變空）
pub fn all_choices(checked: bool) -> Option<ColumnFilter> {
    (!checked).then(|| ColumnFilter::Choices(BTreeSet::new()))
}

#[cfg(test)]
mod tests {
    use rusqlite::types::Value;

    use super::*;
    use crate::device::library::{Book, Library};
    use crate::edits::metadata::record::Column;
    use crate::fixtures::{STORE_ID, make_book, make_record, memberships, shelves, text, titled};
    use crate::gui::sidebar::meta::Metadata;
    use crate::gui::table::table_books;

    const NOVEL: &str = "file:///mnt/onboard/Books/小說/星河.epub";
    const TRIP: &str = "file:///mnt/onboard/Books/旅行/遠方.pdf";

    /// 星河（小說、輕小說，作者甲，2 MB，3 小時）、遠方（旅行，作者乙，標題跟檔名不同）、書城書（沒有書櫃）
    fn books() -> Vec<TableBook> {
        let library = Library {
            books: vec![
                Book { percent_read: 40, ..make_book(NOVEL) },
                titled(TRIP, "Far Away"),
                titled(STORE_ID, "茶道全書"),
            ],
            shelves: shelves(&[("小說", false), ("輕小說", false), ("旅行", false)]),
            memberships: memberships(&[("小說", NOVEL), ("輕小說", NOVEL), ("旅行", TRIP)]),
            drive_items: Vec::new(),
        };
        let mut metadata = Metadata::new(
            vec![
                make_record(
                    NOVEL,
                    &[
                        (Column::Attribution, text("作者甲")),
                        (Column::DateCreated, text("2026-01-02T00:00:00Z")),
                        (Column::TimeSpentReading, Value::Integer(10_800)),
                    ],
                ),
                make_record(TRIP, &[(Column::Attribution, text("作者乙"))]),
            ],
            BTreeMap::new(),
        );
        metadata.file_sizes = BTreeMap::from([(NOVEL.to_owned(), 2 * 1_048_576), (TRIP.to_owned(), 300_000)]);
        table_books(&library, &metadata)
    }

    fn every_column() -> ColumnLayout {
        let mut layout = ColumnLayout::default();
        for column in TableColumn::ALL {
            if !layout.is_visible(column) {
                layout.toggle(column);
            }
        }
        layout
    }

    fn titles(filters: &[(TableColumn, ColumnFilter)]) -> Vec<String> {
        let filters: Filters = filters.iter().cloned().collect();
        let layout = every_column();
        books().into_iter().filter(|book| passes_filters(book, &layout, &filters)).map(|book| book.title).collect()
    }

    fn checked(values: &[&str]) -> ColumnFilter {
        ColumnFilter::Choices(values.iter().map(|value| (*value).to_owned()).collect())
    }

    fn typed(query: &str) -> ColumnFilter {
        ColumnFilter::Text(query.to_owned())
    }

    #[test]
    fn choices_list_every_value_with_counts_and_empty_last() {
        let books = books();
        let listed = |column, search| -> Vec<(String, usize)> {
            choices(&books, column, None, search)
                .into_iter()
                .map(|choice| (choice.label().to_owned(), choice.books))
                .collect()
        };
        // 書櫃一本可以有好幾個；沒有書櫃的是「（空）」，放最後
        assert_eq!(
            listed(TableColumn::Shelves, ""),
            [("小說".to_owned(), 1), ("旅行".to_owned(), 1), ("輕小說".to_owned(), 1), (EMPTY_CHOICE.to_owned(), 1)]
        );
        assert_eq!(
            listed(TableColumn::TitleDiffers, ""),
            [("否".to_owned(), 1), ("是".to_owned(), 1), (EMPTY_CHOICE.to_owned(), 1)]
        );
        assert_eq!(listed(TableColumn::Shelves, "說"), [("小說".to_owned(), 1), ("輕小說".to_owned(), 1)], "搜尋");
        assert!(
            choices(&books, TableColumn::Shelves, None, "").iter().all(|choice| choice.checked),
            "沒有篩選時全部勾選"
        );
    }

    #[test]
    fn checked_values_filter_and_shelves_match_any() {
        assert_eq!(titles(&[(TableColumn::Shelves, checked(&["輕小說"]))]), ["星河"]);
        assert_eq!(
            titles(&[(TableColumn::Shelves, checked(&["", "旅行"]))]),
            ["Far Away", "茶道全書"],
            "未分類是（空）"
        );
        assert_eq!(titles(&[(TableColumn::TitleDiffers, checked(&["是"]))]), ["Far Away"]);
        assert_eq!(titles(&[(TableColumn::Author, checked(&[]))]), Vec::<String>::new(), "全不選");
        // 改成勾選清單的欄還留著文字篩選：不生效
        assert_eq!(titles(&[(TableColumn::Author, typed("甲"))]).len(), 3);
        assert!(!is_filtering(TableColumn::Author, Some(&typed("甲"))));
    }

    #[test]
    fn toggling_back_to_every_value_removes_the_filter() {
        let all = ["小說".to_owned(), "旅行".to_owned(), String::new()];
        let unchecked = toggle_choice(None, &all, "旅行", false);
        assert_eq!(unchecked, Some(checked(&["小說", ""])));
        assert_eq!(toggle_choice(unchecked.as_ref(), &all, "旅行", true), None, "全部勾回來就是沒有篩選");
        // 存的是勾了哪些：書庫多出新的值時沒有勾
        let with_new = ["小說".to_owned(), "旅行".to_owned(), String::new(), "新櫃".to_owned()];
        assert_eq!(toggle_choice(unchecked.as_ref(), &with_new, "旅行", true), Some(checked(&["小說", "旅行", ""])));
        assert_eq!(all_choices(true), None);
        assert_eq!(all_choices(false), Some(checked(&[])));
    }

    #[test]
    fn numeric_columns_use_their_units() {
        assert_eq!(titles(&[(TableColumn::Progress, typed(">=40"))]), ["星河"]);
        assert_eq!(titles(&[(TableColumn::Progress, typed("<= 5%"))]), ["Far Away", "茶道全書"]);
        // 大小以 MB 計：星河 2 MB、遠方 0.29 MB，書城書沒有大小（不符合）
        assert_eq!(titles(&[(TableColumn::Size, typed(">=1"))]), ["星河"]);
        assert_eq!(titles(&[(TableColumn::Size, typed("<=1MB"))]), ["Far Away"]);
        // 累計閱讀時間以小時計
        assert_eq!(titles(&[(TableColumn::TimeSpent, typed(">=2.5小時"))]), ["星河"]);
        // 日期 YYYY-MM-DD（本地時區；這裡的時間在任何時區都是 1/1～1/2）
        assert_eq!(titles(&[(TableColumn::Added, typed(">=2026-01-01"))]), ["星河"]);
        assert_eq!(titles(&[(TableColumn::Added, typed("<=2025-12-31"))]), Vec::<String>::new());
        for query in [">=abc", "<=", "2026/01/01x"] {
            assert_eq!(titles(&[(TableColumn::Added, typed(query))]).len(), 3, "讀不懂的值不生效：{query}");
        }
        assert_eq!(split_filter(TableColumn::Size, "12"), (Comparison::AtLeast, "12"), "數值欄預設至少");
        assert_eq!(split_filter(TableColumn::Title, ">=12"), (Comparison::Contains, ">=12"));
    }

    #[test]
    fn reload_drops_choice_filters_that_already_check_every_value() {
        let mut filters = Filters::from([
            (TableColumn::Author, checked(&["作者甲", "作者乙", "", "已經沒有的作者"])),
            (TableColumn::Shelves, checked(&["小說"])),
            (TableColumn::Title, typed("星")),
        ]);
        drop_complete_choices(&mut filters, &books());
        assert!(!filters.contains_key(&TableColumn::Author), "目前所有值都勾了：拿掉");
        assert!(filters.contains_key(&TableColumn::Shelves), "還有沒勾的值：保留");
        assert!(filters.contains_key(&TableColumn::Title), "文字篩選不動");
    }

    #[test]
    fn zero_reading_time_is_zero_hours() {
        // 書城書沒讀過：累計閱讀時間 0 小時，「至多 1 小時」包含它
        assert_eq!(titles(&[(TableColumn::TimeSpent, typed("<=1"))]), ["Far Away", "茶道全書"]);
    }

    #[test]
    fn hidden_columns_keep_their_filter_without_applying_it() {
        let filters: Filters = Filters::from([(TableColumn::Author, checked(&["作者乙"]))]);
        let layout = ColumnLayout::default();
        assert!(!layout.is_visible(TableColumn::Author));
        assert_eq!(active_filter_count(&layout, &filters), 0);
        assert_eq!(active_filter_count(&every_column(), &filters), 1);
    }
}
