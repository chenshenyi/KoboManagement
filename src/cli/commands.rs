//! 各子命令：讀書庫、算計畫、印出，帶 --apply 才寫入。輸出一律經 `print_lines`。

use std::env;
use std::fs;
use std::path::Path;

use crate::cli::batch::{BatchArgs, BatchOperation, BatchSource};
use crate::device::database::backup_notice;
use crate::device::eject::{EJECTED_NOTICE, eject as eject_volume, interrupted_leftovers, interrupted_lines};
use crate::device::layout::disk_usage;
use crate::device::library::Library;
use crate::device::library::open_library;
use crate::device::reading::markdown::reading_log_lines;
use crate::device::reading::{export_reading_log, read_reading_log};
use crate::device::report::{bookshelf_lines, membership_lines, report_lines};
use crate::edits::batch::saving::{check_table_target, discard_table, write_table};
use crate::edits::batch::table::{parse_order, parse_table};
use crate::edits::batch::{
    BatchPlan, apply_batch, batch_lines, blockers_message, plan_edit, plan_table, select_by_ids, select_by_queries,
};
use crate::edits::lookup::find_book;
use crate::edits::renaming::{apply_rename, describe_rename, plan_rename};
use crate::edits::shelving::{MoveKind, RESHELVE_WARNING_CLI, ShelfAction, apply_shelf_actions, move_lines, plan_move};
use crate::gui::default_library_csv;
use crate::import::pending::pending_notes;
use crate::import::pending::shelve::{apply_shelve, plan_shelve, shelve_plan_lines};
use crate::import::scan_unindexed;
use crate::maintenance::junk::scan_junk;
use crate::maintenance::trash::trash_entries;
use crate::maintenance::{apply_clean, clean_plan_lines, junk_counts, plan_clean};
use crate::paths::migration::{Locations, migrate};
use crate::paths::{home, paths_lines};
use crate::problem::{Outcome, Problem, fatal};

pub const DRY_RUN_NOTICE: &str = "\n（dry-run）加上 --apply 才會實際執行。";
pub const WRITTEN_NOTICE: &str = "寫入完成，退出 USB 後即可在 Kobo 上看到。";
const SHELVES_UP_TO_DATE: &str = "書櫃已是最新狀態，沒有需要變更的項目。";
const SHELVES_ALREADY_SET: &str = "書櫃已是指定的狀態，沒有需要變更的項目。";

/// 命令列唯一的輸出口
#[expect(clippy::print_stdout, reason = "CLI 的結果印到 stdout")]
pub fn print_lines(lines: &[String]) {
    println!("{}", lines.join("\n"));
}

pub fn print_line(line: impl Into<String>) {
    print_lines(&[line.into()]);
}

/// 不屬於結果的說明（舊位置複製過來、沒存到裝置快照）印到 stderr，不混進 stdout 的結果
#[expect(clippy::print_stderr, reason = "不屬於結果的說明印到 stderr")]
pub fn print_notice(lines: &[String]) {
    eprintln!("{}", lines.join("\n"));
}

/// 第一次執行時把舊位置的檔案複製到 XDG 的位置；失敗只提示（舊的都還在，下次再試），不擋住這次的指令
pub fn migrate_legacy() {
    let result =
        Locations::current().map_err(|problem| problem.message().to_owned()).and_then(|places| migrate(&places));
    match result {
        Ok(lines) if lines.is_empty() => {}
        Ok(lines) => print_notice(&lines),
        Err(reason) => print_notice(&[format!("從舊位置複製檔案失敗：{reason}（舊的都還在，下次執行時再試）")]),
    }
}

/// `kobo paths`
pub fn paths(volume: &Path) -> Outcome {
    let mut lines = vec![format!("Kobo  {}（--volume）", volume.display())];
    lines.extend(paths_lines(&home()?, |name| env::var_os(name)));
    print_lines(&lines);
    Ok(())
}

/// dry-run 時印提醒並回傳 true（呼叫端就此結束）
pub fn stop_if_dry_run(apply: bool) -> bool {
    if !apply {
        print_line(DRY_RUN_NOTICE);
    }
    !apply
}

pub fn report(volume: &Path) -> Outcome {
    let (_, library) = open_library(volume)?;
    let usage = disk_usage(volume)?;
    let junk = scan_junk(volume);
    let counts = junk_counts(&junk, &trash_entries(&junk));
    print_lines(&report_lines(&library, usage, &counts, &scan_unindexed(volume, &library)));
    Ok(())
}

