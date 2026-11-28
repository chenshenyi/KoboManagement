//! `cover` 子命令：看目前的封面快取、換封面、換回原封面。邏輯在 `covers`，這裡只解析參數與印出。

use std::path::{Path, PathBuf};

use clap::Subcommand;

use super::commands::{DRY_RUN_NOTICE, print_line, print_lines};
use super::{ApplyOption, Args, VolumeOption};
use crate::covers::book::{apply_book_restore, book_restore_lines, plan_book_restore};
use crate::covers::writing::{
    CoverStatus, apply_cover, apply_restore, books_backup_base, cover_plan_lines, cover_status, covers_backup_root,
    covers_backup_root_for_writing, plan_cover, plan_restore, restore_lines, status_lines, with_book_backup,
};
use crate::device::database::EJECT_NOTICE;
use crate::device::library::open_library;
use crate::edits::lookup::find_book;
use crate::problem::{Outcome, Problem};

const COVER_WRITTEN: &str = "封面快取已寫入，退出 USB 後在 Kobo 的書庫查看。";
const BOOK_RESTORED: &str = "書檔已換回，退出 USB 後在 Kobo 上確認。";

#[derive(Debug, Subcommand)]
pub enum CoverCommand {
    /// 列出這本書的封面快取檔（尺寸）與原封面備份（只讀）
    Show {
        #[command(flatten)]
        volume: VolumeOption,
        /// 書：檔名、路徑或目前標題
        book: String,
    },
    /// 用一張圖片（JPEG、PNG）覆寫三種尺寸的封面快取；寫入前備份原封面（預設 dry-run）。
    /// 預設不改書檔，帶 --book-file 才同時改寫 epub／kepub 書檔裡的封面
    Set {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 書：檔名、路徑或目前標題
        book: String,
        /// 新的封面圖片
        image: PathBuf,
        /// 同時改寫書檔裡的封面圖（只限沒有 DRM 的側載 epub／kepub；改寫前備份到備份資料夾的 books/，位置見 kobo paths）
        #[arg(long)]
        book_file: bool,
    },
    /// 從備份資料夾的 covers/ 換回原封面（預設 dry-run）；帶 --book-file 改成從 books/ 換回原書檔（位置見 kobo paths）
    Restore {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 書：檔名、路徑或目前標題
        book: String,
        /// 換回改寫書檔前的原書檔（Kobo 上的書必須還是這個工具寫的那份）
        #[arg(long)]
        book_file: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverAction {
    Show,
    Set { image: PathBuf, book_file: bool },
    Restore { book_file: bool },
}

pub fn convert(command: CoverCommand) -> Args {
    match command {
        CoverCommand::Show { volume, book } => {
            Args::Cover { volume: volume.volume, book, action: CoverAction::Show, apply: false }
        }
        CoverCommand::Set { volume, apply, book, image, book_file } => Args::Cover {
            volume: volume.volume,
            book,
            action: CoverAction::Set { image, book_file },
            apply: apply.apply,
        },
        CoverCommand::Restore { volume, apply, book, book_file } => {
            Args::Cover { volume: volume.volume, book, action: CoverAction::Restore { book_file }, apply: apply.apply }
        }
    }
}

fn read_status(volume: &Path, backup_root: &Path, query: &str) -> Outcome<CoverStatus> {
    let (_, library) = open_library(volume)?;
    let book = find_book(&library, query, true).map_err(Problem::Fatal)?;
    Ok(with_book_backup(cover_status(volume, backup_root, book), volume, backup_root))
}

pub fn run(volume: &Path, query: &str, action: &CoverAction, apply: bool) -> Outcome {
    let backup_root = covers_backup_root()?;
    let status = read_status(volume, &backup_root, query)?;
    match action {
        CoverAction::Show => print_lines(&status_lines(&status)),
        CoverAction::Set { image, book_file } => {
            let plan = plan_cover(volume, status, image, *book_file)?;
            if !apply {
                print_lines(&cover_plan_lines(&plan, false));
                print_line(DRY_RUN_NOTICE);
                return Ok(());
            }
            covers_backup_root_for_writing()?;
            apply_cover(volume, &backup_root, &plan)?;
            print_lines(&cover_plan_lines(&plan, true));
            print_line(format!("\n{COVER_WRITTEN}{EJECT_NOTICE}"));
        }
        CoverAction::Restore { book_file: true } => {
            let plan = plan_book_restore(volume, &books_backup_base(&backup_root), &status.book)?;
            if !apply {
                print_lines(&book_restore_lines(&plan, false));
                print_line(DRY_RUN_NOTICE);
                return Ok(());
            }
            apply_book_restore(&plan)?;
            print_lines(&book_restore_lines(&plan, true));
            print_line(format!("\n{BOOK_RESTORED}{EJECT_NOTICE}"));
        }
        CoverAction::Restore { book_file: false } => {
            let plan = plan_restore(status)?;
            if !apply {
                print_lines(&restore_lines(&plan, false));
                print_line(DRY_RUN_NOTICE);
                return Ok(());
            }
            covers_backup_root_for_writing()?;
            apply_restore(volume, &backup_root, &plan)?;
            print_lines(&restore_lines(&plan, true));
            print_line(format!("\n{COVER_WRITTEN}{EJECT_NOTICE}"));
        }
    }
    Ok(())
}
