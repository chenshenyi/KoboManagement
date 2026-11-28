//! 把 Mac 上的檔案複製到 Kobo 的受管理資料夾。
//!
//! 計畫（`plan_add`）先檢查格式、同名檔與剩餘空間，空間不夠就在複製任何東西之前拒絕；
//! 同名而內容不同的檔案不覆蓋，確認後另存成「名稱 (2).副檔名」，內容相同的略過。
//! 寫入（`apply_add`）比照資料庫寫回：寫到目標旁的暫存檔、fsync、比對雜湊、rename；中斷留下的暫存檔下次寫入時刪掉。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::iter;
use std::path::{Path, PathBuf};

use super::screensaver::oversize_note;
use super::{Details, Folder, MAX_COPY_NUMBER, files_in, remove_leftovers};
use crate::device::database::{digest, replace_with, staging_path};
use crate::device::layout::{database_path, disk_usage, posix_stem, posix_suffix};
use crate::device::report::format_size;
use crate::problem::{Outcome, Problem};

/// 檔案之外再留的空間（FAT 的目錄項目等）
const SPACE_HEADROOM_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddKind {
    Copy,
    /// 已有內容不同的同名檔（existing）：另存新名稱，不覆蓋
    KeepBoth {
        existing: String,
    },
    /// 已有內容相同的同名檔：略過
    AlreadyThere,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddAction {
    pub source: PathBuf,
    /// Kobo 上的檔名
    pub name: String,
    pub kind: AddKind,
    pub size: u64,
    pub details: Details,
}

impl AddAction {
    pub const fn copies(&self) -> bool {
        !matches!(self.kind, AddKind::AlreadyThere)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddPlan {
    pub folder: Folder,
    pub directory: PathBuf,
    pub actions: Vec<AddAction>,
}

impl AddPlan {
    pub fn copy_count(&self) -> usize {
        self.actions.iter().filter(|action| action.copies()).count()
    }

    /// 同名、內容不同、要另存新名稱的檔案（原本的名稱）
    pub fn collisions(&self) -> Vec<&str> {
        self.actions
            .iter()
            .filter_map(|action| match &action.kind {
                AddKind::KeepBoth { existing } => Some(existing.as_str()),
                AddKind::Copy | AddKind::AlreadyThere => None,
            })
            .collect()
    }

    pub fn needed_bytes(&self) -> u64 {
        self.actions.iter().filter(|action| action.copies()).map(|action| action.size).sum()
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// 「名稱 (2).副檔名」：第一個不在 taken（小寫）裡的名稱
pub fn free_name(name: &str, taken: &HashSet<String>) -> String {
    let stem = posix_stem(name);
    let suffix = posix_suffix(name);
    (2..=MAX_COPY_NUMBER)
        .map(|number| format!("{stem} ({number}){suffix}"))
        .find(|candidate| !taken.contains(&candidate.to_lowercase()))
        .unwrap_or_else(|| name.to_owned())
}

fn same_content(first: &Path, second: &Path) -> bool {
    let size = |path: &Path| fs::metadata(path).map(|metadata| metadata.len()).ok();
    size(first) == size(second) && matches!((digest(first), digest(second)), (Ok(one), Ok(two)) if one == two)
}

fn check_sources(folder: Folder, files: &[PathBuf]) -> Outcome {
    let missing: Vec<String> =
        files.iter().filter(|path| !path.is_file()).map(|path| path.display().to_string()).collect();
    if !missing.is_empty() {
        return Err(Problem::Usage(format!("不是檔案：{}", missing.join(", "))));
    }
    let rejected: Vec<String> = files.iter().map(|path| file_name(path)).filter(|name| !folder.accepts(name)).collect();
    if !rejected.is_empty() {
        return Err(Problem::Usage(format!(
            "{}只能加入 {}：{}",
            folder.label(),
            folder.suffix_list(),
            rejected.join("、")
        )));
    }
    Ok(())
}

/// 剩餘空間不夠時拒絕（還沒複製任何檔案）
/// 剩餘空間（多留 1 MiB）不夠時拒絕（exit 3），Kobo 沒被改動
pub fn check_space(volume: &Path, needed: u64) -> Outcome {
    let available = disk_usage(volume)?.free;
    if needed.saturating_add(SPACE_HEADROOM_BYTES) > available {
        return Err(Problem::Refused(format!(
            "Kobo 剩餘空間不足（需要 {}，只剩 {}），沒有複製任何檔案。請先清出空間。",
            format_size(needed.saturating_add(SPACE_HEADROOM_BYTES)),
            format_size(available)
        )));
    }
    Ok(())
}

/// 算出要複製哪些檔案。不是檔案、格式不符是用法錯誤；空間不足拒絕（exit 3）；字型或圖片讀不出來是一般錯誤。
/// 檢查空間在讀取檔案內容之前，太大的檔案不會先被整個讀進來
pub fn plan_add(volume: &Path, folder: Folder, files: &[PathBuf]) -> Outcome<AddPlan> {
    database_path(volume)?;
    check_sources(folder, files)?;
    let directory = folder.directory(volume);
    let existing: HashMap<String, (String, PathBuf)> =
        files_in(&directory).into_iter().map(|(name, path)| (name.to_lowercase(), (name, path))).collect();
    let mut taken: HashSet<String> = existing.keys().cloned().collect();
    let mut planned = Vec::new();
    for source in files {
        let name = file_name(source);
        let size = fs::metadata(source).map_or(0, |metadata| metadata.len());
        let kind = match existing.get(&name.to_lowercase()) {
            Some((_, path)) if same_content(source, path) => AddKind::AlreadyThere,
            Some((existing_name, _)) => AddKind::KeepBoth { existing: existing_name.clone() },
            None if taken.contains(&name.to_lowercase()) => AddKind::KeepBoth { existing: name.clone() },
            None => AddKind::Copy,
        };
        let target = if matches!(kind, AddKind::KeepBoth { .. }) { free_name(&name, &taken) } else { name };
        taken.insert(target.to_lowercase());
        planned.push((source, target, kind, size));
    }
    check_space(
        volume,
        planned.iter().filter(|(_, _, kind, _)| *kind != AddKind::AlreadyThere).map(|item| item.3).sum(),
    )?;
    let actions = planned
        .into_iter()
        .map(|(source, name, kind, size)| {
            let details = Details::try_read(folder, source)
                .map_err(|reason| Problem::Fatal(format!("{}：{reason}", source.display())))?;
            Ok(AddAction { source: source.clone(), name, kind, size, details })
        })
        .collect::<Outcome<Vec<_>>>()?;
    let plan = AddPlan { folder, directory, actions };
    Ok(plan)
}

/// 動作清單；dry-run（將…）與完成後（已…）只差開頭的字
pub fn add_plan_lines(plan: &AddPlan, apply: bool) -> Vec<String> {
    let verb = if apply { "已" } else { "將" };
    let folder = plan.folder.relative();
    plan.actions
        .iter()
        .flat_map(|action| {
            let source = file_name(&action.source);
            let summary = action.details.summary();
            let size = format_size(action.size);
            let line = match &action.kind {
                AddKind::Copy => format!("  {verb}複製 {source} → {folder}/{}（{summary}，{size}）", action.name),
                AddKind::KeepBoth { existing } => format!(
                    "  {verb}複製 {source} → {folder}/{}（{summary}，{size}；{folder}/ 已有內容不同的 {existing}，\
                     另存新名稱、不覆蓋）",
                    action.name
                ),
                AddKind::AlreadyThere => format!("  略過 {source}：{folder}/{} 已有內容相同的檔案", action.name),
            };
            let note = match &action.details {
                Details::Image(Some(image)) => oversize_note(image).map(|note| format!("    提示：{note}")),
                Details::Image(None) | Details::Font(_) => None,
            };
            iter::once(line).chain(note)
        })
        .collect()
}

fn copy_one(action: &AddAction, target: &Path) -> Result<(), String> {
    let expected = digest(&action.source).map_err(|error| format!("讀取 {}：{error}", action.source.display()))?;
    replace_with(&action.source, target, || {
        if target.exists() {
            return Err(format!("{} 已經有同名檔案，不覆蓋", target.display()));
        }
        let written = digest(&staging_path(target)).map_err(|error| format!("重讀暫存檔：{error}"))?;
        if written == expected { Ok(()) } else { Err("寫到 Kobo 的內容跟原檔不同".to_owned()) }
    })
}

/// 依計畫複製；回傳過程中的說明（刪掉的暫存檔）。中途失敗時，已複製的檔案留在 Kobo 上，訊息寫出完成了幾個
pub fn apply_add(volume: &Path, plan: &AddPlan) -> Outcome<Vec<String>> {
    check_space(volume, plan.needed_bytes())?;
    let mut messages = remove_leftovers(&plan.directory);
    fs::create_dir_all(&plan.directory)
        .map_err(|error| Problem::Fatal(format!("建立 {} 失敗：{error}", plan.directory.display())))?;
    let mut done = 0;
    for action in plan.actions.iter().filter(|action| action.copies()) {
        copy_one(action, &plan.directory.join(&action.name)).map_err(|reason| {
            Problem::Fatal(format!(
                "複製 {} 失敗：{reason}\n已完成 {done} 個，這個檔案沒有寫進 Kobo。",
                action.source.display()
            ))
        })?;
        done += 1;
    }
    if done == 0 {
        messages.push("沒有需要複製的檔案。".to_owned());
    }
    Ok(messages)
}
