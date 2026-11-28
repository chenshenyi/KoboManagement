//! 改書籍資料（CLI 與視窗共用）：標題、作者、出版社、簡介、語言、ISBN、系列，以及「標為已讀／未讀」兩個動作。
//!
//! - 書城書全部唯讀（同步會蓋回）。
//! - 改作者時，書那一列與作者欄有值的章節列在同一個交易裡一起改。
//! - 改標題／作者時，`titleKana`／`attributionKana` 有值就一併清空（舊的讀音不再對應），預覽會標出來。
//! - 系列四欄（`Series`、`SeriesID`、`SeriesNumber`、`SeriesNumberFloat`）一起寫；清除＝前三欄 NULL、`SeriesNumberFloat` 0.0
//!   （跟 Kobo 匯入沒有系列的書一樣）。`SeriesID` 沿用書庫裡同名系列已有的 ID，沒有就用系列名稱（同 Kobo Utilities）。
//! - 已讀／未讀照 Kobo Utilities 的「設定閱讀狀態」改欄位組（見 [`ReadAction`]），不提供任意改進度，不碰 `Event`。
//! - 多本一起改時只能改作者、出版社、語言、系列（不含集數）。
//!
//! 一次儲存＝一個交易、全有或全無，經 `write_database`；交易內再確認每個要改的欄位還是預覽時的值，被改過就整批不寫。
//! 系列與已讀／未讀的寫法沒有在真機上驗證過，預覽會附上照 Kobo Utilities 寫法的提醒。

pub mod checks;
pub mod info;
pub mod record;
#[cfg(test)]
mod tests;
pub mod writing;

use std::collections::{BTreeMap, HashSet};

use rusqlite::types::Value;

use crate::device::layout::relative_path;
use crate::device::library::{KOBO_FALSE, READ_STATUS_FINISHED, READ_STATUS_UNREAD};
use record::{BookRecord, Column, display_value};

/// 欄位的三種狀態：不改、設為某值、清空
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum FieldEdit {
    #[default]
    Keep,
    Set(String),
    Clear,
}

/// 系列：`number` 是 None 時保留各本原本的集數（多本一起設定系列時）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SeriesEdit {
    #[default]
    Keep,
    Set {
        name: String,
        number: Option<String>,
    },
    Clear,
}

/// 照 Kobo Utilities（設定閱讀狀態；標為未讀時連同「重設位置」）改的欄位組，只改書那一列
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadAction {
    /// `ReadStatus` 2、`FirstTimeReading` false；進度與閱讀位置保留
    MarkRead,
    /// `ReadStatus` 0、`___PercentRead` 0、`DateLastRead` 與 `ChapterIDBookmarked` 清空、`FirstTimeReading` true
    MarkUnread,
}

impl ReadAction {
    fn targets(self) -> Vec<(Column, Value)> {
        match self {
            Self::MarkRead => vec![
                (Column::ReadStatus, Value::Integer(READ_STATUS_FINISHED)),
                (Column::FirstTimeReading, Value::Text(KOBO_FALSE.to_owned())),
            ],
            Self::MarkUnread => vec![
                (Column::ReadStatus, Value::Integer(READ_STATUS_UNREAD)),
                (Column::PercentRead, Value::Integer(0)),
                (Column::DateLastRead, Value::Null),
                (Column::ChapterIdBookmarked, Value::Null),
                (Column::FirstTimeReading, Value::Text(KOBO_TRUE.to_owned())),
            ],
        }
    }
}

/// KoboReader.sqlite 以文字存布林值
const KOBO_TRUE: &str = "true";

/// 使用者看得到、可以指定的欄位（CLI 的 `--expect` 也用這些名稱）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Title,
    Attribution,
    Publisher,
    Description,
    Language,
    Isbn,
    Series,
    SeriesNumber,
}

