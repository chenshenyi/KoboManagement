//! 匯入時指定的書籍資料（標題、作者、出版社、語言、系列、簡介、書櫃）先存在這台電腦，
//! Kobo 匯入（`content` 有了紀錄）之後的歸櫃一起用 `plan_metadata`／`plan_move` 寫進資料庫，同一個交易。
//! 不改任何書檔（txt 轉 epub 時指定的封面是放進新產生的 epub，不算改既有書檔）。
//!
//! 存在 `<狀態>/kobo-management/pending-imports.json`（XDG state，見 `paths`），以 `ContentID` 為鍵；
//! 記下裝置序號，只寫進同一台 Kobo。寫進資料庫成功後才從檔案裡刪掉；資料庫還沒有這本書的就繼續等。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::slice;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::device::layout::{ONBOARD_PREFIX, sidecar};
use crate::device::library::Library;
use crate::edits::metadata::record::BookRecord;
use crate::edits::metadata::{FieldEdit, MetaEdit, MetaPlan, SeriesEdit, plan_metadata};
use crate::edits::shelving::{MoveKind, ShelfAction, plan_move};
use crate::paths::{Kind, app_dir, create_private_dir};
use crate::problem::{Outcome, Problem};
use listing::{CLEAR_HOW, STALE_DAYS, label_of, other_device, recorded_long_ago, remove_books};

const PENDING_FILE: &str = "pending-imports.json";
const WRITING_SUFFIX: &str = ".writing";
const FILE_MODE: u32 = 0o600;
const FORMAT_VERSION: u32 = 1;

/// 匯入時指定的書籍資料；沒填的欄位是 None（不改 Kobo 匯入時從書檔讀到的值）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 另外要加入的書櫃（`--shelf` 的資料夾書櫃照舊由歸櫃處理）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shelves: Vec<String>,
}

fn set_or_keep(value: Option<&String>) -> FieldEdit {
    value.filter(|text| !text.trim().is_empty()).map_or(FieldEdit::Keep, |text| FieldEdit::Set(text.clone()))
}

impl BookInfo {
    /// 什麼都沒填（只看填了沒有；格式對不對由 [`Self::problems`] 檢查）
    pub fn is_empty(&self) -> bool {
        let fields = [
            &self.title,
            &self.author,
            &self.publisher,
            &self.language,
            &self.series,
            &self.series_number,
            &self.description,
        ];
        fields.iter().all(|value| value.as_deref().is_none_or(|text| text.trim().is_empty())) && self.shelves.is_empty()
    }

    /// 換成書庫「儲存」用的改動（只有填了的欄位）
    pub fn to_edit(&self) -> MetaEdit {
        let series = self.series.as_ref().filter(|name| !name.trim().is_empty()).map_or(SeriesEdit::Keep, |name| {
            SeriesEdit::Set {
                name: name.clone(),
                number: self.series_number.clone().filter(|number| !number.trim().is_empty()),
            }
        });
        MetaEdit {
            title: set_or_keep(self.title.as_ref()),
            attribution: set_or_keep(self.author.as_ref()),
            publisher: set_or_keep(self.publisher.as_ref()),
            description: set_or_keep(self.description.as_ref()),
            language: set_or_keep(self.language.as_ref()),
            series,
            ..MetaEdit::default()
        }
    }

    /// 匯入前檢查格式（同 `edit-meta`）；有集數沒有系列、書櫃名稱是空的也算問題。全部問題一次列出
    pub fn problems(&self) -> Vec<String> {
        let mut problems = self.to_edit().validated().err().unwrap_or_default();
        if self.series.as_deref().is_none_or(|name| name.trim().is_empty())
            && self.series_number.as_deref().is_some_and(|number| !number.trim().is_empty())
        {
            problems.push("有集數就要指定系列".to_owned());
        }
        if self.shelves.iter().any(|shelf| shelf.trim().is_empty()) {
            problems.push("書櫃名稱不能是空的".to_owned());
        }
        problems
    }

