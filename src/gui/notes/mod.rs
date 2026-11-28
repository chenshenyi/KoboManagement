//! 筆記頁（視窗）：書籤與標註、生字本、手寫註解的列出、篩選與匯出；書庫側欄單本的「筆記」分頁也用這裡的資料。
//! 篩選是書櫃（同書庫表格的勾選清單，含「（空）」＝未分類，三個清單共用）、類型或字典、文字。
//!
//! 讀取、篩選與匯出格式都是 `device::notes` 的函式（跟 CLI 的 `notes`、`words` 相同）；這裡是篩選狀態與
//! 畫面要的列（純函式、有測試），`actions` 是事件、存檔與刪除、`deleting` 是勾選與要刪的內容、
//! `view` 把狀態寫到畫面（`Notes` global，`ui/pages/notes.slint`）。

pub mod actions;
pub mod deleting;
pub mod markups;
pub mod view;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::device::library::Library;
use crate::device::notes::words::{WordFilter, WordItem};
use crate::device::notes::{NoteFilter, NoteItem, Notebook, location, read_notebook};
use crate::device::reading::{AnnotationKind, kobo_time};
use crate::device::report::book_shelves;
use crate::edits::notes::skip_reason;
use crate::gui::table::filters::{self, tally_choices, toggle_checked};
use deleting::Checks;
use markups::{MarkupEntry, load_entries};

/// 「全部」選項的 key
pub const ALL_KEY: &str = "";
const ALL_LABEL: &str = "全部";
const ALL_SHELVES: &str = "全部書櫃";

/// 筆記頁的三個清單
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotesView {
    #[default]
    Annotations,
    Words,
    Markups,
}

impl NotesView {
    pub const fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Words,
            2 => Self::Markups,
            _ => Self::Annotations,
        }
    }

    pub const fn index(self) -> i32 {
        match self {
            Self::Annotations => 0,
            Self::Words => 1,
            Self::Markups => 2,
        }
    }
}

/// 篩選的一個選項（畫面上的 chip）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub key: String,
    pub label: String,
    pub count: usize,
    pub active: bool,
}

impl Choice {
    fn all(count: usize, active: bool) -> Self {
        Self { key: ALL_KEY.to_owned(), label: ALL_LABEL.to_owned(), count, active }
    }
}

/// 畫面上的一則標註
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteLine {
    /// `BookmarkID`（勾選與刪除用）
    pub id: String,
    /// 不能刪的原因（書城書、手寫）；能刪時是空字串
    pub locked: String,
    pub book: String,
    pub kind: String,
    pub location: String,
    pub text: String,
    pub note: String,
    pub created: String,
}

/// 筆記頁的狀態：讀到的資料（Kobo 沒接上是 None）與篩選
#[derive(Debug, Clone, Default)]
pub struct NotesSession {
    pub notebook: Option<Notebook>,
    /// 讀不到時的原因（書庫讀得到、筆記讀不到時才有）
    pub problem: Option<String>,
    pub view: NotesView,
    pub notes: NoteFilter,
    pub words: WordFilter,
    /// 手寫頁的篩選（只用文字）
    pub markups: NoteFilter,
    /// 手寫頁與預覽（讀取時就合成好）
    pub pages: Vec<MarkupEntry>,
    /// 每本書所在的書櫃（讀取時從書庫算好；沒有書櫃的書不在裡面）
    pub shelves: BTreeMap<String, Vec<String>>,
    /// 書櫃篩選勾了哪些（空字串是未分類）；None 是沒有篩選。三個清單共用
    pub shelf_filter: Option<BTreeSet<String>>,
    /// 書櫃勾選清單裡的搜尋
    pub shelf_search: String,
    /// 筆記頁與書庫側欄「筆記」分頁勾選的標註
    pub checks: Checks,
}

impl NotesSession {
    /// 跟書庫一起重新讀取（讀不到書庫時是 None）；選的字典不在了就回到全部
    pub fn load(&mut self, volume: &Path, library: Option<&Library>) {
        self.shelves = library.map_or_default(shelf_map);
        let read = library.map(|_| read_notebook(volume));
        match read {
            Some(Ok(notebook)) => {
                self.pages = load_entries(volume, &notebook.notes.items);
                self.notebook = Some(notebook);
                self.problem = None;
            }
            Some(Err(problem)) => {
                self.notebook = None;
                self.problem = Some(problem.message().to_owned());
            }
            None => {
                self.notebook = None;
                self.problem = None;
            }
        }
        if self.notebook.is_none() {
            self.pages.clear();
        }
        self.drop_missing_choices();
        let items = self.notebook.as_ref().map_or_default(|notebook| notebook.notes.items.as_slice());
        self.checks.retain_existing(items);
    }

