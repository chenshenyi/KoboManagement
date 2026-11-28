//! 把受管理資料夾裡的檔案移回 Mac 的 `~/kobo-removed/<日期>/<fonts|screensaver>/`：釋放 Kobo 的空間，
//! 需要時可以再加回去。不丟進 Kobo 的 `.Trashes`（那不會釋放空間）。
//!
//! 先複製到 Mac（暫存檔、fsync、比對雜湊、rename，不覆蓋 Mac 上的同名檔），成功後才刪 Kobo 上的檔案；
//! 中途中斷時 Kobo 上的檔案還在，Mac 上最多留下暫存檔（下次移除時刪掉）。

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::iter;
use std::path::{Path, PathBuf};

use jiff::ZonedDateTime;

use super::fonts::removal_warning;
use super::{Details, Entry, FIRMWARE_FONT_DIR, Folder, MAX_COPY_NUMBER, appledouble_of, remove_leftovers, scan};
use crate::device::database::{digest, remove_if_exists, replace_with, staging_path};
use crate::device::layout::{database_path, disk_usage, posix_stem, posix_suffix};
use crate::problem::{Outcome, Problem};

pub const REMOVED_DIR_NAME: &str = "kobo-removed";
const DATE_FORMAT: &str = "%Y-%m-%d";
const HOME_PREFIX: &str = "~";
const SPACE_HEADROOM_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveAction {
    pub entry: Entry,
    /// 移除前要看到的警告（例：目前的閱讀字型）
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovePlan {
    pub folder: Folder,
    pub actions: Vec<RemoveAction>,
    /// Mac 上的目的資料夾
    pub destination: PathBuf,
    /// 顯示用（家目錄寫成 ~）
    pub destination_label: String,
}

/// 目的資料夾：`<家目錄>/kobo-removed/<當地日期>/<fonts|screensaver>`，與它的顯示名稱
pub fn removal_destination(folder: Folder) -> Outcome<(PathBuf, String)> {
    removed_folder(folder.command())
}

/// `<家目錄>/kobo-removed/<當地日期>/<subfolder>` 與它的顯示名稱（家目錄寫成 ~）；從 Kobo 移除的東西都存在這裡
pub fn removed_folder(subfolder: &str) -> Outcome<(PathBuf, String)> {
    let home = env::home_dir().ok_or_else(|| Problem::Fatal("找不到家目錄，無法把檔案移回 Mac".to_owned()))?;
    let date = ZonedDateTime::now().strftime(DATE_FORMAT).to_string();
    let relative = Path::new(REMOVED_DIR_NAME).join(date).join(subfolder);
    Ok((home.join(&relative), format!("{HOME_PREFIX}/{}", relative.display())))
}

fn firmware_refusal(name: &str) -> Problem {
    Problem::Refused(format!(
        "fonts/{FIRMWARE_FONT_DIR}/ 是 Kobo 內建的字型，不能移除或修改：{name}\n這裡只管理 fonts/ 第一層自己加入的字型。"
    ))
}

/// 名稱可以是檔名或含資料夾的相對路徑（`fonts/A.ttf`）；指到 `fonts/kobo/` 一律拒絕
fn resolve<'entries>(
    folder: Folder,
    entries: &'entries [Entry],
    volume: &Path,
    name: &str,
) -> Outcome<&'entries Entry> {
    let trimmed = name.trim().trim_start_matches('/');
    let prefix = format!("{}/", folder.relative());
    let inner = trimmed.strip_prefix(&prefix).unwrap_or(trimmed);
    let firmware =
        folder == Folder::Fonts && (inner == FIRMWARE_FONT_DIR || inner.starts_with(&format!("{FIRMWARE_FONT_DIR}/")));
    if firmware {
        return Err(firmware_refusal(name));
    }
    if inner.contains('/') {
        return Err(Problem::Usage(format!("只能指定 {prefix} 第一層的檔案：{name}")));
    }
    let found = entries
        .iter()
        .find(|entry| entry.name == inner)
        .or_else(|| entries.iter().find(|entry| entry.name.eq_ignore_ascii_case(inner)));
    found.ok_or_else(|| {
        let in_firmware =
            folder == Folder::Fonts && folder.directory(volume).join(FIRMWARE_FONT_DIR).join(inner).is_file();
        if in_firmware {
            firmware_refusal(name)
        } else {
            Problem::Fatal(format!("{prefix} 裡沒有 {name}（`kobo {} list` 列出有哪些檔案）", folder.command()))
        }
    })
}

