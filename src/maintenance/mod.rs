//! 清理：macOS 留下的殘留檔，以及顯示未下載的本地快取；CLI 的 clean 與視窗的「清理」共用。

pub mod cache;
pub mod junk;
pub mod trash;

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::device::database::{EJECT_NOTICE, backup_notice, check_writable};
use crate::device::library::Library;
use crate::device::report::format_size;
use crate::paths::migration::require_migrated;
use crate::problem::{Outcome, Problem};
use cache::{CachePlan, apply_cache_cleanup, cache_lines, cover_files, plan_cache_cleanup};
use junk::{INDEX_MARKERS, JunkItem, JunkKind, disable_indexing, remove_junk, scan_junk};
use trash::{TrashEntry, trash_entries};

const CLEAN_DONE: &str = "清除完成。";
const REMOUNTED: &str = "Kobo 在掃描之後重新連線過，請重新讀取後再清除；什麼都沒有刪。";

/// 一種殘留的數量與大小。垃圾桶算的是裡面看得到的項目（跟 Finder 垃圾桶一樣，不含 `._*`、`.DS_Store`），
/// 其他類型算檔案或資料夾數；CLI 的 clean、report 與視窗都用這份
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JunkCount {
    pub kind: JunkKind,
    pub count: usize,
    pub size: u64,
}

impl JunkCount {
    /// 垃圾桶裡只有系統隱藏檔（Finder 看起來是空的）
    pub fn hidden_only(&self) -> bool {
        self.kind == JunkKind::Trash && self.count == 0
    }
}

/// 依類型彙總；沒有的類型不列
pub fn junk_counts(junk: &[JunkItem], trash: &[TrashEntry]) -> Vec<JunkCount> {
    JunkKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let items: Vec<&JunkItem> = junk.iter().filter(|item| item.kind == kind).collect();
            let count = if kind == JunkKind::Trash { trash.len() } else { items.len() };
            (!items.is_empty()).then(|| JunkCount { kind, count, size: items.iter().map(|item| item.size).sum() })
        })
        .collect()
}

/// Kobo 磁碟的裝置編號；重新連線（重新掛載）後通常會變
pub fn volume_device(volume: &Path) -> Option<u64> {
    fs::metadata(volume).ok().map(|metadata| metadata.dev())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanPlan {
    pub junk: Vec<JunkItem>,
    /// Finder 垃圾桶裡的項目（掃描當下），CLI 逐項列出、視窗確認時列出名稱
    pub trash: Vec<TrashEntry>,
    pub cache: CachePlan,
    pub covers: Vec<PathBuf>,
    /// 掃描時 Kobo 磁碟的裝置編號（[`volume_device`]）
    pub volume_device: Option<u64>,
}

impl CleanPlan {
    pub fn total_junk_size(&self) -> u64 {
        self.junk.iter().map(|item| item.size).sum()
    }

    pub fn counts(&self) -> Vec<JunkCount> {
        junk_counts(&self.junk, &self.trash)
    }

    /// 「共 N 項」：各類型的項數加總（垃圾桶算裡面的項目）
    pub fn total_count(&self) -> usize {
        self.counts().iter().map(|count| count.count).sum()
    }

    /// 「共 N 項，大小」；有殘留但全是垃圾桶裡的系統隱藏檔（項數 0）時不寫，免得出現「共 0 項，4KB」
    pub fn total_line(&self) -> Option<String> {
        let count = self.total_count();
        (count > 0 || self.junk.is_empty()).then(|| format!("共 {count} 項，{}", format_size(self.total_junk_size())))
    }

    /// Kobo 在掃描之後重新連線過（或讀不到）：名單與身分都不可信，要重新讀取
    pub fn volume_changed(&self, volume: &Path) -> bool {
        self.volume_device.is_none() || volume_device(volume) != self.volume_device
    }
}

/// 掃描殘留檔與未下載的快取（含要刪的封面）
pub fn plan_clean(volume: &Path, library: &Library) -> CleanPlan {
    let cache = plan_cache_cleanup(library);
    let covers = cover_files(volume, &cache.store_books);
    let junk = scan_junk(volume);
    CleanPlan { trash: trash_entries(&junk), junk, cache, covers, volume_device: volume_device(volume) }
}

/// 停止索引用的標記檔中還沒建立的
pub fn missing_index_markers(volume: &Path) -> Vec<&'static str> {
    INDEX_MARKERS.into_iter().filter(|marker| !volume.join(marker).exists()).collect()
}

pub fn clean_plan_lines(volume: &Path, plan: &CleanPlan, apply: bool) -> Vec<String> {
    let verb = if apply { "刪除" } else { "將刪除" };
    let mut lines = Vec::new();
    for item in &plan.junk {
        let relative = item.path.strip_prefix(volume).unwrap_or(&item.path);
        lines.push(format!("  {verb} [{}] {}  {}", item.kind.label(), relative.display(), format_size(item.size)));
        if item.kind == JunkKind::Trash {
            lines.extend(
                plan.trash
                    .iter()
                    .filter(|entry| entry.path.parent() == Some(item.path.as_path()))
                    .map(|entry| format!("      {}  {}", entry.name(), format_size(entry.size))),
            );
        }
    }
    lines.extend(plan.total_line());
    let create = if apply { "建立" } else { "將建立" };
    lines.extend(
        missing_index_markers(volume).into_iter().map(|marker| format!("  {create} {marker}（停止 macOS 索引）")),
    );
    lines.extend(cache_lines(&plan.cache, plan.covers.len(), apply));
    lines
}

