//! 本機 UI 設定檔（ui.json）的「表格」區段：顯示哪些欄、順序、排序跟 JSON 之間的轉換。
//! 讀寫檔案在 `gui::settings`（只寫自己的區段、其他區段原樣保留）。

use serde_json::{Value, json};

use super::columns::{ColumnLayout, ColumnSetting, SortKey, TableColumn};

/// 在 ui.json 裡的鍵
pub const TABLE_KEY: &str = "table";
const COLUMNS_KEY: &str = "columns";
const SORT_KEY: &str = "sort";
const COLUMN_KEY: &str = "key";
const VISIBLE_KEY: &str = "visible";
const DESCENDING_KEY: &str = "descending";

fn sort_from(value: &Value) -> Option<SortKey> {
    let column = TableColumn::from_key(value.get(COLUMN_KEY)?.as_str()?)?;
    let descending = value.get(DESCENDING_KEY).and_then(Value::as_bool).unwrap_or(false);
    Some(SortKey { column, descending })
}

/// 表格區段 → 欄位設定；沒有區段、格式不對、不認得的欄位都略過（補成預設）
pub fn layout_from_value(table: Option<&Value>) -> ColumnLayout {
    let Some(table) = table else { return ColumnLayout::default() };
    let columns: Vec<ColumnSetting> =
        table.get(COLUMNS_KEY).and_then(Value::as_array).map_or_else(Vec::new, |entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let column = TableColumn::from_key(entry.get(COLUMN_KEY)?.as_str()?)?;
                    let visible = entry.get(VISIBLE_KEY).and_then(Value::as_bool).unwrap_or(true);
                    Some(ColumnSetting { column, visible })
                })
                .collect()
        });
    if columns.is_empty() {
        return ColumnLayout::default();
    }
    ColumnLayout::normalized(columns, table.get(SORT_KEY).and_then(sort_from))
}

pub fn layout_value(layout: &ColumnLayout) -> Value {
    let columns: Vec<Value> = layout
        .columns
        .iter()
        .map(|setting| json!({ COLUMN_KEY: setting.column.key(), VISIBLE_KEY: setting.visible }))
        .collect();
    let sort = layout
        .sort
        .map_or(Value::Null, |sort| json!({ COLUMN_KEY: sort.column.key(), DESCENDING_KEY: sort.descending }));
    json!({ COLUMNS_KEY: columns, SORT_KEY: sort })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn customized() -> ColumnLayout {
        let mut layout = ColumnLayout::default();
        layout.toggle(TableColumn::Folder);
        layout.toggle(TableColumn::File);
        layout.move_column(TableColumn::Shelves, true);
        layout.click_sort(TableColumn::Progress);
        layout.click_sort(TableColumn::Progress);
        layout
    }

    #[test]
    fn layout_round_trips_through_json() {
        let value = layout_value(&customized());
        assert_eq!(layout_from_value(Some(&value)), customized());
        assert_eq!(value[SORT_KEY], json!({ "key": "progress", "descending": true }));
        assert_eq!(value[COLUMNS_KEY][3], json!({ "key": "shelves", "visible": true }));
    }

    #[test]
    fn broken_or_partial_sections_fall_back_to_defaults() {
        for text in ["3", "{}", r#"{"columns": []}"#, r#"{"columns": [{"key": "rating"}]}"#] {
            let value: Value = serde_json::from_str(text).unwrap();
            assert_eq!(layout_from_value(Some(&value)), ColumnLayout::default(), "{text}");
        }
        assert_eq!(layout_from_value(None), ColumnLayout::default());
        let partial: Value =
            serde_json::from_str(r#"{"columns": [{"key": "file"}], "sort": {"key": "file"}}"#).unwrap();
        let partial = layout_from_value(Some(&partial));
        assert_eq!(partial.visible(), [TableColumn::File], "沒寫 visible 當成顯示");
        assert_eq!(partial.sort, Some(SortKey { column: TableColumn::File, descending: false }));
    }
}
