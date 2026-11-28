//! Kobo 磁碟的目錄結構與路徑轉換。

use std::path::{Path, PathBuf};

use nix::sys::statvfs::statvfs;

use crate::device::report::DiskUsage;
use crate::problem::{Outcome, Problem};

pub const DEFAULT_VOLUME: &str = "/Volumes/KOBOeReader";
pub const DB_RELATIVE: &str = ".kobo/KoboReader.sqlite";
/// Kobo 的設定檔（Qt `QSettings` 的 ini 格式）
pub const CONF_RELATIVE: &str = ".kobo/Kobo/Kobo eReader.conf";
pub const ONBOARD_PREFIX: &str = "file:///mnt/onboard/";
pub const BOOKS_DIR: &str = "Books";
pub const HIDDEN_PREFIX: &str = ".";
pub const APPLEDOUBLE_PREFIX: &str = "._";
pub const WAL_SUFFIX: &str = "-wal";
pub const SHM_SUFFIX: &str = "-shm";
/// SQLite WAL 檔頭長度；比它短的 WAL 不含任何交易
pub const WAL_HEADER_BYTES: u64 = 32;

/// 側載書的 `ContentID` 轉成相對於磁碟根目錄的路徑；書城書回傳 None
pub fn relative_path(content_id: &str) -> Option<&str> {
    content_id.strip_prefix(ONBOARD_PREFIX)
}

/// `Books/<書櫃>/...` 的第一層資料夾名稱即書櫃
pub fn shelf_from_folder(relative: &str) -> Option<&str> {
    let parts: Vec<&str> = posix_parts(relative);
    match parts.as_slice() {
        [first, shelf, _, ..] if *first == BOOKS_DIR => Some(shelf),
        _ => None,
    }
}

/// 以「/」分開的路徑元件（略過空元件與「.」，同 `PurePosixPath.parts`）
pub fn posix_parts(relative: &str) -> Vec<&str> {
    relative.split('/').filter(|part| !part.is_empty() && *part != ".").collect()
}

/// 路徑的最後一個元件（檔名）
pub fn posix_name(relative: &str) -> &str {
    posix_parts(relative).last().copied().unwrap_or("")
}

/// 檔名去掉最後一個副檔名（同 `PurePosixPath.stem`：`a.kepub.epub` → `a.kepub`、`.hidden` 不變）
pub fn posix_stem(relative: &str) -> &str {
    split_suffix(posix_name(relative)).0
}

/// Kobo 的 kepub 是雙重副檔名，兩段都算副檔名
const KEPUB_SUFFIX: &str = ".kepub.epub";

/// 書的檔名去掉副檔名：`.kepub.epub` 整段去掉（不分大小寫），其他同 [`posix_stem`]
pub fn book_stem(relative: &str) -> &str {
    let name = posix_name(relative);
    let cut = name.len().saturating_sub(KEPUB_SUFFIX.len());
    match (name.get(..cut), name.get(cut..)) {
        (Some(stem), Some(suffix)) if !stem.is_empty() && suffix.eq_ignore_ascii_case(KEPUB_SUFFIX) => stem,
        _ => posix_stem(relative),
    }
}

/// 檔名常用來代替空白的字：連字號（半形、全形與各種破折號）、底線
const SEPARATORS: [char; 6] = ['-', '_', '‐', '–', '—', '－'];

fn comparable(text: &str) -> String {
    text.chars().filter(|character| !character.is_whitespace() && !SEPARATORS.contains(character)).collect()
}

/// 標題跟檔名（不含副檔名）只差在空白或連字號時算相同：
/// 檔名常把空白換成「-」（`On-Suuri-Sun.pdf` 跟標題 `On Suuri Sun`）
pub fn title_matches_file(title: &str, stem: &str) -> bool {
    comparable(title) == comparable(stem)
}

/// 把檔名拆成（stem, suffix）；開頭或結尾的「.」不算副檔名
fn split_suffix(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 && index + 1 < name.len() => name.split_at(index),
        _ => (name, ""),
    }
}

/// 最後一個副檔名含「.」（同 `PurePosixPath.suffix`）；沒有時為空字串
pub fn posix_suffix(relative: &str) -> &str {
    split_suffix(posix_name(relative)).1
}

/// 在檔名後面接上字串（不用 `with_extension`：名稱含「.」會被截斷）
pub fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

