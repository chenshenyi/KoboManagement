//! 視窗清單的資料列（純函式）：書庫頁的書（library）與匯出（export）、裝置設定（conf），以及要匯入的檔案。

pub mod changes;
pub mod conf;
pub mod export;
pub mod library;

use std::path::Path;

use crate::device::layout::posix_suffix;
use crate::import::is_txt;

/// 不分大小寫，任一欄位含有關鍵字；關鍵字空白時全部符合
pub fn matches_search(query: &str, fields: &[&str]) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || fields.iter().any(|field| field.to_lowercase().contains(&query))
}

/// 要匯入的檔案：檔名與所在資料夾分開顯示，路徑很長時也看得到檔名
pub fn file_parts(path: &Path) -> (String, String) {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let folder = path.parent().map_or_else(String::new, |parent| parent.display().to_string());
    (name, folder)
}

/// 檔案類型標籤（txt 會轉成繁體 epub）
pub fn file_kind(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    if is_txt(path) {
        "txt → 繁體 epub".to_owned()
    } else if name.ends_with(".kepub.epub") {
        "kepub".to_owned()
    } else {
        posix_suffix(&name).trim_start_matches('.').to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn search_is_case_insensitive() {
        assert!(matches_search("", &["a"]));
        assert!(matches_search(" arc ", &["x", "Arcadia"]));
        assert!(!matches_search("美術", &["Arcadia"]));
    }

    #[test]
    fn file_parts_put_name_first() {
        assert_eq!(
            file_parts(&PathBuf::from("/Users/me/Downloads/星海漫游.txt")),
            ("星海漫游.txt".to_owned(), "/Users/me/Downloads".to_owned())
        );
        assert_eq!(file_kind(Path::new("/a/星海漫游.TXT")), "txt → 繁體 epub");
        assert_eq!(file_kind(Path::new("/a/b.kepub.epub")), "kepub");
        assert_eq!(file_kind(Path::new("/a/c.PDF")), "pdf");
    }
}
