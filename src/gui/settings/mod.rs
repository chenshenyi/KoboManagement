//! 視窗的本機設定檔（`<設定>/kobo-management/ui.json`，`paths::settings_file`；舊位置在第一次執行時複製過來）唯一的讀寫入口：
//! 側欄停在哪個分頁（`sidebar` 區段）、表格的欄位與排序（`table` 區段，轉換在 `gui::table::settings`）。
//! 只存在 Mac 上，不寫到 Kobo。
//!
//! - 讀：檔案不存在用預設值；讀不到或不是 JSON 物件時也用預設值，並回傳原因（視窗提示一次，可「恢復預設」）。
//!   區段裡少了欄位、不認得的值都補成預設，之後加設定不用改舊檔。
//! - 寫：每次只換掉自己的區段，其他鍵原樣保留；現有內容不是 JSON 物件時拒絕覆蓋；寫到暫存檔再 rename 取代。
//! - 恢復預設：把讀不懂的檔案改名成 `ui.json.broken` 留著，再寫一份預設的設定。

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::sidebar::{SidebarMode, SidebarTab};
use super::table::columns::ColumnLayout;
use super::table::settings::{TABLE_KEY, layout_from_value, layout_value};
use crate::device::layout::sidecar;
use crate::paths::settings_file;

const SIDEBAR_KEY: &str = "sidebar";
/// 寫到暫存檔再 rename 取代，寫到一半當掉也不會留下半份設定
const WRITING_SUFFIX: &str = ".writing";
/// 恢復預設時，讀不懂的舊檔改名成這個留著
const BROKEN_SUFFIX: &str = ".broken";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarSettings {
    /// 選一本時停在哪個分頁（[`SidebarTab::key`]）；不認得的值當成預設
    pub single_tab: String,
    /// 選多本時停在哪個分頁
    pub multi_tab: String,
}

impl Default for SidebarSettings {
    fn default() -> Self {
        Self { single_tab: SidebarTab::Info.key().to_owned(), multi_tab: SidebarTab::BatchEdit.key().to_owned() }
    }
}

impl SidebarSettings {
    /// 這個呈現上次停的分頁；不認得或不屬於這個呈現時由 [`SidebarMode::current_tab`] 換成第一個
    pub fn tab(&self, mode: SidebarMode) -> SidebarTab {
        let key = if mode == SidebarMode::Multiple { &self.multi_tab } else { &self.single_tab };
        SidebarTab::from_key(key).unwrap_or(SidebarTab::Info)
    }

    pub fn set_tab(&mut self, mode: SidebarMode, tab: SidebarTab) {
        let key = if mode == SidebarMode::Multiple { &mut self.multi_tab } else { &mut self.single_tab };
        tab.key().clone_into(key);
    }
}

/// 設定檔的區段
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Sidebar,
    Table,
}

impl Section {
    const fn key(self) -> &'static str {
        match self {
            Self::Sidebar => SIDEBAR_KEY,
            Self::Table => TABLE_KEY,
        }
    }
}

/// 讀到的設定；`problem` 是檔案讀不到或讀不懂的原因（這時其他欄位是預設值）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    pub sidebar: SidebarSettings,
    pub table: ColumnLayout,
    pub problem: Option<String>,
}

pub fn settings_path() -> Option<PathBuf> {
    settings_file().ok()
}

/// 設定檔內容 → 最上層的物件；空白的內容當成空物件
fn parse_document(text: &str) -> Result<Map<String, Value>, String> {
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(document)) => Ok(document),
        Ok(_) => Err("內容不是 JSON 物件".to_owned()),
        Err(error) => Err(format!("不是 JSON：{error}")),
    }
}

pub fn sidebar_value(sidebar: &SidebarSettings) -> Value {
    serde_json::to_value(sidebar).unwrap_or(Value::Null)
}

/// 設定檔內容 → 各區段（區段壞掉時那一段用預設值）
pub fn parse_settings(text: &str) -> Loaded {
    match parse_document(text) {
        Err(reason) => Loaded { problem: Some(reason), ..Loaded::default() },
        Ok(document) => Loaded {
            sidebar: document
                .get(SIDEBAR_KEY)
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default(),
            table: layout_from_value(document.get(TABLE_KEY)),
            problem: None,
        },
    }
}

fn describe(path: &Path, reason: &str) -> String {
    format!("視窗設定檔（{}）{reason}", path.display())
}

pub fn load_settings(path: &Path) -> Loaded {
    match fs::read_to_string(path) {
        Ok(text) => {
            let mut loaded = parse_settings(&text);
            loaded.problem = loaded.problem.map(|reason| describe(path, &format!("讀不懂：{reason}")));
            loaded
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Loaded::default(),
        Err(error) => Loaded { problem: Some(describe(path, &format!("讀不到：{error}"))), ..Loaded::default() },
    }
}

/// 把一個區段寫進既有的設定檔內容（其他鍵保留）；原本的內容不是 JSON 物件時回傳原因，不覆蓋
pub fn merge_section(existing: Option<&str>, section: Section, value: Value) -> Result<String, String> {
    let mut document = parse_document(existing.unwrap_or_default())?;
    document.insert(section.key().to_owned(), value);
    serde_json::to_string_pretty(&Value::Object(document)).map_err(|error| error.to_string())
}

fn write_replacing(path: &Path, text: &str) -> Result<(), String> {
    let failed = |reason: String| describe(path, &format!("寫不進去：{reason}"));
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|error| failed(error.to_string()))?;
    }
    let writing = sidecar(path, WRITING_SUFFIX);
    fs::write(&writing, text).map_err(|error| failed(error.to_string()))?;
    fs::rename(&writing, path).map_err(|error| failed(error.to_string()))
}

