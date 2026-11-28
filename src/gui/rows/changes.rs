//! 預覽的「舊值 → 新值」列（通用：批次改標題與書庫側欄的儲存用同一種列）。

use crate::device::layout::relative_path;
use crate::edits::batch::BatchPlan;
use crate::edits::metadata::record::Column;
use crate::edits::metadata::writing::{preview_rows, summary};
use crate::edits::metadata::{BookChange, MetaPlan};

/// 預覽的一列。`label` 是列首的短標記（編號），`detail` 是第二行的小字（檔案路徑）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeItem {
    pub label: String,
    pub detail: String,
    pub before: String,
    pub after: String,
    pub changed: bool,
    /// 補充說明（例：已移除舊編號 07）；沒有時是空字串
    pub note: String,
}

/// 預覽整體：每列、必須先處理的問題（擋住套用）、警告（例：同名，確認後仍可套用）與摘要
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangePreview {
    pub items: Vec<ChangeItem>,
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    pub summary: String,
}

/// 批次改標題的計畫轉成預覽：依編號順序列出每本（沒變的也列），舊標題完整顯示
pub fn batch_preview(plan: &BatchPlan) -> ChangePreview {
    let items = plan
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| ChangeItem {
            label: (index + 1).to_string(),
            detail: relative_path(&row.content_id).unwrap_or(&row.content_id).to_owned(),
            before: row.old_title.clone(),
            after: row.new_title.clone(),
            changed: row.changed(),
            // 跟 CLI 的預覽一樣只在有變更的列標記：沒變的列（同一個樣板重跑）不需要說明還原過
            note: row.note.clone().filter(|_| row.changed()).unwrap_or_default(),
        })
        .collect();
    let summary = if plan.rows.is_empty() {
        String::new()
    } else {
        format!("共 {} 本，變更 {} 本", plan.rows.len(), plan.changes().count())
    };
    ChangePreview { items, problems: plan.problems.clone(), warnings: plan.duplicates.clone(), summary }
}

/// 已讀／未讀動作會改的欄位（[`crate::edits::metadata::ReadAction`]）：預覽時跟書籍資料分開寫
const READING_COLUMNS: [Column; 5] = [
    Column::ReadStatus,
    Column::PercentRead,
    Column::DateLastRead,
    Column::ChapterIdBookmarked,
    Column::FirstTimeReading,
];

/// 只留下某一類欄位的計畫（書的順序不變，沒有這類改動的書照樣算在「共 N 本」裡）
fn part_of(plan: &MetaPlan, reading: bool) -> MetaPlan {
    let books = plan
        .books
        .iter()
        .map(|book| BookChange {
            changes: book
                .changes
                .iter()
                .filter(|change| READING_COLUMNS.contains(&change.column) == reading)
                .cloned()
                .collect(),
            ..book.clone()
        })
        .collect();
    MetaPlan { books, problems: Vec::new(), warnings: Vec::new() }
}

/// 側欄「儲存」的書籍資料預覽：每個改動的欄位一列（列首是欄位、第二行是哪本書），提醒放在警告（不擋住儲存）。
/// 閱讀狀態（已讀／未讀動作）跟書籍資料分開：先列書籍資料再列閱讀狀態，摘要各一行
pub fn metadata_preview(plan: &MetaPlan) -> ChangePreview {
    let parts = [("書籍資料", part_of(plan, false)), ("閱讀狀態", part_of(plan, true))];
    let items = parts
        .iter()
        .flat_map(|(_, part)| preview_rows(part))
        .map(|row| ChangeItem {
            label: row.label,
            detail: row.detail,
            before: row.before,
            after: row.after,
            changed: row.changed,
            note: row.note,
        })
        .collect();
    let summary = parts
        .iter()
        .filter(|(_, part)| part.has_changes())
        .map(|(title, part)| format!("{title}：{}", summary(part)))
        .collect::<Vec<_>>()
        .join("\n");
    ChangePreview { items, problems: plan.problems.clone(), warnings: plan.warnings.clone(), summary }
}

#[cfg(test)]
mod tests {
    use rusqlite::types::Value;

    use super::*;
    use crate::edits::batch::BatchRow;
    use crate::edits::metadata::{ColumnChange, READ_NOTICE};

