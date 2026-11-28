//! 找出並清除 macOS 留在 Kobo 上的殘留，停止 Spotlight 索引。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::device::layout::{APPLEDOUBLE_PREFIX, DB_RELATIVE, SHM_SUFFIX, WAL_HEADER_BYTES, WAL_SUFFIX, sidecar};
use crate::problem::{Outcome, Problem};

use super::trash::{TrashEntry, TrashRemoval, empty_trash};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JunkKind {
    Trash,
    AppleDouble,
    DsStore,
    EmptyWal,
    Spotlight,
}

impl JunkKind {
    pub const ALL: [Self; 5] = [Self::Trash, Self::AppleDouble, Self::DsStore, Self::EmptyWal, Self::Spotlight];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Trash => "Finder 垃圾桶",
            Self::AppleDouble => "AppleDouble",
            Self::DsStore => ".DS_Store",
            Self::EmptyWal => "空的 SQLite WAL/SHM",
            Self::Spotlight => "Spotlight 索引",
        }
    }
}

const TRASH_DIR: &str = ".Trashes";
const SPOTLIGHT_DIR: &str = ".Spotlight-V100";
pub const DS_STORE_NAME: &str = ".DS_Store";
pub const INDEX_MARKERS: [&str; 2] = [".metadata_never_index", ".fseventsd/no_log"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JunkItem {
    pub kind: JunkKind,
    pub path: PathBuf,
    pub size: u64,
}

/// 以相對路徑判斷單一檔案是否為殘留；垃圾桶與 Spotlight 目錄整個另外計算
pub fn junk_kind(parts: &[&str]) -> Option<JunkKind> {
    let skipped = match parts {
        [first, ..] if *first == SPOTLIGHT_DIR => true,
        [first, _, _, ..] => *first == TRASH_DIR,
        _ => false,
    };
    match parts.last() {
        Some(name) if !skipped && name.starts_with(APPLEDOUBLE_PREFIX) => Some(JunkKind::AppleDouble),
        Some(name) if !skipped && *name == DS_STORE_NAME => Some(JunkKind::DsStore),
        _ => None,
    }
}

/// 目錄底下（遞迴）所有的路徑，含目錄本身以外的檔案與資料夾；讀不到的目錄略過
pub fn walk(directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(directory) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = entry.file_type().is_ok_and(|file_type| file_type.is_dir());
        found.push(path.clone());
        if is_dir {
            found.extend(walk(&path));
        }
    }
    found
}

/// 目錄底下（遞迴）所有的檔案
pub fn walk_files(directory: &Path) -> Vec<PathBuf> {
    walk(directory).into_iter().filter(|path| path.is_file()).collect()
}

fn size_of(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}

pub fn tree_size(path: &Path) -> u64 {
    if path.is_file() { size_of(path) } else { walk_files(path).iter().map(|child| size_of(child)).sum() }
}

fn has_children(path: &Path) -> bool {
    fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
}

fn parts_of(path: &Path) -> Vec<&str> {
    path.components().filter_map(|component| component.as_os_str().to_str()).collect()
}

