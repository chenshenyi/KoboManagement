//! 管理書櫃：新增、重新命名、刪除（命令列的 `shelf`、視窗書庫側欄的「管理書櫃」）。每個動作自己一個交易、一份備份。
//!
//! - 只動 `Type = 'UserTag'`、沒有標記刪除的書櫃；交易內再確認一次（預覽之後被改過、刪掉就不寫）。
//! - 改名：`Shelf.Name`、`InternalName` 與這個書櫃所有的 `ShelfContent.ShelfName`（含已標記刪除的列）一起改，
//!   `Id` 不動；新名稱撞到任何既有的書櫃（含已刪除的）或 `ShelfContent` 的主鍵就拒絕。
//! - 刪除：跟 Kobo 一樣標記刪除（`_IsDeleted='true'`），書櫃裡的書一起標記移出，書本身不動。
//! - 時間與同步標記比照加入書櫃：`LastModified`／`DateModified` 寫現在時間、`_IsSynced='false'`。

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use rusqlite::{Transaction, params};

use super::{ShelfAction, execute_shelf_actions};
use crate::device::database::{kobo_timestamp, write_database};
use crate::device::layout::{relative_path, shelf_from_folder};
use crate::device::library::Library;
use crate::device::report::{book_shelves, live_shelves};
use crate::edits::EditError;
use crate::problem::Outcome;

const LIVE_SHELF_SQL: &str = "select count(*) from Shelf where Name = ? and Type = 'UserTag' and _IsDeleted = 'false'";
const NAME_TAKEN_SQL: &str =
    "select (select count(*) from Shelf where Name = ?1) + (select count(*) from ShelfContent where ShelfName = ?1)";
const RENAME_SHELF_SQL: &str = "update Shelf set Name = ?1, InternalName = ?1, LastModified = ?2, _IsSynced = 'false' \
                                where Name = ?3 and Type = 'UserTag' and _IsDeleted = 'false'";
const RENAME_MEMBERSHIPS_SQL: &str =
    "update ShelfContent set ShelfName = ?1, DateModified = ?2, _IsSynced = 'false' where ShelfName = ?3";
const DELETE_SHELF_SQL: &str = "update Shelf set _IsDeleted = 'true', _IsSynced = 'false', LastModified = ?1 \
                                where Name = ?2 and Type = 'UserTag' and _IsDeleted = 'false'";
const DELETE_MEMBERSHIPS_SQL: &str = "update ShelfContent set _IsDeleted = 'true', _IsSynced = 'false', \
                                      DateModified = ?1 where ShelfName = ?2 and _IsDeleted = 'false'";

/// 改名與刪除都附上：書櫃同步過帳號（`_IsSynced` 有 true）時，雲端的版本可能在下次同步時蓋回來
pub const SYNC_NOTICE: &str = "Kobo 連網同步時，雲端的書櫃可能把名稱改回或把書櫃加回來；出問題用這次的備份還原";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShelfEdit {
    Create(String),
    Rename { from: String, to: String },
    Delete(String),
}

impl ShelfEdit {
    /// 改名與刪除的原書櫃（新增時沒有）
    pub fn old_name(&self) -> Option<&str> {
        match self {
            Self::Create(_) => None,
            Self::Rename { from, .. } => Some(from),
            Self::Delete(name) => Some(name),
        }
    }
}

/// 檢查過的管理動作（名稱已去掉前後空白）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfEditPlan {
    pub edit: ShelfEdit,
    /// 新增：已有同名但標記刪除的書櫃，改為復原
    pub revive: bool,
    /// 書櫃裡的書（改名、刪除時；沒有標記移出的）
    pub books: usize,
    pub warnings: Vec<String>,
}

/// 書櫃名稱不能用的原因：空白、含換行等控制字元
pub fn shelf_name_problem(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        return Some("請輸入書櫃名稱".to_owned());
    }
    name.chars().any(char::is_control).then(|| "書櫃名稱不能含換行、定位字元等控制字元".to_owned())
}

/// 比對相似名稱用：去掉所有空白（含全形空白）、英文不分大小寫
fn loose(name: &str) -> String {
    name.chars().filter(|character| !character.is_whitespace()).flat_map(char::to_lowercase).collect()
}

/// 跟 `name` 只差大小寫或空白（但不完全相同）的既有名稱
pub fn similar_name<'a>(names: &'a [String], name: &str) -> Option<&'a String> {
    if names.iter().any(|existing| existing == name) {
        return None;
    }
    names.iter().find(|existing| loose(existing) == loose(name))
}

