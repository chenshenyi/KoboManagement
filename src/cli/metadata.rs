//! edit-meta、mark-read、mark-unread：改書籍資料與已讀／未讀（預設 dry-run，全有或全無）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use clap::{Args as ClapArgs, ValueEnum};

use super::commands::{DRY_RUN_NOTICE, WRITTEN_NOTICE, print_line, print_lines};
use super::{ApplyOption, VolumeOption};
use crate::device::database::backup_notice;
use crate::device::library::{Library, open_library};
use crate::edits::lookup::find_book;
use crate::edits::metadata::info::{info_lines, read_records};
use crate::edits::metadata::record::BookRecord;
use crate::edits::metadata::writing::{apply_metadata, metadata_lines, problems_message};
use crate::edits::metadata::{Expectation, FieldEdit, MetaEdit, ReadAction, SeriesEdit, plan_metadata};
use crate::problem::{Outcome, Problem};

const NOTHING_TO_CHANGE: &str = "書籍資料已是指定的值，沒有需要變更的項目。";

/// `--clear` 可以清空的欄位
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ClearTarget {
    Author,
    Publisher,
    Description,
    Language,
    Isbn,
    /// 系列、系列 ID、集數一起清空
    Series,
}

#[derive(Debug, ClapArgs)]
pub struct EditMetaOptions {
    #[command(flatten)]
    volume: VolumeOption,
    #[command(flatten)]
    apply: ApplyOption,
    /// 要改的書：檔名、路徑或目前標題；多本時只能改作者、出版社、語言、系列（不含集數）
    #[arg(required = true)]
    books: Vec<String>,
    /// 標題（不能清空）
    #[arg(long)]
    title: Option<String>,
    /// 作者（作者欄有值的章節列一起改）
    #[arg(long)]
    author: Option<String>,
    #[arg(long)]
    publisher: Option<String>,
    /// 簡介（可以多行）
    #[arg(long)]
    description: Option<String>,
    /// 語言代碼，例：zh、zh-TW、en、ja
    #[arg(long)]
    language: Option<String>,
    /// ISBN-10 或 ISBN-13（檢查檢查碼，存成不含連字號）
    #[arg(long)]
    isbn: Option<String>,
    /// 系列名稱
    #[arg(long)]
    series: Option<String>,
    /// 搭配 --series：集數（0 以上的數字，例：1、1.5）；沒帶就保留原本的集數
    #[arg(long, requires = "series")]
    series_number: Option<String>,
    /// 清空欄位（可重複），例：--clear publisher --clear series
    #[arg(long, value_enum, value_name = "欄位")]
    clear: Vec<ClearTarget>,
    /// 只在目前的值是這個時才改（可重複；欄位：title、author、publisher、description、language、isbn、series、series-number）
    #[arg(long, value_name = "欄位=值")]
    expect: Vec<String>,
}

