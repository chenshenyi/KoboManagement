//! 側欄的書籍資料草稿：單本「資訊」分頁的輸入框、「閱讀」分頁的已讀／未讀動作、多本「批次編輯」分頁每欄的
//! 「不改／設定／清空」，以及把草稿轉成跟 CLI 相同的 [`MetaEdit`]、[`plan_metadata`]。
//!
//! 只送出使用者真的改過的欄位：沒動過的欄位是 `Keep`，格式檢查（ISBN、語言）只套用在被改的新值上，
//! 所以 Kobo 上原本就不合格式的值（例：側載 epub 的 ISBN 欄放的是識別碼）照原樣顯示、不擋住其他欄位。

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use super::Target;
use crate::device::layout::relative_path;
use crate::edits::metadata::checks::isbn;
use crate::edits::metadata::record::{BookRecord, display_value};
use crate::edits::metadata::{Field, FieldEdit, MetaEdit, MetaPlan, ReadAction, SeriesEdit, plan_metadata};

/// 側欄用的書籍資料（跟書庫一起讀）：`ContentID` → 書那一列、系列名稱 → `SeriesID`
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metadata {
    pub records: BTreeMap<String, BookRecord>,
    pub series_ids: BTreeMap<String, String>,
    /// 表格的「大小」欄：Kobo 上實際檔案的大小（`gui::table::details::file_sizes`）
    pub file_sizes: BTreeMap<String, u64>,
}

impl Metadata {
    pub fn new(records: Vec<BookRecord>, series_ids: BTreeMap<String, String>) -> Self {
        Self {
            records: records.into_iter().map(|record| (record.content_id.clone(), record)).collect(),
            series_ids,
            file_sizes: BTreeMap::new(),
        }
    }
}

/// 多本一起改時可以改的欄位（同 `plan_metadata` 的限制；系列不含集數）
pub const BATCH_FIELDS: [Field; 4] = [Field::Attribution, Field::Publisher, Field::Language, Field::Series];

const ISBN_LABEL: &str = "ISBN／識別碼";
const MULTIPLE: &str = "（多個值）";
const EMPTY: &str = "（空）";
const NUMBER_WITHOUT_SERIES: &str = "要先填系列名稱才能設定集數";
const NUMBER_ONLY_CLEARED: &str = "集數不能單獨清空（要移除系列請把系列名稱清空）";
const RECORDS_MISSING: &str = "書籍資料跟書單對不上，請按「重新讀取」";

/// 畫面上的欄位名稱：ISBN 欄在側載書常放的是 epub 的識別碼，寫成「ISBN／識別碼」
pub const fn field_label(field: Field) -> &'static str {
    match field {
        Field::Isbn => ISBN_LABEL,
        Field::Title
        | Field::Attribution
        | Field::Publisher
        | Field::Description
        | Field::Language
        | Field::Series
        | Field::SeriesNumber => field.column().label(),
    }
}

/// 單本的輸入框：`original` 是 Kobo 上的值，`text` 是輸入框裡的字（打字到一半的空白原樣保留）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInput {
    pub original: String,
    pub text: String,
}

impl FieldInput {
    /// 前後空白不算（寫入時會去掉）
    pub fn changed(&self) -> bool {
        self.text.trim() != self.original.trim()
    }
}

/// 多本每欄的三種狀態
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BatchMode {
    #[default]
    Keep,
    Set,
    Clear,
}

impl BatchMode {
    /// 畫面上的編號（0 不改、1 設定、2 清空）
    pub const fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Set,
            2 => Self::Clear,
            _ => Self::Keep,
        }
    }

    pub const fn index(self) -> i32 {
        match self {
            Self::Keep => 0,
            Self::Set => 1,
            Self::Clear => 2,
        }
    }
}

/// 已選的書在某一欄的值：都一樣（含都空的），或不同（多個值）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shared {
    Same(String),
    Multiple,
}

impl Shared {
    /// 畫面上「不改」時顯示的目前值
    pub fn shown(&self) -> &str {
        match self {
            Self::Same(value) if value.is_empty() => EMPTY,
            Self::Same(value) => value,
            Self::Multiple => MULTIPLE,
        }
    }
}

/// 多本的一欄：選「設定」還沒打字時不算修改（不會被當成清空）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchInput {
    pub mode: BatchMode,
    pub text: String,
    pub current: Shared,
}

