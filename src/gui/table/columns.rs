//! 表格的欄位與欄位設定（顯示哪些、順序、排序）；純函式，存檔在 `settings`。

/// 表格可以顯示的欄位
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TableColumn {
    Title,
    File,
    Folder,
    Format,
    Source,
    Status,
    Progress,
    Shelves,
    Author,
    Publisher,
    Language,
    Series,
    SeriesNumber,
    Isbn,
    Size,
    Added,
    LastRead,
    TimeSpent,
    /// 側載書的標題跟檔名不同（「是」「否」；書城書沒有檔名，是空的）
    TitleDiffers,
}

/// 欄寬（px）：`stretch` 的欄（書名）分掉剩下的寬度；其餘固定寬度，放不下時寬的欄一起縮小，
/// `rigid` 的窄欄（狀態、進度、格式）不縮，縮了連「閱讀中」都放不下
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnWidth {
    pub pixels: i32,
    pub stretch: bool,
    pub rigid: bool,
}

impl TableColumn {
    /// 預設的欄位順序；書籍資料、大小與時間的欄接在原本的欄後面，預設隱藏
    pub const ALL: [Self; 19] = [
        Self::Title,
        Self::File,
        Self::Status,
        Self::Progress,
        Self::Shelves,
        Self::Format,
        Self::Source,
        Self::Folder,
        Self::Author,
        Self::Publisher,
        Self::Language,
        Self::Series,
        Self::SeriesNumber,
        Self::Isbn,
        Self::Size,
        Self::Added,
        Self::LastRead,
        Self::TimeSpent,
        Self::TitleDiffers,
    ];

    /// 存進 ui.json 的名稱，改了會讓舊設定失效
    pub const fn key(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::File => "file",
            Self::Folder => "folder",
            Self::Format => "format",
            Self::Source => "source",
            Self::Status => "status",
            Self::Progress => "progress",
            Self::Shelves => "shelves",
            Self::Author => "author",
            Self::Publisher => "publisher",
            Self::Language => "language",
            Self::Series => "series",
            Self::SeriesNumber => "series-number",
            Self::Isbn => "isbn",
            Self::Size => "size",
            Self::Added => "added",
            Self::LastRead => "last-read",
            Self::TimeSpent => "time-spent",
            Self::TitleDiffers => "title-differs",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|column| column.key() == key)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Title => "標題",
            Self::File => "檔名",
            Self::Folder => "資料夾",
            Self::Format => "格式",
            Self::Source => "來源",
            Self::Status => "狀態",
            Self::Progress => "進度",
            Self::Shelves => "書櫃",
            Self::Author => "作者",
            Self::Publisher => "出版社",
            Self::Language => "語言",
            Self::Series => "系列",
            Self::SeriesNumber => "集數",
            Self::Isbn => "ISBN／識別碼",
            Self::Size => "大小",
            Self::Added => "加入日期",
            Self::LastRead => "最後閱讀",
            Self::TimeSpent => "累計閱讀時間",
            Self::TitleDiffers => "標題≠檔名",
        }
    }

    pub const fn width(self) -> ColumnWidth {
        let (pixels, stretch) = match self {
            // 書名欄拿走剩下的寬度（下限 160，見 book_table.slint）；其他欄固定寬度，放不下時一起縮小
            Self::Title => (160, true),
            Self::File | Self::Folder => (140, false),
            Self::Shelves => (150, false),
            // ISBN／識別碼常是很長的 urn:uuid:…：固定寬度、放不下的截斷
            Self::Author | Self::Series | Self::Isbn | Self::LastRead => (120, false),
            Self::Publisher | Self::TimeSpent => (110, false),
            Self::Source | Self::Added => (96, false),
            Self::Size | Self::TitleDiffers => (72, false),
            Self::Language => (64, false),
            Self::Format | Self::Status | Self::Progress | Self::SeriesNumber => (56, false),
        };
        ColumnWidth { pixels, stretch, rigid: !stretch && pixels < RIGID_BELOW }
    }

    /// 第一次開（沒有設定檔）時顯示的欄
    const fn shown_by_default(self) -> bool {
        matches!(self, Self::Title | Self::File | Self::Status | Self::Progress | Self::Shelves)
    }
}