fn similar_warning(library: &Library, name: &str, except: Option<&str>) -> Option<String> {
    let names: Vec<String> =
        live_shelves(library).into_iter().filter(|shelf| Some(*shelf) != except).map(str::to_owned).collect();
    similar_name(&names, name).map(|existing| format!("已有「{existing}」，跟「{name}」只差大小寫或空白"))
}

/// 放在 `Books/<書櫃>/` 資料夾裡的書：歸櫃時會把這個名稱的書櫃建回來
fn folder_warning(library: &Library, name: &str) -> Option<String> {
    let books = library
        .books
        .iter()
        .filter(|book| relative_path(&book.content_id).and_then(shelf_from_folder) == Some(name))
        .count();
    (books > 0).then(|| {
        format!("Books/{name}/ 資料夾裡有 {books} 本書：歸櫃（shelve）時會把「{name}」建回來並放進這些書（書檔不會搬）")
    })
}

fn require_live(library: &Library, name: &str) -> Result<String, String> {
    let name = name.trim();
    if live_shelves(library).contains(&name) {
        Ok(name.to_owned())
    } else {
        Err(format!("沒有「{name}」這個書櫃"))
    }
}

fn books_on(library: &Library, name: &str) -> usize {
    library.books.iter().filter(|book| book_shelves(library, &book.content_id).contains(&name)).count()
}

pub fn plan_shelf_edit(library: &Library, edit: &ShelfEdit) -> Result<ShelfEditPlan, String> {
    let checked = |name: &str| shelf_name_problem(name).map_or_else(|| Ok(name.trim().to_owned()), Err);
    match edit {
        ShelfEdit::Create(name) => {
            let name = checked(name)?;
            if live_shelves(library).contains(&name.as_str()) {
                return Err(format!("已有「{name}」這個書櫃"));
            }
            let warnings = similar_warning(library, &name, None).into_iter().collect();
            let revive = library.shelves.contains_key(&name);
            Ok(ShelfEditPlan { edit: ShelfEdit::Create(name), revive, books: 0, warnings })
        }
        ShelfEdit::Rename { from, to } => {
            let from = require_live(library, from)?;
            let to = checked(to)?;
            if to == from {
                return Err("新名稱跟原本的一樣".to_owned());
            }
            if library.shelves.contains_key(&to) {
                return Err(format!("已有「{to}」這個書櫃（含已刪除的紀錄），不能改成這個名稱"));
            }
            let warnings = similar_warning(library, &to, Some(&from))
                .into_iter()
                .chain(folder_warning(library, &from))
                .chain([SYNC_NOTICE.to_owned()]);
            let books = books_on(library, &from);
            Ok(ShelfEditPlan {
                warnings: warnings.collect(),
                edit: ShelfEdit::Rename { from, to },
                revive: false,
                books,
            })
        }
        ShelfEdit::Delete(name) => {
            let name = require_live(library, name)?;
            let warnings = folder_warning(library, &name).into_iter().chain([SYNC_NOTICE.to_owned()]).collect();
            Ok(ShelfEditPlan {
                books: books_on(library, &name),
                edit: ShelfEdit::Delete(name),
                revive: false,
                warnings,
            })
        }
    }
}

/// 動作清單（命令列的縮排，視窗去掉）：`apply` 為 false 是預覽（「將…」）
pub fn shelf_edit_lines(plan: &ShelfEditPlan, apply: bool) -> Vec<String> {
    let prefix = if apply { "已" } else { "將" };
    let mut lines = vec![match &plan.edit {
        ShelfEdit::Create(name) => {
            let verb = if plan.revive { "復原" } else { "建立" };
            format!("  {prefix}{verb}書櫃「{name}」")
        }
        ShelfEdit::Rename { from, to } => format!("  {prefix}把書櫃「{from}」改名成「{to}」（{} 本書）", plan.books),
        ShelfEdit::Delete(name) => {
            format!("  {prefix}刪除書櫃「{name}」（{} 本書移出這個書櫃，書本身不動）", plan.books)
        }
    }];
    lines.extend(plan.warnings.iter().map(|warning| format!("  ⚠ {warning}")));
    lines
}

fn count(transaction: &Transaction<'_>, sql: &str, name: &str) -> rusqlite::Result<i64> {
    transaction.query_row(sql, [name], |row| row.get(0))
}