pub fn database_path(volume: &Path) -> Outcome<PathBuf> {
    let database = volume.join(DB_RELATIVE);
    if database.is_file() {
        Ok(database)
    } else {
        Err(Problem::Fatal(format!("找不到 {}，請確認 Kobo 已用 USB 連線並掛載。", database.display())))
    }
}

/// 磁碟容量（同 `shutil.disk_usage`：已用＝總量－未配置，剩餘＝一般使用者可用）
pub fn disk_usage(volume: &Path) -> Outcome<DiskUsage> {
    let stat =
        statvfs(volume).map_err(|error| Problem::Fatal(format!("讀取 {} 的容量失敗：{error}", volume.display())))?;
    let block = stat.fragment_size();
    let blocks = u64::from(stat.blocks());
    Ok(DiskUsage {
        total: blocks * block,
        used: (blocks - u64::from(stat.blocks_free())) * block,
        free: u64::from(stat.blocks_available()) * block,
    })
}

/// output 所在的資料夾在 Kobo 上時回傳 true；資料夾不存在時是錯誤
pub fn on_device(volume: &Path, output: &Path) -> Outcome<bool> {
    let folder = match output.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let folder = folder
        .canonicalize()
        .map_err(|error| Problem::Fatal(format!("找不到要存放的資料夾 {}：{error}", folder.display())))?;
    Ok(volume.canonicalize().is_ok_and(|volume| folder.starts_with(volume)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{STORE_ID, TOUR_PDF};

    #[test]
    fn relative_path_of_sideloaded_and_store_books() {
        assert_eq!(relative_path(TOUR_PDF), Some(".kobo/google_drive/春演-山谷之歌.pdf"));
        assert_eq!(relative_path(STORE_ID), None);
    }

    #[test]
    fn shelf_from_folder_cases() {
        for (relative, expected) in [
            ("Books/小說/a.epub", Some("小說")),
            ("Books/a.epub", None),
            ("Other/小說/a.epub", None),
            ("Books/小說/子資料夾/a.epub", Some("小說")),
        ] {
            assert_eq!(shelf_from_folder(relative), expected, "{relative}");
        }
    }

    #[test]
    fn stem_and_suffix_follow_pure_posix_path() {
        for (relative, stem, suffix) in [
            ("Books/書海奇航.kepub.epub", "書海奇航.kepub", ".epub"),
            ("a.pdf", "a", ".pdf"),
            (".hidden", ".hidden", ""),
            ("noext", "noext", ""),
            ("trailing.", "trailing.", ""),
        ] {
            assert_eq!(posix_stem(relative), stem, "{relative}");
            assert_eq!(posix_suffix(relative), suffix, "{relative}");
        }
    }

    #[test]
    fn book_stem_drops_the_whole_kepub_suffix() {
        for (relative, stem) in [
            ("Books/書海奇航.kepub.epub", "書海奇航"),
            ("Books/A.KEPUB.EPUB", "A"),
            ("a.epub", "a"),
            ("a.pdf", "a"),
            (".kepub.epub", ".kepub"),
            ("kepub.epub", "kepub"),
        ] {
            assert_eq!(book_stem(relative), stem, "{relative}");
        }
    }

    #[test]
    fn title_comparison_ignores_spaces_and_hyphens_only() {
        for (title, stem) in [
            ("Lumi Sataa Hiljaa Taas", "Lumi-Sataa-Hiljaa-Taas"),
            ("春演 山谷之歌", "春演-山谷之歌"),
            ("The Lonesome Traveler", "The_Lonesome_Traveler"),
            ("書海奇航", "書海奇航"),
            ("全形　空白", "全形－空白"),
        ] {
            assert!(title_matches_file(title, stem), "{title} ↔ {stem}");
        }
        for (title, stem) in [("甲團-小明-Lantern", "Lantern"), ("Arcadia", "春演-山谷之歌"), ("abc", "ABC")]
        {
            assert!(!title_matches_file(title, stem), "{title} ↔ {stem}");
        }
    }

    #[test]
    fn sidecar_appends_to_name() {
        assert_eq!(
            sidecar(Path::new("/v/.kobo/KoboReader.sqlite"), WAL_SUFFIX),
            PathBuf::from("/v/.kobo/KoboReader.sqlite-wal")
        );
    }
}
