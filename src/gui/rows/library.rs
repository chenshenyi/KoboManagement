//! 書庫頁左邊的書單：篩選、搜尋、勾選的摘要與選取的整理。
//!
//! 書單的資料只從 [`visible_rows`] 來；之後換成表格（欄位、排序、篩選）時換掉這個函式與 `ui/pages/library.slint`
//! 的清單元件即可，側欄只看選取（`State::selected`），不依賴書單長什麼樣子。

use std::collections::{BTreeSet, HashSet};

use super::matches_search;
use crate::device::layout::{book_stem, relative_path, title_matches_file};
use crate::device::library::{BookFormat, Library};
use crate::device::report::{book_name, book_shelves, compare_books, read_status_label};

/// 書單依勾選篩選（表格勾選欄標題的漏斗）：書櫃、未分類、標題跟檔名不同改由表格各欄的篩選（`gui::table::filters`）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShelfView {
    All,
    /// 只看已勾選的書（勾選跨篩選保留，這裡一次看全部）
    Selected,
    Unselected,
}

const VIEW_ALL_KEY: &str = "all";
const VIEW_SELECTED_KEY: &str = "selected";
const VIEW_UNSELECTED_KEY: &str = "unselected";

impl ShelfView {
    pub const fn key(self) -> &'static str {
        match self {
            Self::All => VIEW_ALL_KEY,
            Self::Selected => VIEW_SELECTED_KEY,
            Self::Unselected => VIEW_UNSELECTED_KEY,
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            VIEW_SELECTED_KEY => Self::Selected,
            VIEW_UNSELECTED_KEY => Self::Unselected,
            _ => Self::All,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfRow {
    pub content_id: String,
    pub name: String,
    pub title: String,
    /// 側載書的相對路徑；書城書是 None
    pub relative: Option<String>,
    /// 側載書的標題跟檔名不同（中性提示：很多人刻意用不同的標題）
    pub differs: bool,
    pub shelves: Vec<String>,
    /// 書城書還沒下載
    pub pending: bool,
    /// PDF 的進度是頁數比例，畫面上只顯示數字、不畫進度條
    pub pdf: bool,
    pub status: &'static str,
    pub percent: i64,
}

impl ShelfRow {
    /// 「用檔名當標題」帶入的文字：檔名去掉副檔名（`.kepub.epub` 整段去掉）
    pub fn stem(&self) -> Option<&str> {
        self.relative.as_deref().map(book_stem)
    }
}

/// 書單上方的排序說明，照 [`compare_books`] 寫：側載書用檔名（不含資料夾）、書城書用標題，混在一起自然排序
pub const SHELF_SORT_HINT: &str = "依檔名排序（不看資料夾；書城的書用標題，一起排）。英文與數字在中文前面、中文之間照筆畫，數字照數值比（第2冊在第10冊之前），不分大小寫。";

/// 跟 CLI 的 books 同順序（[`compare_books`]）；`selected` 只有「只看已選」用得到
pub fn shelf_rows(library: &Library, view: ShelfView, selected: &BTreeSet<String>) -> Vec<ShelfRow> {
    let mut books: Vec<_> = library.books.iter().collect();
    books.sort_by(|left, right| compare_books(left, right));
    books
        .into_iter()
        .map(|book| ShelfRow {
            content_id: book.content_id.clone(),
            name: book_name(book).to_owned(),
            title: book.title.clone(),
            relative: relative_path(&book.content_id).map(str::to_owned),
            differs: relative_path(&book.content_id)
                .is_some_and(|relative| !title_matches_file(&book.title, book_stem(relative))),
            shelves: book_shelves(library, &book.content_id).into_iter().map(str::to_owned).collect(),
            pending: !book.downloaded,
            pdf: book.format == BookFormat::Pdf,
            status: read_status_label(book.read_status),
            percent: book.percent_read,
        })
        .filter(|row| match view {
            ShelfView::All => true,
            ShelfView::Selected => selected.contains(&row.content_id),
            ShelfView::Unselected => !selected.contains(&row.content_id),
        })
        .collect()
}

/// 目前書單上的書：篩選後再搜尋檔名或標題
pub fn visible_rows(library: &Library, view: ShelfView, query: &str, selected: &BTreeSet<String>) -> Vec<ShelfRow> {
    shelf_rows(library, view, selected)
        .into_iter()
        .filter(|row| matches_search(query, &[&row.name, &row.title]))
        .collect()
}

/// 勾選的書依清單（全部）的順序；已經不在書庫裡的不算
pub fn selected_ids(library: &Library, selected: &BTreeSet<String>) -> Vec<String> {
    shelf_rows(library, ShelfView::Selected, selected).into_iter().map(|row| row.content_id).collect()
}

/// 整理選取：只拿掉已經不在書庫裡的。換篩選、搜尋不會取消選取（一本、多本都一樣），
/// 被篩掉的書由側欄標示（見 [`single_hidden`]）
pub fn prune_selection(library: &Library, selected: &BTreeSet<String>) -> BTreeSet<String> {
    selected_ids(library, selected).into_iter().collect()
}

/// 只選一本而它不在目前的書單上（被篩掉、搜尋不到）：看不見的書不能被改，側欄不顯示編輯欄位，
/// 只說明並提供「清除篩選」。多選時照常編輯，側欄寫出「其中 M 本不在目前的清單裡」
pub fn single_hidden(targets: &[String], visible: &[&str]) -> bool {
    matches!(targets, [only] if !visible.contains(&only.as_str()))
}

/// 換篩選或搜尋後，原本看得到的已選書會不會從書單上消失（有未儲存的修改時要先問）
pub fn hides_selected(selected: &BTreeSet<String>, before: &[&str], after: &[&str]) -> bool {
    selected.iter().any(|id| before.contains(&id.as_str()) && !after.contains(&id.as_str()))
}

/// 表格勾選欄標題的三態勾選框：目前清單上的書一本都沒選、選了一部分、全選（清單是空的算沒選）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Empty,
    Partial,
    All,
}

impl CheckState {
    /// 畫面上的值（`AppState.library-check-state`）
    pub const fn index(self) -> i32 {
        match self {
            Self::Empty => 0,
            Self::Partial => 1,
            Self::All => 2,
        }
    }
}

/// 只看目前清單上的書；被篩掉的已選書不算
pub fn check_state(selected: &BTreeSet<String>, visible: &[&str]) -> CheckState {
    let chosen = visible.iter().filter(|id| selected.contains(**id)).count();
    match chosen {
        0 => CheckState::Empty,
        count if count == visible.len() => CheckState::All,
        _ => CheckState::Partial,
    }
}

/// 勾選的摘要：共幾本、其中幾本在目前的清單（篩選、搜尋）裡看不到
pub fn selection_text(selected: &[String], visible: &[&str]) -> String {
    let shown: HashSet<&str> = visible.iter().copied().collect();
    let hidden = selected.iter().filter(|id| !shown.contains(id.as_str())).count();
    match (selected.len(), hidden) {
        (0, _) => "還沒有選書".to_owned(),
        (total, 0) => format!("已選 {total} 本"),
        (total, hidden) => format!("已選 {total} 本，其中 {hidden} 本不在目前的清單裡"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_book, make_library, memberships, shelves, titled};

    fn shelf_library() -> Library {
        Library {
            books: vec![make_book(TOUR_PDF), titled(STORE_ID, "茶道全書"), make_book(NOVEL_EPUB)],
            shelves: shelves(&[("美術社", false), ("老友會", false), ("空櫃", false), ("刪掉的", true)]),
            memberships: memberships(&[("美術社", TOUR_PDF), ("老友會", TOUR_PDF), ("刪掉的", NOVEL_EPUB)]),
            drive_items: Vec::new(),
        }
    }

    #[test]
    fn check_state_only_counts_books_on_the_list() {
        let cases: [(&[&str], &[&str], CheckState); 5] = [
            (&[], &[TOUR_PDF, NOVEL_EPUB], CheckState::Empty),
            (&[STORE_ID], &[TOUR_PDF, NOVEL_EPUB], CheckState::Empty),
            (&[TOUR_PDF], &[TOUR_PDF, NOVEL_EPUB], CheckState::Partial),
            (&[TOUR_PDF, NOVEL_EPUB, STORE_ID], &[TOUR_PDF, NOVEL_EPUB], CheckState::All),
            (&[TOUR_PDF], &[], CheckState::Empty),
        ];
        for (selected, visible, expected) in cases {
            assert_eq!(check_state(&picked(selected), visible), expected, "已選 {selected:?}、清單 {visible:?}");
        }
    }

    fn picked(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn shelf_views() {
        let library = shelf_library();
        let none = BTreeSet::new();
        for (view, expected) in [
            (ShelfView::All, vec!["春演-山谷之歌.pdf", "書海奇航.kepub.epub", "茶道全書"]),
            (ShelfView::Selected, vec![]),
            (ShelfView::Unselected, vec!["春演-山谷之歌.pdf", "書海奇航.kepub.epub", "茶道全書"]),
        ] {
            let names: Vec<String> = shelf_rows(&library, view, &none).into_iter().map(|row| row.name).collect();
            assert_eq!(names, expected, "{view:?}");
        }
        let selected = picked(&[STORE_ID, NOVEL_EPUB, "已經不在書庫的"]);
        let names: Vec<String> =
            shelf_rows(&library, ShelfView::Selected, &selected).into_iter().map(|row| row.name).collect();
        assert_eq!(names, ["書海奇航.kepub.epub", "茶道全書"]);
        let unselected: Vec<String> =
            shelf_rows(&library, ShelfView::Unselected, &selected).into_iter().map(|row| row.name).collect();
        assert_eq!(unselected, ["春演-山谷之歌.pdf"]);
        let rows = shelf_rows(&library, ShelfView::All, &none);
        assert_eq!(rows[0].shelves, ["老友會", "美術社"], "書櫃照名稱排序（老 6 畫、美 9 畫）");
        assert!(rows[0].pdf);
        assert!(shelf_rows(&library, ShelfView::All, &none)[2].relative.is_none(), "書城書沒有檔案");
    }

    #[test]
    fn rows_follow_the_sort_hint() {
        // 說明裡的例子：第2冊在第10冊之前
        assert!(SHELF_SORT_HINT.contains("第2冊在第10冊之前"), "{SHELF_SORT_HINT}");
        let library = Library {
            books: vec![
                make_book("file:///mnt/onboard/Books/甲/第10冊.epub"),
                titled(STORE_ID, "第3冊"),
                make_book("file:///mnt/onboard/A/第2冊.epub"),
                make_book("file:///mnt/onboard/Books/b.epub"),
                make_book("file:///mnt/onboard/Z/A.epub"),
            ],
            ..make_library(&[], &[], &[])
        };
        let names: Vec<String> =
            shelf_rows(&library, ShelfView::All, &BTreeSet::new()).into_iter().map(|row| row.name).collect();
        // 不看資料夾、不分大小寫、書城書的標題跟檔名一起排；英文在中文前面
        assert_eq!(names, ["A.epub", "b.epub", "第2冊.epub", "第3冊", "第10冊.epub"]);
    }

    #[test]
    fn view_keys_round_trip() {
        for view in [ShelfView::All, ShelfView::Selected, ShelfView::Unselected] {
            assert_eq!(ShelfView::from_key(view.key()), view);
        }
        assert_eq!(ShelfView::from_key("shelf:小說"), ShelfView::All, "舊的書櫃篩選回到全部");
    }

    #[test]
    fn selection_text_counts_books_outside_the_current_list() {
        let selected = selected_ids(&shelf_library(), &picked(&[TOUR_PDF, NOVEL_EPUB, "已經不在書庫的"]));
        assert_eq!(selected, [TOUR_PDF, NOVEL_EPUB]);
        assert_eq!(selection_text(&[], &[TOUR_PDF]), "還沒有選書");
        assert_eq!(selection_text(&selected, &[TOUR_PDF, NOVEL_EPUB, STORE_ID]), "已選 2 本");
        assert_eq!(selection_text(&selected, &[TOUR_PDF]), "已選 2 本，其中 1 本不在目前的清單裡");
    }

    #[test]
    fn search_and_stems() {
        let library = Library {
            books: vec![
                titled(TOUR_PDF, "Arcadia"),
                // 標題等於去掉 .kepub.epub 的檔名（只差空白）：不算不同
                titled("file:///mnt/onboard/Books/星河 旅人.kepub.epub", "星河旅人"),
                titled(STORE_ID, "茶道全書"),
            ],
            ..make_library(&[], &[], &[])
        };
        let none = BTreeSet::new();
        let names = |view: ShelfView, query: &str| -> Vec<String> {
            visible_rows(&library, view, query, &none).into_iter().map(|row| row.name).collect()
        };
        assert_eq!(names(ShelfView::All, "ARC"), ["春演-山谷之歌.pdf"]);
        assert_eq!(names(ShelfView::All, "旅人"), ["星河 旅人.kepub.epub"]);
        let rows = visible_rows(&library, ShelfView::All, "", &none);
        assert_eq!(
            rows.iter().map(ShelfRow::stem).collect::<Vec<_>>(),
            [Some("星河 旅人"), Some("春演-山谷之歌"), None]
        );
    }

    #[test]
    fn selection_survives_filters_and_only_missing_books_are_dropped() {
        let library = shelf_library();
        for (selected, expected) in [
            (vec![TOUR_PDF], vec![TOUR_PDF]),
            (vec![TOUR_PDF, NOVEL_EPUB], vec![NOVEL_EPUB, TOUR_PDF]),
            // 已經不在書庫的拿掉
            (vec![TOUR_PDF, "已經不在書庫的"], vec![TOUR_PDF]),
        ] {
            assert_eq!(prune_selection(&library, &picked(&selected)), picked(&expected), "{selected:?}");
        }
        // Kobo 斷線：書庫是空的
        assert_eq!(prune_selection(&Library::default(), &picked(&[TOUR_PDF])), BTreeSet::new());
    }

    #[test]
    fn a_single_book_hidden_by_filters_is_locked_but_multiple_are_not() {
        let ids = |items: &[&str]| -> Vec<String> { items.iter().map(|item| (*item).to_owned()).collect() };
        // 一本、被篩掉：看不見的書不能改
        assert!(single_hidden(&ids(&[TOUR_PDF]), &[NOVEL_EPUB]));
        assert!(!single_hidden(&ids(&[TOUR_PDF]), &[TOUR_PDF, NOVEL_EPUB]));
        // 多本（含看不見的）：照常編輯、寫出幾本不在清單裡
        assert!(!single_hidden(&ids(&[TOUR_PDF, NOVEL_EPUB]), &[NOVEL_EPUB]));
        assert!(!single_hidden(&[], &[]));
    }

    #[test]
    fn hiding_a_visible_selected_book_is_detected() {
        let selected = picked(&[TOUR_PDF, NOVEL_EPUB]);
        assert!(hides_selected(&selected, &[TOUR_PDF, STORE_ID], &[STORE_ID]));
        // 原本就看不到的不算
        assert!(!hides_selected(&selected, &[STORE_ID], &[]));
        assert!(!hides_selected(&selected, &[TOUR_PDF], &[TOUR_PDF, NOVEL_EPUB]));
        assert!(!hides_selected(&BTreeSet::new(), &[TOUR_PDF], &[]));
    }
}