impl BatchInput {
    /// 跟 Kobo 上不同：設定成跟每本都一樣的值、清空本來就都空的欄，都不算
    pub fn changed(&self) -> bool {
        match self.mode {
            BatchMode::Keep => false,
            BatchMode::Set => {
                let text = self.text.trim();
                !text.is_empty() && self.current != Shared::Same(text.to_owned())
            }
            BatchMode::Clear => self.current != Shared::Same(String::new()),
        }
    }
}

/// 欄位在 Kobo 上的值（顯示用的文字；NULL 是空字串）
pub fn original_text(record: &BookRecord, field: Field) -> String {
    display_value(record.value(field.column())).unwrap_or_default()
}

/// 已選的書在這一欄的值（前後空白不算）
pub fn shared_value(records: &[&BookRecord], field: Field) -> Shared {
    let mut values = records.iter().map(|record| original_text(record, field).trim().to_owned());
    let first = values.next().unwrap_or_default();
    if values.all(|value| value == first) { Shared::Same(first) } else { Shared::Multiple }
}

/// Kobo 上的值不是 ISBN（多半是 epub 的識別碼）時的說明；只改別的欄位不會檢查它
pub fn isbn_note(record: &BookRecord) -> Option<&'static str> {
    let original = original_text(record, Field::Isbn);
    (!original.trim().is_empty() && isbn(&original).is_err())
        .then_some("目前的值不是 ISBN（例：epub 的識別碼），不改就照原樣保留")
}

/// 這個動作會不會改到這本書（已經是已讀時「標為已讀」沒有作用；書城書不能改）
pub fn read_action_effective(record: &BookRecord, action: ReadAction) -> bool {
    let edit = MetaEdit { read_action: Some(action), ..MetaEdit::default() };
    let plan = plan_metadata(&[record], &edit, &BTreeMap::new(), &[]);
    plan.problems.is_empty() && plan.has_changes()
}

/// 多選裡有書城書時，「批次編輯」分頁停用書籍資料欄位並說明原因（書城書的書籍資料會被同步蓋回）；書櫃照常
pub fn batch_store_note(records: &[&BookRecord]) -> Option<String> {
    let store = records.iter().filter(|record| relative_path(&record.content_id).is_none()).count();
    (store > 0).then(|| format!("選取中有 {store} 本書城書，書籍資料不能改（同步會蓋回）；書櫃仍可操作。"))
}

/// 書籍資料的草稿；選取一變就整份作廢，所以單本的輸入框與多本的批次欄位不會同時有值
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetaDraft {
    /// 單本「資訊」分頁動過的輸入框（原樣保留打的字，是否算修改看 [`FieldInput::changed`]）
    inputs: BTreeMap<Field, FieldInput>,
    /// 多本「批次編輯」分頁動過的欄位
    batch: BTreeMap<Field, BatchInput>,
    /// 單本「閱讀」分頁的已讀／未讀動作
    pub read_action: Option<ReadAction>,
}

impl MetaDraft {
    /// 單本的輸入框變了
    pub fn edit_field(&mut self, field: Field, original: &str, text: &str) {
        self.inputs.insert(field, FieldInput { original: original.to_owned(), text: text.to_owned() });
    }

    /// 單本輸入框裡的字：草稿裡的，或 Kobo 上的值
    pub fn field_text(&self, record: &BookRecord, field: Field) -> String {
        self.inputs.get(&field).map_or_else(|| original_text(record, field), |input| input.text.clone())
    }

    pub fn field_changed(&self, field: Field) -> bool {
        self.inputs.get(&field).is_some_and(FieldInput::changed)
    }

    /// 多本某一欄選了不改／設定／清空
    pub fn set_batch_mode(&mut self, field: Field, mode: BatchMode, current: Shared) {
        let text = self.batch.get(&field).map_or_else(String::new, |input| input.text.clone());
        self.batch.insert(field, BatchInput { mode, text, current });
    }

    /// 多本某一欄「設定」的字變了（打字就等於選了設定）
    pub fn edit_batch_text(&mut self, field: Field, text: &str, current: Shared) {
        self.batch.insert(field, BatchInput { mode: BatchMode::Set, text: text.to_owned(), current });
    }

    /// 多本某一欄的狀態：草稿裡的，或「不改」
    pub fn batch_input(&self, field: Field, current: Shared) -> BatchInput {
        match self.batch.get(&field) {
            Some(input) => BatchInput { current, ..input.clone() },
            None => BatchInput { mode: BatchMode::Keep, text: String::new(), current },
        }
    }

    /// 「標為已讀」「標為未讀」：再按一次取消；沒有作用的動作不放進草稿
    pub fn toggle_read_action(&mut self, action: ReadAction, effective: bool) {
        self.read_action = (self.read_action != Some(action) && effective).then_some(action);
    }

