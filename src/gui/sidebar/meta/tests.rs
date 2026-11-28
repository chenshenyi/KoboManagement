use std::collections::BTreeMap;

use rusqlite::types::Value;

use super::*;
use crate::device::library::Library;
use crate::edits::metadata::record::Column;
use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_library, make_record, text};

/// 真機上側載 epub 的 ISBN 欄放的是 45 字元的識別碼，不是 ISBN
const EPUB_IDENTIFIER: &str = "urn:uuid:3f1c6a52-8d1e-4b7a-9c2f-5e6d7a8b9c0d";

fn library() -> Library {
    make_library(&[TOUR_PDF, NOVEL_EPUB, STORE_ID], &[], &[])
}

fn metadata() -> Metadata {
    Metadata::new(
        vec![
            make_record(
                TOUR_PDF,
                &[
                    (Column::Title, text("春演-山谷之歌")),
                    (Column::Attribution, text("王大明")),
                    (Column::Isbn, text(EPUB_IDENTIFIER)),
                    (Column::Series, text("春演")),
                    (Column::SeriesId, text("春演")),
                    (Column::SeriesNumber, text("2")),
                    (Column::SeriesNumberFloat, Value::Real(2.0)),
                    (Column::ReadStatus, Value::Integer(1)),
                    (Column::PercentRead, Value::Integer(35)),
                    (Column::FirstTimeReading, text("false")),
                ],
            ),
            make_record(
                NOVEL_EPUB,
                &[
                    (Column::Title, text("書海奇航")),
                    (Column::Attribution, text("王大明")),
                    (Column::Publisher, text("尖端")),
                    (Column::Isbn, text("9789864796281")),
                    (Column::ReadStatus, Value::Integer(0)),
                    (Column::PercentRead, Value::Integer(0)),
                    (Column::FirstTimeReading, text("true")),
                ],
            ),
            make_record(STORE_ID, &[(Column::Title, text("茶道全書")), (Column::ReadStatus, Value::Integer(0))]),
        ],
        BTreeMap::new(),
    )
}

fn ids(content_ids: &[&str]) -> Vec<String> {
    content_ids.iter().map(|id| (*id).to_owned()).collect()
}

/// 計畫裡每本書改到的欄位與新值
fn changed(plan: &MetaPlan) -> Vec<(Column, Value)> {
    plan.changed_books()
        .flat_map(|book| book.changes.iter().map(|change| (change.column, change.new.clone())))
        .collect()
}

#[test]
fn field_input_is_unsaved_only_when_it_differs_after_trimming() {
    let mut draft = MetaDraft::default();
    draft.edit_field(Field::Title, "山谷", "山谷 ");
    assert!(!draft.fields_dirty() && !draft.batch_dirty() && draft.read_action.is_none(), "只多了空白");
    // 打字到一半的空白原樣保留
    assert_eq!(draft.inputs.get(&Field::Title).map(|input| input.text.as_str()), Some("山谷 "));
    draft.edit_field(Field::Attribution, "王大明", "王小明");
    assert!(draft.fields_dirty());
    assert!(draft.read_action.is_none());
    assert!(draft.field_changed(Field::Attribution));
    assert!(!draft.field_changed(Field::Title));
    draft.edit_field(Field::Attribution, "王大明", "王大明");
    assert!(!draft.fields_dirty() && !draft.batch_dirty() && draft.read_action.is_none(), "改回原值");
}

#[test]
fn only_changed_fields_are_sent_so_an_existing_non_isbn_identifier_does_not_block() {
    let library = library();
    let metadata = metadata();
    let selected = ids(&[TOUR_PDF]);
    let target = Target { library: &library, metadata: &metadata, selected: &selected };
    let record = &metadata.records[TOUR_PDF];
    assert_eq!(isbn_note(record), Some("目前的值不是 ISBN（例：epub 的識別碼），不改就照原樣保留"));
    assert_eq!(isbn_note(&metadata.records[NOVEL_EPUB]), None, "合格的 ISBN 不用說明");
    // ISBN 欄照原值顯示；只改作者可以存，ISBN 不會被檢查、也不會被送出
    let mut draft = MetaDraft::default();
    assert_eq!(draft.field_text(record, Field::Isbn), EPUB_IDENTIFIER);
    draft.edit_field(Field::Attribution, "王大明", "王小明");
    let author_only = meta_plan(&target, &draft).unwrap().unwrap();
    assert_eq!(changed(&author_only), [(Column::Attribution, text("王小明"))]);
    // 改了 ISBN 才檢查新值
    draft.edit_field(Field::Isbn, EPUB_IDENTIFIER, "978-986-479-628-5");
    let problems = meta_plan(&target, &draft).unwrap_err();
    assert!(problems.iter().any(|problem| problem.contains("檢查碼")), "{problems:?}");
    draft.edit_field(Field::Isbn, EPUB_IDENTIFIER, "978-986-479-628-1");
    let plan = meta_plan(&target, &draft).unwrap().unwrap();
    assert!(changed(&plan).contains(&(Column::Isbn, text("9789864796281"))));
}

