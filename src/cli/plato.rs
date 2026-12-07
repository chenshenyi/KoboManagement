//! Plato 書庫的子命令：列出書（`books`）、刪除書（`delete`）、最佳化 Kobo 上的 PDF（`optimize`）。

use std::path::{Path, PathBuf};

use clap::Subcommand;

use super::{ApplyOption, VolumeOption};

use super::commands::{DRY_RUN_NOTICE, print_line, print_lines};
use crate::plato::deleting::{apply_deletion, deletion_lines, plan_deletion};
use crate::plato::listing::{entries, listing_csv, listing_lines};
use crate::plato::optimizing::{
    OPTIMIZE_NOTICE, apply_optimization, optimization_lines, plan_optimization, size_lines,
};
use crate::plato::store::{Library, backup_directory, open};
use crate::problem::{Outcome, Problem};

#[derive(Debug, Subcommand)]
pub enum PlatoCommand {
    /// 依分類列出 Plato 書庫裡的每一本書與閱讀狀態
    Books {
        #[command(flatten)]
        volume: VolumeOption,
        /// 只列出沒有分類的書
        #[arg(long)]
        unshelved: bool,
        /// 改成輸出 CSV（進度是 0–100 的數字）
        #[arg(long, conflicts_with = "unshelved")]
        csv: bool,
    },
    /// 刪除書：書檔、Plato 的書庫資料、閱讀紀錄、縮圖與手寫筆跡圖層（直接刪除，不留副本；預設 dry-run）
    Delete {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 要刪的書：識別碼、路徑、檔名或標題
        #[arg(required = true)]
        books: Vec<String>,
    },
    /// 直接最佳化 Kobo 上的 PDF（同匯入時的 PDF 最佳化：裁白邊、每頁轉成螢幕大小的灰階圖；原書檔會備份；預設 dry-run）
    Optimize {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 要最佳化的 PDF：識別碼、路徑、檔名或標題
        #[arg(required = true)]
        books: Vec<String>,
    },
}

/// 驗證過的參數
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatoArgs {
    Books { volume: PathBuf, unshelved_only: bool, csv: bool },
    Delete { volume: PathBuf, books: Vec<String>, apply: bool },
    Optimize { volume: PathBuf, books: Vec<String>, apply: bool },
}

impl PlatoCommand {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Books { .. } => "books",
            Self::Delete { .. } => "delete",
            Self::Optimize { .. } => "optimize",
        }
    }

    pub fn convert(self) -> PlatoArgs {
        match self {
            Self::Books { volume, unshelved, csv } => {
                PlatoArgs::Books { volume: volume.volume, unshelved_only: unshelved, csv }
            }
            Self::Delete { volume, apply, books } => {
                PlatoArgs::Delete { volume: volume.volume, books, apply: apply.apply }
            }
            Self::Optimize { volume, apply, books } => {
                PlatoArgs::Optimize { volume: volume.volume, books, apply: apply.apply }
            }
        }
    }
}

impl PlatoArgs {
    pub fn run(&self) -> Outcome {
        match self {
            Self::Books { volume, unshelved_only, csv } => books(volume, *unshelved_only, *csv),
            Self::Delete { volume, books, apply } => delete(volume, books, *apply),
            Self::Optimize { volume, books, apply } => optimize(volume, books, *apply),
        }
    }
}

const DELETED_NOTICE: &str = "刪除完成，退出 USB 後 Plato 的書庫就不會再出現這些書。";

/// 把查詢（識別碼、路徑、檔名或標題）換成書的識別碼；找不到或不只一本時是用法錯誤
fn book_ids(library: &Library, queries: &[String]) -> Outcome<Vec<String>> {
    queries
        .iter()
        .map(|query| library.database.find(query).map(|book| book.id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(Problem::Usage)
}

fn books(volume: &Path, uncategorized_only: bool, csv: bool) -> Outcome {
    let library = open(volume)?;
    let entries = entries(&library);
    if csv {
        let text = listing_csv(&entries);
        print_line(text.strip_suffix("\r\n").unwrap_or(&text));
    } else {
        print_lines(&listing_lines(&entries, uncategorized_only));
    }
    Ok(())
}

/// 刪除書（書檔、書庫資料、閱讀紀錄、縮圖、手寫筆跡圖層）；寫入成功才印「已刪除」
fn delete(volume: &Path, queries: &[String], apply: bool) -> Outcome {
    let library = open(volume)?;
    let ids = book_ids(&library, queries)?;
    let plan = plan_deletion(&library, &ids).map_err(Problem::Usage)?;
    if !apply {
        print_lines(&deletion_lines(&plan, &library.home, false));
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    apply_deletion(&library, &plan, &backup_directory()?)?;
    print_lines(&deletion_lines(&plan, &library.home, true));
    print_line(DELETED_NOTICE);
    Ok(())
}

/// 直接最佳化 Kobo 上的 PDF；寫入成功才印「已最佳化」與前後大小
fn optimize(volume: &Path, queries: &[String], apply: bool) -> Outcome {
    let library = open(volume)?;
    let plan = plan_optimization(&library, &book_ids(&library, queries)?)?;
    if !apply {
        print_lines(&optimization_lines(&plan, false));
        print_line(OPTIMIZE_NOTICE);
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let results = apply_optimization(&library, &plan, &backup_directory()?)?;
    print_lines(&optimization_lines(&plan, true));
    print_lines(&size_lines(&results));
    print_line(OPTIMIZE_NOTICE);
    Ok(())
}
