//! 匯入頁右邊的「書籍資料」：選了哪幾本、各本要在 Kobo 匯入後歸櫃時寫進資料庫的資料（`BookInfo`）、txt 的封面。
//! 都是純函式：多選時顯示的值（相同就顯示、不同就寫「多個值」）、只能一次改一本的欄位、書櫃的聯集、封面只限 txt。
//! 算出來的 `ImportExtras` 交給跟 CLI 相同的 `prepare_import`。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use slint::{ModelRc, VecModel};

use crate::gui::sidebar::shelves::{NewShelf, check_shelf_name};
use crate::gui::ui::{ImportInfo, ImportShelf};
use crate::gui::view::shared;
use crate::import::pending::BookInfo;
use crate::import::{ImportExtras, is_txt};

pub const MIXED: &str = "（多個值）";

/// 側欄可以填的欄位（依畫面順序）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoField {
    Title,
    Author,
    Publisher,
    Language,
    Series,
    SeriesNumber,
    Description,
}

impl InfoField {
    pub const ALL: [Self; 7] = [
        Self::Title,
        Self::Author,
        Self::Publisher,
        Self::Language,
        Self::Series,
        Self::SeriesNumber,
        Self::Description,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Author => "author",
            Self::Publisher => "publisher",
            Self::Language => "language",
            Self::Series => "series",
            Self::SeriesNumber => "series-number",
            Self::Description => "description",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.key() == key)
    }

    /// 只能一次改一本（同書庫側欄的規則）
    pub const fn single_only(self) -> bool {
        matches!(self, Self::Title | Self::SeriesNumber | Self::Description)
    }

    const fn value(self, info: &BookInfo) -> Option<&String> {
        match self {
            Self::Title => info.title.as_ref(),
            Self::Author => info.author.as_ref(),
            Self::Publisher => info.publisher.as_ref(),
            Self::Language => info.language.as_ref(),
            Self::Series => info.series.as_ref(),
            Self::SeriesNumber => info.series_number.as_ref(),
            Self::Description => info.description.as_ref(),
        }
    }

    const fn value_mut(self, info: &mut BookInfo) -> &mut Option<String> {
        match self {
            Self::Title => &mut info.title,
            Self::Author => &mut info.author,
            Self::Publisher => &mut info.publisher,
            Self::Language => &mut info.language,
            Self::Series => &mut info.series,
            Self::SeriesNumber => &mut info.series_number,
            Self::Description => &mut info.description,
        }
    }
}

/// 畫面上一個欄位：值、提示文字、能不能改
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldView {
    pub field: InfoField,
    pub text: String,
    pub placeholder: String,
    pub enabled: bool,
}

/// 匯入頁的書籍資料草稿
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportDraft {
    pub selected: BTreeSet<PathBuf>,
    pub infos: HashMap<PathBuf, BookInfo>,
    pub covers: HashMap<PathBuf, PathBuf>,
    /// 新增書櫃輸入框底下的提示，與已經提示過的相似名稱（同書庫側欄，再按一次才建立）
    pub shelf_hint: String,
    shelf_warned: String,
}

impl ImportDraft {
    /// 點一本：加入或移出選取
    pub fn toggle(&mut self, path: &Path) {
        if !self.selected.remove(path) {
            self.selected.insert(path.to_path_buf());
        }
    }

    /// 清單變了：不在清單裡的書的選取、資料、封面都拿掉
    pub fn keep_only(&mut self, files: &[PathBuf]) {
        self.selected.retain(|path| files.contains(path));
        self.infos.retain(|path, _| files.contains(path));
        self.covers.retain(|path, _| files.contains(path));
    }

