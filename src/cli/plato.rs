//! Plato 書庫的子命令：列出書（`books`）與刪除書（`delete`）。

use std::path::Path;

use super::commands::{DRY_RUN_NOTICE, print_line, print_lines};
use crate::plato::deleting::{apply_deletion, deletion_lines, plan_deletion};
use crate::plato::listing::{entries, listing_csv, listing_lines};
use crate::plato::store::{backup_directory, open};
use crate::problem::{Outcome, Problem};

const DELETED_NOTICE: &str = "刪除完成，退出 USB 後 Plato 的書庫就不會再出現這些書。";

pub fn books(volume: &Path, uncategorized_only: bool, csv: bool) -> Outcome {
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
pub fn delete(volume: &Path, queries: &[String], apply: bool) -> Outcome {
    let library = open(volume)?;
    let ids = queries
        .iter()
        .map(|query| library.database.find(query).map(|book| book.id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(Problem::Usage)?;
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