#[test]
fn single_series_keeps_or_clears_all_four_columns() {
    let library = library();
    let metadata = metadata();
    let selected = ids(&[TOUR_PDF]);
    let target = Target { library: &library, metadata: &metadata, selected: &selected };
    let plan_of = |edits: &[(Field, &str, &str)]| {
        let mut draft = MetaDraft::default();
        for (field, original, typed) in edits {
            draft.edit_field(*field, original, typed);
        }
        meta_plan(&target, &draft)
    };
    // 只改集數：系列名稱沿用
    let number_only = plan_of(&[(Field::SeriesNumber, "2", "3")]).unwrap().unwrap();
    assert_eq!(
        changed(&number_only),
        [(Column::SeriesNumber, text("3")), (Column::SeriesNumberFloat, Value::Real(3.0))]
    );
    // 系列名稱清空＝四欄一起清
    let plan = plan_of(&[(Field::Series, "春演", " ")]).unwrap().unwrap();
    assert_eq!(
        changed(&plan),
        [
            (Column::Series, Value::Null),
            (Column::SeriesId, Value::Null),
            (Column::SeriesNumber, Value::Null),
            (Column::SeriesNumberFloat, Value::Real(0.0)),
        ]
    );
    assert!(plan.warnings.iter().any(|warning| warning.contains("Kobo Utilities")));
    for (edits, reason) in [
        (vec![(Field::Series, "春演", ""), (Field::SeriesNumber, "2", "5")], "要先填系列名稱"),
        (vec![(Field::SeriesNumber, "2", "")], "集數不能單獨清空"),
    ] {
        let problems = plan_of(&edits).unwrap_err();
        assert!(problems.iter().any(|problem| problem.contains(reason)), "{edits:?}: {problems:?}");
    }
}

#[test]
fn batch_fields_show_multiple_values_and_only_real_changes_count() {
    let metadata = metadata();
    let records: Vec<&BookRecord> = [TOUR_PDF, NOVEL_EPUB].iter().map(|id| &metadata.records[*id]).collect();
    assert_eq!(shared_value(&records, Field::Attribution), Shared::Same("王大明".to_owned()));
    assert_eq!(shared_value(&records, Field::Publisher), Shared::Multiple);
    assert_eq!(shared_value(&records, Field::Language), Shared::Same(String::new()));
    assert_eq!(Shared::Multiple.shown(), "（多個值）");
    assert_eq!(Shared::Same(String::new()).shown(), "（空）");
    let input = |mode: BatchMode, text: &str, current: Shared| BatchInput { mode, text: text.to_owned(), current };
    let same = |value: &str| Shared::Same(value.to_owned());
    for (batch, expected) in [
        (input(BatchMode::Keep, "新值", Shared::Multiple), false),
        (input(BatchMode::Set, "  ", Shared::Multiple), false),
        (input(BatchMode::Set, " 王大明 ", same("王大明")), false),
        (input(BatchMode::Set, "王小明", same("王大明")), true),
        (input(BatchMode::Set, "王小明", Shared::Multiple), true),
        (input(BatchMode::Clear, "", same("")), false),
        (input(BatchMode::Clear, "", Shared::Multiple), true),
        (input(BatchMode::Clear, "", same("尖端")), true),
    ] {
        assert_eq!(batch.changed(), expected, "{batch:?}");
    }
    for mode in [BatchMode::Keep, BatchMode::Set, BatchMode::Clear] {
        assert_eq!(BatchMode::from_index(mode.index()), mode);
    }
}

