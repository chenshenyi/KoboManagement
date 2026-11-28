//! `shelf` 子命令：新增、改名、刪除書櫃（預設 dry-run）。邏輯在 `edits::shelving::manage` 與 `import::pending::retarget`，這裡只解析參數與印出。

use std::path::Path;

use clap::Subcommand;

use super::commands::{DRY_RUN_NOTICE, WRITTEN_NOTICE, print_line, print_lines};
use super::{ApplyOption, Args, VolumeOption};
use crate::device::database::backup_notice;
use crate::device::library::open_library;
use crate::edits::shelving::manage::ShelfEdit;
use crate::import::pending::retarget::{apply_shelf_admin, plan_shelf_admin, shelf_admin_lines};
use crate::problem::Outcome;

#[derive(Debug, Subcommand)]
pub enum ShelfCommand {
    /// 新增空的書櫃；已刪除的同名書櫃改為復原（預設 dry-run）
    Create {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        name: String,
    },
    /// 書櫃改名，書櫃裡的書跟著（預設 dry-run）
    Rename {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 目前的名稱
        from: String,
        /// 新名稱（不能跟任何書櫃相同，含已刪除的）
        to: String,
    },
    /// 刪除書櫃：跟 Kobo 一樣標記刪除，書本身不動（預設 dry-run）
    Delete {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        name: String,
    },
}

pub fn convert(command: ShelfCommand) -> Args {
    let (volume, apply, edit) = match command {
        ShelfCommand::Create { volume, apply, name } => (volume, apply, ShelfEdit::Create(name)),
        ShelfCommand::Rename { volume, apply, from, to } => (volume, apply, ShelfEdit::Rename { from, to }),
        ShelfCommand::Delete { volume, apply, name } => (volume, apply, ShelfEdit::Delete(name)),
    };
    Args::Shelf { volume: volume.volume, edit, apply: apply.apply }
}

/// 一個動作一個交易、一份備份；改名、刪除時暫存的匯入資料裡的舊名稱一起改
pub fn run(volume: &Path, edit: &ShelfEdit, apply: bool) -> Outcome {
    let (database, library) = open_library(volume)?;
    let admin = plan_shelf_admin(volume, &library, edit)?;
    if !apply {
        print_lines(&shelf_admin_lines(&admin, false));
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let (backup, note) = apply_shelf_admin(&database, &admin)?;
    print_lines(&shelf_admin_lines(&admin, true));
    if let Some(note) = note {
        print_line(note);
    }
    print_line(format!("{}\n{WRITTEN_NOTICE}", backup_notice(&backup)));
    Ok(())
}