    fn selected_infos(&self) -> impl Iterator<Item = BookInfo> + '_ {
        self.selected.iter().map(|path| self.infos.get(path).cloned().unwrap_or_default())
    }

    /// 每個欄位的顯示：選取的書都一樣就顯示那個值，不一樣寫「多個值」；多選時只能改一本的欄位停用
    pub fn fields(&self) -> Vec<FieldView> {
        let many = self.selected.len() > 1;
        InfoField::ALL
            .into_iter()
            .map(|field| {
                let values: BTreeSet<String> =
                    self.selected_infos().map(|info| field.value(&info).cloned().unwrap_or_default()).collect();
                let mixed = values.len() > 1;
                let enabled = !(many && field.single_only());
                let placeholder = if mixed {
                    MIXED.to_owned()
                } else if enabled {
                    "（不填就用書檔裡的）".to_owned()
                } else {
                    "多選時不能改".to_owned()
                };
                let text = if mixed { String::new() } else { values.into_iter().next().unwrap_or_default() };
                FieldView { field, text, placeholder, enabled }
            })
            .collect()
    }

    /// 改一個欄位：套到每一本選取的書；多選時只能改一本的欄位不動
    pub fn edit(&mut self, field: InfoField, text: &str) {
        if self.selected.len() > 1 && field.single_only() {
            return;
        }
        let value = (!text.trim().is_empty()).then(|| text.to_owned());
        for path in &self.selected {
            field.value_mut(self.infos.entry(path.clone()).or_default()).clone_from(&value);
        }
    }

    /// 選取的書的書櫃：（名稱, 是否每一本都有）
    pub fn shelves(&self) -> Vec<(String, bool)> {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for info in self.selected_infos() {
            for shelf in info.shelves {
                *counts.entry(shelf).or_default() += 1;
            }
        }
        counts.into_iter().map(|(name, count)| (name, count == self.selected.len())).collect()
    }

    /// 新增書櫃（同書庫側欄的檢查：不能空白或含控制字元；跟既有的只差大小寫或空白先提示）。
    /// `existing` 是 Kobo 上的書櫃；已經填在任何一本的也算。加入了回傳 true（輸入框清空）
    pub fn add_shelf(&mut self, typed: &str, existing: &[String]) -> bool {
        let mut names = existing.to_vec();
        for info in self.infos.values() {
            names.extend(info.shelves.iter().cloned());
        }
        let checked = check_shelf_name(&names, typed, &self.shelf_warned);
        self.shelf_hint = checked.hint();
        let NewShelf::Add(name) = checked else {
            if let NewShelf::Similar { name, .. } = checked {
                self.shelf_warned = name;
            }
            return false;
        };
        self.shelf_warned.clear();
        for path in &self.selected {
            let shelves = &mut self.infos.entry(path.clone()).or_default().shelves;
            if !shelves.contains(&name) {
                shelves.push(name.clone());
            }
        }
        true
    }

    /// 書櫃改名（`to`）或刪除（None）後，所有還沒匯入的書跟著改（不只選取的）
    pub fn retarget_shelf(&mut self, from: &str, to: Option<&str>) {
        for info in self.infos.values_mut() {
            if info.shelves.iter().any(|shelf| shelf == from) {
                info.shelves.retain(|shelf| shelf != from);
                if let Some(to) = to.filter(|to| !info.shelves.iter().any(|shelf| shelf == to)) {
                    info.shelves.push(to.to_owned());
                }
            }
        }
    }

    pub fn remove_shelf(&mut self, name: &str) {
        for path in &self.selected {
            if let Some(info) = self.infos.get_mut(path) {
                info.shelves.retain(|shelf| shelf != name);
            }
        }
    }

    /// 封面只能用在 txt（轉 epub 時放進新產生的 epub）：選取的全部是 txt 才能設
    pub fn can_cover(&self) -> bool {
        !self.selected.is_empty() && self.selected.iter().all(|path| is_txt(path))
    }

    pub fn set_cover(&mut self, cover: &Path) {
        if self.can_cover() {
            for path in &self.selected {
                self.covers.insert(path.clone(), cover.to_path_buf());
            }
        }
    }

    pub fn clear_cover(&mut self) {
        for path in &self.selected {
            self.covers.remove(path);
        }
    }

    /// 選取的書的封面檔名：沒有是空字串，不一樣寫「多個值」
    pub fn cover_name(&self) -> String {
        let names: BTreeSet<String> = self
            .selected
            .iter()
            .map(|path| {
                self.covers
                    .get(path)
                    .map_or_default(|cover| cover.file_name().unwrap_or_default().to_string_lossy().into_owned())
            })
            .collect();
        if names.len() > 1 { MIXED.to_owned() } else { names.into_iter().next().unwrap_or_default() }
    }

    /// 這本有填書籍資料或封面（清單上標出來）
    pub fn has_extras(&self, path: &Path) -> bool {
        self.infos.get(path).is_some_and(|info| !info.is_empty()) || self.covers.contains_key(path)
    }

    /// 交給 `prepare_import`：只留清單裡、有填的
    pub fn extras(&self, files: &[PathBuf]) -> ImportExtras {
        ImportExtras {
            infos: self
                .infos
                .iter()
                .filter(|(path, info)| files.contains(path) && !info.is_empty())
                .map(|(path, info)| (path.clone(), info.clone()))
                .collect(),
            covers: self
                .covers
                .iter()
                .filter(|(path, _)| files.contains(path))
                .map(|(path, cover)| (path.clone(), cover.clone()))
                .collect(),
            optimize_pdf: false,
        }
    }
}

