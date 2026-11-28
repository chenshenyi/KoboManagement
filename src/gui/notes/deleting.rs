//! 筆記頁與書庫側欄「筆記」分頁的刪除：勾選狀態、要刪的內容與確認框的文字（純函式、有測試）。
//!
//! 要刪什麼、能不能刪、怎麼寫入都是 `edits::notes`（跟 CLI 的 `delete-notes`／`delete-words` 相同）；
//! 書城書與手寫可以勾，確認框寫出略過與原因，全部都不能刪時直接說明、不開確認框。

use std::collections::BTreeSet;

use super::NotesSession;
use crate::device::notes::{NoteFilter, NoteItem, filter_notes};
use crate::edits::notes::{Deletion, deletion_lines, plan_note_deletion, plan_word_deletion};

/// 勾選的範圍：筆記頁（目前篩選）或側欄（選的這本書）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Page,
    Book,
}

/// 勾選的 `BookmarkID`：筆記頁與書庫側欄各一份
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checks {
    page: BTreeSet<String>,
    book: BTreeSet<String>,
}

impl Checks {
    const fn set(&self, scope: Scope) -> &BTreeSet<String> {
        match scope {
            Scope::Page => &self.page,
            Scope::Book => &self.book,
        }
    }

    const fn set_mut(&mut self, scope: Scope) -> &mut BTreeSet<String> {
        match scope {
            Scope::Page => &mut self.page,
            Scope::Book => &mut self.book,
        }
    }

    pub fn is_checked(&self, scope: Scope, bookmark_id: &str) -> bool {
        self.set(scope).contains(bookmark_id)
    }

    pub fn toggle(&mut self, scope: Scope, bookmark_id: &str) {
        if bookmark_id.is_empty() {
            return;
        }
        let set = self.set_mut(scope);
        if !set.remove(bookmark_id) {
            set.insert(bookmark_id.to_owned());
        }
    }

    /// 看得到的裡面勾了的
    pub fn checked_in<'a>(&self, scope: Scope, shown: Vec<&'a NoteItem>) -> Vec<&'a NoteItem> {
        shown.into_iter().filter(|item| self.is_checked(scope, &item.bookmark_id)).collect()
    }

    /// 看得到的全部都勾了（而且至少一則）
    pub fn all_checked(&self, scope: Scope, shown: &[&NoteItem]) -> bool {
        !shown.is_empty() && shown.iter().all(|item| self.is_checked(scope, &item.bookmark_id))
    }

    /// 「全選目前篩選」：都勾了就全部取消，否則勾上看得到的全部（書城書、手寫也勾，刪除時略過並說明）
    pub fn toggle_all(&mut self, scope: Scope, shown: &[&NoteItem]) {
        let all = self.all_checked(scope, shown);
        let set = self.set_mut(scope);
        if all {
            set.clear();
        } else {
            set.extend(shown.iter().map(|item| item.bookmark_id.clone()).filter(|id| !id.is_empty()));
        }
    }

    /// 重新讀取後拿掉不在的勾選
    pub fn retain_existing(&mut self, items: &[NoteItem]) {
        let ids: BTreeSet<&str> = items.iter().map(|item| item.bookmark_id.as_str()).collect();
        self.page.retain(|id| ids.contains(id.as_str()));
        self.book.retain(|id| ids.contains(id.as_str()));
    }

    /// 刪除成功後拿掉勾選
    pub fn forget(&mut self, deletion: &Deletion) {
        for item in &deletion.notes {
            self.page.remove(&item.bookmark_id);
            self.book.remove(&item.bookmark_id);
        }
    }
}

/// 這個範圍目前看得到的標註：筆記頁是目前篩選（書櫃、類型、文字），側欄是選的這本書
pub fn shown<'a>(session: &'a NotesSession, scope: Scope, book: Option<&str>) -> Vec<&'a NoteItem> {
    let Some(notebook) = &session.notebook else { return Vec::new() };
    match scope {
        Scope::Page => session.shown_notes(),
        Scope::Book => book.map_or_else(Vec::new, |book| {
            let filter = NoteFilter { book: Some(book.to_owned()), ..NoteFilter::default() };
            filter_notes(&notebook.notes.items, &filter)
        }),
    }
}

/// 看得到、勾了的
pub fn checked_shown<'a>(session: &'a NotesSession, scope: Scope, book: Option<&str>) -> Vec<&'a NoteItem> {
    session.checks.checked_in(scope, shown(session, scope, book))
}

/// 刪除勾選的（只算看得到的）
pub fn checked_deletion(session: &NotesSession, scope: Scope, book: Option<&str>) -> Deletion {
    plan_note_deletion(checked_shown(session, scope, book))
}

/// 單則的「刪除…」
pub fn note_deletion(session: &NotesSession, bookmark_id: &str) -> Deletion {
    let items = session.notebook.as_ref().map_or_default(|notebook| notebook.notes.items.as_slice());
    plan_note_deletion(items.iter().filter(|item| !bookmark_id.is_empty() && item.bookmark_id == bookmark_id))
}

/// 生字的「刪除…」
pub fn word_deletion(session: &NotesSession, word: &str) -> Deletion {
    let items = session.notebook.as_ref().map_or_default(|notebook| notebook.words.items.as_slice());
    plan_word_deletion(items.iter().filter(|item| item.word == word))
}

/// 確認框的標題
pub fn confirm_title(deletion: &Deletion) -> String {
    match (deletion.notes.len(), deletion.words.as_slice()) {
        (0, [word]) => format!("從整個生字本刪除「{}」？", word.word),
        (0, words) => format!("從整個生字本刪除 {} 個字？", words.len()),
        (notes, _) => format!("刪除 {notes} 則書籤與標註？"),
    }
}

/// 確認框（`applied` 是 false）與完成後（true）的內容：動作清單去掉縮排
pub fn dialog_lines(deletion: &Deletion, applied: bool) -> Vec<String> {
    deletion_lines(deletion, applied).into_iter().map(|line| line.trim().to_owned()).collect()
}
