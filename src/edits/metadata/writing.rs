//! 書籍資料的預覽（文字行、舊值→新值列）與寫入（一個交易，交易內再確認舊值）。

use std::path::{Path, PathBuf};

use rusqlite::types::Value;
use rusqlite::{Transaction, params, params_from_iter};

use super::record::{Column, shown_value};
use super::{BookChange, ColumnChange, MetaPlan};
use crate::device::database::write_database;
use crate::edits::EditError;
use crate::problem::{Outcome, Problem};

const EMPTY: &str = "（空）";
/// 文字行裡把簡介的換行顯示成這個（預覽列保留原本的換行）
const NEWLINE_MARK: &str = " ⏎ ";
const CHAPTERS_SQL: &str =
    "update content set Attribution = ?1 where BookID = ?2 and ContentType = 9 and Attribution is not null";

/// 預覽的一列，欄位跟視窗的 `ChangeItem` 相同：`label` 是欄位名稱、`detail` 是哪本書
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRow {
    pub label: String,
    pub detail: String,
    pub before: String,
    pub after: String,
    pub changed: bool,
    pub note: String,
}

fn quoted(column: Column, value: &Value) -> String {
    shown_value(column, value)
        .filter(|text| !text.is_empty())
        .map_or_else(|| EMPTY.to_owned(), |text| format!("「{}」", text.replace('\n', NEWLINE_MARK)))
}

/// 每個改動的欄位一列（含一併清空的讀音），依書的順序（視窗書庫側欄的儲存預覽；命令列用 [`metadata_lines`]）
pub fn preview_rows(plan: &MetaPlan) -> Vec<PreviewRow> {
    let shown = |column: Column, value: &Value| {
        shown_value(column, value).filter(|text| !text.is_empty()).unwrap_or_else(|| EMPTY.to_owned())
    };
    plan.changed_books()
        .flat_map(|book| {
            book.changes.iter().map(|change| PreviewRow {
                label: change.column.label().to_owned(),
                detail: format!("{}（{}）", book.name, book.label()),
                before: shown(change.column, &change.old),
                after: shown(change.column, &change.new),
                changed: true,
                note: change.note.clone().unwrap_or_default(),
            })
        })
        .collect()
}

/// 預覽的摘要（例：共 2 本，變更 1 本、3 個欄位）
pub fn summary(plan: &MetaPlan) -> String {
    let fields: usize = plan.changed_books().map(|book| book.changes.len()).sum();
    format!("共 {} 本，變更 {} 本、{fields} 個欄位", plan.books.len(), plan.changed_books().count())
}

fn change_line(change: &ColumnChange, apply: bool) -> String {
    let verb = if apply { "已把" } else { "將把" };
    let note = change.note.as_ref().map_or_else(String::new, |note| format!("［{note}］"));
    format!(
        "    {verb}{}{}改成{}{note}",
        change.column.label(),
        quoted(change.column, &change.old),
        quoted(change.column, &change.new)
    )
}

/// 預覽／結果的文字行：每本書一段，不變的書也列
pub fn metadata_lines(plan: &MetaPlan, apply: bool) -> Vec<String> {
    let mut lines = vec![format!("修改書籍資料：{}", summary(plan))];
    for book in &plan.books {
        if book.changes.is_empty() {
            lines.push(format!("  不變 {}（{}）", book.name, book.label()));
        } else {
            lines.push(format!("  {}（{}）", book.name, book.label()));
            lines.extend(book.changes.iter().map(|change| change_line(change, apply)));
        }
    }
    if !plan.warnings.is_empty() {
        lines.push("提醒：".to_owned());
        lines.extend(plan.warnings.iter().map(|warning| format!("  ！{warning}")));
    }
    lines
}

/// 問題清單（全有或全無：一本都沒寫）
pub fn problems_message(problems: &[String]) -> String {
    let listing: Vec<String> = problems.iter().map(|problem| format!("  - {problem}")).collect();
    format!(
        "修改書籍資料沒有執行（全有或全無，Kobo 沒有變更）。請先處理這 {} 個問題：\n{}",
        problems.len(),
        listing.join("\n")
    )
}

fn stale(book: &BookChange) -> EditError {
    EditError::Stale(format!("「{}」（{}）的書籍資料在預覽之後被改過，整批不寫入", book.name, book.label()))
}

/// `update content set A = ?, B = ? where ContentID = ? and ContentType = 6 and A is ? and B is ?`：
/// 舊值用 `is`（NULL 也比得到）並指定 binary（`Title`、`Attribution` 宣告成 NOCASE，只差大小寫也要算被改過）
fn update_sql(book: &BookChange) -> String {
    let assignments: Vec<String> = book.changes.iter().map(|change| format!("{} = ?", change.column.name())).collect();
    let conditions: Vec<String> =
        book.changes.iter().map(|change| format!(" and {} is ? collate binary", change.column.name())).collect();
    format!(
        "update content set {} where ContentID = ? and ContentType = 6{}",
        assignments.join(", "),
        conditions.concat()
    )
}

/// 在呼叫端的交易裡寫入；任何一本的舊值不符就回錯（整個交易不寫）
pub fn execute_metadata(transaction: &Transaction<'_>, plan: &MetaPlan) -> Result<(), EditError> {
    for book in plan.changed_books() {
        let content_id = Value::Text(book.content_id.clone());
        let values = book
            .changes
            .iter()
            .map(|change| &change.new)
            .chain([&content_id])
            .chain(book.changes.iter().map(|change| &change.old));
        if transaction.execute(&update_sql(book), params_from_iter(values))? != 1 {
            return Err(stale(book));
        }
        if let Some(attribution) = book.new_value(Column::Attribution).filter(|_| book.chapters > 0) {
            transaction.execute(CHAPTERS_SQL, params![attribution, book.content_id])?;
        }
    }
    Ok(())
}

/// 整批一個交易、一份備份；成功時回傳備份位置。有問題或沒有變更時不寫
pub fn apply_metadata(database: &Path, plan: &MetaPlan) -> Outcome<PathBuf> {
    if !plan.problems.is_empty() {
        return Err(Problem::Fatal(problems_message(&plan.problems)));
    }
    if !plan.has_changes() {
        return Err(Problem::Fatal("沒有需要變更的書籍資料".to_owned()));
    }
    write_database(database, |transaction| execute_metadata(transaction, plan))
}
