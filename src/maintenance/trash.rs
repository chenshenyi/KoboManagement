//! Finder 垃圾桶（`.Trashes/<uid>/`）：掃描時列出每一項並記下身分，清空時只刪名單上、沒變過的項目。

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::device::layout::APPLEDOUBLE_PREFIX;
use crate::device::natural::natural_order;

use super::junk::{DS_STORE_NAME, JunkItem, JunkKind, remove_path, tree_size, walk};

/// 一個檔案或資料夾在某個時間點的樣子：（相對路徑、大小、修改時間秒、奈秒）
type Stamp = (PathBuf, u64, i64, i64);

/// 掃描時記下的身分，刪除前再比一次，任何一欄不同就不刪（寧可留下）：裝置編號、inode、大小與修改時間全都要相同。
///
/// 2026-11-24 在 FAT32 映像（`hdiutil create -fs MS-DOS`）實測：macOS 給 FAT 的 inode 由目錄項的位置推出，
/// 同一個檔案重新掛載後不變，但刪掉後放進的新檔會拿到同一個編號，所以 inode 相同不代表是同一個檔案，
/// 分辨同名新檔靠的是大小與修改時間（FAT 的 mtime 只有 2 秒解析度）。重新連線後裝置編號通常會變，
/// 這時全部都會被當成變動過而留下（[`TrashRemoval::remounted`]）。
/// 資料夾比對底下每個檔案的路徑、大小與修改時間；資料夾本身的 mtime 不比，`._*`、`.DS_Store` 也不算，
/// 因為在 Finder 打開資料夾就會寫入 `.DS_Store`、改到資料夾的 mtime。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryIdentity {
    device: u64,
    inode: u64,
    /// 檔案：只有自己一筆（路徑空白）；資料夾：自己一筆加上底下每一項，遞迴（資料夾只記路徑）
    stamps: Vec<Stamp>,
}

impl EntryIdentity {
    pub const fn device(&self) -> u64 {
        self.device
    }
}

fn stamp(relative: PathBuf, metadata: &fs::Metadata) -> Stamp {
    if metadata.is_dir() {
        (relative, 0, 0, 0)
    } else {
        (relative, metadata.len(), metadata.mtime(), metadata.mtime_nsec())
    }
}

/// 讀不到（已經不在、沒有權限）時回傳 None
pub fn identify(path: &Path) -> Option<EntryIdentity> {
    let metadata = fs::symlink_metadata(path).ok()?;
    let mut stamps = vec![stamp(PathBuf::new(), &metadata)];
    if metadata.is_dir() {
        let mut children: Vec<PathBuf> = walk(path)
            .into_iter()
            .filter(|child| {
                child.file_name().and_then(|name| name.to_str()).is_none_or(|name| !is_hidden_metadata(name))
            })
            .collect();
        children.sort();
        for child in children {
            let child_metadata = fs::symlink_metadata(&child).ok()?;
            let relative = child.strip_prefix(path).unwrap_or(&child).to_path_buf();
            stamps.push(stamp(relative, &child_metadata));
        }
    }
    Some(EntryIdentity { device: metadata.dev(), inode: metadata.ino(), stamps })
}

/// 垃圾桶裡的一項（`.Trashes/<uid>/` 的第一層，Finder 垃圾桶裡看到的那一層）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashEntry {
    pub path: PathBuf,
    pub size: u64,
    /// 掃描當下的身分；讀不到時是 None，這一項就不會被刪
    pub identity: Option<EntryIdentity>,
}

impl TrashEntry {
    /// 檔名或資料夾名稱
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// 現在的樣子跟掃描時相同
    fn unchanged(&self) -> bool {
        self.identity.is_some() && identify(&self.path) == self.identity
    }

    /// 現在所在的裝置編號跟掃描時不同
    fn device_changed(&self) -> bool {
        let now = fs::symlink_metadata(&self.path).ok().map(|metadata| metadata.dev());
        now.is_some() && now != self.identity.as_ref().map(EntryIdentity::device)
    }
}

fn trash_children(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut children: Vec<PathBuf> = fs::read_dir(directory)?.flatten().map(|entry| entry.path()).collect();
    children.sort();
    Ok(children)
}

fn is_hidden_metadata(name: &str) -> bool {
    name.starts_with(APPLEDOUBLE_PREFIX) || name == DS_STORE_NAME
}

/// Finder 垃圾桶裡的項目（依名稱的自然順序），CLI 與視窗的清單都用這份；macOS 的隱藏附屬檔（`._*`、`.DS_Store`）
/// Finder 也不顯示，不列出但會跟著刪
pub fn trash_entries(items: &[JunkItem]) -> Vec<TrashEntry> {
    let mut entries: Vec<TrashEntry> = items
        .iter()
        .filter(|item| item.kind == JunkKind::Trash)
        .flat_map(|item| trash_children(&item.path).unwrap_or_default())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| !is_hidden_metadata(name)))
        .map(|path| TrashEntry { size: tree_size(&path), identity: identify(&path), path })
        .collect();
    entries.sort_by(|left, right| natural_order(&left.name(), &right.name()));
    entries
}