#[derive(Debug, ClapArgs)]
pub struct MarkOptions {
    #[command(flatten)]
    volume: VolumeOption,
    #[command(flatten)]
    apply: ApplyOption,
    /// 要標記的書：檔名、路徑或目前標題
    #[arg(required = true)]
    books: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaArgs {
    pub volume: PathBuf,
    pub books: Vec<String>,
    pub edit: MetaEdit,
    pub expectations: Vec<Expectation>,
    pub apply: bool,
}

/// 同一個欄位同時設值又清空是用法錯誤
fn field(value: Option<String>, clear: bool, option: &str) -> Result<FieldEdit, String> {
    match (value, clear) {
        (Some(_), true) => Err(format!("--{option} 跟 --clear {option} 不能同時用")),
        (Some(value), false) => Ok(FieldEdit::Set(value)),
        (None, true) => Ok(FieldEdit::Clear),
        (None, false) => Ok(FieldEdit::Keep),
    }
}

impl EditMetaOptions {
    /// 格式不對（語言代碼、ISBN、集數、控制字元…）是用法錯誤，一次列出
    pub fn convert(self) -> Result<MetaArgs, String> {
        let clears = |target: ClearTarget| self.clear.contains(&target);
        let series = match field(self.series, clears(ClearTarget::Series), "series")? {
            FieldEdit::Set(name) => SeriesEdit::Set { name, number: self.series_number },
            FieldEdit::Clear => SeriesEdit::Clear,
            FieldEdit::Keep => SeriesEdit::Keep,
        };
        let edit = MetaEdit {
            title: self.title.map_or(FieldEdit::Keep, FieldEdit::Set),
            attribution: field(self.author, clears(ClearTarget::Author), "author")?,
            publisher: field(self.publisher, clears(ClearTarget::Publisher), "publisher")?,
            description: field(self.description, clears(ClearTarget::Description), "description")?,
            language: field(self.language, clears(ClearTarget::Language), "language")?,
            isbn: field(self.isbn, clears(ClearTarget::Isbn), "isbn")?,
            series,
            read_action: None,
        };
        if edit.is_empty() {
            return Err("沒有指定要改的欄位（例：--author 作者、--clear publisher、--series 系列）".to_owned());
        }
        let edit = edit.validated().map_err(|problems| problems.join("\n"))?;
        let expectations = self.expect.iter().map(|raw| Expectation::parse(raw)).collect::<Result<Vec<_>, _>>()?;
        Ok(MetaArgs { volume: self.volume.volume, books: self.books, edit, expectations, apply: self.apply.apply })
    }
}

impl MarkOptions {
    pub fn convert(self, action: ReadAction) -> MetaArgs {
        MetaArgs {
            volume: self.volume.volume,
            books: self.books,
            edit: MetaEdit { read_action: Some(action), ..MetaEdit::default() },
            expectations: Vec::new(),
            apply: self.apply.apply,
        }
    }
}

/// 依序找書（書城書也找得到，由計畫拒絕並說明原因）；找不到、對到多本記成問題
fn select<'a>(library: &Library, records: &'a [BookRecord], queries: &[String]) -> (Vec<&'a BookRecord>, Vec<String>) {
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    for query in queries {
        match find_book(library, query, true) {
            Err(error) => problems.push(error),
            Ok(book) if !seen.insert(book.content_id.clone()) => problems.push(format!("「{}」重複列出", query.trim())),
            Ok(book) => match records.iter().find(|record| record.content_id == book.content_id) {
                Some(record) => selected.push(record),
                None => problems.push(format!("讀不到「{}」的書籍資料", book.title)),
            },
        }
    }
    (selected, problems)
}

pub fn run(args: &MetaArgs) -> Outcome {
    let MetaArgs { volume, books, edit, expectations, apply } = args;
    let (database, library) = open_library(volume)?;
    let (records, series_ids) = read_records(&database)?;
    let (selected, mut problems) = select(&library, &records, books);
    let mut plan = plan_metadata(&selected, edit, &series_ids, expectations);
    problems.append(&mut plan.problems);
    plan.problems = problems;
    if !plan.problems.is_empty() {
        // 失敗時 stdout 不印動作；預覽跟問題一起放進錯誤訊息
        let preview = metadata_lines(&plan, false).join("\n");
        return Err(Problem::Fatal(format!("{}\n\n{preview}", problems_message(&plan.problems))));
    }
    if !plan.has_changes() {
        print_lines(&metadata_lines(&plan, false));
        print_line(NOTHING_TO_CHANGE);
        return Ok(());
    }
    if !apply {
        print_lines(&metadata_lines(&plan, false));
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let backup = apply_metadata(&database, &plan)?;
    print_lines(&metadata_lines(&plan, true));
    print_line(format!("{}\n{WRITTEN_NOTICE}", backup_notice(&backup)));
    Ok(())
}

/// 只讀不寫：列出一本書的書籍資料、閱讀統計與檔案資訊（書城書也可以）
pub fn book_info(volume: &Path, query: &str) -> Outcome {
    let (database, library) = open_library(volume)?;
    let (records, _) = read_records(&database)?;
    let book = find_book(&library, query, true).map_err(Problem::Fatal)?;
    let record = records
        .iter()
        .find(|record| record.content_id == book.content_id)
        .ok_or_else(|| Problem::Fatal(format!("讀不到「{}」的書籍資料", book.title)))?;
    print_lines(&info_lines(record));
    Ok(())
}