impl Field {
    const ALL: [Self; 8] = [
        Self::Title,
        Self::Attribution,
        Self::Publisher,
        Self::Description,
        Self::Language,
        Self::Isbn,
        Self::Series,
        Self::SeriesNumber,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Attribution => "author",
            Self::Publisher => "publisher",
            Self::Description => "description",
            Self::Language => "language",
            Self::Isbn => "isbn",
            Self::Series => "series",
            Self::SeriesNumber => "series-number",
        }
    }

    pub const fn column(self) -> Column {
        match self {
            Self::Title => Column::Title,
            Self::Attribution => Column::Attribution,
            Self::Publisher => Column::Publisher,
            Self::Description => Column::Description,
            Self::Language => Column::Language,
            Self::Isbn => Column::Isbn,
            Self::Series => Column::Series,
            Self::SeriesNumber => Column::SeriesNumber,
        }
    }

    pub fn from_key(key: &str) -> Result<Self, String> {
        Self::ALL.into_iter().find(|field| field.key() == key).ok_or_else(|| {
            let keys: Vec<&str> = Self::ALL.iter().map(|field| field.key()).collect();
            format!("不認得的欄位「{key}」（可用：{}）", keys.join("、"))
        })
    }
}

/// 預期的目前值（`--expect 欄位=值`）：不符就當成過期，整批不寫。空字串代表空的（NULL 或空字串）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expectation {
    pub field: Field,
    pub value: String,
}

impl Expectation {
    /// 解析 `欄位=值`
    pub fn parse(raw: &str) -> Result<Self, String> {
        let (key, value) = raw.split_once('=').ok_or_else(|| format!("「{raw}」要寫成 欄位=目前的值"))?;
        Ok(Self { field: Field::from_key(key.trim())?, value: value.to_owned() })
    }
}

/// 一次要做的改動；`Default` 是什麼都不改
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetaEdit {
    pub title: FieldEdit,
    pub attribution: FieldEdit,
    pub publisher: FieldEdit,
    pub description: FieldEdit,
    pub language: FieldEdit,
    pub isbn: FieldEdit,
    pub series: SeriesEdit,
    pub read_action: Option<ReadAction>,
}

fn normalize_field(edit: &FieldEdit, check: impl Fn(&str) -> Result<String, String>) -> Result<FieldEdit, String> {
    match edit {
        FieldEdit::Set(raw) if raw.trim().is_empty() => Ok(FieldEdit::Clear),
        FieldEdit::Set(raw) => check(raw).map(FieldEdit::Set),
        FieldEdit::Keep | FieldEdit::Clear => Ok(edit.clone()),
    }
}

impl MetaEdit {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// 檢查格式並正規化（去前後空白、語言代碼大小寫、ISBN 去連字號、集數最短寫法）；
    /// 設為空字串等於清空。標題不能清空、系列名稱不能是空的。全部問題一次列出
    pub fn validated(&self) -> Result<Self, Vec<String>> {
        let mut problems = Vec::new();
        let mut keep_ok = |result: Result<FieldEdit, String>| {
            result.unwrap_or_else(|problem| {
                problems.push(problem);
                FieldEdit::Keep
            })
        };
        let title = keep_ok(normalize_field(&self.title, |raw| checks::single_line("標題", raw)));
        let attribution = keep_ok(normalize_field(&self.attribution, |raw| checks::single_line("作者", raw)));
        let publisher = keep_ok(normalize_field(&self.publisher, |raw| checks::single_line("出版社", raw)));
        let description = keep_ok(normalize_field(&self.description, |raw| checks::multi_line("簡介", raw)));
        let language = keep_ok(normalize_field(&self.language, checks::language));
        let isbn = keep_ok(normalize_field(&self.isbn, checks::isbn));
        if title == FieldEdit::Clear {
            problems.push("標題不能清空".to_owned());
        }
        let series = match &self.series {
            SeriesEdit::Set { name, number } => {
                let name = checks::single_line("系列名稱", name).and_then(|name| {
                    if name.is_empty() {
                        Err("系列名稱不能是空的（要移除系列請用清空）".to_owned())
                    } else {
                        Ok(name)
                    }
                });
                let number = number.as_deref().map(checks::series_number).transpose();
                match (name, number) {
                    (Ok(name), Ok(number)) => SeriesEdit::Set { name, number: number.map(|(text, _)| text) },
                    (name, number) => {
                        problems.extend(name.err().into_iter().chain(number.err()));
                        SeriesEdit::Keep
                    }
                }
            }
            SeriesEdit::Keep | SeriesEdit::Clear => self.series.clone(),
        };
        let edit =
            Self { title, attribution, publisher, description, language, isbn, series, read_action: self.read_action };
        if problems.is_empty() { Ok(edit) } else { Err(problems) }
    }