/// 先確定資料庫寫得進去，再停止索引、刪殘留、清快取（先備份資料庫）；每完成一步就把訊息交給 report，中途失敗時前面的訊息也已送出
pub fn apply_clean(volume: &Path, database: &Path, plan: &CleanPlan, report: &mut dyn FnMut(String)) -> Outcome {
    if plan.volume_changed(volume) {
        return Err(Problem::Refused(REMOUNTED.to_owned()));
    }
    // 資料庫寫不進去（有交易的 -wal、被鎖住…）時，連殘留檔都不先刪，結束碼 3 才代表什麼都沒動
    if !plan.cache.is_empty() {
        require_migrated()?;
        check_writable(database)?;
    }
    report(disable_indexing(volume)?);
    remove_junk(&plan.junk, &plan.trash)?.lines().into_iter().for_each(&mut *report);
    if !plan.cache.is_empty() {
        let cleanup = apply_cache_cleanup(database, &plan.cache, &plan.covers)?;
        cleanup.skipped_lines().into_iter().for_each(&mut *report);
        report(backup_notice(&cleanup.backup));
    }
    report(CLEAN_DONE.to_owned());
    report(EJECT_NOTICE.to_owned());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_lines_list_each_trash_entry_under_its_folder() {
        let volume = Path::new("/沒有這個磁碟");
        let trash = volume.join(".Trashes/501");
        let plan = CleanPlan {
            junk: vec![JunkItem { kind: JunkKind::Trash, path: trash.clone(), size: 8 }],
            trash: vec![
                TrashEntry { path: trash.join("刪掉的書.pdf"), size: 5, identity: None },
                TrashEntry { path: trash.join("舊資料夾"), size: 3, identity: None },
            ],
            cache: CachePlan { drive_paths: Vec::new(), store_books: Vec::new() },
            covers: Vec::new(),
            volume_device: None,
        };
        assert_eq!(
            clean_plan_lines(volume, &plan, false)[..4],
            [
                "  將刪除 [Finder 垃圾桶] .Trashes/501  8B",
                "      刪掉的書.pdf  5B",
                "      舊資料夾  3B",
                "共 2 項，8B"
            ]
        );
    }

    #[test]
    fn trash_counts_its_visible_items() {
        let trash = Path::new("/v/.Trashes/501");
        let junk = [
            JunkItem { kind: JunkKind::Trash, path: trash.to_path_buf(), size: 8 },
            JunkItem { kind: JunkKind::DsStore, path: PathBuf::from("/v/.DS_Store"), size: 1 },
        ];
        let entries = [
            TrashEntry { path: trash.join("a.pdf"), size: 5, identity: None },
            TrashEntry { path: trash.join("資料夾"), size: 3, identity: None },
        ];
        let counts = junk_counts(&junk, &entries);
        assert_eq!(
            counts,
            [
                JunkCount { kind: JunkKind::Trash, count: 2, size: 8 },
                JunkCount { kind: JunkKind::DsStore, count: 1, size: 1 }
            ]
        );
        assert!(!counts[0].hidden_only());
        // 垃圾桶裡只有 ._*、.DS_Store：0 項
        let hidden = junk_counts(&junk[..1], &[]);
        assert_eq!(hidden, [JunkCount { kind: JunkKind::Trash, count: 0, size: 8 }]);
        assert!(hidden[0].hidden_only());
    }

    #[test]
    fn plan_from_another_mount_needs_a_reload() {
        let volume = tempfile::tempdir().unwrap();
        let plan = |volume_device| CleanPlan {
            junk: Vec::new(),
            trash: Vec::new(),
            cache: CachePlan { drive_paths: Vec::new(), store_books: Vec::new() },
            covers: Vec::new(),
            volume_device,
        };
        let device = volume_device(volume.path());
        assert!(device.is_some());
        assert!(!plan(device).volume_changed(volume.path()));
        assert!(plan(device.map(|device| device + 1)).volume_changed(volume.path()));
        assert!(plan(None).volume_changed(volume.path()));
        assert!(plan(device).volume_changed(&volume.path().join("不存在")));
        // 重新連線過就整個拒絕，什麼都不動
        let database = volume.path().join("KoboReader.sqlite");
        let refused = apply_clean(volume.path(), &database, &plan(device.map(|device| device + 1)), &mut |_| {});
        assert!(matches!(refused, Err(Problem::Refused(message)) if message.contains("重新讀取")));
    }

    #[test]
    fn total_line_is_left_out_when_only_hidden_files_remain() {
        let plan = |junk: Vec<JunkItem>, trash: Vec<TrashEntry>| CleanPlan {
            junk,
            trash,
            cache: CachePlan { drive_paths: Vec::new(), store_books: Vec::new() },
            covers: Vec::new(),
            volume_device: None,
        };
        let trash_folder = PathBuf::from("/v/.Trashes/501");
        let trash = JunkItem { kind: JunkKind::Trash, path: trash_folder.clone(), size: 4096 };
        let ds_store = JunkItem { kind: JunkKind::DsStore, path: PathBuf::from("/v/.DS_Store"), size: 6 };
        // 垃圾桶裡只有 ._*、.DS_Store：不寫「共 0 項，4KB」
        assert_eq!(plan(vec![trash.clone()], Vec::new()).total_line(), None);
        // 還有別的殘留：照常加總（垃圾桶算 0 項）
        assert_eq!(plan(vec![trash.clone(), ds_store], Vec::new()).total_line().as_deref(), Some("共 1 項，4KB"));
        let entry = TrashEntry { path: trash_folder.join("a.pdf"), size: 4096, identity: None };
        assert_eq!(plan(vec![trash], vec![entry]).total_line().as_deref(), Some("共 1 項，4KB"));
        // 什麼都沒有：CLI 照舊寫「共 0 項，0B」
        assert_eq!(plan(Vec::new(), Vec::new()).total_line().as_deref(), Some("共 0 項，0B"));
    }
}