/// 把草稿寫到右邊的「書籍資料」
pub fn refresh(draft: &ImportDraft, globals: &ImportInfo<'_>) {
    globals.set_count(i32::try_from(draft.selected.len()).unwrap_or(i32::MAX));
    globals.set_many(draft.selected.len() > 1);
    for view in draft.fields() {
        let (text, hint) = (shared(&view.text), shared(&view.placeholder));
        match view.field {
            InfoField::Title => (globals.set_title(text), globals.set_title_hint(hint)),
            InfoField::Author => (globals.set_author(text), globals.set_author_hint(hint)),
            InfoField::Publisher => (globals.set_publisher(text), globals.set_publisher_hint(hint)),
            InfoField::Language => (globals.set_language(text), globals.set_language_hint(hint)),
            InfoField::Series => (globals.set_series(text), globals.set_series_hint(hint)),
            InfoField::SeriesNumber => (globals.set_series_number(text), globals.set_series_number_hint(hint)),
            InfoField::Description => (globals.set_description(text), globals.set_description_hint(hint)),
        };
    }
    let shelves: Vec<ImportShelf> =
        draft.shelves().into_iter().map(|(name, all)| ImportShelf { name: shared(&name), all }).collect();
    globals.set_shelves(ModelRc::new(VecModel::from(shelves)));
    globals.set_shelf_hint(shared(&draft.shelf_hint));
    globals.set_can_cover(draft.can_cover());
    globals.set_cover_name(shared(&draft.cover_name()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (PathBuf, PathBuf, PathBuf) {
        (PathBuf::from("/in/甲.txt"), PathBuf::from("/in/乙.txt"), PathBuf::from("/in/丙.epub"))
    }

    fn view(draft: &ImportDraft, field: InfoField) -> FieldView {
        draft.fields().into_iter().find(|view| view.field == field).unwrap()
    }

    #[test]
    fn single_selection_edits_every_field() {
        let (first, _, _) = paths();
        let mut draft = ImportDraft::default();
        draft.toggle(&first);
        draft.edit(InfoField::Title, "新書名");
        draft.edit(InfoField::Description, "簡介");
        assert_eq!(view(&draft, InfoField::Title).text, "新書名");
        assert!(view(&draft, InfoField::Description).enabled);
        draft.edit(InfoField::Title, "  ");
        assert_eq!(draft.infos[&first].title, None, "清空就是不填");
        draft.toggle(&first);
        assert!(draft.selected.is_empty());
    }

    #[test]
    fn multiple_selection_shares_fields_and_marks_mixed() {
        let (first, second, _) = paths();
        let mut draft = ImportDraft::default();
        draft.toggle(&first);
        draft.edit(InfoField::Author, "甲作者");
        draft.toggle(&second);
        let author = view(&draft, InfoField::Author);
        assert_eq!((author.text.as_str(), author.placeholder.as_str()), ("", MIXED));
        assert!(!view(&draft, InfoField::Title).enabled, "多選時書名停用");
        draft.edit(InfoField::Title, "不該套用");
        assert_eq!(draft.infos.get(&second).and_then(|info| info.title.clone()), None);
        draft.edit(InfoField::Author, "同一個作者");
        assert_eq!(view(&draft, InfoField::Author).text, "同一個作者");
        assert_eq!(draft.infos[&second].author.as_deref(), Some("同一個作者"));
    }

    #[test]
    fn shelves_union_and_cover_only_for_txt() {
        let (first, second, epub) = paths();
        let mut draft = ImportDraft::default();
        draft.toggle(&first);
        assert!(draft.add_shelf("小說", &[]));
        draft.toggle(&second);
        assert!(draft.add_shelf(" 新書 ", &[]));
        assert_eq!(draft.shelves(), [("小說".to_owned(), false), ("新書".to_owned(), true)]);
        draft.remove_shelf("新書");
        assert_eq!(draft.shelves(), [("小說".to_owned(), false)]);
        assert!(draft.can_cover());
        draft.set_cover(Path::new("/images/封面.png"));
        assert_eq!(draft.cover_name(), "封面.png");
        draft.toggle(&epub);
        assert!(!draft.can_cover(), "選到不是 txt 的就不能設封面");
        draft.set_cover(Path::new("/images/別的.png"));
        assert_eq!(draft.covers.get(&epub), None);
        assert_eq!(draft.cover_name(), MIXED);
    }

    #[test]
    fn new_shelf_names_are_checked_like_the_library() {
        let (first, _, _) = paths();
        let mut draft = ImportDraft::default();
        draft.toggle(&first);
        let existing = ["Fantasy".to_owned()];
        assert!(!draft.add_shelf("a\tb", &existing));
        assert!(draft.shelf_hint.contains("控制字元"), "{}", draft.shelf_hint);
        assert!(!draft.add_shelf("fantasy", &existing), "只差大小寫先提示");
        assert!(draft.shelf_hint.contains("已有「Fantasy」"), "{}", draft.shelf_hint);
        assert!(draft.add_shelf("fantasy", &existing), "同一個名稱再按一次就建立");
        assert_eq!(draft.shelf_hint, "");
        assert!(draft.add_shelf("Fantasy", &existing), "完全相同就是加入那個書櫃");
        assert_eq!(draft.shelves(), [("Fantasy".to_owned(), true), ("fantasy".to_owned(), true)]);
    }

    #[test]
    fn extras_only_keep_listed_and_filled() {
        let (first, second, epub) = paths();
        let mut draft = ImportDraft::default();
        draft.toggle(&first);
        draft.edit(InfoField::Author, "作者");
        draft.set_cover(Path::new("/images/封面.png"));
        draft.toggle(&first);
        draft.toggle(&second);
        draft.edit(InfoField::Author, "");
        draft.keep_only(&[first.clone(), epub.clone()]);
        let extras = draft.extras(&[first.clone(), epub]);
        assert_eq!(extras.infos.keys().collect::<Vec<_>>(), [&first]);
        assert_eq!(extras.covers.keys().collect::<Vec<_>>(), [&first]);
        assert!(draft.has_extras(&first));
        assert!(!draft.has_extras(&second), "移出清單後資料也拿掉");
    }
}
