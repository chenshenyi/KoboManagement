//! `fonts`、`screensaver` 子命令：列出、加入（從 Mac 複製）、移回 Mac；`screensaver` 另有改檔名。邏輯在 `managed`，這裡只解析參數與印出。

use std::path::{Path, PathBuf};

use clap::Subcommand;

use super::commands::{DRY_RUN_NOTICE, print_line, print_lines};
use super::{ApplyOption, Args, VolumeOption};
use crate::device::layout::database_path;
use crate::managed::adding::{add_plan_lines, apply_add, plan_add};
use crate::managed::removing::{apply_remove, plan_remove, removal_destination, remove_plan_lines};
use crate::managed::renaming::{apply_rename, plan_rename, rename_lines};
use crate::managed::{Folder, listing_lines, scan, written_notice};
use crate::problem::{Outcome, Problem};

const KEEP_BOTH_HINT: &str = "有內容不同的同名檔案：不會覆蓋，--apply 時要加上 --keep-both 才會另存新名稱。";

#[derive(Debug, Subcommand)]
pub enum ManagedCommand {
    /// 列出目前的檔案
    List {
        #[command(flatten)]
        volume: VolumeOption,
    },
    /// 從 Mac 複製進 Kobo（預設 dry-run）；同名而內容不同時不覆蓋，加 --keep-both 另存新名稱
    Add {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// 確認同名而內容不同的檔案另存成「名稱 (2).副檔名」
        #[arg(long)]
        keep_both: bool,
    },
    /// 移回 Mac 的 ~/kobo-removed/<日期>/，釋放 Kobo 的空間（預設 dry-run）
    Remove {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 檔名（`list` 列出的名稱）
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// 改檔名（只有螢幕保護程式圖片；副檔名保留，預設 dry-run）
    Rename {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 目前的檔名（`list` 列出的名稱）
        name: String,
        /// 新的檔名（副檔名可以不寫，一律保留原本的）
        new_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedAction {
    List,
    Add { files: Vec<PathBuf>, keep_both: bool },
    Remove { names: Vec<String> },
    Rename { name: String, new_name: String },
}

pub fn convert(folder: Folder, command: ManagedCommand) -> Args {
    match command {
        ManagedCommand::List { volume } => {
            Args::Managed { folder, volume: volume.volume, action: ManagedAction::List, apply: false }
        }
        ManagedCommand::Add { volume, apply, files, keep_both } => Args::Managed {
            folder,
            volume: volume.volume,
            action: ManagedAction::Add { files, keep_both },
            apply: apply.apply,
        },
        ManagedCommand::Remove { volume, apply, names } => {
            Args::Managed { folder, volume: volume.volume, action: ManagedAction::Remove { names }, apply: apply.apply }
        }
        ManagedCommand::Rename { volume, apply, name, new_name } => Args::Managed {
            folder,
            volume: volume.volume,
            action: ManagedAction::Rename { name, new_name },
            apply: apply.apply,
        },
    }
}

pub fn run(volume: &Path, folder: Folder, action: &ManagedAction, apply: bool) -> Outcome {
    match action {
        ManagedAction::List => {
            database_path(volume)?;
            print_lines(&listing_lines(&scan(volume, folder)));
            Ok(())
        }
        ManagedAction::Add { files, keep_both } => add(volume, folder, files, *keep_both, apply),
        ManagedAction::Remove { names } => remove(volume, folder, names, apply),
        ManagedAction::Rename { name, new_name } => rename(volume, folder, name, new_name, apply),
    }
}

fn rename(volume: &Path, folder: Folder, name: &str, new_name: &str, apply: bool) -> Outcome {
    let plan = plan_rename(volume, folder, name, new_name)?;
    if !apply {
        print_lines(&rename_lines(&plan, false));
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let messages = apply_rename(volume, &plan)?;
    print_lines(&rename_lines(&plan, true));
    if !messages.is_empty() {
        print_lines(&messages);
    }
    print_line(format!("\n{}", written_notice(folder)));
    Ok(())
}

fn add(volume: &Path, folder: Folder, files: &[PathBuf], keep_both: bool, apply: bool) -> Outcome {
    let plan = plan_add(volume, folder, files)?;
    let collisions = plan.collisions();
    if !apply {
        print_lines(&add_plan_lines(&plan, false));
        if !collisions.is_empty() && !keep_both {
            print_line(KEEP_BOTH_HINT);
        }
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    if !collisions.is_empty() && !keep_both {
        return Err(Problem::Refused(format!(
            "{}/ 已有內容不同的同名檔案：{}。不會覆蓋，也沒有複製任何檔案；確定要另存新名稱，請加上 --keep-both。",
            folder.relative(),
            collisions.join("、")
        )));
    }
    let messages = apply_add(volume, &plan)?;
    print_lines(&add_plan_lines(&plan, true));
    if !messages.is_empty() {
        print_lines(&messages);
    }
    if plan.copy_count() > 0 {
        print_line(format!("\n{}", written_notice(folder)));
    }
    Ok(())
}

fn remove(volume: &Path, folder: Folder, names: &[String], apply: bool) -> Outcome {
    let plan = plan_remove(volume, folder, names, removal_destination(folder)?)?;
    if !apply {
        print_lines(&remove_plan_lines(&plan, false));
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let messages = apply_remove(volume, &plan)?;
    print_lines(&remove_plan_lines(&plan, true));
    if !messages.is_empty() {
        print_lines(&messages);
    }
    print_line(format!("\n{}", written_notice(folder)));
    Ok(())
}