pub fn clean(volume: &Path, apply: bool) -> Outcome {
    let (database, library) = open_library(volume)?;
    let plan = plan_clean(volume, &library);
    let lines = clean_plan_lines(volume, &plan, apply);
    if !apply {
        print_lines(&lines);
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    // 完成後才印動作清單；中途失敗時只印已完成的步驟，不宣稱全部做完
    let mut messages = Vec::new();
    let result = apply_clean(volume, &database, &plan, &mut |line| messages.push(line));
    if result.is_ok() {
        print_lines(&lines);
    }
    if !messages.is_empty() {
        print_lines(&messages);
    }
    result
}

pub fn shelves(volume: &Path) -> Outcome {
    let (_, library) = open_library(volume)?;
    print_lines(&membership_lines(&library));
    Ok(())
}

/// `csv` 時印出視窗書庫表格的預設欄位與預設順序（印到 stdout 不加 BOM）
pub fn books(volume: &Path, unshelved_only: bool, csv: bool) -> Outcome {
    let (_, library) = open_library(volume)?;
    if !csv {
        print_lines(&bookshelf_lines(&library, unshelved_only));
        return Ok(());
    }
    let text = default_library_csv(&library);
    print_line(text.strip_suffix('\n').unwrap_or(&text));
    Ok(())
}

/// 寫入成功後才印出動作清單（已…）與備份位置；失敗時 stdout 不印任何東西
fn write_shelf_actions(database: &Path, actions: &[ShelfAction], lines: &[String]) -> Outcome {
    let backup = apply_shelf_actions(database, actions)?;
    print_lines(lines);
    print_line(format!("{}\n{WRITTEN_NOTICE}", backup_notice(&backup)));
    Ok(())
}

/// 依資料夾歸櫃，加上匯入時暫存、Kobo 已匯入的書的書籍資料與書櫃（同一個交易）
pub fn shelve(volume: &Path, apply: bool) -> Outcome {
    let (database, library) = open_library(volume)?;
    let plan = plan_shelve(volume, &database, &library)?;
    if plan.is_empty() {
        print_line(SHELVES_UP_TO_DATE);
        let notes = pending_notes(&plan.pending);
        if !notes.is_empty() {
            print_lines(&notes);
        }
        return Ok(());
    }
    if !apply {
        print_lines(&shelve_plan_lines(&plan, false));
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let (backup, note) = apply_shelve(&database, &plan)?;
    print_lines(&shelve_plan_lines(&plan, true));
    print_line(format!("{}\n{WRITTEN_NOTICE}", backup_notice(&backup)));
    if let Some(note) = note {
        print_line(note);
    }
    Ok(())
}

pub fn rename(volume: &Path, book: &str, title: &str, apply: bool) -> Outcome {
    let (database, library) = open_library(volume)?;
    let rename = fatal(plan_rename(&library, book, title))?;
    if rename.unchanged() {
        print_line(format!("標題已經是「{}」，不需要變更。", rename.new_title));
        return Ok(());
    }
    if !apply {
        print_line(describe_rename(&rename, apply));
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let backup = apply_rename(&database, &rename)?;
    print_line(describe_rename(&rename, apply));
    print_line(format!("{}\n{WRITTEN_NOTICE}", backup_notice(&backup)));
    Ok(())
}

const DUPLICATES_HINT: &str = "\n確定要讓它們同名（Kobo 允許）請加上 --allow-duplicates。";
const NOTHING_TO_RENAME: &str = "沒有需要變更的標題，不寫入。";
const BATCH_RESTORE_NOTICE: &str =
    "要復原：--from-csv 對照表 --reverse；完整復原（含所有欄位）是用上面的備份蓋回 Kobo 上的 KoboReader.sqlite。";

fn read_text(path: &Path, what: &str) -> Outcome<String> {
    fs::read_to_string(path).map_err(|error| Problem::Fatal(format!("讀取{what} {} 失敗：{error}", path.display())))
}

fn plan_batch(library: &Library, operation: &BatchOperation) -> Outcome<BatchPlan> {
    Ok(match operation {
        BatchOperation::Edit { source: BatchSource::Books(queries), edit } => {
            let (books, problems) = select_by_queries(library, queries);
            plan_edit(library, &books, problems, edit)
        }
        BatchOperation::Edit { source: BatchSource::OrderFile(path), edit } => {
            let content_ids = fatal(parse_order(&read_text(path, "順序檔")?))?;
            let (books, problems) = select_by_ids(library, &content_ids);
            plan_edit(library, &books, problems, edit)
        }
        BatchOperation::Table { path, reverse } => {
            plan_table(library, &fatal(parse_table(&read_text(path, "對照表")?))?, *reverse)
        }
    })
}

/// 預覽一律印出；有問題就整批不寫（全有或全無）。--save-csv 在確定沒有問題之後、寫入之前存
pub fn rename_batch(batch: &BatchArgs) -> Outcome {
    let BatchArgs { volume, operation, allow_duplicates, save_csv, overwrite_csv, apply } = batch;
    if let Some(path) = save_csv {
        check_table_target(volume, path, *overwrite_csv)?;
    }
    let (database, library) = open_library(volume)?;
    let plan = plan_batch(&library, operation)?;
    let blockers = plan.blockers(*allow_duplicates);
    if !blockers.is_empty() {
        // 失敗時 stdout 不印動作；預覽跟問題一起放進錯誤訊息
        let hint = if plan.duplicates.is_empty() { "" } else { DUPLICATES_HINT };
        let preview = batch_lines(&plan, false).join("\n");
        return Err(Problem::Fatal(format!("{}{hint}\n\n{preview}", blockers_message(&blockers))));
    }
    if plan.changes().next().is_none() {
        print_lines(&batch_lines(&plan, false));
        print_line(NOTHING_TO_RENAME);
        return Ok(());
    }
    if let Some(path) = save_csv {
        write_table(path, &plan.table_entries())?;
    }
    let saved = save_csv.as_ref().map(|path| format!("已存對照表 → {}", path.display()));
    if !apply {
        print_lines(&batch_lines(&plan, false));
        if let Some(saved) = &saved {
            print_line(saved);
        }
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let backup = match (apply_batch(&database, &plan, *allow_duplicates), save_csv) {
        (Err(problem), Some(path)) => return Err(discard_table(problem, path)),
        (result, _) => result?,
    };
    print_lines(&batch_lines(&plan, true));
    if let Some(saved) = &saved {
        print_line(saved);
    }
    print_line(format!("{}\n{BATCH_RESTORE_NOTICE}\n{WRITTEN_NOTICE}", backup_notice(&backup)));
    Ok(())
}

pub fn move_books(volume: &Path, books: &[String], shelf: &str, kind: MoveKind, apply: bool) -> Outcome {
    let (database, library) = open_library(volume)?;
    let content_ids = books
        .iter()
        .map(|query| find_book(&library, query, true).map(|book| book.content_id.clone()))
        .collect::<Result<Vec<_>, _>>();
    let actions = fatal(content_ids.and_then(|content_ids| plan_move(&library, &content_ids, shelf, kind)))?;
    if actions.is_empty() {
        print_line(SHELVES_ALREADY_SET);
        return Ok(());
    }
    let lines = move_lines(&library, &actions, apply, RESHELVE_WARNING_CLI);
    if !apply {
        print_lines(&lines);
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    write_shelf_actions(&database, &actions, &lines)
}

/// 只讀不寫 Kobo；沒帶 output 時 stdout 就是 Markdown 本身
pub fn reading_log(volume: &Path, output: Option<&Path>) -> Outcome {
    let Some(output) = output else {
        print_lines(&reading_log_lines(&read_reading_log(volume)?));
        return Ok(());
    };
    let log = export_reading_log(volume, output)?;
    print_line(format!("已匯出閱讀紀錄（{} 本書）到 {}", log.entries.len(), output.display()));
    Ok(())
}

/// 不改資料：有中斷的暫存檔時沒帶 `ignore_interrupted` 就拒絕（exit 3），帶了照樣退出並印出警告
pub fn eject(volume: &Path, ignore_interrupted: bool) -> Outcome {
    let leftovers = interrupted_leftovers(volume);
    if !leftovers.is_empty() {
        let warning = interrupted_lines(volume, &leftovers);
        if !ignore_interrupted {
            return Err(Problem::Refused(format!(
                "{}\n確定要照樣退出時加上 --ignore-interrupted。",
                warning.join("\n")
            )));
        }
        print_lines(&warning);
    }
    print_lines(&[eject_volume(volume)?, EJECTED_NOTICE.to_owned()]);
    Ok(())
}