    fn drop_missing_choices(&mut self) {
        let notebook = self.notebook.clone().unwrap_or_default();
        if self
            .words
            .dictionary
            .as_ref()
            .is_some_and(|label| !notebook.words.items.iter().any(|item| item.dictionary_label() == label))
        {
            self.words.dictionary = None;
        }
        // 已經勾了目前所有書櫃的篩選拿掉（同書庫表格），之後新出現的書櫃不會被默默擋掉
        let all = self.all_shelves();
        if self.shelf_filter.as_ref().is_some_and(|checked| all.iter().all(|shelf| checked.contains(shelf))) {
            self.shelf_filter = None;
        }
    }

    /// 這本書的書櫃；沒有書櫃（或沒記錄書）是空值（「（空）」）
    fn shelves_of(&self, book_id: &str) -> Vec<String> {
        self.shelves.get(book_id).cloned().unwrap_or_else(|| vec![String::new()])
    }

    /// 這本書有任一個勾選的書櫃（沒有篩選時都算）
    pub fn in_shelves(&self, book_id: &str) -> bool {
        self.shelf_filter
            .as_ref()
            .is_none_or(|checked| self.shelves_of(book_id).iter().any(|shelf| checked.contains(shelf)))
    }

    /// 這個清單裡有項目的書（不重複）
    fn view_books(&self, view: NotesView) -> BTreeSet<&str> {
        let notebook = self.notebook.as_ref();
        match view {
            NotesView::Annotations => {
                notebook.map(|notebook| notebook.notes.items.iter().map(|item| item.book_id.as_str()).collect())
            }
            NotesView::Words => {
                notebook.map(|notebook| notebook.words.items.iter().map(|item| item.book_id.as_str()).collect())
            }
            NotesView::Markups => Some(self.pages.iter().map(|entry| entry.page.item.book_id.as_str()).collect()),
        }
        .unwrap_or_default()
    }

    /// 三個清單裡出現的所有書櫃（全部勾回來時拿掉篩選用）
    fn all_shelves(&self) -> Vec<String> {
        let views = [NotesView::Annotations, NotesView::Words, NotesView::Markups];
        let books: BTreeSet<&str> = views.into_iter().flat_map(|view| self.view_books(view)).collect();
        let shelves: BTreeSet<String> = books.into_iter().flat_map(|book| self.shelves_of(book)).collect();
        shelves.into_iter().collect()
    }

    /// 書櫃勾選清單：目前清單裡有項目的書所在的書櫃與本數（`search` 只留名稱包含它的）
    fn shelf_choices_matching(&self, search: &str) -> Vec<filters::Choice> {
        let books = self.view_books(self.view).into_iter().map(|book| self.shelves_of(book));
        tally_choices(books, self.shelf_filter.as_ref(), search)
    }

    pub fn shelf_choices(&self) -> Vec<filters::Choice> {
        self.shelf_choices_matching(&self.shelf_search)
    }

    /// 書櫃按鈕上的字：沒有篩選是「全部書櫃」，否則是目前清單的書櫃勾了幾個
    pub fn shelf_summary(&self) -> String {
        if self.shelf_filter.is_none() {
            return ALL_SHELVES.to_owned();
        }
        let listed = self.shelf_choices_matching("");
        format!("{}／{} 個書櫃", listed.iter().filter(|choice| choice.checked).count(), listed.len())
    }

    /// 勾或取消一個書櫃；全部勾回來就是沒有篩選
    pub fn toggle_shelf(&mut self, name: &str, checked: bool) {
        self.shelf_filter = toggle_checked(self.shelf_filter.as_ref(), &self.all_shelves(), name, checked);
    }

    /// 全選是沒有篩選；全不選是一個都沒勾
    pub fn check_all_shelves(&mut self, checked: bool) {
        self.shelf_filter = (!checked).then(BTreeSet::new);
    }

    /// 在勾選的書櫃裡的標註（類型的選項數的是這些）
    pub fn notes_in_shelves(&self) -> Vec<&NoteItem> {
        let items = self.notebook.as_ref().map_or(&[][..], |notebook| &notebook.notes.items);
        items.iter().filter(|item| self.in_shelves(&item.book_id)).collect()
    }

    /// 在勾選的書櫃裡的生字（字典的選項數的是這些）
    pub fn words_in_shelves(&self) -> Vec<&WordItem> {
        let items = self.notebook.as_ref().map_or(&[][..], |notebook| &notebook.words.items);
        items.iter().filter(|item| self.in_shelves(&item.book_id)).collect()
    }

    /// 清單上顯示的標註：書櫃、類型與文字都符合（匯出的也是這些）
    pub fn shown_notes(&self) -> Vec<&NoteItem> {
        self.notes_in_shelves().into_iter().filter(|item| self.notes.matches(item)).collect()
    }

