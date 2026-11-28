//! 書庫側欄的書籍資料寫到畫面（`SidebarMeta`）：單本的「資訊」「閱讀」「檔案」分頁、多本的「批次編輯」分頁，
//! 以及草稿不能儲存的原因。

use super::{model, shared};
use crate::device::layout::relative_path;
use crate::edits::metadata::info::{file_info, reading_stats};
use crate::edits::metadata::record::BookRecord;
use crate::edits::metadata::{Field, ReadAction};
use crate::gui::shell::State;
use crate::gui::sidebar::Target;
use crate::gui::sidebar::meta::{
    BATCH_FIELDS, batch_store_note, field_label, isbn_note, meta_plan, read_action_effective, records, shared_value,
};
use crate::gui::ui::{BatchField, FigureItem, MetaChanged, ReadActionItem, SidebarMeta};

/// 動作、按鈕文字、沒有作用時的狀態說明
const READ_ACTIONS: [(ReadAction, &str, &str); 2] =
    [(ReadAction::MarkRead, "標為已讀", "已讀"), (ReadAction::MarkUnread, "標為未讀", "未讀、沒有進度")];

fn figure(label: &str, value: &str) -> FigureItem {
    FigureItem { label: shared(label), value: shared(value) }
}

pub fn refresh_meta(state: &State, targets: &[String], globals: &SidebarMeta<'_>) {
    let Some((_, library)) = &state.library else { return globals.set_problems(model(Vec::new())) };
    let target = Target { library, metadata: &state.metadata, selected: targets };
    let draft = &state.draft;
    let problems = meta_plan(&target, &draft.meta).err().unwrap_or_default();
    globals.set_problems(model(problems.iter().map(|problem| shared(problem)).collect()));
    let Ok(records) = records(&target) else { return };
    match records.as_slice() {
        [] => {}
        [record] => {
            refresh_info(state, record, globals);
            refresh_reading(state, record, globals);
            refresh_file(record, globals);
        }
        _ => refresh_batch(state, &records, globals),
    }
}

fn refresh_info(state: &State, record: &BookRecord, globals: &SidebarMeta<'_>) {
    let draft = &state.draft.meta;
    globals.set_editable(relative_path(&record.content_id).is_some());
    let text = |field: Field| shared(&draft.field_text(record, field));
    globals.set_title(text(Field::Title));
    globals.set_author(text(Field::Attribution));
    globals.set_publisher(text(Field::Publisher));
    globals.set_language(text(Field::Language));
    globals.set_isbn(text(Field::Isbn));
    globals.set_series(text(Field::Series));
    globals.set_series_number(text(Field::SeriesNumber));
    globals.set_description(text(Field::Description));
    globals.set_changed(MetaChanged {
        title: draft.field_changed(Field::Title),
        author: draft.field_changed(Field::Attribution),
        publisher: draft.field_changed(Field::Publisher),
        language: draft.field_changed(Field::Language),
        isbn: draft.field_changed(Field::Isbn),
        series: draft.field_changed(Field::Series),
        series_number: draft.field_changed(Field::SeriesNumber),
        description: draft.field_changed(Field::Description),
    });
    let isbn_untouched = !draft.field_changed(Field::Isbn);
    globals.set_isbn_note(shared(isbn_note(record).filter(|_| isbn_untouched).unwrap_or_default()));
}

/// 已放進草稿的動作，或按鈕停用的原因
fn read_hint(state: &State, record: &BookRecord) -> String {
    if let Some((_, label, _)) = READ_ACTIONS.iter().find(|(action, ..)| state.draft.meta.read_action == Some(*action))
    {
        return format!("按「儲存」預覽後{label}。");
    }
    if relative_path(&record.content_id).is_none() {
        return "Kobo 書城的書不能改閱讀狀態（同步會蓋回）。".to_owned();
    }
    READ_ACTIONS
        .iter()
        .filter(|(action, ..)| !read_action_effective(record, *action))
        .map(|(_, label, already)| format!("已經是{already}，「{label}」沒有作用"))
        .collect::<Vec<_>>()
        .join("；")
}

fn refresh_reading(state: &State, record: &BookRecord, globals: &SidebarMeta<'_>) {
    let reading = reading_stats(record);
    globals.set_status(shared(&format!("{} {}%", reading.status, reading.percent)));
    globals.set_reading_stats(model(vec![
        figure("累計時間", &reading.time_spent),
        figure("最後閱讀", &reading.last_read),
        figure("最後讀完", &reading.last_finished),
        figure("開始次數", &reading.times_started.to_string()),
        figure("預估剩餘", &reading.rest_of_book),
    ]));
    globals.set_read_actions(model(
        READ_ACTIONS
            .iter()
            .map(|(action, label, _)| ReadActionItem {
                label: shared(label),
                enabled: read_action_effective(record, *action),
                chosen: state.draft.meta.read_action == Some(*action),
            })
            .collect(),
    ));
    globals.set_read_hint(shared(&read_hint(state, record)));
}

fn refresh_file(record: &BookRecord, globals: &SidebarMeta<'_>) {
    let file = file_info(record);
    globals.set_file_rows(model(vec![
        figure("路徑", file.path.as_deref().unwrap_or("（書城的書沒有檔案）")),
        figure("格式", file.format),
        figure("大小", &file.size),
        figure("建立日期", &file.date_created),
    ]));
    globals.set_source_rows(model(vec![
        figure("來源", file.origin.label()),
        figure("已下載", if file.downloaded { "是" } else { "否" }),
    ]));
}

fn refresh_batch(state: &State, records: &[&BookRecord], globals: &SidebarMeta<'_>) {
    let mut fields = BATCH_FIELDS.iter().map(|field| {
        let input = state.draft.meta.batch_input(*field, shared_value(records, *field));
        let item = BatchField {
            key: shared(field.key()),
            label: shared(field_label(*field)),
            mode: input.mode.index(),
            current: shared(input.current.shown()),
            changed: input.changed(),
        };
        (item, shared(&input.text))
    });
    // 依 BATCH_FIELDS 的順序：作者、出版社、語言、系列
    if let (Some(author), Some(publisher), Some(language), Some(series)) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    {
        globals.set_batch_author(author.0);
        globals.set_batch_author_text(author.1);
        globals.set_batch_publisher(publisher.0);
        globals.set_batch_publisher_text(publisher.1);
        globals.set_batch_language(language.0);
        globals.set_batch_language_text(language.1);
        globals.set_batch_series(series.0);
        globals.set_batch_series_text(series.1);
    }
    let note = batch_store_note(records);
    globals.set_batch_locked(note.is_some());
    globals.set_batch_note(shared(&note.unwrap_or_default()));
}
