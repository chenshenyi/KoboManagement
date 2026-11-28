//! 讀寫 `Kobo eReader.conf`（「裝置設定」頁與 `settings` 子命令共用）。
//!
//! 檔案是 Qt `QSettings` 的 ini 格式：`[區段]` 底下一行一個 `鍵=值`，非 ASCII 字寫成 `\x` 跳脫，
//! 另有 `@Variant(…)`、`@ByteArray(…)` 這類二進位值。這裡以位元組處理整個檔案、不重新產生：
//! 只顯示白名單（`keys`）裡的鍵，其他鍵只算個數；寫入只把要改的那一行的值換掉，其餘位元組原樣保留
//! （換行、跳脫、`@Variant`、有沒有 BOM 都不動），寫入流程見 `writing`。

pub mod keys;
pub mod writing;

#[cfg(test)]
mod tests;

use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::device::database::backup::latest_backup;
use crate::device::database::{backup_directory, staging_path};
use crate::device::eject::eject_how;
use crate::device::info::{LAST_SYNC_KEY, decode_sync_time, sync_time_text};
use crate::device::layout::{CONF_RELATIVE, database_path};
use crate::managed::qt_unescape;
use crate::paths::backups_label;
use crate::problem::{Outcome, Problem};
use keys::{KNOWN_KEYS, KeyKind, KnownKey, Section, known_key};
use writing::{CONF_NAMING, conf_backup_directory};

/// 沒有區段標頭的鍵屬於 `[General]`（Qt 的規則）
const DEFAULT_SECTION: &str = "General";
/// 整數設定的上限（四位數）；查不到各鍵的實際範圍，只擋明顯打錯的值
pub const NUMBER_MAX: u32 = 9999;
const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";
const TRUE_TEXT: &str = "true";
const FALSE_TEXT: &str = "false";
pub const EJECT_NOTICE: &str =
    concat!("寫入後退出 Kobo（", eject_how!(), "），Kobo 才會讀到新的值；有問題時用備份蓋回。");

/// 檔案裡的一個 `鍵=值`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub section: String,
    pub key: String,
    /// 第幾行（從 0 起算）
    pub line: usize,
    /// 值在整個檔案裡的位元組範圍（不含前後空白與行尾的 `\r`）
    pub value: Range<usize>,
}

/// 讀進來的設定檔：原始位元組與解析出的每個鍵
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conf {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub entries: Vec<Entry>,
}

/// 目前的值能不能改；不能時是原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    Toggle(bool),
    Number(u32),
}

impl Value {
    pub fn text(self) -> String {
        match self {
            Self::Toggle(true) => TRUE_TEXT.to_owned(),
            Self::Toggle(false) => FALSE_TEXT.to_owned(),
            Self::Number(number) => number.to_string(),
        }
    }

    /// 依鍵的型別解析文字（CLI 的參數、畫面的輸入框、檔案裡的值）
    pub fn parse(kind: KeyKind, text: &str) -> Result<Self, String> {
        match kind {
            KeyKind::Toggle => match text {
                TRUE_TEXT => Ok(Self::Toggle(true)),
                FALSE_TEXT => Ok(Self::Toggle(false)),
                _ => Err(format!("要是 true 或 false，不是「{text}」")),
            },
            KeyKind::Number => {
                let in_range = |number: &u32| *number <= NUMBER_MAX;
                let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
                text.parse::<u32>()
                    .ok()
                    .filter(|number| digits && in_range(number))
                    .map(Self::Number)
                    .ok_or_else(|| format!("要是 0～{NUMBER_MAX} 的整數，不是「{text}」"))
            }
            KeyKind::Text => Err("這一版只顯示、不能改".to_owned()),
        }
    }
}

/// 白名單裡、檔案裡有的一個設定
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub known: &'static KnownKey,
    /// 畫面上顯示的值（解開 Qt 跳脫）
    pub shown: String,
    /// 可以改時是目前的值，不能改時是原因
    pub current: Result<Value, String>,
    pub entry: Entry,
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// 前後的 ASCII 空白各有幾個位元組
fn padding(bytes: &[u8]) -> (usize, usize) {
    let leading = bytes.iter().take_while(|byte| byte.is_ascii_whitespace()).count();
    let trailing = bytes.iter().rev().take_while(|byte| byte.is_ascii_whitespace()).count();
    (leading, trailing.min(bytes.len() - leading))
}

/// 逐行找出區段與 `鍵=值`；註解（Qt 的格式只認 `;` 開頭）與沒有 `=` 的行略過
pub fn parse_entries(bytes: &[u8]) -> Vec<Entry> {
    let mut section = DEFAULT_SECTION.to_owned();
    let mut entries = Vec::new();
    let mut start = 0;
    for (line, raw) in bytes.split(|byte| *byte == b'\n').enumerate() {
        let without_cr = raw.strip_suffix(b"\r").unwrap_or(raw);
        // 開頭的 BOM 不算進區段名稱或鍵名（寫入時原樣保留）
        let skipped = if line == 0 && without_cr.starts_with(UTF8_BOM) { UTF8_BOM.len() } else { 0 };
        let content = without_cr.get(skipped..).unwrap_or_default();
        let trimmed = content.trim_ascii();
        if let Some(name) = trimmed.strip_prefix(b"[").and_then(|rest| rest.strip_suffix(b"]")) {
            section = lossy(name);
        } else if !trimmed.starts_with(b";") {
            let split = content.iter().position(|byte| *byte == b'=');
            if let Some((key, value)) = split.and_then(|at| Some((content.get(..at)?, content.get(at + 1..)?))) {
                let (leading, trailing) = padding(value);
                let value_start = start + skipped + key.len() + 1 + leading;
                let value_end = start + skipped + content.len() - trailing;
                entries.push(Entry {
                    section: section.clone(),
                    key: lossy(key.trim_ascii()),
                    line,
                    value: value_start..value_end.max(value_start),
                });
            }
        }
        start += raw.len() + 1;
    }
    entries
}

