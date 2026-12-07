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
pub const EPOCH_FILE: &str = ".fat32-epoch";
/// 手寫筆跡圖層（Plato 擴充版，`<書的資料夾>/.ink/<檔名>.json`）
pub const INK_DIR: &str = ".ink";

/// Plato 給書的識別碼：檔案修改時間（距 `.fat32-epoch` 修改時間的秒數）左旋 32 位元，再跟檔案大小做 XOR，
/// 寫成 16 位大寫十六進位。用相對時間是因為 FAT 存的是沒有時區的當地時間，Mac 與 Kobo 解讀的時區可能不同，
/// 兩個時間相減就抵消了（`fingerprint` in Plato 的 `helpers.rs`）
pub fn fingerprint(seconds_since_epoch: u64, size: u64) -> String {
    format!("{:016X}", seconds_since_epoch.rotate_left(32) ^ size)
}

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

    /// 書檔換過（識別碼跟著變）之後，把資料搬到新的識別碼、更新檔案大小，位置不變；
    /// 不這樣做的話 Plato 會當成同路徑的新檔，重新從書檔讀書籍資料、蓋掉改過的標題等
    pub fn rekey(&mut self, id: &str, new_id: &str, size: u64) -> Result<(), String> {
        if self.entries.contains_key(new_id) {
            return Err(format!("書庫裡已經有 {new_id}"));
        }
        let index = self.entries.get_index_of(id).ok_or_else(|| format!("書庫裡沒有 {id}"))?;
        let mut entry = self.entries.shift_remove(id).ok_or_else(|| format!("書庫裡沒有 {id}"))?;
        if let Some(file) = entry.get_mut("file").and_then(Value::as_object_mut) {
            file.insert("size".to_owned(), Value::from(size));
        }
        self.entries.shift_insert(index, new_id.to_owned(), entry);
        Ok(())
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
    fn fingerprint_matches_plato() {
        // Plato：(秒數).rotate_left(32) ^ 大小，16 位大寫十六進位
        assert_eq!(fingerprint(1, 2), "0000000100000002");
        assert_eq!(fingerprint(0x1234, 0xABCD), "000012340000ABCD");
    }

    #[test]
    fn rekeying_keeps_position_and_fields() {
        let mut database = Database::parse(SAMPLE.as_bytes()).unwrap();
        database.rekey("00000000000000AA", "00000000000000CC", 77).unwrap();
        let books = database.books();
        assert_eq!(
            (books[0].id.as_str(), books[0].title.as_str(), books[0].size),
            ("00000000000000CC", "星海旅人", 77)
        );
        assert!(database.rekey("00000000000000CC", "00000000000000BB", 1).unwrap_err().contains("已經有"));
        assert!(database.rekey("FFFF", "EEEE", 1).unwrap_err().contains("沒有"));
    }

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
