//! 標註與生字本的匯出格式（純函式）：Markdown、CSV（UTF-8、RFC 4180、CRLF）、Anki 的 TSV
//! （Anki 2.1.54 起認得的檔頭：tab 分隔、欄位是 HTML、第 3 欄是標籤）。存檔不能存到 Kobo、不覆寫既有檔（除非明確選擇）。
//!
//! CSV 是給試算表開的：存成檔案時開頭加 BOM（Excel 才認得是 UTF-8；印到 stdout 給程式接時不加），以 `=`、`+`、`-`、`@`、tab、CR 開頭的欄位前加單引號，
//! 開檔時才不會被當成公式執行（OWASP 的 CSV injection 建議）。批次改標題的對照表要讀回來，不走這兩條。

use std::fs;
use std::iter;
use std::path::Path;

use super::NoteItem;
use super::words::WordItem;
use crate::device::layout::on_device;
use crate::device::reading::markdown::{TIME_NOTE, annotation_lines, inline_text};
use crate::device::reading::{AnnotationKind, kobo_time};
use crate::edits::batch::table::csv_field;
use crate::problem::{Outcome, Problem};

const CSV_LINE_END: &str = "\r\n";
const BYTE_ORDER_MARK: &str = "\u{feff}";
/// 試算表會當成公式開頭的字元
const FORMULA_STARTS: [char; 6] = ['=', '+', '-', '@', '\t', '\r'];
const NOTE_HEADER: [&str; 9] = ["書名", "作者", "類型", "章節", "章節位置", "原文", "筆記", "建立時間", "ContentID"];
const WORD_HEADER: [&str; 5] = ["單字", "來源書", "字典", "加入時間", "ContentID"];
const ANKI_HEADER: [&str; 3] = ["#separator:tab", "#html:true", "#tags column:3"];
const ANKI_TAG: &str = "kobo";
const WORD_TAG: &str = "生字";
const NO_NOTES: &str = "沒有符合的書籤或標註。";
const NO_WORDS: &str = "沒有符合的生字。";
const FILE_EXISTS: &str = "檔案已經存在，為了不蓋掉它而拒絕；請換一個檔名，或加上 --overwrite 覆寫";

/// 匯出格式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Csv,
    Anki,
}

impl ExportFormat {
    pub const ALL: [Self; 3] = [Self::Markdown, Self::Csv, Self::Anki];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Csv => "CSV",
            Self::Anki => "Anki",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Csv => "csv",
            Self::Anki => "txt",
        }
    }

    /// 存檔視窗的檔案類型名稱
    pub const fn filter_name(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Csv => "CSV",
            Self::Anki => "Anki 匯入檔（tab 分隔）",
        }
    }
}

fn counts_line(items: &[&NoteItem]) -> String {
    let counts: Vec<String> = AnnotationKind::ALL
        .into_iter()
        .map(|kind| (kind, items.iter().filter(|item| item.annotation.kind == kind).count()))
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| format!("{} {count}", kind.label()))
        .collect();
    let detail = if counts.is_empty() { String::new() } else { format!("：{}", counts.join("、")) };
    format!("- 共 {} 則{detail}", items.len())
}

fn joined(lines: &[String], line_end: &str) -> String {
    let mut text = lines.join(line_end);
    text.push_str(line_end);
    text
}

/// 標註依書分組的 Markdown；`missing` 是讀不到時的說明
pub fn notes_markdown(items: &[&NoteItem], missing: Option<&str>) -> String {
    let mut lines = vec!["# Kobo 筆記".to_owned(), String::new(), counts_line(items), TIME_NOTE.to_owned()];
    if items.is_empty() {
        lines.extend([String::new(), missing.unwrap_or(NO_NOTES).to_owned()]);
    }
    let mut previous: Option<&str> = None;
    let mut index = 0;
    for item in items {
        if previous != Some(item.book_id.as_str()) {
            previous = Some(&item.book_id);
            index = 0;
            lines.extend([String::new(), format!("## {}", inline_text(&item.book_title)), String::new()]);
            if !item.author.trim().is_empty() {
                lines.extend([format!("- 作者：{}", inline_text(&item.author)), String::new()]);
            }
        }
        lines.extend(annotation_lines(index, &item.annotation));
        index += 1;
    }
    joined(&lines, "\n")
}

