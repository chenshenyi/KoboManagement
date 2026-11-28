//! 書櫃：依資料夾（`Books/<書櫃>/`）自動歸櫃（只新增），以及手動把書移到／加入／移出書櫃，寫入 KoboReader.sqlite。
//! 新增、改名、刪除書櫃本身在 `manage`。

pub mod manage;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{Transaction, params};

use crate::device::database::{kobo_timestamp, write_database};
use crate::device::layout::{relative_path, shelf_from_folder};
use crate::device::library::Library;
use crate::device::report::{book_name, book_shelves, live_shelves};
use crate::problem::Outcome;

const SHELF_TYPE: &str = "UserTag";
/// 移出後會被依資料夾歸櫃加回去的提醒（命令列版）
pub const RESHELVE_WARNING_CLI: &str = "以下依資料夾（Books/<書櫃>/）歸櫃，之後執行 shelve 會再加回去：";
/// 跟建立、加入、移出一樣標 `_IsSynced='false'`，下次同步才會把復原上傳；否則雲端仍是刪除狀態
const REVIVE_SHELF_SQL: &str = "update Shelf set _IsDeleted = 'false', _IsVisible = 'true', _IsSynced = 'false', \
                                LastModified = ? where Name = ?";
const INSERT_SHELF_SQL: &str = "insert into Shelf (CreationDate, Id, InternalName, LastModified, Name, Type, \
                                _IsDeleted, _IsVisible, _IsSynced, _SyncTime, LastAccessed) \
                                values (?, ?, ?, ?, ?, ?, 'false', 'true', 'false', ?, ?)";
const INSERT_MEMBERSHIP_SQL: &str = "insert or replace into ShelfContent \
                                     (ShelfName, ContentId, DateModified, _IsDeleted, _IsSynced) \
                                     values (?, ?, ?, 'false', 'false')";