/// 交易內再確認原書櫃還在（`UserTag`、沒有刪除），而且只有一個（同名的有兩個以上時不知道要改哪一個）
fn require_live_row(transaction: &Transaction<'_>, name: &str) -> Result<(), EditError> {
    match count(transaction, LIVE_SHELF_SQL, name)? {
        1 => Ok(()),
        0 => Err(EditError::Stale(format!("書櫃「{name}」在預覽之後被改過或刪除，沒有寫入"))),
        rows => Err(EditError::Stale(format!(
            "Kobo 的資料庫裡有 {rows} 個沒刪除的「{name}」書櫃（名稱重複），不知道要改哪一個，沒有寫入；\
             請先在 Kobo 上把重複的書櫃整理掉"
        ))),
    }
}

/// 在呼叫端的交易裡執行（[`apply_shelf_edit`] 用）
pub fn execute_shelf_edit(transaction: &Transaction<'_>, plan: &ShelfEditPlan) -> Result<(), EditError> {
    let timestamp = kobo_timestamp(Timestamp::now());
    match &plan.edit {
        ShelfEdit::Create(name) => {
            execute_shelf_actions(transaction, &[ShelfAction::Create { name: name.clone(), revive: plan.revive }])?;
        }
        ShelfEdit::Rename { from, to } => {
            require_live_row(transaction, from)?;
            if count(transaction, NAME_TAKEN_SQL, to)? > 0 {
                return Err(EditError::Stale(format!(
                    "資料庫裡已有「{to}」的書櫃或書櫃內容紀錄（含已刪除的），不能改成這個名稱，沒有寫入"
                )));
            }
            transaction.execute(RENAME_SHELF_SQL, params![to, timestamp, from])?;
            transaction.execute(RENAME_MEMBERSHIPS_SQL, params![to, timestamp, from])?;
        }
        ShelfEdit::Delete(name) => {
            require_live_row(transaction, name)?;
            transaction.execute(DELETE_SHELF_SQL, params![timestamp, name])?;
            transaction.execute(DELETE_MEMBERSHIPS_SQL, params![timestamp, name])?;
        }
    }
    Ok(())
}

