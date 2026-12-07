//! Plato 書庫的資料庫：`<書庫>/.metadata.json`（Plato 的 database 模式）。
//!
//! 檔案是 `{ "<識別碼>": { "title": …, "file": { "path": …, "kind": …, "size": … }, "added": …, … } }`，
//! 只改認得的欄位，其他欄位（目錄 `toc`、Plato 之後新增的欄位…）與書的順序原樣保留。

use indexmap::IndexMap;
use serde_json::{Map, Value};

/// 書庫資料夾裡的檔案與資料夾（Plato 的 `library.rs`）
pub const METADATA_FILE: &str = ".metadata.json";
pub const READING_STATES_DIR: &str = ".reading-states";
pub const THUMBNAILS_DIR: &str = ".thumbnail-previews";
/// 手寫筆跡圖層（Plato 擴充版，`<書的資料夾>/.ink/<檔名>.json`）
pub const INK_DIR: &str = ".ink";

/// 一本書（只讀的檢視；改動透過 [`Database`] 的方法）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Book {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub author: String,
    pub year: String,
    pub language: String,
    pub publisher: String,
    pub series: String,
    pub number: String,
    pub identifier: String,
    /// 分類（Plato 的 `categories`，取代 Kobo 的書櫃）
    pub categories: Vec<String>,
    /// 相對書庫資料夾的路徑
    pub path: String,
    /// 副檔名小寫（`epub`、`pdf`…）
    pub kind: String,
    pub size: u64,
    pub added: String,
}

fn text(entry: &Map<String, Value>, key: &str) -> String {
    entry.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

impl Book {
    fn from_entry(id: &str, entry: &Map<String, Value>) -> Self {
        let file = entry.get("file").and_then(Value::as_object);
        let file_text = |key: &str| file.map_or_else(String::new, |file| text(file, key));
        let categories = entry
            .get("categories")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |values| values.iter().filter_map(Value::as_str).map(str::to_owned).collect());
        Self {
            id: id.to_owned(),
            title: text(entry, "title"),
            subtitle: text(entry, "subtitle"),
            author: text(entry, "author"),
            year: text(entry, "year"),
            language: text(entry, "language"),
            publisher: text(entry, "publisher"),
            series: text(entry, "series"),
            number: text(entry, "number"),
            identifier: text(entry, "identifier"),
            categories,
            path: file_text("path"),
            kind: file_text("kind"),
            size: file.and_then(|file| file.get("size")).and_then(Value::as_u64).unwrap_or_default(),
            added: text(entry, "added"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Database {
    entries: IndexMap<String, Value>,
}

impl Database {
    /// 讀 `.metadata.json` 的內容；不是「識別碼 → 物件」的 JSON 時回傳原因
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let entries: IndexMap<String, Value> =
            serde_json::from_slice(bytes).map_err(|error| format!("不是 Plato 的書庫資料：{error}"))?;
        match entries.iter().find(|(_, entry)| !entry.is_object()) {
            Some((id, _)) => Err(format!("不是 Plato 的書庫資料：{id} 不是物件")),
            None => Ok(Self { entries }),
        }
    }

    /// 寫回的內容：跟 Plato 一樣是縮排兩格的 JSON
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(&self.entries).map_err(|error| format!("無法產生書庫資料：{error}"))
    }

    pub fn books(&self) -> Vec<Book> {
        self.entries
            .iter()
            .filter_map(|(id, entry)| entry.as_object().map(|entry| Book::from_entry(id, entry)))
            .collect()
    }

    pub fn book(&self, id: &str) -> Option<Book> {
        self.entries.get(id).and_then(Value::as_object).map(|entry| Book::from_entry(id, entry))
    }

    /// 依識別碼、路徑、檔名或標題（完全相同）找書；找不到或不只一本時回傳原因
    pub fn find(&self, query: &str) -> Result<Book, String> {
        let books = self.books();
        if let Some(book) = books.iter().find(|book| book.id == query || book.path == query) {
            return Ok(book.clone());
        }
        let file_name = |book: &Book| book.path.rsplit('/').next().unwrap_or_default().to_owned();
        let matches: Vec<&Book> = books.iter().filter(|book| file_name(book) == query || book.title == query).collect();
        match matches.as_slice() {
            [book] => Ok((*book).clone()),
            [] => Err(format!("書庫裡找不到「{query}」（可以用識別碼、路徑、檔名或標題）")),
            several => Err(format!(
                "符合「{query}」的書有 {} 本，請改用路徑指定：{}",
                several.len(),
                several.iter().map(|book| book.path.as_str()).collect::<Vec<_>>().join("、")
            )),
        }
    }

    /// 刪掉一本書的資料，其他書的順序不變；回傳刪掉的資料
    pub fn remove(&mut self, id: &str) -> Option<Value> {
        self.entries.shift_remove(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
  "00000000000000AA": {
    "title": "星海旅人",
    "author": "合成作者",
    "categories": ["小說", "科幻"],
    "file": { "path": "Books/星海旅人.epub", "kind": "epub", "size": 1234 },
    "toc": [{ "title": "第一章", "location": 0 }],
    "added": "2026-11-01 08:00:00"
  },
  "00000000000000BB": {
    "file": { "path": "Books/講義.pdf", "kind": "pdf", "size": 99 },
    "added": "2026-11-02 09:00:00"
  }
}"#;

    #[test]
    fn reads_books_in_order() {
        let database = Database::parse(SAMPLE.as_bytes()).unwrap();
        let books = database.books();
        assert_eq!(
            books.iter().map(|book| book.id.as_str()).collect::<Vec<_>>(),
            ["00000000000000AA", "00000000000000BB"]
        );
        assert_eq!(books[0].categories, ["小說", "科幻"]);
        assert_eq!(
            (books[0].path.as_str(), books[0].kind.as_str(), books[0].size),
            ("Books/星海旅人.epub", "epub", 1234)
        );
        assert_eq!(books[1].title, "", "沒有標題的書");
    }

    #[test]
    fn finds_books_by_id_path_name_or_title() {
        let database = Database::parse(SAMPLE.as_bytes()).unwrap();
        for query in ["00000000000000AA", "Books/星海旅人.epub", "星海旅人.epub", "星海旅人"] {
            assert_eq!(database.find(query).unwrap().id, "00000000000000AA", "{query}");
        }
        assert!(database.find("沒有這本").unwrap_err().contains("找不到"));
    }

    #[test]
    fn removing_keeps_the_rest() {
        let mut database = Database::parse(SAMPLE.as_bytes()).unwrap();
        assert!(database.remove("00000000000000AA").is_some());
        assert_eq!(database.books().len(), 1);
        assert!(database.remove("00000000000000AA").is_none());
    }

    #[test]
    fn rejects_other_json() {
        assert!(Database::parse(b"[1, 2]").is_err());
        assert!(Database::parse(br#"{"A": 1}"#).is_err());
        assert_eq!(Database::parse(b"{}").unwrap().books(), []);
    }
}