    /// 計畫裡印出的說明（「標題：…」）
    pub fn lines(&self) -> Vec<String> {
        let fields = [
            ("標題", &self.title),
            ("作者", &self.author),
            ("出版社", &self.publisher),
            ("語言", &self.language),
            ("系列", &self.series),
            ("集數", &self.series_number),
            ("簡介", &self.description),
        ];
        let mut lines: Vec<String> = fields
            .iter()
            .filter_map(|(label, value)| {
                let value = value.as_deref().filter(|text| !text.trim().is_empty())?;
                let first = value.lines().next().unwrap_or_default();
                let more = if value.lines().count() > 1 { "…" } else { "" };
                Some(format!("{label}：{first}{more}"))
            })
            .collect();
        if !self.shelves.is_empty() {
            lines.push(format!("書櫃：{}", self.shelves.join("、")));
        }
        lines
    }
}

/// 一本等著寫進資料庫的書
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingBook {
    #[serde(flatten)]
    pub info: BookInfo,
    /// 匯入時的 Kobo 序號（`.kobo/version`）；讀不到時是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub imported: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingFile {
    pub version: u32,
    /// `ContentID` → 資料
    pub books: BTreeMap<String, PendingBook>,
}

impl Default for PendingFile {
    fn default() -> Self {
        Self { version: FORMAT_VERSION, books: BTreeMap::new() }
    }
}

/// `<狀態>/kobo-management/pending-imports.json`
pub fn pending_path() -> Outcome<PathBuf> {
    Ok(app_dir(Kind::State)?.join(PENDING_FILE))
}

/// 讀暫存的資料；檔案不存在是空的，讀不懂是錯誤（不覆蓋，免得蓋掉還沒寫的資料）
pub fn load(path: &Path) -> Result<PendingFile, String> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| format!("{} 讀不懂：{error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(PendingFile::default()),
        Err(error) => Err(format!("讀取 {}：{error}", path.display())),
    }
}

/// 寫到暫存檔再 rename 取代（0600，資料夾 0700）
pub fn save(path: &Path, file: &PendingFile) -> Result<(), String> {
    let failed = |error: io::Error| format!("寫入 {}：{error}", path.display());
    create_private_dir(path.parent().unwrap_or(path)).map_err(failed)?;
    let text = serde_json::to_string_pretty(file).map_err(|error| format!("整理暫存資料：{error}"))?;
    let writing = sidecar(path, WRITING_SUFFIX);
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(FILE_MODE)
        .open(&writing)
        .map_err(failed)?;
    io::Write::write_all(&mut output, text.as_bytes()).map_err(failed)?;
    output.sync_all().map_err(failed)?;
    fs::rename(&writing, path).map_err(failed)
}

/// Kobo 上的書檔（磁碟上的路徑）→ Kobo 匯入後的 `ContentID`
pub fn content_id_of(volume: &Path, destination: &Path) -> Option<String> {
    let relative = destination.strip_prefix(volume).ok()?;
    let parts: Vec<&str> = relative.components().filter_map(|part| part.as_os_str().to_str()).collect();
    Some(format!("{ONBOARD_PREFIX}{}", parts.join("/")))
}

/// 匯入成功後記下（同一本再匯入時蓋掉舊的）
pub fn remember(path: &Path, books: Vec<(String, BookInfo)>, device: Option<&str>) -> Outcome {
    let failed =
        |reason: String| Problem::Fatal(format!("書已複製到 Kobo，但記下要寫進資料庫的書籍資料失敗：{reason}"));
    let mut file = load(path).map_err(failed)?;
    let imported = Timestamp::now().to_string();
    for (content_id, info) in books.into_iter().filter(|(_, info)| !info.is_empty()) {
        file.books
            .insert(content_id, PendingBook { info, device: device.map(str::to_owned), imported: imported.clone() });
    }
    save(path, &file).map_err(failed)
}

/// 歸櫃時一起寫進資料庫的部分
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PendingPlan {
    pub metadata: MetaPlan,
    pub shelf_actions: Vec<ShelfAction>,
    /// 這次會寫進資料庫、成功後從暫存刪掉的書（`ContentID`）
    pub applied: Vec<String>,
    /// Kobo 還沒匯入（資料庫沒有這本）的書，繼續等（相對路徑）
    pub waiting: Vec<String>,
    /// 資料有問題、這次略過的書與原因（繼續留著）
    pub skipped: Vec<String>,
    /// 別台 Kobo 匯入時記下的（不寫進這台，相對路徑）
    pub other_devices: Vec<String>,
    /// 還在等、但記下超過 30 天的（相對路徑；也在 `waiting` 裡）
    pub stale: Vec<String>,
}

