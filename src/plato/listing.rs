//! 書單：書庫裡的書加上閱讀紀錄，依分類列出或輸出 CSV（`books`）。

use std::collections::BTreeMap;

use super::database::Book;
use super::states::{ReadingState, Status, read_state, status};
use super::store::Library;
use crate::device::natural::natural_order;
use crate::edits::batch::table::csv_field;

/// 沒有分類的書列在這裡
pub const UNCATEGORIZED: &str = "未分類";
const CSV_HEADER: [&str; 12] =
    ["識別碼", "標題", "作者", "系列", "集數", "分類", "狀態", "進度", "路徑", "格式", "大小", "加入時間"];

/// 一本書與它的閱讀紀錄
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub book: Book,
    pub state: Option<ReadingState>,
}

impl Entry {
    pub const fn status(&self) -> Status {
        status(self.state.as_ref())
    }

    pub fn percent(&self) -> u8 {
        self.state.as_ref().map_or(0, ReadingState::percent)
    }

    /// 給人看的書名：沒有標題時用路徑
    pub fn display_title(&self) -> &str {
        if self.book.title.is_empty() { &self.book.path } else { &self.book.title }
    }
}

/// 書庫裡的每一本書，依書名排序（zh-TW 排序規則、數字照數值）
pub fn entries(library: &Library) -> Vec<Entry> {
    let mut entries: Vec<Entry> = library
        .database
        .books()
        .into_iter()
        .map(|book| Entry { state: read_state(&library.home, &book.id), book })
        .collect();
    entries.sort_by(|left, right| natural_order(left.display_title(), right.display_title()));
    entries
}

fn entry_line(entry: &Entry) -> String {
    let progress = match entry.status() {
        Status::Reading => format!("{} {}%", Status::Reading.label(), entry.percent()),
        status @ (Status::Unread | Status::Finished) => status.label().to_owned(),
    };
    let author = if entry.book.author.is_empty() { String::new() } else { format!(" — {}", entry.book.author) };
    format!("  {}{author}（{}，{progress}）", entry.display_title(), entry.book.path)
}

/// 依分類列出；一本書有幾個分類就列在幾處。`uncategorized_only` 只列沒有分類的書
pub fn listing_lines(entries: &[Entry], uncategorized_only: bool) -> Vec<String> {
    let mut groups: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for entry in entries {
        if entry.book.categories.is_empty() {
            groups.entry(UNCATEGORIZED).or_default().push(entry);
        } else if !uncategorized_only {
            for category in &entry.book.categories {
                groups.entry(category).or_default().push(entry);
            }
        }
    }
    let mut names: Vec<&str> = groups.keys().copied().filter(|name| *name != UNCATEGORIZED).collect();
    names.sort_by(|left, right| natural_order(left, right));
    names.push(UNCATEGORIZED);
    let mut lines = Vec::new();
    for name in names {
        let Some(group) = groups.get(name) else { continue };
        lines.push(format!("{name}（{} 本）", group.len()));
        lines.extend(group.iter().map(|entry| entry_line(entry)));
    }
    let total = if uncategorized_only { groups.get(UNCATEGORIZED).map_or(0, Vec::len) } else { entries.len() };
    lines.push(format!("共 {total} 本"));
    lines
}

/// CSV（CRLF 換行、必要時加引號）；分類以「；」分隔，進度是 0–100 的數字
pub fn listing_csv(entries: &[Entry]) -> String {
    let mut text = CSV_HEADER.map(csv_field).join(",");
    text.push_str("\r\n");
    for entry in entries {
        let book = &entry.book;
        let fields = [
            book.id.clone(),
            book.title.clone(),
            book.author.clone(),
            book.series.clone(),
            book.number.clone(),
            book.categories.join("；"),
            entry.status().label().to_owned(),
            entry.percent().to_string(),
            book.path.clone(),
            book.kind.clone(),
            book.size.to_string(),
            book.added.clone(),
        ];
        text.push_str(&fields.map(|field| csv_field(&field)).join(","));
        text.push_str("\r\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, categories: &[&str], state: Option<ReadingState>) -> Entry {
        let book = Book {
            id: format!("ID-{title}"),
            title: title.to_owned(),
            path: format!("Books/{title}.epub"),
            categories: categories.iter().map(|name| (*name).to_owned()).collect(),
            ..Book::default()
        };
        Entry { book, state }
    }

    #[test]
    fn groups_by_category_with_uncategorized_last() {
        let reading = ReadingState { current_page: 1, pages_count: 4, ..ReadingState::default() };
        let entries = [entry("甲", &["小說", "科幻"], Some(reading)), entry("乙", &[], None)];
        assert_eq!(
            listing_lines(&entries, false),
            [
                "小說（1 本）",
                "  甲（Books/甲.epub，閱讀中 25%）",
                "科幻（1 本）",
                "  甲（Books/甲.epub，閱讀中 25%）",
                "未分類（1 本）",
                "  乙（Books/乙.epub，未讀）",
                "共 2 本",
            ]
        );
        assert_eq!(listing_lines(&entries, true), ["未分類（1 本）", "  乙（Books/乙.epub，未讀）", "共 1 本"]);
    }

    #[test]
    fn csv_quotes_fields() {
        let text = listing_csv(&[entry("a,b", &["x", "y"], None)]);
        assert!(text.ends_with("\"a,b\",,,,x；y,未讀,0,\"Books/a,b.epub\",,0,\r\n"), "{text}");
    }
}