/// 跟 Kobo 一樣標記刪除，讓同步也把雲端的書櫃內容移除
const REMOVE_MEMBERSHIP_SQL: &str = "update ShelfContent set _IsDeleted = 'true', _IsSynced = 'false', \
                                     DateModified = ? where ShelfName = ? and ContentId = ?";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShelfAction {
    /// revive：已有同名但標記刪除的書櫃，改為復原
    Create {
        name: String,
        revive: bool,
    },
    Add {
        shelf: String,
        content_id: String,
    },
    Remove {
        shelf: String,
        content_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveKind {
    /// 加入目標書櫃並移出原本所有書櫃
    Move,
    Add,
    Remove,
}

fn ensure_shelf(library: &Library, shelf: &str) -> Option<ShelfAction> {
    match library.shelves.get(shelf) {
        Some(false) => None,
        deleted => Some(ShelfAction::Create { name: shelf.to_owned(), revive: deleted.is_some() }),
    }
}

/// 只新增，不會把書移出書櫃
pub fn plan_shelving(library: &Library) -> Vec<ShelfAction> {
    let mut wanted: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for book in &library.books {
        if let Some(shelf) = relative_path(&book.content_id).and_then(shelf_from_folder) {
            wanted.entry(shelf.to_owned()).or_default().insert(&book.content_id);
        }
    }
    let mut actions = Vec::new();
    for (shelf, content_ids) in wanted {
        actions.extend(ensure_shelf(library, &shelf));
        actions.extend(
            content_ids
                .into_iter()
                .filter(|content_id| !library.memberships.contains(&(shelf.clone(), (*content_id).to_owned())))
                .map(|content_id| ShelfAction::Add { shelf: shelf.clone(), content_id: content_id.to_owned() }),
        );
    }
    actions
}

fn validate_shelf_name(library: &Library, shelf: &str, kind: MoveKind) -> Result<String, String> {
    let name = shelf.trim();
    if name.is_empty() {
        return Err("請指定書櫃".to_owned());
    }
    if kind == MoveKind::Remove && !live_shelves(library).contains(&name) {
        return Err(format!("沒有「{name}」這個書櫃"));
    }
    Ok(name.to_owned())
}

pub fn plan_move(
    library: &Library,
    content_ids: &[String],
    shelf: &str,
    kind: MoveKind,
) -> Result<Vec<ShelfAction>, String> {
    let name = validate_shelf_name(library, shelf, kind)?;
    let on_shelf = |content_id: &str| book_shelves(library, content_id).contains(&name.as_str());
    let mut actions = Vec::new();
    if kind == MoveKind::Remove {
        actions.extend(
            content_ids
                .iter()
                .filter(|content_id| on_shelf(content_id))
                .map(|content_id| ShelfAction::Remove { shelf: name.clone(), content_id: content_id.clone() }),
        );
        return Ok(actions);
    }
    let additions: Vec<ShelfAction> = content_ids
        .iter()
        .filter(|content_id| !on_shelf(content_id))
        .map(|content_id| ShelfAction::Add { shelf: name.clone(), content_id: content_id.clone() })
        .collect();
    if !additions.is_empty() {
        actions.extend(ensure_shelf(library, &name));
        actions.extend(additions);
    }
    if kind == MoveKind::Move {
        for content_id in content_ids {
            actions.extend(
                book_shelves(library, content_id)
                    .into_iter()
                    .filter(|other| *other != name)
                    .map(|other| ShelfAction::Remove { shelf: other.to_owned(), content_id: content_id.clone() }),
            );
        }
    }
    Ok(actions)
}

/// names：`ContentID` → 顯示名稱；沒有的用相對路徑
pub fn describe_shelf_action(action: &ShelfAction, apply: bool, names: &HashMap<&str, &str>) -> String {
    let label = |content_id: &str| -> String {
        names
            .get(content_id)
            .filter(|name| !name.is_empty())
            .map(|name| (*name).to_owned())
            .or_else(|| relative_path(content_id).map(str::to_owned))
            .unwrap_or_else(|| content_id.to_owned())
    };
    let prefix = if apply { "" } else { "將" };
    match action {
        ShelfAction::Create { name, revive } => {
            let verb = if *revive { "復原" } else { "建立" };
            format!("  {prefix}{verb}書櫃：{name}")
        }
        ShelfAction::Add { shelf, content_id } => {
            format!("  {prefix}加入 {shelf} ← {}", label(content_id))
        }
        ShelfAction::Remove { shelf, content_id } => {
            format!("  {prefix}移出 {shelf} → {}", label(content_id))
        }
    }
}

/// 移出後，下次 shelve 依資料夾會再加回去的
fn restored_by_shelve(actions: &[ShelfAction]) -> Vec<(&str, &str)> {
    actions
        .iter()
        .filter_map(|action| match action {
            ShelfAction::Remove { shelf, content_id } => relative_path(content_id)
                .filter(|relative| shelf_from_folder(relative) == Some(shelf.as_str()))
                .map(|_| (shelf.as_str(), content_id.as_str())),
            ShelfAction::Create { .. } | ShelfAction::Add { .. } => None,
        })
        .collect()
}

/// `warning`：移出後會被依資料夾歸櫃加回去時的提醒（命令列跟視窗的用語不同）
pub fn move_lines(library: &Library, actions: &[ShelfAction], apply: bool, warning: &str) -> Vec<String> {
    let names: HashMap<&str, &str> =
        library.books.iter().map(|book| (book.content_id.as_str(), book_name(book))).collect();
    let mut lines: Vec<String> = actions.iter().map(|action| describe_shelf_action(action, apply, &names)).collect();
    let restored = restored_by_shelve(actions);
    if !restored.is_empty() {
        lines.push(format!("  ⚠ {warning}"));
        lines.extend(
            restored
                .into_iter()
                .map(|(shelf, content_id)| format!("    {shelf} ← {}", names.get(content_id).unwrap_or(&content_id))),
        );
    }
    lines
}

fn execute_shelf_action(transaction: &Transaction<'_>, action: &ShelfAction, timestamp: &str) -> rusqlite::Result<()> {
    match action {
        ShelfAction::Create { name, revive: true } => {
            transaction.execute(REVIVE_SHELF_SQL, params![timestamp, name])?;
        }
        ShelfAction::Create { name, revive: false } => {
            let shelf_id = uuid::Uuid::new_v4().to_string();
            transaction.execute(
                INSERT_SHELF_SQL,
                params![timestamp, shelf_id, name, timestamp, name, SHELF_TYPE, timestamp, timestamp],
            )?;
        }
        ShelfAction::Add { shelf, content_id } => {
            transaction.execute(INSERT_MEMBERSHIP_SQL, params![shelf, content_id, timestamp])?;
        }
        ShelfAction::Remove { shelf, content_id } => {
            transaction.execute(REMOVE_MEMBERSHIP_SQL, params![timestamp, shelf, content_id])?;
        }
    }
    Ok(())
}

/// 在呼叫端的交易裡執行書櫃動作（`apply_shelf_actions` 與視窗書庫頁的一次儲存共用）
pub fn execute_shelf_actions(transaction: &Transaction<'_>, actions: &[ShelfAction]) -> rusqlite::Result<()> {
    let timestamp = kobo_timestamp(Timestamp::now());
    actions.iter().try_for_each(|action| execute_shelf_action(transaction, action, &timestamp))
}

/// 成功時回傳備份位置
pub fn apply_shelf_actions(database: &Path, actions: &[ShelfAction]) -> Outcome<PathBuf> {
    write_database(database, |transaction| execute_shelf_actions(transaction, actions))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_library};

    /// 放在 Books/美術社/ 底下的書，shelve 會歸入「美術社」
    const TOUR_IN_FOLDER: &str = "file:///mnt/onboard/Books/美術社/春演-山谷之歌.pdf";

    fn create(name: &str, revive: bool) -> ShelfAction {
        ShelfAction::Create { name: name.to_owned(), revive }
    }

    fn add(shelf: &str, content_id: &str) -> ShelfAction {
        ShelfAction::Add { shelf: shelf.to_owned(), content_id: content_id.to_owned() }
    }

    fn remove(shelf: &str, content_id: &str) -> ShelfAction {
        ShelfAction::Remove { shelf: shelf.to_owned(), content_id: content_id.to_owned() }
    }

    #[test]
    fn creates_shelf_and_adds_by_folder_only() {
        let library = make_library(&[TOUR_PDF, NOVEL_EPUB, STORE_ID, TOUR_IN_FOLDER], &[], &[]);
        assert_eq!(
            plan_shelving(&library),
            [create("小說", false), add("小說", NOVEL_EPUB), create("美術社", false), add("美術社", TOUR_IN_FOLDER)]
        );
    }

    #[test]
    fn skips_existing_membership() {
        let library = make_library(&[TOUR_IN_FOLDER], &[("美術社", false)], &[("美術社", TOUR_IN_FOLDER)]);
        assert_eq!(plan_shelving(&library), []);
    }

    #[test]
    fn revives_deleted_shelf() {
        let library = make_library(&[TOUR_IN_FOLDER], &[("美術社", true)], &[]);
        assert_eq!(plan_shelving(&library), [create("美術社", true), add("美術社", TOUR_IN_FOLDER)]);
    }

    #[test]
    fn describe_dry_run() {
        let names = HashMap::new();
        assert_eq!(describe_shelf_action(&create("美術社", false), false, &names), "  將建立書櫃：美術社");
        assert_eq!(
            describe_shelf_action(&add("美術社", TOUR_PDF), true, &names),
            "  加入 美術社 ← .kobo/google_drive/春演-山谷之歌.pdf"
        );
    }

    fn move_library() -> Library {
        make_library(
            &[TOUR_PDF, NOVEL_EPUB, STORE_ID],
            &[("美術社", false), ("老友會", false), ("舊櫃", true)],
            &[("美術社", TOUR_PDF), ("老友會", TOUR_PDF), ("舊櫃", NOVEL_EPUB)],
        )
    }

    fn plan(content_ids: &[&str], shelf: &str, kind: MoveKind) -> Result<Vec<ShelfAction>, String> {
        let content_ids: Vec<String> = content_ids.iter().map(|content_id| (*content_id).to_owned()).collect();
        plan_move(&move_library(), &content_ids, shelf, kind)
    }

    #[test]
    fn move_adds_and_leaves_other_shelves() {
        assert_eq!(
            plan(&[TOUR_PDF, STORE_ID], " 新櫃 ", MoveKind::Move),
            Ok(vec![
                create("新櫃", false),
                add("新櫃", TOUR_PDF),
                add("新櫃", STORE_ID),
                // 書櫃照名稱排序（老 6 畫、美 9 畫）
                remove("老友會", TOUR_PDF),
                remove("美術社", TOUR_PDF),
            ])
        );
    }

    #[test]
    fn move_into_current_shelf_only_leaves_others() {
        assert_eq!(plan(&[TOUR_PDF], "美術社", MoveKind::Move), Ok(vec![remove("老友會", TOUR_PDF)]));
    }

    #[test]
    fn add_keeps_other_shelves_and_revives_deleted_shelf() {
        assert_eq!(plan(&[TOUR_PDF], "舊櫃", MoveKind::Add), Ok(vec![create("舊櫃", true), add("舊櫃", TOUR_PDF)]));
    }

    #[test]
    fn add_when_already_there_is_noop() {
        assert_eq!(plan(&[TOUR_PDF], "美術社", MoveKind::Add), Ok(vec![]));
    }

    #[test]
    fn remove_only_books_on_that_shelf() {
        assert_eq!(plan(&[TOUR_PDF, NOVEL_EPUB], "老友會", MoveKind::Remove), Ok(vec![remove("老友會", TOUR_PDF)]));
    }

    #[test]
    fn rejects_blank_or_unknown_shelf() {
        for (shelf, kind, reason) in [
            ("  ", MoveKind::Move, "請指定"),
            ("沒有的櫃", MoveKind::Remove, "沒有「沒有的櫃」"),
            ("舊櫃", MoveKind::Remove, "沒有「舊櫃」"),
        ] {
            assert!(plan(&[TOUR_PDF], shelf, kind).is_err_and(|error| error.contains(reason)), "{shelf}");
        }
    }

    #[test]
    fn revive_marks_shelf_for_sync() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch(include_str!("../../../tests/kobo-fixture/schema.sql")).unwrap();
        connection.execute_batch(include_str!("../../../tests/kobo-fixture/data.sql")).unwrap();
        let transaction = connection.transaction().unwrap();
        execute_shelf_action(&transaction, &create("散文", true), "2026-11-24T00:00:00Z").unwrap();
        let row: (String, String, String) = transaction
            .query_row("select _IsDeleted, _IsVisible, _IsSynced from Shelf where Name = '散文'", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(row, ("false".to_owned(), "true".to_owned(), "false".to_owned()));
    }

    #[test]
    fn move_lines_warn_when_shelve_would_restore() {
        let actions = [remove("小說", NOVEL_EPUB), remove("美術社", TOUR_PDF), remove("老友會", TOUR_PDF)];
        assert_eq!(
            move_lines(&move_library(), &actions, false, RESHELVE_WARNING_CLI),
            [
                "  將移出 小說 → 書海奇航.kepub.epub",
                "  將移出 美術社 → 春演-山谷之歌.pdf",
                "  將移出 老友會 → 春演-山谷之歌.pdf",
                "  ⚠ 以下依資料夾（Books/<書櫃>/）歸櫃，之後執行 shelve 會再加回去：",
                "    小說 ← 書海奇航.kepub.epub",
            ]
        );
    }
}
