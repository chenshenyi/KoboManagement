//! 刪除書籤與標註、生字（命令列的 `delete-notes`／`delete-words`，視窗的筆記頁與書庫側欄「筆記」分頁）。
//!
//! - 只刪側載書（`file:///mnt/onboard/` 開頭）的折角、畫線、筆記；書城書的標註會跟帳號同步，手寫（`markup`）連著
//!   `.kobo/markups/` 的檔案，兩者都不刪：多選時略過並說明，全部都不能刪時拒絕。隱藏（`Hidden`）的列不列出、不刪。
//! - `Bookmark`、`WordList` 都是真的刪列（`delete`），不是標記刪除；`WordList` 以 `Text` 為主鍵，刪的是整個生字本裡的這個字。
//! - 交易內再確認：書籤的 `BookmarkID`＋`Text`＋`Annotation` 仍跟預覽相同、沒被隱藏、生字仍在；有一筆不符整批不寫。
//!   帶確認碼（`fingerprint`）時，交易內用同一套篩選重算要刪的內容，還要跟產生確認碼的那次預覽相同。
//! - 交易內、刪列前，把被刪的整列寫成 JSON 暫存檔到 Mac 的 `~/kobo-removed/<日期>/notes/`（`saved`）；經 `write_database`
//!   寫入成功（一個交易一份備份）才改成正式檔名，失敗就刪掉。只供參考，沒有加回去的指令。

mod saved;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use jiff::ZonedDateTime;
use rusqlite::types::Value;
use rusqlite::{Connection, Transaction};
use sha2::{Digest as _, Sha256};

use crate::covers::book::store::hex;
use crate::device::database::write_database;
use crate::device::layout::relative_path;
use crate::device::notes::words::WordItem;
use crate::device::notes::{NoteItem, location};
use crate::device::reading::AnnotationKind;
use crate::edits::EditError;
use crate::managed::removing::removed_folder;
use crate::problem::{Outcome, Problem};
use saved::{Row, SavedRows, Staged, save_rows};

const REMOVED_SUBFOLDER: &str = "notes";
const STAMP_FORMAT: &str = "%Y%m%d-%H%M%S";
const SELECT_BOOKMARK_SQL: &str = "select * from Bookmark where BookmarkID = ?";
const DELETE_BOOKMARK_SQL: &str = "delete from Bookmark where BookmarkID = ?";
const SELECT_WORD_SQL: &str = "select * from WordList where Text = ?";
const DELETE_WORD_SQL: &str = "delete from WordList where Text = ?";
const MARKUP_TYPE: &str = "markup";
const TRUE_VALUES: [&str; 2] = ["true", "1"];
/// 確認碼取雜湊的前幾個十六進位字
const FINGERPRINT_LENGTH: usize = 10;
/// 動作清單裡摘錄的字數
const EXCERPT_CHARS: usize = 30;
const ELLIPSIS: &str = "…";
/// 整個生字本都刪：確認時一定要寫出來
pub const WHOLE_WORD_LIST: &str = "從整個生字本刪除";

/// 不能刪的原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// 書城書：標註會跟帳號同步
    Store,
    /// 手寫：連著 `.kobo/markups/` 的檔案
    Markup,
    /// 韌體的 `Bookmark` 表沒有 `BookmarkID`，無法指定要刪哪一列
    NoId,
}

impl SkipReason {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Store => "書城書的標註會跟帳號同步，不刪",
            Self::Markup => "手寫註解不刪",
            Self::NoId => "沒有 BookmarkID，無法指定",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub item: NoteItem,
    pub reason: SkipReason,
}

/// 一次刪除：要刪的書籤與標註、略過的、要刪的生字
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Deletion {
    pub notes: Vec<NoteItem>,
    pub skipped: Vec<Skipped>,
    pub words: Vec<WordItem>,
}

impl Deletion {
    pub const fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.words.is_empty()
    }
}

/// 確認碼的再確認：`replan` 在交易內從資料庫重算要刪的內容（跟 dry-run 同一套篩選），確認碼要跟 `code` 相同
pub struct Recheck<'a> {
    pub code: &'a str,
    pub replan: &'a dyn Fn(&Connection) -> Result<Deletion, String>,
}

/// 刪除成功：資料庫的備份、另存被刪內容的檔案
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deleted {
    pub backup: PathBuf,
    pub saved: PathBuf,
}

/// 這則不能刪的原因；能刪時是 None
pub fn skip_reason(item: &NoteItem) -> Option<SkipReason> {
    if relative_path(&item.book_id).is_none() {
        Some(SkipReason::Store)
    } else if item.annotation.kind == AnnotationKind::Markup {
        Some(SkipReason::Markup)
    } else if item.bookmark_id.is_empty() {
        Some(SkipReason::NoId)
    } else {
        None
    }
}