/// 算出要移回 Mac 的檔案；找不到是一般錯誤，`fonts/kobo/` 的內建字型拒絕（exit 3）
pub fn plan_remove(
    volume: &Path,
    folder: Folder,
    names: &[String],
    destination: (PathBuf, String),
) -> Outcome<RemovePlan> {
    database_path(volume)?;
    let listing = scan(volume, folder);
    let mut seen = BTreeSet::new();
    let mut actions = Vec::new();
    for name in names {
        let entry = resolve(folder, &listing.entries, volume, name)?;
        if seen.insert(entry.name.clone()) {
            let warning = match &entry.details {
                Details::Font(Some(font)) => removal_warning(font, &listing.settings),
                Details::Font(None) | Details::Image(_) => None,
            };
            actions.push(RemoveAction { entry: entry.clone(), warning });
        }
    }
    let (destination, destination_label) = destination;
    Ok(RemovePlan { folder, actions, destination, destination_label })
}

pub fn remove_plan_lines(plan: &RemovePlan, apply: bool) -> Vec<String> {
    let verb = if apply { "已" } else { "將" };
    let folder = plan.folder.relative();
    let mut lines = vec![format!("移回 Mac 的 {}/（Kobo 上的檔案會刪掉以釋放空間）：", plan.destination_label)];
    for action in &plan.actions {
        lines.push(format!("  {verb}移回 Mac {folder}/{}（{}）", action.entry.name, action.entry.summary()));
        lines.extend(action.warning.iter().map(|warning| format!("    {warning}")));
    }
    lines
}

/// Mac 上不覆蓋：已有同名檔時改成「名稱 (2).副檔名」
fn free_target(directory: &Path, name: &str) -> PathBuf {
    let stem = posix_stem(name);
    let suffix = posix_suffix(name);
    let candidates = (2..=MAX_COPY_NUMBER).map(|number| directory.join(format!("{stem} ({number}){suffix}")));
    iter::once(directory.join(name)).chain(candidates).find(|path| !path.exists()).unwrap_or_default()
}

fn check_mac_space(destination: &Path, needed: u64) -> Outcome {
    let existing = destination.ancestors().find(|path| path.is_dir()).unwrap_or(destination);
    let available = disk_usage(existing)?.free;
    if needed.saturating_add(SPACE_HEADROOM_BYTES) > available {
        return Err(Problem::Refused("Mac 的剩餘空間不足，沒有移動任何檔案。".to_owned()));
    }
    Ok(())
}

fn move_one(entry: &Entry, target: &Path) -> Result<(), String> {
    let expected = digest(&entry.path).map_err(|error| format!("讀取 Kobo 上的檔案：{error}"))?;
    replace_with(&entry.path, target, || {
        if target.exists() {
            return Err(format!("{} 已經有同名檔案，不覆蓋", target.display()));
        }
        let written = digest(&staging_path(target)).map_err(|error| format!("重讀暫存檔：{error}"))?;
        if written == expected { Ok(()) } else { Err("複製到 Mac 的內容跟 Kobo 上的不同".to_owned()) }
    })?;
    remove_if_exists(&entry.path).map_err(|error| {
        format!("已複製到 {}，但刪除 Kobo 上的檔案失敗（Kobo 上的檔案還在）：{error}", target.display())
    })?;
    remove_if_exists(&appledouble_of(&entry.path)).unwrap_or_default();
    Ok(())
}

/// 依計畫移回 Mac；回傳過程中的說明（刪掉的暫存檔、Mac 上改了名稱的檔案）
pub fn apply_remove(volume: &Path, plan: &RemovePlan) -> Outcome<Vec<String>> {
    check_mac_space(&plan.destination, plan.actions.iter().map(|action| action.entry.size).sum())?;
    let mut messages = remove_leftovers(&plan.folder.directory(volume));
    messages.extend(remove_leftovers(&plan.destination));
    fs::create_dir_all(&plan.destination)
        .map_err(|error| Problem::Fatal(format!("建立 {} 失敗：{error}", plan.destination.display())))?;
    for (done, action) in plan.actions.iter().enumerate() {
        let target = free_target(&plan.destination, &action.entry.name);
        move_one(&action.entry, &target).map_err(|reason| {
            Problem::Fatal(format!("移動 {} 失敗：{reason}\n已完成 {done} 個。", action.entry.name))
        })?;
        let saved = target.file_name().unwrap_or_default().to_string_lossy();
        if saved != action.entry.name.as_str() {
            messages.push(format!("Mac 上已有同名的 {}，存成 {saved}", action.entry.name));
        }
    }
    Ok(messages)
}