/// 清空垃圾桶後沒刪的項目
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrashRemoval {
    /// 確認之後才放進垃圾桶的（不在名單上）
    pub added: usize,
    /// 在名單上、但掃描之後被換掉或改過的
    pub changed: Vec<String>,
    /// 有項目的裝置編號跟掃描時不同：Kobo 重新連線過
    pub remounted: bool,
}

impl TrashRemoval {
    pub fn extend(&mut self, other: Self) {
        self.added += other.added;
        self.changed.extend(other.changed);
        self.remounted |= other.remounted;
    }

    /// 結果訊息；都刪了的時候是空的
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.added > 0 {
            lines.push(format!("垃圾桶裡有 {} 項是確認之後才放進去的，沒有刪除。", self.added));
        }
        if !self.changed.is_empty() {
            lines.push(format!("垃圾桶裡這些項目在確認之後有變動，沒有刪除：{}", self.changed.join("、")));
        }
        if self.remounted {
            lines.push("Kobo 在確認之後重新連線過，請重新讀取後再清除。".to_owned());
        }
        lines
    }
}

/// 清空垃圾桶時，垃圾桶目錄裡的一項怎麼處理
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrashChild {
    Remove,
    /// 確認之後才放進垃圾桶的（不在名單上）
    KeepAdded,
    /// 在名單上但掃描後變動過
    KeepChanged,
    /// 留下的那一項的 `._` 附屬檔，跟著留下
    KeepSidecar,
}

/// `removable`：名單上、沒變過的名稱；`changed`：名單上、變動過的名稱；`main_exists`：`._X` 的主檔 X 現在還在不在
fn classify_trash_child(
    name: &str,
    removable: &HashSet<String>,
    changed: &HashSet<String>,
    main_exists: impl Fn(&str) -> bool,
) -> TrashChild {
    if removable.contains(name) || name == DS_STORE_NAME {
        return TrashChild::Remove;
    }
    if changed.contains(name) {
        return TrashChild::KeepChanged;
    }
    match name.strip_prefix(APPLEDOUBLE_PREFIX) {
        Some(main) if removable.contains(main) || !main_exists(main) => TrashChild::Remove,
        Some(_) => TrashChild::KeepSidecar,
        None => TrashChild::KeepAdded,
    }
}