/// 選中的書籤與標註分成要刪的與略過的（保持原本的順序）
pub fn plan_note_deletion<'a>(items: impl IntoIterator<Item = &'a NoteItem>) -> Deletion {
    let mut deletion = Deletion::default();
    for item in items {
        match skip_reason(item) {
            Some(reason) => deletion.skipped.push(Skipped { item: item.clone(), reason }),
            None => deletion.notes.push(item.clone()),
        }
    }
    deletion
}

pub fn plan_word_deletion<'a>(items: impl IntoIterator<Item = &'a WordItem>) -> Deletion {
    Deletion { words: items.into_iter().cloned().collect(), ..Deletion::default() }
}

/// 第一行、最多 `EXCERPT_CHARS` 個字
fn excerpt(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    let mut characters = line.chars();
    let head: String = characters.by_ref().take(EXCERPT_CHARS).collect();
    if characters.next().is_some() || text.trim().lines().nth(1).is_some() { format!("{head}{ELLIPSIS}") } else { head }
}

/// 「書名：畫線 · 章節 · 摘錄（BookmarkID）」
pub fn note_label(item: &NoteItem) -> String {
    let annotation = &item.annotation;
    let quoted = if annotation.text.trim().is_empty() { &annotation.note } else { &annotation.text };
    let parts = [
        annotation.kind.label().to_owned(),
        location(&annotation.chapter, annotation.chapter_percent),
        excerpt(quoted),
    ];
    let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    let id = if item.bookmark_id.is_empty() { String::new() } else { format!("（{}）", item.bookmark_id) };
    format!("{}：{}{id}", item.book_title, parts.join(" · "))
}

/// 動作清單：dry-run 與確認框是「將…」，寫入後是「已…」；略過的兩者相同
pub fn deletion_lines(deletion: &Deletion, applied: bool) -> Vec<String> {
    let verb = if applied { "已" } else { "將" };
    let mut lines = Vec::new();
    if !deletion.notes.is_empty() || !deletion.skipped.is_empty() {
        lines.push(format!(
            "刪除書籤與標註：{} 則{}",
            deletion.notes.len(),
            if deletion.skipped.is_empty() {
                String::new()
            } else {
                format!("（略過 {} 則）", deletion.skipped.len())
            }
        ));
    }
    lines.extend(deletion.notes.iter().map(|item| format!("  {verb}刪除 {}", note_label(item))));
    lines.extend(
        deletion
            .skipped
            .iter()
            .map(|skipped| format!("  略過 {}：{}", note_label(&skipped.item), skipped.reason.label())),
    );
    if !deletion.words.is_empty() {
        lines.push(format!("刪除生字：{} 個（{WHOLE_WORD_LIST}）", deletion.words.len()));
        lines.extend(deletion.words.iter().map(|item| format!("  {verb}{WHOLE_WORD_LIST}「{}」", item.word)));
    }
    lines
}

/// 確認碼：要刪的書籤（`BookmarkID`＋`Text`＋`Annotation`）與生字的雜湊，跟順序無關
pub fn fingerprint(deletion: &Deletion) -> String {
    let mut entries: Vec<String> = deletion
        .notes
        .iter()
        .map(|item| format!("note\0{}\0{}\0{}", item.bookmark_id, item.stored_text, item.annotation.note))
        .chain(deletion.words.iter().map(|item| format!("word\0{}", item.word)))
        .collect();
    entries.sort();
    let hash = Sha256::digest(entries.join("\n").as_bytes());
    hex(&hash).chars().take(FINGERPRINT_LENGTH).collect()
}

/// 全部都不能刪（或沒有選）時拒絕，說明原因
pub fn require_deletable(deletion: &Deletion) -> Outcome {
    if !deletion.is_empty() {
        return Ok(());
    }
    if deletion.skipped.is_empty() {
        return Err(Problem::Usage("沒有選中要刪的書籤、標註或生字".to_owned()));
    }
    let reasons: Vec<String> = deletion
        .skipped
        .iter()
        .map(|skipped| format!("  {}：{}", note_label(&skipped.item), skipped.reason.label()))
        .collect();
    Err(Problem::Refused(format!(
        "選中的都不能刪（只刪側載書的折角、畫線、筆記）；Kobo 上的資料庫沒有變更。\n{}",
        reasons.join("\n")
    )))
}

fn text_of(row: &Row, column: &str) -> String {
    match row.value(column) {
        Some(Value::Text(text)) => text.clone(),
        _ => String::new(),
    }
}

fn is_true(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Integer(number)) => *number != 0,
        Some(Value::Text(text)) => TRUE_VALUES.contains(&text.trim().to_lowercase().as_str()),
        _ => false,
    }
}