fn merge_metadata(into: &mut MetaPlan, plan: MetaPlan) {
    into.books.extend(plan.books);
    for warning in plan.warnings {
        if !into.warnings.contains(&warning) {
            into.warnings.push(warning);
        }
    }
}

/// 對已經匯入的書算出要寫的改動；別台 Kobo 匯入的、還沒匯入的不動（列出來提示，太舊的另外標出）
pub fn plan_pending(
    file: &PendingFile,
    records: &[BookRecord],
    series_ids: &BTreeMap<String, String>,
    library: &Library,
    device: Option<&str>,
    now: Timestamp,
) -> PendingPlan {
    let mut plan = PendingPlan::default();
    for (content_id, pending) in &file.books {
        let label = label_of(content_id);
        if other_device(pending, device) {
            plan.other_devices.push(label);
            continue;
        }
        let Some(record) = records.iter().find(|record| record.content_id == *content_id) else {
            if recorded_long_ago(pending, now) {
                plan.stale.push(label.clone());
            }
            plan.waiting.push(label);
            continue;
        };
        let edit = pending.info.to_edit();
        let metadata =
            if edit.is_empty() { MetaPlan::default() } else { plan_metadata(&[record], &edit, series_ids, &[]) };
        if !metadata.problems.is_empty() {
            plan.skipped.push(format!("{label}：{}", metadata.problems.join("；")));
            continue;
        }
        let mut actions = Vec::new();
        let mut failed = None;
        for shelf in &pending.info.shelves {
            match plan_move(library, slice::from_ref(content_id), shelf, MoveKind::Add) {
                Ok(more) => actions.extend(more),
                Err(reason) => failed = Some(reason),
            }
        }
        if let Some(reason) = failed {
            plan.skipped.push(format!("{label}：{reason}"));
            continue;
        }
        merge_metadata(&mut plan.metadata, metadata);
        add_unique(&mut plan.shelf_actions, actions);
        plan.applied.push(content_id.clone());
    }
    plan
}

/// 加進動作清單，已有一樣的（同一個書櫃建一次、同一本加一次）不重複
pub fn add_unique(actions: &mut Vec<ShelfAction>, more: Vec<ShelfAction>) {
    for action in more {
        if !actions.contains(&action) {
            actions.push(action);
        }
    }
}

/// 歸櫃寫進資料庫成功後，把寫過的從暫存刪掉；刪不掉只回傳說明（下次再寫一次，內容一樣不會多改）
pub fn forget(path: &Path, applied: &[String]) -> Option<String> {
    remove_books(path, applied)
        .err()
        .map(|reason| format!("書籍資料已寫進 Kobo，但更新暫存檔失敗（下次歸櫃會再寫一次，內容相同）：{reason}"))
}

/// 匯入後、歸櫃前在書庫手動改過的欄位會被蓋回匯入時指定的值（確認前要看得到）
pub const OVERWRITE_NOTE: &str = "注意：匯入後在書庫手動改過的欄位，歸櫃時會改回匯入時指定的值（上面列出的書籍資料）。";

/// 計畫底下列出的說明：會蓋回的提醒、還在等的、略過的、別台 Kobo 與太舊的
pub fn pending_notes(plan: &PendingPlan) -> Vec<String> {
    let mut lines = Vec::new();
    if !plan.applied.is_empty() {
        lines.push(OVERWRITE_NOTE.to_owned());
    }
    lines.extend(plan.waiting.iter().map(|label| format!("還沒被 Kobo 匯入，書籍資料先留著：{label}")));
    lines.extend(plan.skipped.iter().map(|reason| format!("書籍資料有問題、這次略過：{reason}")));
    lines.extend(plan.other_devices.iter().map(|label| format!("別台 Kobo 匯入時記下的書籍資料，不寫進這台：{label}")));
    lines.extend(plan.stale.iter().map(|label| format!("記下超過 {STALE_DAYS} 天還沒被 Kobo 匯入：{label}")));
    if !plan.other_devices.is_empty() || !plan.stale.is_empty() {
        lines.push(CLEAR_HOW.to_owned());
    }
    lines
}

pub mod listing;
pub mod retarget;
pub mod shelve;

#[cfg(test)]
mod tests;
