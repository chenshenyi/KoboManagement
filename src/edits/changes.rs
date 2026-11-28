//! 一次寫入多種改動（視窗書庫頁的「儲存」）：書籍資料（含標題、已讀／未讀）與書櫃動作在同一個交易裡，
//! 全部成功或全部不寫。

use std::path::{Path, PathBuf};

use crate::device::database::write_database;
use crate::device::library::Library;
use crate::edits::EditError;
use crate::edits::metadata::MetaPlan;
use crate::edits::metadata::writing::{execute_metadata, metadata_lines};
use crate::edits::shelving::{ShelfAction, execute_shelf_actions, move_lines};
use crate::problem::Outcome;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Changes {
    /// 沒有改書籍資料時是空的計畫
    pub metadata: MetaPlan,
    pub shelf_actions: Vec<ShelfAction>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        !self.metadata.has_changes() && self.shelf_actions.is_empty()
    }
}

/// 預覽（`apply` 為 false）或完成後的動作清單：書籍資料（同 CLI 的 `edit-meta`）在前、書櫃在後；`warning` 同 [`move_lines`]
pub fn change_lines(library: &Library, changes: &Changes, apply: bool, warning: &str) -> Vec<String> {
    let mut lines = if changes.metadata.has_changes() { metadata_lines(&changes.metadata, apply) } else { Vec::new() };
    lines.extend(move_lines(library, &changes.shelf_actions, apply, warning).into_iter().map(|line| {
        // 書櫃的行在命令列版有縮排，跟書籍資料的標題行放在一起時對齊到同一層
        line.strip_prefix("  ").map_or_else(|| line.clone(), str::to_owned)
    }));
    lines
}

/// 成功時回傳備份位置；任何一步失敗整個交易都不寫（見 [`write_database`]）
pub fn apply_changes(database: &Path, changes: &Changes) -> Outcome<PathBuf> {
    write_database(database, |transaction| {
        execute_metadata(transaction, &changes.metadata)?;
        Ok::<(), EditError>(execute_shelf_actions(transaction, &changes.shelf_actions)?)
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::types::Value;

    use super::*;
    use crate::edits::metadata::record::Column;
    use crate::edits::metadata::{BookChange, ColumnChange};
    use crate::fixtures::{NOVEL_EPUB, TOUR_PDF, make_library};

    #[test]
    fn lines_put_metadata_first_and_align_shelf_lines() {
        let library = make_library(&[TOUR_PDF, NOVEL_EPUB], &[("美術社", false)], &[]);
        let metadata = MetaPlan {
            books: vec![BookChange {
                content_id: TOUR_PDF.to_owned(),
                name: "春演-山谷之歌".to_owned(),
                changes: vec![ColumnChange {
                    column: Column::Title,
                    old: Value::Text("春演-山谷之歌".to_owned()),
                    new: Value::Text("山谷".to_owned()),
                    note: None,
                }],
                chapters: 0,
            }],
            problems: Vec::new(),
            warnings: Vec::new(),
        };
        let changes = Changes {
            metadata,
            shelf_actions: vec![ShelfAction::Add { shelf: "美術社".to_owned(), content_id: NOVEL_EPUB.to_owned() }],
        };
        assert_eq!(
            change_lines(&library, &changes, false, ""),
            [
                "修改書籍資料：共 1 本，變更 1 本、1 個欄位",
                "  春演-山谷之歌（.kobo/google_drive/春演-山谷之歌.pdf）",
                "    將把標題「春演-山谷之歌」改成「山谷」",
                "將加入 美術社 ← 書海奇航.kepub.epub",
            ]
        );
        assert!(!changes.is_empty());
        assert!(Changes::default().is_empty());
        let shelves_only = Changes { metadata: MetaPlan::default(), ..changes };
        assert_eq!(change_lines(&library, &shelves_only, false, ""), ["將加入 美術社 ← 書海奇航.kepub.epub"]);
    }
}