#[test]
fn batch_edit_sets_or_clears_and_keeps_each_series_number() {
    let library = library();
    let metadata = metadata();
    let selected = ids(&[TOUR_PDF, NOVEL_EPUB]);
    let target = Target { library: &library, metadata: &metadata, selected: &selected };
    let records = records(&target).unwrap();
    let mut draft = MetaDraft::default();
    // 選了「設定」還沒打字：不算修改
    draft.set_batch_mode(Field::Publisher, BatchMode::Set, shared_value(&records, Field::Publisher));
    assert!(!draft.fields_dirty() && !draft.batch_dirty() && draft.read_action.is_none());
    assert_eq!(meta_plan(&target, &draft), Ok(None));
    draft.set_batch_mode(Field::Publisher, BatchMode::Clear, shared_value(&records, Field::Publisher));
    draft.edit_batch_text(Field::Series, "合集", shared_value(&records, Field::Series));
    assert!(draft.batch_dirty());
    assert!(!draft.fields_dirty());
    // 回到「不改」時打過的字保留，再選「設定」還在
    draft.set_batch_mode(Field::Series, BatchMode::Keep, shared_value(&records, Field::Series));
    assert_eq!(draft.batch_input(Field::Series, Shared::Multiple).text, "合集");
    draft.set_batch_mode(Field::Series, BatchMode::Set, shared_value(&records, Field::Series));
    let plan = meta_plan(&target, &draft).unwrap().unwrap();
    let tour: Vec<Column> = plan.books.first().unwrap().changes.iter().map(|change| change.column).collect::<Vec<_>>();
    // 山谷之歌原本是春演第 2 集：改系列名稱、集數保留；它沒有出版社，清空不變
    assert_eq!(tour, [Column::Series, Column::SeriesId]);
    let novel: Vec<(Column, Value)> =
        plan.books[1].changes.iter().map(|change| (change.column, change.new.clone())).collect();
    assert_eq!(
        novel,
        [(Column::Publisher, Value::Null), (Column::Series, text("合集")), (Column::SeriesId, text("合集"))]
    );
}

#[test]
fn batch_edit_with_a_store_book_is_refused_but_shelves_alone_are_not() {
    let library = library();
    let metadata = metadata();
    let selected = ids(&[NOVEL_EPUB, STORE_ID]);
    let target = Target { library: &library, metadata: &metadata, selected: &selected };
    let records = records(&target).unwrap();
    let mut draft = MetaDraft::default();
    draft.edit_batch_text(Field::Attribution, "某人", shared_value(&records, Field::Attribution));
    let problems = meta_plan(&target, &draft).unwrap_err();
    assert!(problems.iter().any(|problem| problem.contains("書城")), "{problems:?}");
}

#[test]
fn batch_fields_are_locked_only_when_a_store_book_is_selected() {
    let metadata = metadata();
    let pick = |content_ids: &[&str]| -> Vec<&BookRecord> {
        content_ids.iter().map(|content_id| &metadata.records[*content_id]).collect()
    };
    assert_eq!(batch_store_note(&pick(&[TOUR_PDF, NOVEL_EPUB])), None);
    assert_eq!(
        batch_store_note(&pick(&[NOVEL_EPUB, STORE_ID])).as_deref(),
        Some("選取中有 1 本書城書，書籍資料不能改（同步會蓋回）；書櫃仍可操作。")
    );
}

#[test]
fn read_actions_toggle_and_are_offered_only_when_they_change_something() {
    let metadata = metadata();
    let reading = &metadata.records[TOUR_PDF];
    let unread = &metadata.records[NOVEL_EPUB];
    let store = &metadata.records[STORE_ID];
    assert!(read_action_effective(reading, ReadAction::MarkRead));
    assert!(read_action_effective(reading, ReadAction::MarkUnread));
    assert!(read_action_effective(unread, ReadAction::MarkRead));
    assert!(!read_action_effective(unread, ReadAction::MarkUnread), "已經是未讀、沒有進度");
    assert!(!read_action_effective(store, ReadAction::MarkRead), "書城書不能改");
    let mut draft = MetaDraft::default();
    draft.toggle_read_action(ReadAction::MarkUnread, false);
    assert_eq!(draft.read_action, None, "沒有作用的動作不放進草稿");
    draft.toggle_read_action(ReadAction::MarkRead, true);
    assert_eq!(draft.read_action, Some(ReadAction::MarkRead));
    assert!(draft.read_action.is_some());
    assert!(!draft.fields_dirty());
    draft.toggle_read_action(ReadAction::MarkUnread, true);
    assert_eq!(draft.read_action, Some(ReadAction::MarkUnread), "換成另一個動作");
    let library = library();
    let selected = ids(&[TOUR_PDF]);
    let target = Target { library: &library, metadata: &metadata, selected: &selected };
    let plan = meta_plan(&target, &draft).unwrap().unwrap();
    assert!(changed(&plan).contains(&(Column::PercentRead, Value::Integer(0))));
    assert!(plan.warnings.iter().any(|warning| warning.contains("Kobo Utilities")));
    draft.toggle_read_action(ReadAction::MarkUnread, true);
    assert_eq!(draft.read_action, None, "再按一次取消");
    assert!(!draft.fields_dirty() && !draft.batch_dirty() && draft.read_action.is_none());
}

#[test]
fn isbn_field_is_labelled_as_identifier() {
    assert_eq!(field_label(Field::Isbn), "ISBN／識別碼");
    assert_eq!(field_label(Field::Attribution), "作者");
}