    /// 只能一次改一本的欄位（多選時不能改）
    fn single_book_fields(&self) -> Vec<&'static str> {
        let mut fields = Vec::new();
        for (edit, column) in
            [(&self.title, Column::Title), (&self.description, Column::Description), (&self.isbn, Column::Isbn)]
        {
            if *edit != FieldEdit::Keep {
                fields.push(column.label());
            }
        }
        if matches!(self.series, SeriesEdit::Set { number: Some(_), .. }) {
            fields.push(Column::SeriesNumber.label());
        }
        fields
    }
}

/// 一個欄位的舊值 → 新值
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnChange {
    pub column: Column,
    pub old: Value,
    pub new: Value,
    /// 補充說明（例：改標題時一併清空、連同章節列）
    pub note: Option<String>,
}

/// 一本書的改動；`changes` 是空的代表這本不變
#[derive(Debug, Clone, PartialEq)]
pub struct BookChange {
    pub content_id: String,
    pub name: String,
    pub changes: Vec<ColumnChange>,
    /// 改作者時一起改的章節列數
    pub chapters: i64,
}

impl BookChange {
    pub fn label(&self) -> &str {
        relative_path(&self.content_id).unwrap_or(&self.content_id)
    }

    pub fn new_value(&self, column: Column) -> Option<&Value> {
        self.changes.iter().find(|change| change.column == column).map(|change| &change.new)
    }
}

/// 計畫：每本書（依選取順序）、擋住寫入的問題、提醒（不擋）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetaPlan {
    pub books: Vec<BookChange>,
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
}

impl MetaPlan {
    pub fn changed_books(&self) -> impl Iterator<Item = &BookChange> {
        self.books.iter().filter(|book| !book.changes.is_empty())
    }

    pub fn has_changes(&self) -> bool {
        self.changed_books().next().is_some()
    }
}

const STORE_REFUSED: &str = "是 Kobo 書城的書，書籍資料會被同步蓋回，不能改";
const KANA_NOTE: &str = "改標題時一併清空，舊的讀音不再對應";
const ATTRIBUTION_KANA_NOTE: &str = "改作者時一併清空，舊的讀音不再對應";
pub const SERIES_NOTICE: &str = "系列的四個欄位照 Kobo Utilities 的寫法改。";
pub const READ_NOTICE: &str = "已讀／未讀照 Kobo Utilities 改的欄位組；\
                                Kobo 連網同步時可能改回伺服器上的閱讀狀態。";

/// NULL 與空字串都算空的；其他照值比
fn same_value(old: &Value, new: &Value) -> bool {
    let empty = |value: &Value| matches!(value, Value::Null) || matches!(value, Value::Text(text) if text.is_empty());
    (empty(old) && empty(new)) || old == new
}

fn field_target(edit: &FieldEdit) -> Option<Value> {
    match edit {
        FieldEdit::Keep => None,
        FieldEdit::Set(text) => Some(Value::Text(text.clone())),
        FieldEdit::Clear => Some(Value::Null),
    }
}

fn series_targets(
    record: &BookRecord,
    edit: &SeriesEdit,
    series_ids: &BTreeMap<String, String>,
) -> Vec<(Column, Value)> {
    match edit {
        SeriesEdit::Keep => Vec::new(),
        SeriesEdit::Clear => vec![
            (Column::Series, Value::Null),
            (Column::SeriesId, Value::Null),
            (Column::SeriesNumber, Value::Null),
            (Column::SeriesNumberFloat, Value::Real(0.0)),
        ],
        SeriesEdit::Set { name, number } => {
            let own_id = Some(record.text(Column::SeriesId))
                .filter(|series_id| !series_id.is_empty() && record.text(Column::Series) == name);
            let series_id = own_id.or_else(|| series_ids.get(name).map(String::as_str)).unwrap_or(name);
            let mut targets = vec![
                (Column::Series, Value::Text(name.clone())),
                (Column::SeriesId, Value::Text(series_id.to_owned())),
            ];
            if let Some((text, float)) = number.as_deref().and_then(|number| checks::series_number(number).ok()) {
                targets.push((Column::SeriesNumber, Value::Text(text)));
                targets.push((Column::SeriesNumberFloat, Value::Real(float)));
            }
            targets
        }
    }
}