    pub fn fields_dirty(&self) -> bool {
        self.inputs.values().any(FieldInput::changed)
    }

    pub fn batch_dirty(&self) -> bool {
        self.batch.values().any(BatchInput::changed)
    }

    fn changed_text(&self, field: Field) -> Option<&str> {
        self.inputs.get(&field).filter(|input| input.changed()).map(|input| input.text.as_str())
    }

    /// 單本：改過的欄位設成輸入框的字（空的＝清空，由 `MetaEdit::validated` 處理），其他不改
    fn single_edit(&self, record: &BookRecord) -> Result<MetaEdit, Vec<String>> {
        let field =
            |field: Field| self.changed_text(field).map_or(FieldEdit::Keep, |text| FieldEdit::Set(text.to_owned()));
        Ok(MetaEdit {
            title: field(Field::Title),
            attribution: field(Field::Attribution),
            publisher: field(Field::Publisher),
            description: field(Field::Description),
            language: field(Field::Language),
            isbn: field(Field::Isbn),
            series: self.single_series(record)?,
            read_action: self.read_action,
        })
    }

    /// 單本的系列：系列名稱清空＝移除系列（四欄一起清）；集數空白時保留原本的集數，原本有集數就不能單獨清空
    fn single_series(&self, record: &BookRecord) -> Result<SeriesEdit, Vec<String>> {
        if !self.field_changed(Field::Series) && !self.field_changed(Field::SeriesNumber) {
            return Ok(SeriesEdit::Keep);
        }
        let name = self.field_text(record, Field::Series).trim().to_owned();
        let number = self.field_text(record, Field::SeriesNumber).trim().to_owned();
        if name.is_empty() {
            return if self.field_changed(Field::SeriesNumber) && !number.is_empty() {
                Err(vec![NUMBER_WITHOUT_SERIES.to_owned()])
            } else {
                Ok(SeriesEdit::Clear)
            };
        }
        if number.is_empty() && !original_text(record, Field::SeriesNumber).trim().is_empty() {
            return Err(vec![NUMBER_ONLY_CLEARED.to_owned()]);
        }
        Ok(SeriesEdit::Set { name, number: Some(number).filter(|number| !number.is_empty()) })
    }

    /// 多本：改過的欄位設定或清空；系列只改名稱，各本的集數保留
    fn batch_edit(&self) -> MetaEdit {
        let field = |field: Field| match self.batch.get(&field).filter(|input| input.changed()) {
            Some(BatchInput { mode: BatchMode::Set, text, .. }) => FieldEdit::Set(text.clone()),
            Some(BatchInput { mode: BatchMode::Clear, .. }) => FieldEdit::Clear,
            Some(BatchInput { mode: BatchMode::Keep, .. }) | None => FieldEdit::Keep,
        };
        let series = match field(Field::Series) {
            FieldEdit::Set(name) => SeriesEdit::Set { name, number: None },
            FieldEdit::Clear => SeriesEdit::Clear,
            FieldEdit::Keep => SeriesEdit::Keep,
        };
        MetaEdit {
            attribution: field(Field::Attribution),
            publisher: field(Field::Publisher),
            language: field(Field::Language),
            series,
            ..MetaEdit::default()
        }
    }
}

/// 已選的書的書籍資料（依選取順序）
pub fn records<'a>(target: &Target<'a>) -> Result<Vec<&'a BookRecord>, Vec<String>> {
    target
        .selected
        .iter()
        .map(|content_id| target.metadata.records.get(content_id))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| vec![RECORDS_MISSING.to_owned()])
}

/// 草稿要寫入的書籍資料（跟 CLI 相同的 `plan_metadata`）；沒有改書籍資料時是 None，有問題時回傳全部問題
pub fn meta_plan(target: &Target<'_>, draft: &MetaDraft) -> Result<Option<MetaPlan>, Vec<String>> {
    if !draft.fields_dirty() && !draft.batch_dirty() && draft.read_action.is_none() {
        return Ok(None);
    }
    let records = records(target)?;
    let edit = match records.as_slice() {
        [record] => draft.single_edit(record)?,
        _ => draft.batch_edit(),
    };
    if edit.is_empty() {
        return Ok(None);
    }
    let plan = plan_metadata(&records, &edit, &target.metadata.series_ids, &[]);
    if plan.problems.is_empty() { Ok(Some(plan)) } else { Err(plan.problems) }
}