/// 清空一個垃圾桶目錄：只刪名單上、身分跟掃描時相同的項目（已經不在的略過），加上隱藏附屬檔
pub fn empty_trash(directory: &Path, trash: &[TrashEntry]) -> io::Result<TrashRemoval> {
    let (removable, changed): (Vec<&TrashEntry>, Vec<&TrashEntry>) = trash
        .iter()
        .filter(|entry| entry.path.parent() == Some(directory) && entry.path.exists())
        .partition(|entry| entry.unchanged());
    let mut removal =
        TrashRemoval { remounted: changed.iter().any(|entry| entry.device_changed()), ..TrashRemoval::default() };
    let removable: HashSet<String> = removable.into_iter().map(TrashEntry::name).collect();
    let changed: HashSet<String> = changed.into_iter().map(TrashEntry::name).collect();
    for child in trash_children(directory)? {
        let name = child.file_name().unwrap_or_default().to_string_lossy().into_owned();
        match classify_trash_child(&name, &removable, &changed, |main| directory.join(main).exists()) {
            TrashChild::Remove => remove_path(&child)?,
            TrashChild::KeepAdded => removal.added += 1,
            TrashChild::KeepChanged => removal.changed.push(name),
            TrashChild::KeepSidecar => {}
        }
    }
    removal.changed.sort_by(|left, right| natural_order(left, right));
    Ok(removal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maintenance::junk::scan_junk;

    fn names_in(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn items_put_in_trash_after_the_scan_are_kept() {
        let volume = tempfile::tempdir().unwrap();
        let trash = volume.path().join(".Trashes/501");
        fs::create_dir_all(&trash).unwrap();
        for name in ["名單上.pdf", "._名單上.pdf", "已經不在.pdf"] {
            fs::write(trash.join(name), b"1").unwrap();
        }
        let items = scan_junk(volume.path());
        let entries = trash_entries(&items);
        assert_eq!(entries.iter().map(TrashEntry::name).collect::<Vec<_>>(), ["已經不在.pdf", "名單上.pdf"]);
        // 確認之後：名單上的一項先被別人刪了，又丟進新的書（含 ._ 附屬檔）與 .DS_Store、孤兒 ._ 檔
        fs::remove_file(trash.join("已經不在.pdf")).unwrap();
        for name in ["之後才丟.pdf", "._之後才丟.pdf", ".DS_Store", "._主檔不在.pdf"] {
            fs::write(trash.join(name), b"1").unwrap();
        }
        fs::create_dir_all(trash.join("之後才丟的資料夾")).unwrap();
        let removal = empty_trash(&trash, &entries).unwrap();
        assert_eq!(removal, TrashRemoval { added: 2, changed: Vec::new(), remounted: false });
        assert_eq!(names_in(&trash), ["._之後才丟.pdf", "之後才丟.pdf", "之後才丟的資料夾"]);
    }

    #[test]
    fn listed_items_replaced_or_changed_after_the_scan_are_kept() {
        let volume = tempfile::tempdir().unwrap();
        let trash = volume.path().join(".Trashes/501");
        fs::create_dir_all(trash.join("資料夾")).unwrap();
        fs::write(trash.join("換掉.pdf"), b"old").unwrap();
        fs::write(trash.join("._換掉.pdf"), b"m").unwrap();
        fs::write(trash.join("沒變.pdf"), b"same").unwrap();
        fs::write(trash.join("資料夾/裡面.pdf"), b"1").unwrap();
        let entries = trash_entries(&scan_junk(volume.path()));
        // 同名新檔（大小不同，不依賴 FAT 2 秒的 mtime 解析度）；資料夾裡多一個檔案
        fs::remove_file(trash.join("換掉.pdf")).unwrap();
        fs::write(trash.join("換掉.pdf"), b"new book").unwrap();
        fs::write(trash.join("資料夾/新的.pdf"), b"2").unwrap();
        let removal = empty_trash(&trash, &entries).unwrap();
        assert_eq!(removal.changed, ["換掉.pdf", "資料夾"]);
        assert_eq!(removal.added, 0);
        assert_eq!(names_in(&trash), ["._換掉.pdf", "換掉.pdf", "資料夾"]);
        assert_eq!(names_in(&trash.join("資料夾")), ["新的.pdf", "裡面.pdf"]);
        assert_eq!(removal.lines(), ["垃圾桶裡這些項目在確認之後有變動，沒有刪除：換掉.pdf、資料夾"]);
    }

    #[test]
    fn identity_of_a_folder_ignores_finder_metadata() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("資料夾");
        fs::create_dir_all(folder.join("子")).unwrap();
        fs::write(folder.join("子/a.pdf"), b"1").unwrap();
        let before = identify(&folder);
        // 在 Finder 打開過：寫入 .DS_Store 與 ._ 檔（也改到資料夾的 mtime）
        for name in [".DS_Store", "子/.DS_Store", "._子", "子/._a.pdf"] {
            fs::write(folder.join(name), b"finder").unwrap();
        }
        assert_eq!(identify(&folder), before);
        // 多一個看得到的檔案就不同
        fs::write(folder.join("子/b.pdf"), b"").unwrap();
        assert_ne!(identify(&folder), before);
    }

    #[test]
    fn identity_of_a_folder_follows_its_contents() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("資料夾");
        fs::create_dir_all(folder.join("子")).unwrap();
        fs::write(folder.join("子/a.pdf"), b"1").unwrap();
        let before = identify(&folder);
        assert!(before.is_some());
        assert_eq!(identify(&folder), before);
        fs::write(folder.join("子/a.pdf"), b"12").unwrap();
        assert_ne!(identify(&folder), before);
        assert_eq!(identify(&root.path().join("不存在")), None);
    }

    #[test]
    fn trash_children_are_removed_only_when_listed_unchanged_or_hidden_leftovers() {
        let removable: HashSet<String> = ["a.pdf".to_owned()].into();
        let changed: HashSet<String> = ["c.pdf".to_owned()].into();
        let exists = |main: &str| main == "b.pdf" || main == "c.pdf";
        for (name, expected) in [
            ("a.pdf", TrashChild::Remove),
            ("._a.pdf", TrashChild::Remove),
            (".DS_Store", TrashChild::Remove),
            ("._gone.pdf", TrashChild::Remove),
            ("b.pdf", TrashChild::KeepAdded),
            ("._b.pdf", TrashChild::KeepSidecar),
            ("c.pdf", TrashChild::KeepChanged),
            ("._c.pdf", TrashChild::KeepSidecar),
        ] {
            assert_eq!(classify_trash_child(name, &removable, &changed, exists), expected, "{name}");
        }
    }

    #[test]
    fn removal_lines_mention_added_and_changed_items() {
        assert_eq!(TrashRemoval::default().lines(), Vec::<String>::new());
        let removal = TrashRemoval { added: 2, changed: vec!["a.pdf".to_owned()], remounted: true };
        assert_eq!(
            removal.lines(),
            [
                "垃圾桶裡有 2 項是確認之後才放進去的，沒有刪除。",
                "垃圾桶裡這些項目在確認之後有變動，沒有刪除：a.pdf",
                "Kobo 在確認之後重新連線過，請重新讀取後再清除。"
            ]
        );
    }
}
