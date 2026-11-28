//! 批次改標題（CLI 與視窗共用）：依樣板編號、取代文字、去前綴，或套用對照表；只改 content.Title，不改檔名。
//!
//! 一律全有或全無：任何一本有問題（書城書、對到多本、重複列出、結果為空或含控制字元、對照表過期、同名未允許）
//! 就完全不寫入，並一次列出全部問題。整批一個交易、一份備份，經 `write_database`。

pub mod saving;
pub mod table;
pub mod template;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::device::database::write_database;
use crate::device::layout::{book_stem, relative_path};
use crate::device::library::{Book, Library};
use crate::edits::lookup::book_label;
use crate::edits::renaming::{Rename, execute_rename_or, find_book as find_sideloaded};
use crate::problem::{Outcome, Problem};
use table::TableEntry;
use template::Template;

/// 交易內再確認標題還是預覽時的樣子（[`execute_rename_or`]），被改過就整批不寫
const STALE: &str = "在預覽之後被改過，整批不寫入";
const STORE_REFUSED: &str = "是 Kobo 書城的書，標題會被同步蓋回，不能改";

/// 套在每本書上的改法
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// 依樣板改名；`start` 是第一本的編號
    Template { template: Template, start: u64 },
    /// 字面取代（不是正規表示式、分大小寫）；`leading_only` 時只取代標題開頭的一處
    Replace { find: String, replacement: String, leading_only: bool },
    /// 去掉字面前綴
    StripPrefix(String),
}

impl Edit {
    pub fn replace(find: &str, replacement: &str, leading_only: bool) -> Result<Self, String> {
        if find.is_empty() {
            return Err("要取代的文字不能是空的".to_owned());
        }
        Ok(Self::Replace { find: find.to_owned(), replacement: replacement.to_owned(), leading_only })
    }

    pub fn strip_prefix(prefix: &str) -> Result<Self, String> {
        if prefix.is_empty() {
            return Err("要去掉的前綴不能是空的".to_owned());
        }
        Ok(Self::StripPrefix(prefix.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRow {
    pub content_id: String,
    pub old_title: String,
    pub new_title: String,
    /// 目前標題已符合樣板、先還原再套時的說明（例：已移除舊編號 07）
    pub note: Option<String>,
}

impl BatchRow {
    pub fn changed(&self) -> bool {
        self.old_title != self.new_title
    }

    fn label(&self) -> &str {
        relative_path(&self.content_id).unwrap_or(&self.content_id)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchPlan {
    /// 依指定的順序
    pub rows: Vec<BatchRow>,
    /// 一定要先處理的問題
    pub problems: Vec<String>,
    /// 同名警告（Kobo 允許同名，使用者明確允許才寫）
    pub duplicates: Vec<String>,
}

impl BatchPlan {
    pub fn changes(&self) -> impl Iterator<Item = &BatchRow> {
        self.rows.iter().filter(|row| row.changed())
    }

    /// 擋住寫入的問題；空的才能套用
    pub fn blockers(&self, allow_duplicates: bool) -> Vec<String> {
        let duplicates = if allow_duplicates { &[][..] } else { self.duplicates.as_slice() };
        self.problems.iter().chain(duplicates).cloned().collect()
    }

    /// 存成對照表的列（每本都列，沒變的舊標題＝新標題）
    pub fn table_entries(&self) -> Vec<TableEntry> {
        self.rows
            .iter()
            .map(|row| TableEntry {
                content_id: row.content_id.clone(),
                old_title: row.old_title.clone(),
                new_title: row.new_title.clone(),
            })
            .collect()
    }
}

/// 把選到的書（依順序，附上是第幾個指定的）去掉重複；重複列出算問題
fn deduplicate<'a>(books: Vec<(usize, &'a Book)>, problems: &mut Vec<String>) -> Vec<&'a Book> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut unique = Vec::new();
    for (index, book) in books {
        if let Some(first) = seen.get(book.content_id.as_str()) {
            problems.push(format!("{} 重複列出（第 {} 與第 {} 個）", book_label(book), first + 1, index + 1));
        } else {
            seen.insert(&book.content_id, index);
            unique.push(book);
        }
    }
    unique
}

/// 用 CLI 的找書規則（檔名、路徑、目前標題）依序選書；找不到、對到多本、書城書都記成問題
pub fn select_by_queries<'a>(library: &'a Library, queries: &[String]) -> (Vec<&'a Book>, Vec<String>) {
    let mut problems = Vec::new();
    let books = queries
        .iter()
        .enumerate()
        .filter_map(|(index, query)| {
            find_sideloaded(library, query).map(|book| (index, book)).map_err(|error| problems.push(error)).ok()
        })
        .collect();
    let books = deduplicate(books, &mut problems);
    (books, problems)
}

fn book_by_id<'a>(library: &'a Library, content_id: &str) -> Result<&'a Book, String> {
    let book = library
        .books
        .iter()
        .find(|book| book.content_id == content_id)
        .ok_or_else(|| format!("書庫裡沒有 ContentID「{content_id}」的書"))?;
    match relative_path(&book.content_id) {
        Some(_) => Ok(book),
        None => Err(format!("「{}」{STORE_REFUSED}", book.title)),
    }
}