/// 比這個窄的固定欄不縮小
const RIGID_BELOW: i32 = 96;

/// 一欄在畫面上的位置：前面幾欄會縮小的固定寬度總和、不縮小的窄欄寬度總和、可伸縮的欄數（畫面依實際寬度算出 x）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ColumnOffset {
    pub shrinking: i32,
    pub rigid: i32,
    pub stretching: i32,
}

/// 依序算出每一欄的 [`ColumnOffset`]，最後再多一個（＝全部欄的總和）
pub fn column_offsets(columns: &[TableColumn]) -> Vec<ColumnOffset> {
    let mut offsets = vec![ColumnOffset::default()];
    for column in columns {
        let previous = offsets.last().copied().unwrap_or_default();
        let width = column.width();
        offsets.push(if width.stretch {
            ColumnOffset { stretching: previous.stretching.saturating_add(1), ..previous }
        } else if width.rigid {
            ColumnOffset { rigid: previous.rigid.saturating_add(width.pixels), ..previous }
        } else {
            ColumnOffset { shrinking: previous.shrinking.saturating_add(width.pixels), ..previous }
        });
    }
    offsets
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnSetting {
    pub column: TableColumn,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortKey {
    pub column: TableColumn,
    pub descending: bool,
}

/// 欄位設定：每個欄位各出現一次（含隱藏的，記住它的位置），至少一欄顯示；沒有排序時照預設順序（[`compare_books`]）
///
/// [`compare_books`]: crate::device::report::compare_books
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnLayout {
    pub columns: Vec<ColumnSetting>,
    pub sort: Option<SortKey>,
}

impl Default for ColumnLayout {
    fn default() -> Self {
        let columns = TableColumn::ALL
            .into_iter()
            .map(|column| ColumnSetting { column, visible: column.shown_by_default() })
            .collect();
        Self { columns, sort: None }
    }
}

impl ColumnLayout {
    /// 從存檔讀回的設定補成合法的：去掉重複、補上缺的欄位（放最後、隱藏）、全部隱藏時回到預設、排序的欄沒顯示就不排
    pub fn normalized(columns: Vec<ColumnSetting>, sort: Option<SortKey>) -> Self {
        let mut kept: Vec<ColumnSetting> = Vec::new();
        for setting in columns {
            if !kept.iter().any(|existing| existing.column == setting.column) {
                kept.push(setting);
            }
        }
        for column in TableColumn::ALL {
            if !kept.iter().any(|existing| existing.column == column) {
                kept.push(ColumnSetting { column, visible: false });
            }
        }
        if !kept.iter().any(|setting| setting.visible) {
            return Self::default();
        }
        let mut layout = Self { columns: kept, sort };
        layout.drop_hidden_sort();
        layout
    }

    /// 顯示中的欄，依順序
    pub fn visible(&self) -> Vec<TableColumn> {
        self.columns.iter().filter(|setting| setting.visible).map(|setting| setting.column).collect()
    }

    pub fn is_visible(&self, column: TableColumn) -> bool {
        self.columns.iter().any(|setting| setting.column == column && setting.visible)
    }

    /// 顯示／隱藏；最後一欄不能隱藏（回傳 false 表示沒變）。隱藏排序中的欄時改回預設順序
    pub fn toggle(&mut self, column: TableColumn) -> bool {
        let last_visible = self.visible() == [column];
        let Some(setting) = self.columns.iter_mut().find(|setting| setting.column == column) else { return false };
        if last_visible {
            return false;
        }
        setting.visible = !setting.visible;
        self.drop_hidden_sort();
        true
    }

    /// 往前（`earlier`）或往後移一格；已經在頭尾時不動（回傳 false）
    pub fn move_column(&mut self, column: TableColumn, earlier: bool) -> bool {
        let Some(index) = self.columns.iter().position(|setting| setting.column == column) else { return false };
        let target = if earlier { index.checked_sub(1) } else { index.checked_add(1) };
        match target {
            Some(target) if target < self.columns.len() => {
                self.columns.swap(index, target);
                true
            }
            _ => false,
        }
    }

    /// 拖曳排序：把這一欄放到插入點 `slot`（0＝最前、欄數＝最後），一步步沿用 [`Self::move_column`]。
    /// 放回原處或超出範圍時不動、回傳 false
    pub fn move_column_to(&mut self, column: TableColumn, slot: usize) -> bool {
        let Some(from) = self.columns.iter().position(|setting| setting.column == column) else { return false };
        if slot > self.columns.len() {
            return false;
        }
        let target = if slot > from { slot - 1 } else { slot };
        let earlier = target < from;
        let mut moved = false;
        for _ in 0..from.abs_diff(target) {
            moved |= self.move_column(column, earlier);
        }
        moved
    }

    /// 點欄位標題：換欄先升冪，同一欄依序升冪 → 降冪 → 不排（回到預設順序）
    pub fn click_sort(&mut self, column: TableColumn) {
        self.sort = match self.sort {
            Some(SortKey { column: current, descending: false }) if current == column => {
                Some(SortKey { column, descending: true })
            }
            Some(SortKey { column: current, descending: true }) if current == column => None,
            _ => Some(SortKey { column, descending: false }),
        };
    }

    fn drop_hidden_sort(&mut self) {
        if self.sort.is_some_and(|sort| !self.is_visible(sort.column)) {
            self.sort = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible_keys(layout: &ColumnLayout) -> Vec<&'static str> {
        layout.visible().into_iter().map(TableColumn::key).collect()
    }

    #[test]
    fn keys_round_trip_and_are_unique() {
        for column in TableColumn::ALL {
            assert_eq!(TableColumn::from_key(column.key()), Some(column), "{column:?}");
        }
        assert_eq!(TableColumn::from_key("rating"), None);
    }

    #[test]
    fn offsets_add_up_fixed_widths_and_count_stretch_columns() {
        let offsets =
            column_offsets(&[TableColumn::Status, TableColumn::Title, TableColumn::Shelves, TableColumn::File]);
        let triples: Vec<(i32, i32, i32)> =
            offsets.iter().map(|offset| (offset.shrinking, offset.rigid, offset.stretching)).collect();
        // 狀態是不縮的窄欄、書名伸縮、書櫃與檔名會縮
        assert_eq!(triples, [(0, 0, 0), (0, 56, 0), (0, 56, 1), (150, 56, 1), (290, 56, 1)]);
        // 只有書名欄會伸縮
        let stretching: Vec<TableColumn> =
            TableColumn::ALL.into_iter().filter(|column| column.width().stretch).collect();
        assert_eq!(stretching, [TableColumn::Title]);
        assert_eq!(column_offsets(&[]), [ColumnOffset::default()]);
    }

    #[test]
    fn default_layout_shows_the_shelf_page_columns() {
        let layout = ColumnLayout::default();
        assert_eq!(visible_keys(&layout), ["title", "file", "status", "progress", "shelves"]);
        assert_eq!(layout.columns.len(), TableColumn::ALL.len());
        assert_eq!(layout.sort, None);
    }

    #[test]
    fn toggle_keeps_at_least_one_column_and_drops_a_hidden_sort() {
        let mut layout = ColumnLayout::default();
        layout.click_sort(TableColumn::Status);
        assert!(layout.toggle(TableColumn::Status));
        assert_eq!(layout.sort, None, "排序中的欄被隱藏就不排");
        assert!(layout.toggle(TableColumn::Format));
        assert_eq!(visible_keys(&layout), ["title", "file", "progress", "shelves", "format"]);
        for column in [TableColumn::File, TableColumn::Progress, TableColumn::Shelves, TableColumn::Format] {
            assert!(layout.toggle(column), "{column:?}");
        }
        assert!(!layout.toggle(TableColumn::Title), "最後一欄不能隱藏");
        assert_eq!(visible_keys(&layout), ["title"]);
    }

    #[test]
    fn move_column_swaps_with_its_neighbour_and_stops_at_the_ends() {
        let mut layout = ColumnLayout::default();
        assert!(!layout.move_column(TableColumn::Title, true));
        assert!(!layout.move_column(TableColumn::TitleDiffers, false));
        assert!(layout.move_column(TableColumn::Status, true));
        assert!(layout.move_column(TableColumn::Title, false));
        assert_eq!(visible_keys(&layout), ["status", "title", "file", "progress", "shelves"]);
        // 隱藏的欄也有位置：往前移過隱藏的欄，顯示順序不變但位置記住了
        assert!(layout.move_column(TableColumn::TitleDiffers, true));
        assert_eq!(layout.columns.last().map(|setting| setting.column), Some(TableColumn::TimeSpent));
    }

    #[test]
    fn move_column_to_drops_at_the_insertion_point() {
        let keys = |layout: &ColumnLayout| layout.columns.iter().map(|setting| setting.column).collect::<Vec<_>>();
        let original = keys(&ColumnLayout::default());
        let mut layout = ColumnLayout::default();
        assert!(!layout.move_column_to(original[1], 1), "放回自己前面");
        assert!(!layout.move_column_to(original[1], 2), "放回自己後面");
        assert!(!layout.move_column_to(original[0], original.len() + 1), "超出範圍");
        assert!(layout.move_column_to(original[0], 3), "第一欄拖到第三欄之前");
        let mut expected = original.clone();
        let first = expected.remove(0);
        expected.insert(2, first);
        assert_eq!(keys(&layout), expected);
        let last = *original.last().unwrap();
        assert!(layout.move_column_to(last, 0), "最後一欄拖到最前");
        assert_eq!(keys(&layout)[0], last);
    }

    #[test]
    fn click_sort_cycles_ascending_descending_none() {
        let mut layout = ColumnLayout::default();
        let ascending = |column| Some(SortKey { column, descending: false });
        layout.click_sort(TableColumn::Title);
        assert_eq!(layout.sort, ascending(TableColumn::Title));
        layout.click_sort(TableColumn::Title);
        assert_eq!(layout.sort, Some(SortKey { column: TableColumn::Title, descending: true }));
        layout.click_sort(TableColumn::File);
        assert_eq!(layout.sort, ascending(TableColumn::File), "換欄從升冪開始");
        layout.click_sort(TableColumn::File);
        layout.click_sort(TableColumn::File);
        assert_eq!(layout.sort, None);
    }

    #[test]
    fn normalized_repairs_saved_settings() {
        let setting = |column, visible| ColumnSetting { column, visible };
        let sort = Some(SortKey { column: TableColumn::Folder, descending: true });
        let layout = ColumnLayout::normalized(
            vec![
                setting(TableColumn::Shelves, true),
                setting(TableColumn::Title, true),
                setting(TableColumn::Shelves, false),
            ],
            sort,
        );
        let order: Vec<_> = layout.columns.iter().map(|entry| entry.column).collect();
        let front = [TableColumn::Shelves, TableColumn::Title];
        let expected: Vec<_> =
            front.into_iter().chain(TableColumn::ALL.into_iter().filter(|column| !front.contains(column))).collect();
        assert_eq!(order, expected, "缺的欄依預設順序補在後面");
        assert_eq!(visible_keys(&layout), ["shelves", "title"], "重複的只留第一個，補上的欄隱藏");
        assert_eq!(layout.sort, None, "排序的欄沒顯示");
        let all_hidden = ColumnLayout::normalized(vec![setting(TableColumn::Title, false)], None);
        assert_eq!(all_hidden, ColumnLayout::default());
    }
}
