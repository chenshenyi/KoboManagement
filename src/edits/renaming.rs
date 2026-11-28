//! 改書在 Kobo 書庫裡顯示的標題（content.Title）；不改檔名，閱讀進度與書櫃都保留。

use std::path::{Path, PathBuf};

use rusqlite::{Transaction, params};

use crate::device::database::write_database;
use crate::device::layout::relative_path;
use crate::device::library::{Book, Library};
use crate::edits::{EditError, lookup};
use crate::problem::Outcome;

/// 只改當初預覽時的那個標題：交易內再比一次，被改過就不寫（整個交易都不寫）。
/// 書庫讀到的 NULL 標題是空字串，比對時 NULL 也當空字串；`coalesce` 的結果不帶欄位的 NOCASE，只差大小寫也算被改過
const RENAME_SQL: &str =
    "update content set Title = ?1 where ContentID = ?2 and ContentType = 6 and coalesce(Title, '') = ?3";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    pub content_id: String,
    pub old_title: String,
    pub new_title: String,
}

impl Rename {
    pub fn unchanged(&self) -> bool {
        self.old_title == self.new_title
    }
}

/// 只找側載書；書城書的標題會被同步蓋回
pub fn find_book<'a>(library: &'a Library, query: &str) -> Result<&'a Book, String> {
    lookup::find_book(library, query, false)
}

pub fn plan_rename(library: &Library, query: &str, new_title: &str) -> Result<Rename, String> {
    let title = new_title.trim();
    if title.is_empty() {
        return Err("新標題不能是空的".to_owned());
    }
    let book = find_book(library, query)?;
    Ok(Rename { content_id: book.content_id.clone(), old_title: book.title.clone(), new_title: title.to_owned() })
}

pub fn describe_rename(rename: &Rename, apply: bool) -> String {
    let verb = if apply { "已把" } else { "將把" };
    format!(
        "  {verb}「{}」改成「{}」（{}）",
        rename.old_title,
        rename.new_title,
        relative_path(&rename.content_id).unwrap_or("None")
    )
}

/// 在呼叫端的交易裡改標題（`apply_rename`、批次改標題與視窗書庫頁的一次儲存共用）；
/// 標題已不是 `old_title`（預覽之後被改過）時回錯，`reason` 接在書名與路徑後面
pub fn execute_rename_or(transaction: &Transaction<'_>, rename: &Rename, reason: &str) -> Result<(), EditError> {
    let updated = transaction.execute(RENAME_SQL, params![rename.new_title, rename.content_id, rename.old_title])?;
    if updated == 1 {
        return Ok(());
    }
    let label = relative_path(&rename.content_id).unwrap_or(&rename.content_id);
    let message = format!("「{}」（{label}）{reason}", rename.old_title);
    Err(EditError::Stale(message))
}

/// [`execute_rename_or`]，被改過時的說明是「在預覽之後被改過，沒有寫入」
pub fn execute_rename(transaction: &Transaction<'_>, rename: &Rename) -> Result<(), EditError> {
    execute_rename_or(transaction, rename, STALE)
}

const STALE: &str = "的標題在預覽之後被改過，沒有寫入";

/// 成功時回傳備份位置
pub fn apply_rename(database: &Path, rename: &Rename) -> Outcome<PathBuf> {
    write_database(database, |transaction| execute_rename(transaction, rename))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{STORE_ID, TOUR_PDF, make_book, make_library, titled};

    const OTHER_TOUR: &str = "file:///mnt/onboard/Books/美術社/春演-山谷之歌.pdf";

    fn library() -> Library {
        Library {
            books: vec![titled(TOUR_PDF, "Arcadia"), Book { downloaded: false, ..titled(STORE_ID, "Lethal Prey") }],
            ..make_library(&[], &[], &[])
        }
    }

    #[test]
    fn finds_by_path_name_stem_or_title() {
        let library = library();
        for query in
            [".kobo/google_drive/春演-山谷之歌.pdf", "春演-山谷之歌.pdf", "春演-山谷之歌", "Arcadia", "  Arcadia  "]
        {
            assert_eq!(find_book(&library, query).map(|book| book.content_id.as_str()), Ok(TOUR_PDF), "{query}");
        }
    }

    #[test]
    fn refuses_store_book() {
        assert!(find_book(&library(), "Lethal Prey").is_err_and(|error| error.contains("書城")));
    }

    #[test]
    fn missing_book_points_to_books_command() {
        assert!(find_book(&library(), "不存在").is_err_and(|error| error.contains("books")));
    }

    #[test]
    fn ambiguous_name_lists_paths() {
        let library =
            Library { books: vec![make_book(TOUR_PDF), make_book(OTHER_TOUR)], ..make_library(&[], &[], &[]) };
        let error = find_book(&library, "春演-山谷之歌.pdf").err().unwrap_or_default();
        assert!(error.contains("2 本"));
        assert!(error.contains("  Books/美術社/春演-山谷之歌.pdf"));
    }

    #[test]
    fn plan_and_describe() {
        let rename = plan_rename(&library(), "Arcadia", " 春演-山谷之歌 ");
        let expected = Rename {
            content_id: TOUR_PDF.to_owned(),
            old_title: "Arcadia".to_owned(),
            new_title: "春演-山谷之歌".to_owned(),
        };
        assert_eq!(rename, Ok(expected.clone()));
        assert!(!expected.unchanged());
        assert_eq!(
            describe_rename(&expected, false),
            "  將把「Arcadia」改成「春演-山谷之歌」（.kobo/google_drive/春演-山谷之歌.pdf）"
        );
    }

    #[test]
    fn same_title_is_unchanged() {
        assert!(plan_rename(&library(), "春演-山谷之歌.pdf", "Arcadia").is_ok_and(|rename| rename.unchanged()));
    }

    #[test]
    fn execute_checks_the_previewed_title() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch(include_str!("../../tests/kobo-fixture/schema.sql")).unwrap();
        connection.execute_batch(include_str!("../../tests/kobo-fixture/data.sql")).unwrap();
        let manual = "file:///mnt/onboard/Books/測試手冊.pdf";
        let rename = |old: &str| Rename {
            content_id: manual.to_owned(),
            old_title: old.to_owned(),
            new_title: "新標題".to_owned(),
        };
        let transaction = connection.transaction().unwrap();
        // 只差大小寫（Title 宣告成 NOCASE）也算被改過
        for stale in ["manual draft", "別的標題", ""] {
            let error = execute_rename(&transaction, &rename(stale)).unwrap_err().to_string();
            assert!(error.contains("預覽之後被改過") && error.contains("Books/測試手冊.pdf"), "{stale}: {error}");
        }
        execute_rename(&transaction, &rename("Manual Draft")).unwrap();
        let title: String =
            transaction.query_row("select Title from content where ContentID = ?", [manual], |row| row.get(0)).unwrap();
        assert_eq!(title, "新標題");
    }

    #[test]
    fn rejects_blank_title() {
        assert!(plan_rename(&library(), "Arcadia", "   ").is_err_and(|error| error.contains('空')));
    }
}
