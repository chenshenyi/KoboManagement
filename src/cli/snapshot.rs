//! 裝置快照：每個會讀 Kobo 的子命令先存快照（失敗只在 stderr 警告），`diff` 列出跟上次接上時的差異。邏輯在 `device::snapshot`。

use std::path::Path;

use super::Args;
use super::commands::{print_lines, print_notice};
use crate::device::library::open_library;
use crate::device::snapshot::changes::comparison_lines;
use crate::device::snapshot::{compare_with_previous, snapshot_warning, take_snapshot};
use crate::problem::Outcome;

/// 會讀 Kobo 資料庫的子命令要存快照的磁碟；`paths`、`eject` 不讀資料庫，視窗在「重新讀取」時自己存
fn read_volume(args: &Args) -> Option<&Path> {
    let volume = match args {
        Args::Report { volume }
        | Args::Clean { volume, .. }
        | Args::Pending { volume, .. }
        | Args::Shelve { volume, .. }
        | Args::Shelves { volume }
        | Args::Diff { volume }
        | Args::Shelf { volume, .. }
        | Args::Rename { volume, .. }
        | Args::Move { volume, .. }
        | Args::BookInfo { volume, .. }
        | Args::ReadingLog { volume, .. }
        | Args::Managed { volume, .. }
        | Args::Cover { volume, .. }
        | Args::Settings { volume, .. } => volume,
        Args::Import(import) => &import.volume,
        Args::RenameBatch(batch) => &batch.volume,
        Args::Metadata(metadata) => &metadata.volume,
        Args::Notes(export) => &export.volume,
        Args::Delete(deletion) => &deletion.volume,
        Args::Markups(markups) => &markups.volume,
        // Plato 的書庫（books、delete）不在原廠資料庫裡，不存原廠資料庫的快照
        Args::Books { .. } | Args::DeleteBooks { .. } | Args::Eject { .. } | Args::Paths { .. } | Args::Gui { .. } => {
            return None;
        }
    };
    Some(volume.as_path())
}

/// 子命令開始前存快照；存不了時在 stderr 警告並回傳 false（讀取照常）
pub fn snapshot_before(args: &Args) -> bool {
    let Some(volume) = read_volume(args) else { return true };
    match take_snapshot(volume) {
        Ok(_) => true,
        Err(reason) => {
            print_notice(&[snapshot_warning(&reason)]);
            false
        }
    }
}

/// `diff`：現在的書庫跟上次接上時比較；這次沒存到快照時不比較（最新一份不一定是這次連線）
pub fn diff(volume: &Path, snapshot_saved: bool) -> Outcome {
    let (_, library) = open_library(volume)?;
    if !snapshot_saved {
        return Ok(());
    }
    let comparison = compare_with_previous(volume, &library)?;
    let (summary, details) = comparison_lines(comparison.as_ref());
    print_lines(&[vec![summary], details].concat());
    Ok(())
}