/// 存一個區段；失敗時回傳給使用者看的原因（含檔案路徑）
pub fn save_section(path: &Path, section: Section, value: Value) -> Result<(), String> {
    let existing = match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(describe(path, &format!("讀不到：{error}"))),
    };
    let text = merge_section(existing.as_deref(), section, value)
        .map_err(|reason| describe(path, &format!("讀不懂（{reason}），為了不蓋掉它，設定沒有存")))?;
    write_replacing(path, &text)
}

/// 恢復預設：讀不懂的舊檔改名成 `ui.json.broken`，再寫一份預設的設定
pub fn reset_settings(path: &Path) -> Result<(), String> {
    if path.exists() {
        fs::rename(path, sidecar(path, BROKEN_SUFFIX))
            .map_err(|error| describe(path, &format!("無法改名留存：{error}")))?;
    }
    let mut document = Map::new();
    document.insert(SIDEBAR_KEY.to_owned(), sidebar_value(&SidebarSettings::default()));
    document.insert(TABLE_KEY.to_owned(), layout_value(&ColumnLayout::default()));
    let text = serde_json::to_string_pretty(&Value::Object(document)).map_err(|error| error.to_string())?;
    write_replacing(path, &text)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::gui::table::columns::TableColumn;

    #[test]
    fn missing_unknown_and_broken_values_fall_back_to_defaults() {
        assert_eq!(parse_settings("{}"), Loaded::default());
        assert_eq!(parse_settings("  "), Loaded::default());
        let shelves = parse_settings(r#"{"sidebar":{"single_tab":"shelves"}}"#).sidebar;
        assert_eq!(shelves.tab(SidebarMode::Single), SidebarTab::Shelves);
        assert_eq!(shelves.tab(SidebarMode::Multiple), SidebarTab::BatchEdit, "沒寫 multi_tab 用預設");
        let batch = parse_settings(r#"{"sidebar":{"multi_tab":"batch-rename"}}"#).sidebar;
        assert_eq!(batch.tab(SidebarMode::Multiple), SidebarTab::BatchRename);
        assert_eq!(batch.tab(SidebarMode::Single), SidebarTab::Info);
        // 之後的版本加的欄位、不認得的分頁名稱、壞掉的區段
        let newer = parse_settings(r#"{"sidebar":{"single_tab":"comments","width":3},"future":{}}"#);
        assert_eq!(newer.sidebar.tab(SidebarMode::Single), SidebarTab::Info);
        assert_eq!(parse_settings(r#"{"sidebar":3,"table":"x"}"#), Loaded::default());
        for (text, reason) in [("不是 JSON", "不是 JSON："), ("[1, 2]", "內容不是 JSON 物件")] {
            let loaded = parse_settings(text);
            assert!(loaded.problem.as_deref().is_some_and(|problem| problem.starts_with(reason)), "{text}：{loaded:?}");
            assert_eq!(Loaded { problem: None, ..loaded }, Loaded::default());
        }
    }

    #[test]
    fn each_section_keeps_the_others() {
        let existing = r#"{"sidebar": {"single_tab": "shelves"}, "future": [1]}"#;
        let mut layout = ColumnLayout::default();
        layout.toggle(TableColumn::Folder);
        let merged = merge_section(Some(existing), Section::Table, layout_value(&layout)).unwrap();
        let loaded = parse_settings(&merged);
        assert_eq!(loaded.sidebar.tab(SidebarMode::Single), SidebarTab::Shelves);
        assert_eq!(loaded.table, layout);
        let merged: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(merged["future"], json!([1]));
        for (text, reason) in [("[1, 2]", "內容不是 JSON 物件"), ("{", "不是 JSON：")] {
            let error = merge_section(Some(text), Section::Sidebar, json!({})).unwrap_err();
            assert!(error.starts_with(reason), "{text}：{error}");
        }
    }

    #[test]
    fn saves_refuses_to_overwrite_a_broken_file_and_resets() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("沒有的資料夾").join("ui.json");
        assert_eq!(load_settings(&path), Loaded::default());
        let mut sidebar = SidebarSettings::default();
        sidebar.set_tab(SidebarMode::Single, SidebarTab::Shelves);
        sidebar.set_tab(SidebarMode::Multiple, SidebarTab::BatchRename);
        save_section(&path, Section::Sidebar, sidebar_value(&sidebar)).unwrap();
        assert_eq!(load_settings(&path).sidebar, sidebar);
        assert!(!sidecar(&path, WRITING_SUFFIX).exists());
        // 讀不懂的檔案：讀時回報原因、寫時拒絕覆蓋、恢復預設時舊檔改名留著
        fs::write(&path, "[壞掉").unwrap();
        assert!(load_settings(&path).problem.is_some_and(|problem| problem.contains("讀不懂")));
        let refused = save_section(&path, Section::Sidebar, sidebar_value(&sidebar)).unwrap_err();
        assert!(refused.contains("沒有存"), "{refused}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "[壞掉");
        reset_settings(&path).unwrap();
        assert_eq!(fs::read_to_string(sidecar(&path, BROKEN_SUFFIX)).unwrap(), "[壞掉");
        assert_eq!(load_settings(&path), Loaded::default());
    }
}
