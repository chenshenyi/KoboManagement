//! 從 Plato 的設定檔（`.adds/plato/Settings.toml`）找出目前選用的書庫資料夾。
//!
//! 沒有設定檔時照 Plato 的預設：書庫是 Kobo 內建儲存空間的根目錄（`/mnt/onboard`），database 模式。

use std::path::{Path, PathBuf};

use toml::{Table, Value};

pub const SETTINGS_FILE: &str = ".adds/plato/Settings.toml";
/// Kobo 上內建儲存空間的路徑（Plato 設定檔裡的路徑都是 Kobo 上的路徑）
const ONBOARD_ROOT: &str = "/mnt/onboard";
const DATABASE_MODE: &str = "database";

/// 選用的書庫：相對掛載點的資料夾（空的是根目錄）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryLocation {
    pub relative: PathBuf,
}

/// 從設定檔的內容找出選用的書庫；沒有設定檔時傳 None。
/// 書庫不在內建儲存空間（例如外接記憶卡）或是 filesystem 模式（沒有 `.metadata.json`）時回傳原因
pub fn library_location(settings: Option<&str>) -> Result<LibraryLocation, String> {
    let Some(settings) = settings else {
        return Ok(LibraryLocation { relative: PathBuf::new() });
    };
    let table: Table = settings.parse().map_err(|error| format!("讀不懂 Plato 的設定檔 {SETTINGS_FILE}：{error}"))?;
    let libraries = table.get("libraries").and_then(Value::as_array);
    let Some(libraries) = libraries.filter(|libraries| !libraries.is_empty()) else {
        // Plato 不寫出空的 libraries，這時用的是預設的書庫
        return Ok(LibraryLocation { relative: PathBuf::new() });
    };
    let selected = table.get("selected-library").and_then(Value::as_integer).unwrap_or_default();
    let library = usize::try_from(selected)
        .ok()
        .and_then(|index| libraries.get(index))
        .and_then(Value::as_table)
        .ok_or_else(|| format!("Plato 的設定檔 {SETTINGS_FILE} 選用的書庫（第 {selected} 個）不存在"))?;
    let name = library.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
    let mode = library.get("mode").and_then(Value::as_str).unwrap_or(DATABASE_MODE);
    if mode != DATABASE_MODE {
        return Err(format!(
            "Plato 的書庫「{name}」是 {mode} 模式，沒有書庫資料（.metadata.json）；請在 Plato 改成 database 模式"
        ));
    }
    let path = library.get("path").and_then(Value::as_str).unwrap_or(ONBOARD_ROOT);
    let relative = Path::new(path)
        .strip_prefix(ONBOARD_ROOT)
        .map_err(|_outside| format!("Plato 的書庫「{name}」在 {path}，不在 Kobo 的內建儲存空間，這裡管不到"))?;
    Ok(LibraryLocation { relative: relative.to_path_buf() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_library_is_the_onboard_root() {
        for settings in [None, Some("selected-library = 0\n")] {
            assert_eq!(library_location(settings).unwrap().relative, PathBuf::new(), "{settings:?}");
        }
    }

    #[test]
    fn selected_library_is_used() {
        let settings = r#"
selected-library = 1
[[libraries]]
name = "On Board"
path = "/mnt/onboard"
mode = "database"
[[libraries]]
name = "講義"
path = "/mnt/onboard/講義"
"#;
        let location = library_location(Some(settings)).unwrap();
        assert_eq!(location.relative, Path::new("講義"));
    }

    #[test]
    fn unsupported_libraries_are_explained() {
        let cases = [
            ("[[libraries]]\nname = \"卡\"\npath = \"/mnt/sd\"\n", "不在 Kobo 的內建儲存空間"),
            ("[[libraries]]\nname = \"檔\"\npath = \"/mnt/onboard\"\nmode = \"filesystem\"\n", "filesystem 模式"),
            ("selected-library = 3\n[[libraries]]\npath = \"/mnt/onboard\"\n", "不存在"),
            ("not toml = = =", "讀不懂"),
        ];
        for (settings, reason) in cases {
            let error = library_location(Some(settings)).unwrap_err();
            assert!(error.contains(reason), "{settings}：{error}");
        }
    }
}
