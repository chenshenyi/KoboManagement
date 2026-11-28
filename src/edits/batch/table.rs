//! 批次改標題的對照表（CSV：ContentID、舊標題、新標題）。UTF-8、RFC 4180 的引號規則、CRLF 換行；
//! 讀的時候也接受 LF 與 Excel 加的 BOM。對照表可以拿來套用、反向套用（復原），或只取第一欄當順序檔。

use std::iter;
use std::mem;

pub const HEADER: [&str; 3] = ["ContentID", "舊標題", "新標題"];
const BYTE_ORDER_MARK: char = '\u{feff}';
const LINE_END: &str = "\r\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableEntry {
    pub content_id: String,
    pub old_title: String,
    pub new_title: String,
}

/// CSV 的一個欄位：含逗號、引號、換行或前後空白時加引號（RFC 4180）
pub fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\r', '\n']) || field.trim() != field {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

/// 對照表的內容（含標題列）
pub fn table_text(entries: &[TableEntry]) -> String {
    let mut text = String::new();
    let rows = iter::once(HEADER.map(str::to_owned))
        .chain(entries.iter().map(|entry| [&entry.content_id, &entry.old_title, &entry.new_title].map(String::clone)));
    for row in rows {
        let fields: Vec<String> = row.iter().map(|field| csv_field(field)).collect();
        text.push_str(&fields.join(","));
        text.push_str(LINE_END);
    }
    text
}

#[derive(Default)]
struct Reader {
    records: Vec<Vec<String>>,
    record: Vec<String>,
    field: String,
    /// 目前的欄位用引號包住（空字串的 `""` 也算一欄）
    quoted: bool,
}

impl Reader {
    fn end_field(&mut self) {
        self.record.push(mem::take(&mut self.field));
        self.quoted = false;
    }

    /// 空白行（只有一個沒引號的空欄位）略過
    fn end_record(&mut self) {
        let blank = self.field.is_empty() && !self.quoted && self.record.is_empty();
        self.end_field();
        let record = mem::take(&mut self.record);
        if !blank {
            self.records.push(record);
        }
    }
}

/// 拆成一列列的欄位。格式錯誤時回傳第幾行
fn parse_records(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut reader = Reader::default();
    let mut line = 1;
    let mut characters = text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(text).chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '"' if reader.field.is_empty() && !reader.quoted => {
                let start = line;
                reader.quoted = true;
                loop {
                    match characters.next() {
                        Some('"') if characters.peek() == Some(&'"') => {
                            characters.next();
                            reader.field.push('"');
                        }
                        Some('"') => break,
                        Some(inner) => {
                            line += usize::from(inner == '\n');
                            reader.field.push(inner);
                        }
                        None => return Err(format!("對照表第 {start} 行的引號沒有結束")),
                    }
                }
            }
            ',' => reader.end_field(),
            '\r' if characters.peek() == Some(&'\n') => {}
            '\n' => {
                reader.end_record();
                line += 1;
            }
            _ if reader.quoted => return Err(format!("對照表第 {line} 行：引號結束後應該接逗號或換行")),
            '"' => return Err(format!("對照表第 {line} 行：沒有引號包住的欄位裡不能有引號")),
            _ => reader.field.push(character),
        }
    }
    if !reader.field.is_empty() || reader.quoted || !reader.record.is_empty() {
        reader.end_record();
    }
    Ok(reader.records)
}

fn check_header(first: Option<&Vec<String>>, columns: usize) -> Result<(), String> {
    let expected = HEADER.get(..columns).unwrap_or_default();
    match first {
        Some(header) if header.get(..columns).is_some_and(|start| start == expected) => Ok(()),
        _ => Err(format!("對照表第一行應該是標題列「{}」", expected.join(","))),
    }
}

/// 讀對照表：第一行是標題列，之後每行恰好三欄
pub fn parse_table(text: &str) -> Result<Vec<TableEntry>, String> {
    let records = parse_records(text)?;
    check_header(records.first(), HEADER.len())?;
    records
        .iter()
        .enumerate()
        .skip(1)
        .map(|(index, record)| match record.as_slice() {
            [content_id, old_title, new_title] => Ok(TableEntry {
                content_id: content_id.clone(),
                old_title: old_title.clone(),
                new_title: new_title.clone(),
            }),
            fields => Err(format!("對照表第 {} 筆有 {} 欄，應該是 3 欄", index, fields.len())),
        })
        .collect()
}

/// 讀順序檔：只看第一欄（ContentID），其他欄不管
pub fn parse_order(text: &str) -> Result<Vec<String>, String> {
    let records = parse_records(text)?;
    check_header(records.first(), 1)?;
    Ok(records.iter().skip(1).filter_map(|record| record.first().cloned()).collect())
}