/// 依 `ContentID` 依序選書（視窗勾選、順序檔）
pub fn select_by_ids<'a>(library: &'a Library, content_ids: &[String]) -> (Vec<&'a Book>, Vec<String>) {
    let mut problems = Vec::new();
    let books = content_ids
        .iter()
        .enumerate()
        .filter_map(|(index, content_id)| {
            book_by_id(library, content_id).map(|book| (index, book)).map_err(|error| problems.push(error)).ok()
        })
        .collect();
    let books = deduplicate(books, &mut problems);
    (books, problems)
}

fn file_name_title(book: &Book) -> &str {
    relative_path(&book.content_id).map_or("", book_stem)
}

fn edited_row(book: &Book, edit: &Edit, number: &str) -> BatchRow {
    let current = book.title.as_str();
    let (new_title, note) = match edit {
        Edit::Template { template, .. } => {
            let file = file_name_title(book);
            let restored = template.restore(current, file).filter(|restored| restored.title != current);
            let note = restored.as_ref().map(|restored| {
                restored
                    .number
                    .as_ref()
                    .map_or_else(|| "已移除舊的樣板文字".to_owned(), |old| format!("已移除舊編號 {old}"))
            });
            let title = restored.as_ref().map_or(current, |restored| restored.title.as_str());
            (template.render(number, title, file), note)
        }
        Edit::Replace { find, replacement, leading_only } => {
            let replaced = if *leading_only {
                current.strip_prefix(find.as_str()).map(|rest| format!("{replacement}{rest}"))
            } else {
                current.contains(find.as_str()).then(|| current.replace(find.as_str(), replacement))
            };
            (replaced.map_or_else(|| current.to_owned(), |title| title.trim().to_owned()), None)
        }
        Edit::StripPrefix(prefix) => {
            let stripped = current.strip_prefix(prefix.as_str()).map(str::trim);
            (stripped.unwrap_or(current).to_owned(), None)
        }
    };
    BatchRow { content_id: book.content_id.clone(), old_title: current.to_owned(), new_title, note }
}

/// 對選好的書（依順序）套用改法
pub fn plan_edit(library: &Library, books: &[&Book], selection_problems: Vec<String>, edit: &Edit) -> BatchPlan {
    let mut problems = selection_problems;
    let mut width = 0;
    if let Edit::Template { template, start } = edit
        && template.has_number()
    {
        let largest = start.saturating_add(u64::try_from(books.len().saturating_sub(1)).unwrap_or(u64::MAX));
        match template.number_width(largest) {
            Ok(found) => width = found,
            Err(error) => problems.push(error),
        }
    }
    let start = if let Edit::Template { start, .. } = edit { *start } else { 0 };
    let rows =
        (start..).zip(books).map(|(number, book)| edited_row(book, edit, &format!("{number:0width$}"))).collect();
    finish(library, rows, problems)
}

/// 套用對照表；`reverse` 時把新標題改回舊標題（復原）。目前標題必須等於表上的舊標題（反向時是新標題）
pub fn plan_table(library: &Library, entries: &[TableEntry], reverse: bool) -> BatchPlan {
    let mut problems = Vec::new();
    let mut matched = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        // 新標題跟單本改標題一樣修前後空白；舊標題照原樣，反向套用才能完全還原
        let new_title = entry.new_title.trim();
        let (expected, target) =
            if reverse { (new_title, entry.old_title.as_str()) } else { (entry.old_title.as_str(), new_title) };
        match book_by_id(library, &entry.content_id) {
            Err(error) => problems.push(error),
            Ok(book) if book.title != expected => problems.push(format!(
                "{} 目前的標題是「{}」，對照表上是「{expected}」：對照表已過期",
                book_label(book),
                book.title
            )),
            Ok(book) => matched.push((index, book, target)),
        }
    }
    let books = deduplicate(matched.iter().map(|(index, book, _)| (*index, *book)).collect(), &mut problems);
    let rows = books
        .iter()
        .filter_map(|book| matched.iter().find(|(_, candidate, _)| candidate.content_id == book.content_id))
        .map(|(_, book, target)| BatchRow {
            content_id: book.content_id.clone(),
            old_title: book.title.clone(),
            new_title: (*target).to_owned(),
            note: None,
        })
        .collect();
    finish(library, rows, problems)
}