    fn change(column: Column, old: Value, new: Value) -> ColumnChange {
        ColumnChange { column, old, new, note: None }
    }

    fn book(path: &str, name: &str, changes: Vec<ColumnChange>) -> BookChange {
        BookChange { content_id: format!("file:///mnt/onboard/{path}"), name: name.to_owned(), changes, chapters: 0 }
    }

    fn rows(preview: &ChangePreview) -> Vec<(&str, &str, &str, &str)> {
        preview
            .items
            .iter()
            .map(|item| (item.label.as_str(), item.detail.as_str(), item.before.as_str(), item.after.as_str()))
            .collect()
    }

    #[test]
    fn metadata_preview_writes_reading_status_apart_from_book_data() {
        // 閱讀狀態的欄位排在前面，預覽仍先列書籍資料
        let plan = MetaPlan {
            books: vec![book(
                "Books/a.epub",
                "甲",
                vec![
                    change(Column::ReadStatus, Value::Integer(1), Value::Integer(2)),
                    change(Column::Attribution, Value::Null, Value::Text("王大明".to_owned())),
                    change(Column::FirstTimeReading, Value::Text("true".to_owned()), Value::Text("false".to_owned())),
                ],
            )],
            problems: Vec::new(),
            warnings: vec![READ_NOTICE.to_owned()],
        };
        let preview = metadata_preview(&plan);
        assert_eq!(preview.summary, "書籍資料：共 1 本，變更 1 本、1 個欄位\n閱讀狀態：共 1 本，變更 1 本、2 個欄位");
        assert_eq!(preview.warnings, [READ_NOTICE]);
        assert_eq!(
            rows(&preview),
            [
                ("作者", "甲（Books/a.epub）", "（空）", "王大明"),
                ("閱讀狀態", "甲（Books/a.epub）", "閱讀中", "已讀完"),
                ("首次閱讀", "甲（Books/a.epub）", "是", "否")
            ]
        );
        assert_eq!(metadata_preview(&MetaPlan::default()), ChangePreview::default());
    }

    #[test]
    fn metadata_preview_titles_only_the_parts_that_change() {
        let reading = |name: &str| {
            book(
                &format!("Books/{name}.epub"),
                name,
                vec![change(Column::ReadStatus, Value::Integer(0), Value::Integer(2))],
            )
        };
        let only_reading = MetaPlan { books: vec![reading("甲"), reading("乙")], ..MetaPlan::default() };
        assert_eq!(metadata_preview(&only_reading).summary, "閱讀狀態：共 2 本，變更 2 本、2 個欄位");
        let publisher = change(Column::Publisher, Value::Null, Value::Text("尖端".to_owned()));
        let only_data = MetaPlan { books: vec![book("Books/a.epub", "甲", vec![publisher])], ..MetaPlan::default() };
        assert_eq!(metadata_preview(&only_data).summary, "書籍資料：共 1 本，變更 1 本、1 個欄位");
    }

    #[test]
    fn preview_lists_every_row_in_order() {
        let row = |id: &str, old: &str, new: &str, note: Option<&str>| BatchRow {
            content_id: format!("file:///mnt/onboard/{id}"),
            old_title: old.to_owned(),
            new_title: new.to_owned(),
            note: note.map(str::to_owned),
        };
        let plan = BatchPlan {
            rows: vec![
                row("b.epub", "02 乙", "01 乙", Some("已移除舊編號 02")),
                row("a.epub", "01 甲", "01 甲", Some("已移除舊編號 01")),
            ],
            problems: vec!["問題".to_owned()],
            duplicates: vec!["同名".to_owned()],
        };
        let preview = batch_preview(&plan);
        assert_eq!(preview.summary, "共 2 本，變更 1 本");
        assert_eq!(preview.problems, ["問題"]);
        assert_eq!(preview.warnings, ["同名"]);
        let first = &preview.items[0];
        assert_eq!((first.label.as_str(), first.detail.as_str()), ("1", "b.epub"));
        assert_eq!((first.before.as_str(), first.after.as_str(), first.changed), ("02 乙", "01 乙", true));
        assert_eq!(first.note, "已移除舊編號 02");
        assert!(!preview.items[1].changed);
        assert_eq!(preview.items[1].note, "", "沒變的列不標記");
        assert_eq!(batch_preview(&BatchPlan::default()).summary, "");
    }
}