    pub fn shown_words(&self) -> Vec<&WordItem> {
        self.words_in_shelves().into_iter().filter(|item| self.words.matches(item)).collect()
    }

    /// 「手寫」清單有沒有顯示這一頁
    pub fn shows_page(&self, entry: &MarkupEntry) -> bool {
        self.in_shelves(&entry.page.item.book_id) && self.markups.matches(&entry.page.item)
    }

    /// 標註的類型可以複選（點「全部」清掉）；生字本的字典是單選；手寫沒有類型
    pub fn toggle_kind(&mut self, key: &str) {
        match self.view {
            NotesView::Markups => {}
            NotesView::Annotations => {
                let Some(kind) = kind_from_key(key) else {
                    self.notes.kinds.clear();
                    return;
                };
                if !self.notes.kinds.remove(&kind) {
                    self.notes.kinds.insert(kind);
                }
            }
            NotesView::Words => {
                let same = self.words.dictionary.as_deref() == Some(key);
                self.words.dictionary = if key == ALL_KEY || same { None } else { Some(key.to_owned()) };
            }
        }
    }

    pub fn set_search(&mut self, text: &str) {
        match self.view {
            NotesView::Annotations => text.clone_into(&mut self.notes.text),
            NotesView::Words => text.clone_into(&mut self.words.text),
            NotesView::Markups => text.clone_into(&mut self.markups.text),
        }
    }

    pub fn search(&self) -> &str {
        match self.view {
            NotesView::Annotations => &self.notes.text,
            NotesView::Words => &self.words.text,
            NotesView::Markups => &self.markups.text,
        }
    }
}

/// 類型的 key 是 `AnnotationKind::ALL` 的位置
pub fn kind_key(kind: AnnotationKind) -> String {
    AnnotationKind::ALL.iter().position(|candidate| *candidate == kind).unwrap_or_default().to_string()
}

fn kind_from_key(key: &str) -> Option<AnnotationKind> {
    key.parse::<usize>().ok().and_then(|index| AnnotationKind::ALL.get(index).copied())
}

/// 每本書所在的書櫃（不含已刪除的書櫃）
fn shelf_map(library: &Library) -> BTreeMap<String, Vec<String>> {
    let books: BTreeSet<&str> = library.memberships.iter().map(|(_, book)| book.as_str()).collect();
    books
        .into_iter()
        .map(|book| (book.to_owned(), book_shelves(library, book).into_iter().map(str::to_owned).collect::<Vec<_>>()))
        .filter(|(_, shelves)| !shelves.is_empty())
        .collect()
}

/// 標註類型的選項：全部＋有出現的類型（`items` 是勾選的書櫃裡的）
pub fn kind_choices(items: &[&NoteItem], filter: &NoteFilter) -> Vec<Choice> {
    let mut choices = vec![Choice::all(items.len(), filter.kinds.is_empty())];
    for kind in AnnotationKind::ALL {
        let count = items.iter().filter(|item| item.annotation.kind == kind).count();
        if count > 0 {
            let active = filter.kinds.contains(&kind);
            choices.push(Choice { key: kind_key(kind), label: kind.label().to_owned(), count, active });
        }
    }
    choices
}

/// 字典的選項：全部＋有出現的字典（`items` 是勾選的書櫃裡的）
pub fn dictionary_choices(items: &[&WordItem], filter: &WordFilter) -> Vec<Choice> {
    let mut labels: Vec<&str> = items.iter().map(|item| item.dictionary_label()).collect();
    labels.sort_unstable();
    labels.dedup();
    let mut choices = vec![Choice::all(items.len(), filter.dictionary.is_none())];
    choices.extend(labels.into_iter().map(|label| Choice {
        key: label.to_owned(),
        label: label.to_owned(),
        count: items.iter().filter(|item| item.dictionary_label() == label).count(),
        active: filter.dictionary.as_deref() == Some(label),
    }));
    choices
}

pub fn note_line(item: &NoteItem) -> NoteLine {
    let annotation = &item.annotation;
    NoteLine {
        id: item.bookmark_id.clone(),
        locked: skip_reason(item).map_or_else(String::new, |reason| reason.label().to_owned()),
        book: item.book_title.clone(),
        kind: annotation.kind.label().to_owned(),
        location: location(&annotation.chapter, annotation.chapter_percent),
        text: annotation.text.trim().to_owned(),
        note: annotation.note.trim().to_owned(),
        created: kobo_time(&annotation.created),
    }
}

/// 清單本身沒有項目時的標題與說明；有項目時是 None
pub fn empty_state(missing: Option<&str>, total: usize, what: &str, hint: &str) -> Option<(String, String)> {
    match missing {
        Some(reason) => Some((format!("讀不到{what}"), reason.to_owned())),
        None if total == 0 => Some((format!("Kobo 上還沒有{what}"), hint.to_owned())),
        None => None,
    }
}