fn csv_text<const COLUMNS: usize>(header: [&str; COLUMNS], rows: impl Iterator<Item = [String; COLUMNS]>) -> String {
    csv_table(iter::once(header.map(str::to_owned)).chain(rows))
}

/// 每一列（第一列是標題）寫成 CSV：欄位照 RFC 4180 加引號、防公式（[`spreadsheet_safe`]）、CRLF 換行；
/// 書庫匯出（`gui::rows::export`）也用這個
pub fn csv_table<Row: AsRef<[String]>>(rows: impl Iterator<Item = Row>) -> String {
    let lines: Vec<String> = rows
        .map(|row| row.as_ref().iter().map(|field| csv_field(&spreadsheet_safe(field))).collect::<Vec<_>>().join(","))
        .collect();
    joined(&lines, CSV_LINE_END)
}

/// 以公式字元開頭的欄位前加單引號，試算表就當成文字
pub fn spreadsheet_safe(field: &str) -> String {
    if field.starts_with(FORMULA_STARTS) { format!("'{field}") } else { field.to_owned() }
}

pub fn notes_csv(items: &[&NoteItem]) -> String {
    csv_text(
        NOTE_HEADER,
        items.iter().map(|item| {
            let annotation = &item.annotation;
            [
                item.book_title.clone(),
                item.author.clone(),
                annotation.kind.label().to_owned(),
                annotation.chapter.clone(),
                annotation.chapter_percent.map_or_else(String::new, |percent| format!("{percent}%")),
                annotation.text.clone(),
                annotation.note.clone(),
                annotation.created.clone(),
                item.book_id.clone(),
            ]
        }),
    )
}

/// Anki 的欄位：HTML 跳脫，換行改成 `<br>`，tab 改成空白。開頭的 `#` 寫成 `&#35;`：Anki 的匯入把 `#` 開頭的行
/// 當成註解或檔頭（文件只寫了檔頭要在最上面，沒寫資料行怎麼處理），欄位是 HTML，`&#35;` 顯示出來還是 `#`
pub fn anki_field(text: &str) -> String {
    let escaped = text
        .trim()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace("\r\n", "\n")
        .replace(['\n', '\r'], "<br>")
        .replace('\t', " ");
    if let Some(rest) = escaped.strip_prefix('#') {
        return format!("&#35;{rest}");
    }
    escaped
}

/// 標籤用空白分隔，標籤裡的空白改成底線
fn anki_tags(tags: &[&str]) -> String {
    tags.iter().map(|tag| tag.split_whitespace().collect::<Vec<_>>().join("_")).collect::<Vec<_>>().join(" ")
}

fn anki_text(rows: impl Iterator<Item = [String; 3]>) -> String {
    let lines: Vec<String> =
        ANKI_HEADER.iter().map(|line| (*line).to_owned()).chain(rows.map(|row| row.join("\t"))).collect();
    joined(&lines, "\n")
}

/// 正面是原文、背面是筆記與出處；沒有原文的（例：只有位置的折角）略過
pub fn notes_anki(items: &[&NoteItem]) -> String {
    anki_text(items.iter().filter(|item| !item.annotation.text.trim().is_empty()).map(|item| {
        let annotation = &item.annotation;
        let source = [item.book_title.as_str(), annotation.chapter.as_str()]
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let back = [anki_field(&annotation.note), format!("<small>{}</small>", anki_field(&source))]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("<br><br>");
        [anki_field(&annotation.text), back, anki_tags(&[ANKI_TAG, annotation.kind.label()])]
    }))
}