impl Conf {
    pub fn parse(path: PathBuf, bytes: Vec<u8>) -> Self {
        let entries = parse_entries(&bytes);
        Self { path, bytes, entries }
    }

    fn raw_value(&self, entry: &Entry) -> String {
        self.bytes.get(entry.value.clone()).map_or_default(lossy)
    }

    /// 白名單裡、檔案裡有的設定，依白名單的順序；檔案裡沒有的鍵不列（也不會新增）
    pub fn settings(&self) -> Vec<Setting> {
        KNOWN_KEYS
            .iter()
            .filter_map(|known| {
                let mut matches =
                    self.entries.iter().filter(|entry| entry.section == known.section.name() && entry.key == known.key);
                let entry = matches.next()?.clone();
                let repeated = 1 + matches.count();
                let raw = self.raw_value(&entry);
                let current = if repeated > 1 {
                    Err(format!("檔案裡出現 {repeated} 次，不能改"))
                } else if known.writable_kind() {
                    Value::parse(known.kind, &raw).map_err(|reason| format!("目前的值不能改：{reason}"))
                } else {
                    Err("這一版只顯示、不能改".to_owned())
                };
                let shown = if known.key == LAST_SYNC_KEY {
                    decode_sync_time(&raw).map_or_else(|reason| format!("（讀不出：{reason}）"), sync_time_text)
                } else if raw.starts_with('@') {
                    "（二進位資料，不顯示）".to_owned()
                } else {
                    qt_unescape(&raw)
                };
                Some(Setting { known, shown, current, entry })
            })
            .collect()
    }

    /// 白名單裡這個鍵在檔案裡的原始值（沒解開 Qt 跳脫）；不在白名單、檔案裡沒有或出現不只一次時是 None。
    /// 總覽的「裝置」卡片經這裡讀，讀的鍵一樣受白名單管理
    pub fn known_value(&self, key: &str) -> Option<String> {
        let known = known_key(key)?;
        let mut matches =
            self.entries.iter().filter(|entry| entry.section == known.section.name() && entry.key == known.key);
        let entry = matches.next()?;
        matches.next().is_none().then(|| self.raw_value(entry))
    }

    /// 不在白名單裡的鍵有幾個（只算個數，鍵名可能含個人資訊）
    pub fn hidden_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| {
                !KNOWN_KEYS.iter().any(|known| entry.section == known.section.name() && entry.key == known.key)
            })
            .count()
    }
}

/// 上次寫入設定檔中斷留下的暫存檔：讀寫都先停下，給出處理步驟
pub fn check_interrupted(conf: &Path) -> Outcome {
    let staging = staging_path(conf);
    if !staging.exists() {
        return Ok(());
    }
    let latest =
        backup_directory().ok().and_then(|directory| latest_backup(&conf_backup_directory(&directory), CONF_NAMING));
    let restore = latest.map_or_else(
        || format!("{} 裡沒有備份：先把暫存檔與設定檔複製到電腦保存，再決定怎麼處理。", backups_label("conf")),
        |backup| format!("設定檔不完整時，從最新的備份還原：cp '{}' '{}'", backup.display(), conf.display()),
    );
    Err(Problem::Refused(format!(
        "上次寫入 Kobo 的設定檔時被中斷，處理之前不會讀寫設定檔。\n暫存檔：{}\n{restore}\n處理完刪掉暫存檔（rm '{}'）後再試。",
        staging.display(),
        staging.display()
    )))
}

/// 讀裝置上的設定檔；不是 Kobo、找不到設定檔是一般錯誤，上次寫入中斷是拒絕（結束碼 3）
pub fn read_conf(volume: &Path) -> Outcome<Conf> {
    database_path(volume)?;
    let path = volume.join(CONF_RELATIVE);
    check_interrupted(&path)?;
    let bytes = fs::read(&path).map_err(|error| Problem::Fatal(format!("讀取 {} 失敗：{error}", path.display())))?;
    Ok(Conf::parse(path, bytes))
}

/// CLI 的 `settings list`：依區段列出白名單裡的設定、其他鍵的個數
pub fn listing_lines(conf: &Conf) -> Vec<String> {
    let settings = conf.settings();
    let mut lines = vec![format!("== Kobo 設定（{CONF_RELATIVE}）")];
    for section in Section::ALL {
        let in_section: Vec<&Setting> = settings.iter().filter(|setting| setting.known.section == section).collect();
        if in_section.is_empty() {
            continue;
        }
        lines.push(format!("[{}] {}", section.name(), section.label()));
        for setting in in_section {
            let known = setting.known;
            let note = match &setting.current {
                Ok(_) => format!("可改：{}", known.kind.label()),
                Err(reason) => reason.clone(),
            };
            let warning = if known.warning.is_some() { "，改之前要再確認" } else { "" };
            lines.push(format!("  {}（{}）：{}  ← {note}{warning}", known.label, known.key, setting.shown));
        }
    }
    if settings.is_empty() {
        lines.push("  （白名單裡的設定都不在檔案裡）".to_owned());
    }
    lines.push(format!("另有 {} 個設定不在清單裡，不顯示（鍵名可能含個人資訊）。", conf.hidden_count()));
    lines.push(EJECT_NOTICE.to_owned());
    lines
}