fn book_change(record: &BookRecord, edit: &MetaEdit, series_ids: &BTreeMap<String, String>) -> BookChange {
    let field_targets = [
        (Column::Title, &edit.title),
        (Column::Attribution, &edit.attribution),
        (Column::Publisher, &edit.publisher),
        (Column::Description, &edit.description),
        (Column::Language, &edit.language),
        (Column::Isbn, &edit.isbn),
    ]
    .into_iter()
    .filter_map(|(column, field)| field_target(field).map(|value| (column, value)));
    let targets = field_targets.chain(series_targets(record, &edit.series, series_ids));
    let mut changes: Vec<ColumnChange> = targets
        .chain(edit.read_action.map_or_default(ReadAction::targets))
        .filter(|(column, new)| !same_value(record.value(*column), new))
        .map(|(column, new)| ColumnChange { column, old: record.value(column).clone(), new, note: None })
        .collect();
    let is_changed = |column: Column| changes.iter().any(|change| change.column == column);
    let (title_changed, attribution_changed) = (is_changed(Column::Title), is_changed(Column::Attribution));
    let chapters = if attribution_changed { record.chapters_with_attribution } else { 0 };
    for change in changes.iter_mut().filter(|change| change.column == Column::Attribution && chapters > 0) {
        change.note = Some(format!("連同 {chapters} 個章節列"));
    }
    for (kana, trigger, note) in [
        (Column::TitleKana, title_changed, KANA_NOTE),
        (Column::AttributionKana, attribution_changed, ATTRIBUTION_KANA_NOTE),
    ] {
        if trigger && !record.text(kana).is_empty() {
            changes.push(ColumnChange {
                column: kana,
                old: record.value(kana).clone(),
                new: Value::Null,
                note: Some(note.to_owned()),
            });
        }
    }
    BookChange { content_id: record.content_id.clone(), name: record.name().to_owned(), changes, chapters }
}

fn expectation_problem(record: &BookRecord, expectation: &Expectation) -> Option<String> {
    let current = display_value(record.value(expectation.field.column())).unwrap_or_default();
    (current != expectation.value).then(|| {
        format!(
            "「{}」的{}目前是「{current}」，不是指定的「{}」：已過期（預覽之後被改過）",
            record.name(),
            expectation.field.column().label(),
            expectation.value
        )
    })
}

/// 對選好的書（依順序）套用改動。`series_ids` 是 [`record::query_series_ids`] 的結果。
/// 格式不對、書城書、重複列出、多本時改了只能改一本的欄位、`expectations` 不符都記成問題（全有或全無）
pub fn plan_metadata(
    records: &[&BookRecord],
    edit: &MetaEdit,
    series_ids: &BTreeMap<String, String>,
    expectations: &[Expectation],
) -> MetaPlan {
    let (edit, mut problems) = match edit.validated() {
        Ok(edit) => (edit, Vec::new()),
        Err(problems) => (MetaEdit::default(), problems),
    };
    if records.is_empty() {
        problems.push("沒有選書".to_owned());
    }
    let single_only = edit.single_book_fields();
    if records.len() > 1 && !single_only.is_empty() {
        problems.push(format!(
            "{}只能一次改一本（多本一起改時只能改作者、出版社、語言、系列；設定系列時集數留空會保留各本原本的集數）",
            single_only.join("、")
        ));
    }
    let mut seen = HashSet::new();
    let mut books = Vec::new();
    for record in records {
        if !seen.insert(record.content_id.as_str()) {
            problems.push(format!("「{}」重複列出", record.name()));
            continue;
        }
        if relative_path(&record.content_id).is_none() {
            problems.push(format!("「{}」{STORE_REFUSED}", record.name()));
            continue;
        }
        problems.extend(expectations.iter().filter_map(|expectation| expectation_problem(record, expectation)));
        books.push(book_change(record, &edit, series_ids));
    }
    let mut warnings = Vec::new();
    if edit.series != SeriesEdit::Keep {
        warnings.push(SERIES_NOTICE.to_owned());
    }
    if edit.read_action.is_some() {
        warnings.push(READ_NOTICE.to_owned());
    }
    MetaPlan { books, problems, warnings }
}