/// 沒有原文、Anki 匯出會略過的則數
pub fn anki_skipped(items: &[&NoteItem]) -> usize {
    items.iter().filter(|item| item.annotation.text.trim().is_empty()).count()
}

pub fn words_markdown(items: &[&WordItem], missing: Option<&str>) -> String {
    let mut lines =
        vec!["# Kobo 生字本".to_owned(), String::new(), format!("- 共 {} 個生字", items.len()), TIME_NOTE.to_owned()];
    lines.push(String::new());
    if items.is_empty() {
        lines.push(missing.unwrap_or(NO_WORDS).to_owned());
    } else {
        lines.extend(["| 單字 | 來源書 | 字典 | 加入時間 |".to_owned(), "| --- | --- | --- | --- |".to_owned()]);
        lines.extend(items.iter().map(|item| {
            format!(
                "| {} | {} | {} | {} |",
                inline_text(&item.word),
                inline_text(&item.book_title),
                inline_text(item.dictionary_label()),
                kobo_time(&item.created)
            )
        }));
    }
    joined(&lines, "\n")
}

pub fn words_csv(items: &[&WordItem]) -> String {
    csv_text(
        WORD_HEADER,
        items.iter().map(|item| {
            [
                item.word.clone(),
                item.book_title.clone(),
                item.dictionary.clone(),
                item.created.clone(),
                item.book_id.clone(),
            ]
        }),
    )
}

/// 正面是單字、背面是出處（書名），自己在 Anki 補上解釋
pub fn words_anki(items: &[&WordItem]) -> String {
    anki_text(items.iter().map(|item| {
        let mut tags = vec![ANKI_TAG, WORD_TAG];
        if !item.dictionary.is_empty() {
            tags.push(&item.dictionary);
        }
        [anki_field(&item.word), anki_field(&item.book_title), anki_tags(&tags)]
    }))
}

/// 標註匯出成指定格式
pub fn notes_text(format: ExportFormat, items: &[&NoteItem], missing: Option<&str>) -> String {
    match format {
        ExportFormat::Markdown => notes_markdown(items, missing),
        ExportFormat::Csv => notes_csv(items),
        ExportFormat::Anki => notes_anki(items),
    }
}

/// 生字本匯出成指定格式
pub fn words_text(format: ExportFormat, items: &[&WordItem], missing: Option<&str>) -> String {
    match format {
        ExportFormat::Markdown => words_markdown(items, missing),
        ExportFormat::Csv => words_csv(items),
        ExportFormat::Anki => words_anki(items),
    }
}

/// 匯出檔的位置檢查：在 Kobo 上拒絕（用法錯誤，匯出只讀不寫 Kobo）；已存在時要明確 `overwrite` 才覆寫
pub fn check_output(volume: &Path, output: &Path, overwrite: bool) -> Outcome {
    if on_device(volume, output)? {
        return Err(Problem::Usage(format!(
            "匯出檔要存在電腦上，不能存到 Kobo（匯出只讀不寫 Kobo）：{}",
            output.display()
        )));
    }
    if output.exists() && !overwrite {
        return Err(Problem::Usage(format!("{FILE_EXISTS}：{}", output.display())));
    }
    Ok(())
}

/// 寫出匯出檔；失敗時寫出是哪個檔案
pub fn write_output(output: &Path, contents: impl AsRef<[u8]>) -> Outcome {
    fs::write(output, contents).map_err(|error| Problem::Fatal(format!("寫入 {} 失敗：{error}", output.display())))
}

/// 存到電腦上（`check_output` 的規則）；CSV 檔開頭加 BOM
pub fn save_export(volume: &Path, output: &Path, format: ExportFormat, text: &str, overwrite: bool) -> Outcome {
    check_output(volume, output, overwrite)?;
    let bom = if format == ExportFormat::Csv { BYTE_ORDER_MARK } else { "" };
    write_output(output, format!("{bom}{text}"))
}