pub fn scan_junk(volume: &Path) -> Vec<JunkItem> {
    let mut items = Vec::new();
    let trash = volume.join(TRASH_DIR);
    if trash.is_dir() {
        let mut children: Vec<PathBuf> =
            fs::read_dir(&trash).map_or_default(|entries| entries.flatten().map(|entry| entry.path()).collect());
        children.sort();
        items.extend(
            children.into_iter().filter(|child| child.is_dir() && has_children(child)).map(|child| JunkItem {
                kind: JunkKind::Trash,
                size: tree_size(&child),
                path: child,
            }),
        );
    }
    let mut paths = walk(volume);
    paths.sort();
    for path in paths {
        let relative = path.strip_prefix(volume).unwrap_or(&path);
        if let Some(kind) = junk_kind(&parts_of(relative))
            && path.is_file()
        {
            items.push(JunkItem { kind, size: size_of(&path), path });
        }
    }
    let database = volume.join(DB_RELATIVE);
    let wal = sidecar(&database, WAL_SUFFIX);
    // 沒有交易的 -wal 與沒有 -wal 的 -shm 都不含資料（寫入時也會一起刪）
    if !wal.exists() || size_of(&wal) < WAL_HEADER_BYTES {
        items.extend(
            [wal, sidecar(&database, SHM_SUFFIX)].into_iter().filter(|path| path.exists()).map(|path| JunkItem {
                kind: JunkKind::EmptyWal,
                size: size_of(&path),
                path,
            }),
        );
    }
    let spotlight = volume.join(SPOTLIGHT_DIR);
    if spotlight.is_dir() {
        items.push(JunkItem { kind: JunkKind::Spotlight, size: tree_size(&spotlight), path: spotlight });
    }
    items
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// FAT 上刪除主檔會連帶移除對應的 ._ 檔，之後找不到的檔案略過
pub fn remove_path(path: &Path) -> io::Result<()> {
    let is_dir = fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir());
    if !is_dir {
        return ignore_missing(fs::remove_file(path));
    }
    let entries = match fs::read_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    for entry in entries {
        match entry {
            Ok(entry) => remove_path(&entry.path())?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    ignore_missing(fs::remove_dir(path))
}

/// 刪除殘留。垃圾桶只清內容、保留使用者目錄本身，而且只刪 `trash`（確認時列出的名單）上、掃描後沒變過的項目
/// （見 [`empty_trash`]）；回傳沒刪的項目
pub fn remove_junk(items: &[JunkItem], trash: &[TrashEntry]) -> Outcome<TrashRemoval> {
    let result = items.iter().try_fold(TrashRemoval::default(), |mut removal, item| {
        if item.kind == JunkKind::Trash {
            removal.extend(empty_trash(&item.path, trash)?);
        } else {
            remove_path(&item.path)?;
        }
        Ok(removal)
    });
    result.map_err(|error: io::Error| Problem::Fatal(format!("刪除失敗：{error}")))
}

pub fn disable_indexing(volume: &Path) -> Outcome<String> {
    let result = (|| -> io::Result<String> {
        let output = Command::new("mdutil").arg("-i").arg("off").arg(volume).output()?;
        for marker in INDEX_MARKERS {
            let path = volume.join(marker);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::OpenOptions::new().create(true).append(true).open(&path)?;
        }
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let trimmed = text.trim();
        Ok(if trimmed.is_empty() {
            format!("mdutil 結束碼 {}", output.status.code().unwrap_or(-1))
        } else {
            trimmed.to_owned()
        })
    })();
    result.map_err(|error| Problem::Fatal(format!("停止索引失敗：{error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maintenance::trash::trash_entries;

    #[test]
    fn junk_kind_cases() {
        let cases: [(&[&str], Option<JunkKind>); 7] = [
            (&[".kobo", "._KoboReader.sqlite"], Some(JunkKind::AppleDouble)),
            (&[".Trashes", "._501"], Some(JunkKind::AppleDouble)),
            (&["fonts", ".DS_Store"], Some(JunkKind::DsStore)),
            (&[".Trashes", "501", "._a.pdf"], None),
            (&[".Spotlight-V100", "._VolumeConfiguration.plist"], None),
            (&[".kobo", "KoboReader.sqlite"], None),
            (&[], None),
        ];
        for (parts, expected) in cases {
            assert_eq!(junk_kind(parts), expected, "{parts:?}");
        }
    }

    #[test]
    fn scan_and_remove_keep_trash_folder() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        fs::create_dir_all(root.join(".Trashes/501/sub")).unwrap();
        fs::write(root.join(".Trashes/501/sub/a.pdf"), b"12345").unwrap();
        fs::write(root.join(".Trashes/501/刪掉的書.epub"), b"123").unwrap();
        fs::write(root.join(".Trashes/501/第10冊.pdf"), b"").unwrap();
        fs::write(root.join(".Trashes/501/第2冊.pdf"), b"").unwrap();
        fs::write(root.join(".Trashes/501/._刪掉的書.epub"), b"1").unwrap();
        fs::write(root.join(".Trashes/501/.DS_Store"), b"1").unwrap();
        fs::create_dir_all(root.join("Books")).unwrap();
        fs::write(root.join("Books/._a.epub"), b"xx").unwrap();
        fs::write(root.join("Books/a.epub"), b"book").unwrap();
        let items = scan_junk(root);
        assert_eq!(
            items.iter().map(|item| (item.kind, item.size)).collect::<Vec<_>>(),
            [(JunkKind::Trash, 10), (JunkKind::AppleDouble, 2)]
        );
        // 垃圾桶的第一層，Finder 不顯示的 ._*、.DS_Store 不列（但一樣會刪）
        let entries = trash_entries(&items);
        assert_eq!(
            entries.iter().map(|entry| (entry.name(), entry.size)).collect::<Vec<_>>(),
            [
                ("sub".to_owned(), 5),
                ("刪掉的書.epub".to_owned(), 3),
                ("第2冊.pdf".to_owned(), 0),
                ("第10冊.pdf".to_owned(), 0)
            ]
        );
        assert_eq!(remove_junk(&items, &entries).unwrap(), TrashRemoval::default());
        assert!(root.join(".Trashes/501").is_dir());
        assert!(!root.join(".Trashes/501/sub").exists());
        assert_eq!(fs::read_dir(root.join(".Trashes/501")).unwrap().count(), 0);
        assert!(!root.join("Books/._a.epub").exists());
        assert!(root.join("Books/a.epub").exists());
    }
}