/// 交易內的這一列跟預覽不同的原因
fn note_mismatch(item: &NoteItem, row: Option<&Row>) -> Option<&'static str> {
    let Some(row) = row else { return Some("已經不在") };
    if text_of(row, "VolumeID") != item.book_id {
        Some("換了書")
    } else if text_of(row, "Text") != item.stored_text || text_of(row, "Annotation") != item.annotation.note {
        Some("內容被改過")
    } else if is_true(row.value("Hidden")) {
        Some("已被隱藏")
    } else if text_of(row, "Type").eq_ignore_ascii_case(MARKUP_TYPE) {
        Some("是手寫註解")
    } else {
        None
    }
}

/// 交易內讀出被刪的整列並再確認；有一筆不符就整批不寫
fn verified_rows(transaction: &Transaction<'_>, deletion: &Deletion) -> Result<SavedRows, EditError> {
    let mut saved = SavedRows::default();
    let mut problems = Vec::new();
    for item in &deletion.notes {
        let row = Row::select(transaction, SELECT_BOOKMARK_SQL, &item.bookmark_id)?;
        match note_mismatch(item, row.as_ref()) {
            Some(problem) => problems.push(format!("  {}：{problem}", note_label(item))),
            None => saved.bookmarks.extend(row),
        }
    }
    for item in &deletion.words {
        match Row::select(transaction, SELECT_WORD_SQL, &item.word)? {
            Some(row) => saved.words.push(row),
            None => problems.push(format!("  生字「{}」：已經不在", item.word)),
        }
    }
    if problems.is_empty() {
        Ok(saved)
    } else {
        Err(EditError::Stale(format!(
            "預覽之後 Kobo 上的筆記或生字被改過，整批沒有刪除，請重新讀取：\n{}",
            problems.join("\n")
        )))
    }
}

/// 交易內：再確認、重算要刪的內容比對確認碼、把被刪的整列先寫成暫存檔、刪列。回傳暫存檔（寫入成功後才定案）
fn delete_in_transaction(
    transaction: &Transaction<'_>,
    deletion: &Deletion,
    recheck: Option<&Recheck<'_>>,
    destination: &Path,
    stamp: &str,
) -> Result<Staged, EditError> {
    let saved = verified_rows(transaction, deletion)?;
    if let Some(recheck) = recheck {
        let replanned = (recheck.replan)(transaction)
            .map_err(|reason| EditError::Stale(format!("交易內重算要刪的內容失敗，整批沒有刪除：{reason}")))?;
        let actual = fingerprint(&replanned);
        if actual != recheck.code.trim() || actual != fingerprint(deletion) {
            return Err(EditError::Stale(format!(
                "要刪的內容跟確認碼 {} 那次預覽不同（交易內重算是 {actual}），整批沒有刪除；請重新預覽後再確認",
                recheck.code.trim()
            )));
        }
    }
    let staged = save_rows(destination, stamp, &saved).map_err(EditError::Aborted)?;
    let deleted = (|| -> rusqlite::Result<()> {
        for item in &deletion.notes {
            transaction.execute(DELETE_BOOKMARK_SQL, [&item.bookmark_id])?;
        }
        for item in &deletion.words {
            transaction.execute(DELETE_WORD_SQL, [&item.word])?;
        }
        Ok(())
    })();
    match deleted {
        Ok(()) => Ok(staged),
        Err(error) => {
            staged.discard();
            Err(error.into())
        }
    }
}

/// 刪除（一個交易一份備份）；帶 `recheck` 時交易內重算要刪的內容，跟 dry-run 的確認碼不同就整批不寫。
/// 被刪的整列寫入成功後才定案到 `~/kobo-removed/`，失敗時不留下
pub fn apply_deletion(database: &Path, deletion: &Deletion, recheck: Option<&Recheck<'_>>) -> Outcome<Deleted> {
    require_deletable(deletion)?;
    let (destination, _) = removed_folder(REMOVED_SUBFOLDER)?;
    let stamp = ZonedDateTime::now().strftime(STAMP_FORMAT).to_string();
    let mut staged = None;
    let written = write_database(database, |transaction| {
        staged = Some(delete_in_transaction(transaction, deletion, recheck, &destination, &stamp)?);
        Ok::<(), EditError>(())
    });
    match (written, staged) {
        (Ok(backup), Some(staged)) => Ok(Deleted { backup, saved: staged.settle() }),
        (Ok(_), None) => Err(Problem::Fatal("刪除完成，但沒有拿到另存的檔案位置".to_owned())),
        (Err(problem), staged) => {
            if let Some(staged) = staged {
                staged.discard();
            }
            Err(problem)
        }
    }
}

/// 刪除前說明被刪的內容存到哪裡
pub fn saved_notice(applied: Option<&Deleted>) -> Outcome<String> {
    Ok(match applied {
        Some(deleted) => format!("已另存被刪的內容 → {}", deleted.saved.display()),
        None => format!("刪除前會把被刪的整列另存到 {}/（JSON）", removed_folder(REMOVED_SUBFOLDER)?.1),
    })
}
