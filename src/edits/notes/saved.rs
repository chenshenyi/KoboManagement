//! 刪除前另存被刪的整列：`~/kobo-removed/<日期>/notes/<時間>.json`，每個欄位照原樣（BLOB 寫成十六進位），需要時可以照著加回去。
//! 不覆蓋既有檔（同一秒內第二次加上序號）、權限只有本人（0600）。交易裡先寫成 `.partial`、fsync 後才刪列，
//! 寫入資料庫成功才改成正式檔名，失敗就刪掉暫存檔。

use std::fmt::Display;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use rusqlite::types::Value;
use rusqlite::{OptionalExtension as _, Transaction};
use serde_json::{Map, Number, Value as Json, json};

use crate::covers::book::store::hex;
use crate::device::database::remove_if_exists;

const SAVED_SUFFIX: &str = ".json";
const PARTIAL_SUFFIX: &str = ".partial";
const MAX_COPY_NUMBER: u32 = 99;
const BLOB_KEY: &str = "blob_hex";
/// 筆記是個人內容：只有本人能讀寫
const PRIVATE_MODE: u32 = 0o600;

/// 一整列：(欄位名稱, 值)，照資料表的欄位順序
#[derive(Debug, Clone, PartialEq)]
pub struct Row(Vec<(String, Value)>);

impl Row {
    /// `sql` 以一個參數查一列（`select * … where 主鍵 = ?`）；沒有這一列時是 `None`
    pub fn select(transaction: &Transaction<'_>, sql: &str, key: &str) -> rusqlite::Result<Option<Self>> {
        let mut statement = transaction.prepare(sql)?;
        let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
        statement
            .query_row([key], |row| {
                let values =
                    (0..names.len()).map(|index| row.get::<_, Value>(index)).collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(Self(names.iter().cloned().zip(values).collect()))
            })
            .optional()
    }

    pub fn value(&self, column: &str) -> Option<&Value> {
        self.0.iter().find(|(name, _)| name == column).map(|(_, value)| value)
    }

    fn to_json(&self) -> Json {
        let fields: Map<String, Json> = self.0.iter().map(|(name, value)| (name.clone(), value_json(value))).collect();
        Json::Object(fields)
    }
}

fn value_json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Integer(number) => Json::from(*number),
        Value::Real(number) => Number::from_f64(*number).map_or(Json::Null, Json::Number),
        Value::Text(text) => Json::String(text.clone()),
        Value::Blob(bytes) => json!({ BLOB_KEY: hex(bytes) }),
    }
}

/// 被刪的列，依資料表分開
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedRows {
    pub bookmarks: Vec<Row>,
    pub words: Vec<Row>,
}

impl SavedRows {
    fn to_json(&self) -> Json {
        json!({
            "Bookmark": self.bookmarks.iter().map(Row::to_json).collect::<Vec<_>>(),
            "WordList": self.words.iter().map(Row::to_json).collect::<Vec<_>>(),
        })
    }
}

fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(PRIVATE_MODE).open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

/// 交易裡先寫好的另存檔：寫入資料庫成功後才改成正式檔名（`settle`），失敗就刪掉（`discard`），
/// 不會留下沒真的刪掉的「被刪內容」
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    partial: PathBuf,
    final_path: PathBuf,
}

impl Staged {
    /// 改成正式檔名；改不了時留在暫存檔名（內容一樣），回傳實際的位置
    pub fn settle(self) -> PathBuf {
        match fs::rename(&self.partial, &self.final_path) {
            Ok(()) => self.final_path,
            Err(_) => self.partial,
        }
    }

    pub fn discard(self) {
        remove_if_exists(&self.partial).unwrap_or_default();
    }
}

/// 先寫到 `destination/<stamp>.json.partial`（正式檔名已存在時 `<stamp>-2.json`…）；失敗時是原因
pub fn save_rows(destination: &Path, stamp: &str, rows: &SavedRows) -> Result<Staged, String> {
    let failed = |step: &str, path: &Path, error: &dyn Display| {
        format!("刪除前另存被刪的內容失敗（{step} {}）：{error}", path.display())
    };
    fs::create_dir_all(destination).map_err(|error| failed("建立資料夾", destination, &error))?;
    let mut text =
        serde_json::to_string_pretty(&rows.to_json()).map_err(|error| failed("轉成 JSON", destination, &error))?;
    text.push('\n');
    for number in 1..=MAX_COPY_NUMBER {
        let name =
            if number == 1 { format!("{stamp}{SAVED_SUFFIX}") } else { format!("{stamp}-{number}{SAVED_SUFFIX}") };
        let final_path = destination.join(&name);
        if final_path.exists() {
            continue;
        }
        let partial = destination.join(format!("{name}{PARTIAL_SUFFIX}"));
        match write_new(&partial, text.as_bytes()) {
            Ok(()) => return Ok(Staged { partial, final_path }),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(failed("寫入", &partial, &error)),
        }
    }
    Err(failed("寫入", destination, &"同名檔太多"))
}
