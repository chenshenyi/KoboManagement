//! 管理書櫃（`shelf`／視窗的「管理書櫃」）：書櫃改名或刪除時，暫存的匯入資料裡的舊名稱一起改名或拿掉，
//! 不然歸櫃時會把舊名稱的書櫃建回來。別台 Kobo 匯入時記下的不動（那是另一台的書櫃）。
//! 先寫資料庫，成功後才改暫存檔；暫存檔改不了只回傳說明（資料庫已經改好）。

use std::path::{Path, PathBuf};

use super::listing::other_device;
use super::{PendingFile, load, pending_path, save};
use crate::device::info::device_serial;
use crate::device::library::Library;
use crate::edits::shelving::manage::{ShelfEdit, ShelfEditPlan, apply_shelf_edit, plan_shelf_edit, shelf_edit_lines};
use crate::problem::{Outcome, Problem};

/// 改名或刪除：暫存的資料裡用到舊名稱的書改掉，刪除後什麼都沒填的書整筆拿掉；回傳改了幾本
pub fn retarget(file: &mut PendingFile, edit: &ShelfEdit, device: Option<&str>) -> usize {
    let Some(old) = edit.old_name() else { return 0 };
    let mut changed = 0;
    for book in file.books.values_mut() {
        if other_device(book, device) || !book.info.shelves.iter().any(|shelf| shelf == old) {
            continue;
        }
        changed += 1;
        book.info.shelves.retain(|shelf| shelf != old);
        if let ShelfEdit::Rename { to, .. } = edit
            && !book.info.shelves.contains(to)
        {
            book.info.shelves.push(to.clone());
        }
    }
    file.books.retain(|_, book| !book.info.is_empty());
    changed
}

/// 檢查過的管理動作，加上暫存的匯入資料會跟著改幾本
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfAdmin {
    pub plan: ShelfEditPlan,
    pub pending_books: usize,
    pending_path: PathBuf,
    device: Option<String>,
}

/// 名稱不能用、書櫃不在時是 `Problem::Fatal`；改名與刪除要讀得懂暫存檔（讀不懂就不改，免得歸櫃時建回舊名稱）
pub fn plan_shelf_admin(volume: &Path, library: &Library, edit: &ShelfEdit) -> Outcome<ShelfAdmin> {
    let plan = plan_shelf_edit(library, edit).map_err(Problem::Fatal)?;
    let pending_path = pending_path()?;
    let device = device_serial(volume);
    let pending_books = if plan.edit.old_name().is_some() {
        let mut file = load(&pending_path).map_err(Problem::Fatal)?;
        retarget(&mut file, &plan.edit, device.as_deref())
    } else {
        0
    };
    Ok(ShelfAdmin { plan, pending_books, pending_path, device })
}

pub fn shelf_admin_lines(admin: &ShelfAdmin, apply: bool) -> Vec<String> {
    let mut lines = shelf_edit_lines(&admin.plan, apply);
    let books = admin.pending_books;
    let note = match &admin.plan.edit {
        ShelfEdit::Rename { from, to } if books > 0 => Some(format!("{from}」一併改成「{to}」")),
        ShelfEdit::Delete(name) if books > 0 => Some(format!("{name}」一併拿掉")),
        ShelfEdit::Create(_) | ShelfEdit::Rename { .. } | ShelfEdit::Delete(_) => None,
    };
    lines.extend(note.map(|note| format!("  暫存的匯入資料裡有 {books} 本指定了「{note}")));
    lines
}

/// 寫進資料庫，成功後改暫存的匯入資料。回傳備份位置與暫存檔沒改成功時的說明
pub fn apply_shelf_admin(database: &Path, admin: &ShelfAdmin) -> Outcome<(PathBuf, Option<String>)> {
    let backup = apply_shelf_edit(database, &admin.plan)?;
    if admin.pending_books == 0 {
        return Ok((backup, None));
    }
    let updated = load(&admin.pending_path).and_then(|mut file| {
        retarget(&mut file, &admin.plan.edit, admin.device.as_deref());
        save(&admin.pending_path, &file)
    });
    let note = updated.err().map(|reason| {
        format!("書櫃已改好，但更新暫存的匯入資料失敗（歸櫃時可能把舊名稱建回來，請用 kobo pending 檢查）：{reason}")
    });
    Ok((backup, note))
}