/// 檢查結果標題，並跟整個書庫（改完之後）比同名，不分大小寫
fn finish(library: &Library, rows: Vec<BatchRow>, mut problems: Vec<String>) -> BatchPlan {
    for row in rows.iter().filter(|row| row.changed()) {
        if row.new_title.trim().is_empty() {
            problems.push(format!("「{}」（{}）改完是空的標題", row.old_title, row.label()));
        } else if row.new_title.chars().any(char::is_control) {
            problems.push(format!("「{}」（{}）改完的標題含控制字元", row.old_title, row.label()));
        }
    }
    let renamed: HashMap<&str, &str> =
        rows.iter().map(|row| (row.content_id.as_str(), row.new_title.as_str())).collect();
    let final_titles: Vec<(&Book, String)> = library
        .books
        .iter()
        .map(|book| {
            let title = renamed.get(book.content_id.as_str()).copied().unwrap_or(&book.title);
            (book, title.to_lowercase())
        })
        .collect();
    let duplicates = rows
        .iter()
        .filter(|row| row.changed())
        .filter_map(|row| {
            let key = row.new_title.to_lowercase();
            let others: Vec<String> = final_titles
                .iter()
                .filter(|(book, title)| book.content_id != row.content_id && *title == key)
                .map(|(book, _)| book_label(book))
                .collect();
            (!others.is_empty())
                .then(|| format!("「{}」（{}）跟 {} 同名", row.new_title, row.label(), others.join("、")))
        })
        .collect();
    BatchPlan { rows, problems, duplicates }
}

/// 預覽／結果的文字行：每本都列出完整的舊標題；沒變的也列，順序就是編號的順序
pub fn batch_lines(plan: &BatchPlan, apply: bool) -> Vec<String> {
    let verb = if apply { "已把" } else { "將把" };
    let changed = plan.changes().count();
    let mut lines = vec![format!("批次改標題：共 {} 本，變更 {changed} 本", plan.rows.len())];
    for row in &plan.rows {
        lines.push(if row.changed() {
            let note = row.note.as_ref().map_or_else(String::new, |note| format!("［{note}］"));
            format!("  {verb}「{}」改成「{}」（{}）{note}", row.old_title, row.new_title, row.label())
        } else {
            format!("  不變「{}」（{}）", row.old_title, row.label())
        });
    }
    if !plan.duplicates.is_empty() {
        lines.push("同名警告（Kobo 允許同名，但書庫裡不好分辨）：".to_owned());
        lines.extend(plan.duplicates.iter().map(|duplicate| format!("  ！{duplicate}")));
    }
    lines
}

/// 問題清單（全有或全無：一本都沒寫）
pub fn blockers_message(blockers: &[String]) -> String {
    let listing: Vec<String> =
        blockers.iter().map(|blocker| format!("  - {}", blocker.replace('\n', "\n    "))).collect();
    format!(
        "批次改標題沒有執行（整批全有或全無，Kobo 沒有變更）。請先處理這 {} 個問題：\n{}",
        blockers.len(),
        listing.join("\n")
    )
}

/// 整批一個交易、一份備份；成功時回傳備份位置。有擋住的問題或沒有變更時不寫
pub fn apply_batch(database: &Path, plan: &BatchPlan, allow_duplicates: bool) -> Outcome<PathBuf> {
    let blockers = plan.blockers(allow_duplicates);
    if !blockers.is_empty() {
        return Err(Problem::Fatal(blockers_message(&blockers)));
    }
    let changes: Vec<&BatchRow> = plan.changes().collect();
    if changes.is_empty() {
        return Err(Problem::Fatal("沒有需要變更的標題".to_owned()));
    }
    write_database(database, |transaction| {
        changes.iter().try_for_each(|row| {
            let rename = Rename {
                content_id: row.content_id.clone(),
                old_title: row.old_title.clone(),
                new_title: row.new_title.clone(),
            };
            execute_rename_or(transaction, &rename, STALE)
        })
    })
}