/// 成功時回傳備份位置
pub fn apply_shelf_edit(database: &Path, plan: &ShelfEditPlan) -> Outcome<PathBuf> {
    write_database(database, |transaction| execute_shelf_edit(transaction, plan))
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::fixtures::{NOVEL_EPUB, TOUR_PDF, make_library};

    fn library() -> Library {
        make_library(
            &[TOUR_PDF, NOVEL_EPUB],
            &[("小說", false), ("美術社", false), ("Fantasy", false), ("舊櫃", true)],
            &[("小說", NOVEL_EPUB), ("美術社", TOUR_PDF)],
        )
    }

    fn plan(edit: &ShelfEdit) -> Result<ShelfEditPlan, String> {
        plan_shelf_edit(&library(), edit)
    }

    fn rename(from: &str, to: &str) -> ShelfEdit {
        ShelfEdit::Rename { from: from.to_owned(), to: to.to_owned() }
    }

    #[test]
    fn create_trims_revives_and_warns_about_similar_names() {
        let created = plan(&ShelfEdit::Create("  新櫃 ".to_owned())).unwrap();
        assert_eq!((created.edit, created.revive), (ShelfEdit::Create("新櫃".to_owned()), false));
        assert!(plan(&ShelfEdit::Create("舊櫃".to_owned())).unwrap().revive, "已刪除的同名書櫃改為復原");
        let similar = plan(&ShelfEdit::Create("fan tasy".to_owned())).unwrap();
        assert_eq!(similar.warnings, ["已有「Fantasy」，跟「fan tasy」只差大小寫或空白"]);
        assert_eq!(shelf_edit_lines(&similar, false)[0], "  將建立書櫃「fan tasy」");
    }

    #[test]
    fn refusals_name_the_reason() {
        for (edit, reason) in [
            (ShelfEdit::Create(" ".to_owned()), "請輸入"),
            (ShelfEdit::Create("a\tb".to_owned()), "控制字元"),
            (ShelfEdit::Create("小說".to_owned()), "已有「小說」"),
            (rename("沒有的櫃", "x"), "沒有「沒有的櫃」"),
            (rename("舊櫃", "x"), "沒有「舊櫃」"),
            (rename("小說", "小說"), "一樣"),
            (rename("小說", "美術社"), "已有「美術社」"),
            (rename("小說", "舊櫃"), "含已刪除"),
            (ShelfEdit::Delete("舊櫃".to_owned()), "沒有「舊櫃」"),
        ] {
            assert!(plan(&edit).is_err_and(|error| error.contains(reason)), "{edit:?}");
        }
    }

    #[test]
    fn rename_and_delete_count_books_and_warn_about_the_folder() {
        let renamed = plan(&rename("小說", "長篇")).unwrap();
        assert_eq!(
            shelf_edit_lines(&renamed, false),
            [
                "  將把書櫃「小說」改名成「長篇」（1 本書）",
                "  ⚠ Books/小說/ 資料夾裡有 1 本書：歸櫃（shelve）時會把「小說」建回來並放進這些書（書檔不會搬）",
                "  ⚠ Kobo 連網同步時，雲端的書櫃可能把名稱改回或把書櫃加回來；出問題用這次的備份還原",
            ]
        );
        let deleted = plan(&ShelfEdit::Delete("美術社".to_owned())).unwrap();
        assert_eq!(
            shelf_edit_lines(&deleted, true),
            ["  已刪除書櫃「美術社」（1 本書移出這個書櫃，書本身不動）", &format!("  ⚠ {SYNC_NOTICE}")]
        );
        let created = plan(&ShelfEdit::Create("新櫃".to_owned())).unwrap();
        assert!(created.warnings.is_empty(), "新增不會被同步蓋回");
    }

    fn fixture() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(include_str!("../../../tests/kobo-fixture/schema.sql")).unwrap();
        connection.execute_batch(include_str!("../../../tests/kobo-fixture/data.sql")).unwrap();
        connection
    }

    fn direct(edit: ShelfEdit) -> ShelfEditPlan {
        ShelfEditPlan { edit, revive: false, books: 0, warnings: Vec::new() }
    }

    fn rows(connection: &Connection, sql: &str) -> Vec<String> {
        let mut statement = connection.prepare(sql).unwrap();
        statement.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn rename_moves_every_membership_and_keeps_the_id() {
        let mut connection = fixture();
        let transaction = connection.transaction().unwrap();
        execute_shelf_edit(&transaction, &direct(rename("舊書櫃", "x"))).unwrap_err();
        execute_shelf_edit(&transaction, &direct(rename("小說", "長篇"))).unwrap();
        transaction.commit().unwrap();
        assert_eq!(
            rows(&connection, "select Id || ' ' || InternalName || ' ' || _IsSynced from Shelf where Name = '長篇'"),
            ["shelf-0 長篇 false"]
        );
        assert_eq!(
            rows(&connection, "select ContentId from ShelfContent where ShelfName = '小說'"),
            Vec::<String>::new()
        );
        assert_eq!(
            rows(&connection, "select _IsSynced from ShelfContent where ShelfName = '長篇'"),
            ["false", "false"]
        );
    }

    #[test]
    fn rename_refuses_names_used_by_any_row() {
        let mut connection = fixture();
        connection
            .execute(
                "insert into ShelfContent values ('孤兒', 'file:///mnt/onboard/Books/a.epub', '', 'true', 'true')",
                [],
            )
            .unwrap();
        let transaction = connection.transaction().unwrap();
        for to in ["散文", "孤兒"] {
            let error = execute_shelf_edit(&transaction, &direct(rename("旅行", to))).unwrap_err().to_string();
            assert!(error.contains("不能改成這個名稱"), "{to}: {error}");
        }
    }

    #[test]
    fn duplicate_live_shelves_are_refused_with_their_own_reason() {
        let mut connection = fixture();
        connection
            .execute(
                "insert into Shelf (Id, InternalName, Name, Type, _IsDeleted, _IsVisible, _IsSynced) \
                 values ('shelf-dup', '旅行', '旅行', 'UserTag', 'false', 'true', 'true')",
                [],
            )
            .unwrap();
        let transaction = connection.transaction().unwrap();
        for edit in [rename("旅行", "遠方"), ShelfEdit::Delete("旅行".to_owned())] {
            let error = execute_shelf_edit(&transaction, &direct(edit.clone())).unwrap_err().to_string();
            assert!(error.contains("2 個沒刪除的「旅行」") && !error.contains("預覽之後"), "{edit:?}: {error}");
        }
    }

    #[test]
    fn delete_marks_the_shelf_and_its_books() {
        let mut connection = fixture();
        let transaction = connection.transaction().unwrap();
        execute_shelf_edit(&transaction, &direct(ShelfEdit::Delete("旅行".to_owned()))).unwrap();
        transaction.commit().unwrap();
        assert_eq!(rows(&connection, "select _IsDeleted || _IsSynced from Shelf where Name = '旅行'"), ["truefalse"]);
        assert_eq!(
            rows(&connection, "select distinct _IsDeleted || _IsSynced from ShelfContent where ShelfName = '旅行'"),
            ["truefalse"]
        );
    }
}
