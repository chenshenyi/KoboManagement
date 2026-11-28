//! 換封面與還原：讀目前的快取（`cover_status`）、算計畫（`plan_cover`／`plan_restore`）、排版（`*_lines`）、
//! 寫入（`apply_cover`／`apply_restore`）。CLI 的 `cover` 與視窗側欄的「書封」共用。
//!
//! 寫每個快取檔都經 `replace_with`（暫存檔、fsync、比對雜湊、rename）；中途失敗時把這次寫過的檔案換回寫入前的內容
//! （寫入前先複製到本機暫存目錄），原本不存在的刪掉。

use std::fs;
use std::path::{Path, PathBuf};

use super::backup::{COVERS_BACKUP_DIR, CoverBackup, create_backup, find_backup};
use super::book::store::OriginalBackup;
use super::book::{BookPlan, apply_book, book_plan_lines, plan_book, restorable_backup};
use super::rendering::{SourceImage, load_source, render};
use super::{CacheKind, Size, cache_path, cache_relative, image_id_of, refusal};
use crate::device::database::{backup_directory, digest, remove_if_exists, replace_with, staging_path};
use crate::device::library::{Book, BookFormat};
use crate::edits::lookup::book_label;
use crate::managed::adding::check_space;
use crate::paths::backups_label;
use crate::paths::migration::require_migrated;
use crate::problem::{Outcome, Problem};

pub const REGENERATE_NOTICE: &str =
    "只換 Kobo 的封面快取（.kobo-images），不改書檔；Kobo 重新產生縮圖時（書被重新匯入、快取被清）會回到原封面。";
pub const RESTORE_NOTICE: &str = "Kobo 上沒有變或顯示不對時，用「還原」換回原封面。";
pub const PDF_NOTICE: &str = "PDF 的原封面是第一頁，快取被清或重新匯入時會回到第一頁。";
const MISSING: &str = "不存在";
const UNREADABLE: &str = "讀不出尺寸";

/// 一種尺寸的快取檔目前的狀態
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheFile {
    pub kind: CacheKind,
    pub path: PathBuf,
    /// 相對於磁碟根目錄
    pub relative: String,
    pub exists: bool,
    /// 讀得出來時的尺寸
    pub size: Option<Size>,
}

impl CacheFile {
    fn describe(&self) -> String {
        match (self.exists, self.size) {
            (false, _) => MISSING.to_owned(),
            (true, Some(size)) => size.to_string(),
            (true, None) => UNREADABLE.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverStatus {
    pub book: Book,
    pub image_id: String,
    pub files: Vec<CacheFile>,
    pub backup: Option<CoverBackup>,
    /// 可以還原的原書檔備份（改寫過書檔、Kobo 上仍是最近一次寫的內容）；
    /// 要算整本書的雜湊，[`cover_status`] 不算，用 [`with_book_backup`] 另外補上
    pub book_backup: Option<OriginalBackup>,
    /// 不能換封面的原因（書城書、還沒下載）
    pub refusal: Option<&'static str>,
}

/// 換封面、還原前用：還沒成功從舊位置遷移就拒絕（[`require_migrated`]），否則同 [`covers_backup_root`]
pub fn covers_backup_root_for_writing() -> Outcome<PathBuf> {
    require_migrated()?;
    covers_backup_root()
}

/// 原封面快取的備份：`backups/covers/`
pub fn covers_backup_root() -> Outcome<PathBuf> {
    Ok(backup_directory()?.join(COVERS_BACKUP_DIR))
}

/// 封面快取備份在 `backups/covers/`，書檔備份在它旁邊（`backups/books/`）：回傳 `backups`
pub fn books_backup_base(covers_backup_root: &Path) -> PathBuf {
    covers_backup_root.parent().unwrap_or(covers_backup_root).to_path_buf()
}

/// 讀 Kobo 上這本書的快取檔與 Mac 上的原封面備份（只讀）
pub fn cover_status(volume: &Path, backup_root: &Path, book: &Book) -> CoverStatus {
    let image_id = image_id_of(book);
    let files = CacheKind::ALL
        .iter()
        .map(|kind| {
            let path = cache_path(volume, &image_id, *kind);
            let size = imagesize::size(&path).ok().and_then(|found| {
                Some(Size { width: u32::try_from(found.width).ok()?, height: u32::try_from(found.height).ok()? })
            });
            CacheFile { kind: *kind, exists: path.is_file(), path, relative: cache_relative(&image_id, *kind), size }
        })
        .collect();
    let backup = find_backup(backup_root, &image_id, &book.content_id);
    CoverStatus { refusal: refusal(book), book: book.clone(), image_id, files, backup, book_backup: None }
}

/// 補上可以還原的原書檔備份（有書檔備份時讀整本書算雜湊，視窗要在背景呼叫）
pub fn with_book_backup(status: CoverStatus, volume: &Path, backup_root: &Path) -> CoverStatus {
    let book_backup = restorable_backup(volume, &books_backup_base(backup_root), &status.book);
    CoverStatus { book_backup, ..status }
}

fn header_lines(status: &CoverStatus) -> Vec<String> {
    vec![format!("書：{}（{}）", book_label(&status.book), status.book.format)]
}

fn backup_line(status: &CoverStatus) -> String {
    status.backup.as_ref().map_or_else(
        || "原封面備份：沒有（還沒換過封面，或已還原）".to_owned(),
        |backup| format!("原封面備份：{}（{}）", backup.directory.display(), backup.created),
    )
}

/// `cover show`：目前的快取檔與備份
pub fn status_lines(status: &CoverStatus) -> Vec<String> {
    let mut lines = header_lines(status);
    lines.push("封面快取：".to_owned());
    for file in &status.files {
        lines.push(format!("  {:<15} {:<10} {}", file.kind.name(), file.describe(), file.relative));
    }
    lines.push(backup_line(status));
    if let Some(backup) = &status.book_backup {
        lines.push(format!("最初的原書檔備份：{}（可以用 cover restore --book-file 換回）", backup.path.display()));
    }
    if let Some(reason) = status.refusal {
        lines.push(format!("不能換封面：{reason}"));
    }
    lines
}

/// 改寫書檔時不提「不改書檔、會回到原封面」（書檔裡的封面也換了），改由書檔那段說明
fn notice_lines(format: BookFormat, rewrite_book: bool) -> Vec<String> {
    let mut lines = Vec::new();
    if !rewrite_book {
        lines.push(format!("注意：{REGENERATE_NOTICE}"));
    }
    lines.push(format!("注意：{RESTORE_NOTICE}"));
    if format == BookFormat::Pdf {
        lines.push(format!("注意：{PDF_NOTICE}"));
    }
    lines
}

/// 一種尺寸要寫的內容
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub kind: CacheKind,
    pub size: Size,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CoverPlan {
    pub status: CoverStatus,
    pub source: SourceImage,
    pub rendered: Vec<Rendered>,
    /// 同時改寫書檔裡的封面（明確選擇時才有）
    pub book: Option<BookPlan>,
}

impl CoverPlan {
    fn needed_bytes(&self) -> u64 {
        self.rendered.iter().map(|item| u64::try_from(item.bytes.len()).unwrap_or(u64::MAX)).sum()
    }
}

/// 不能換封面（書城書、未下載）或圖片讀不出來時失敗；`rewrite_book` 時另外規劃改寫書檔（不能改寫時失敗）
pub fn plan_cover(volume: &Path, status: CoverStatus, image: &Path, rewrite_book: bool) -> Outcome<CoverPlan> {
    if let Some(reason) = status.refusal {
        return Err(Problem::Fatal(format!("{}：{reason}", book_label(&status.book))));
    }
    let source = load_source(image).map_err(Problem::Fatal)?;
    let rendered = CacheKind::ALL
        .iter()
        .map(|kind| render(&source, *kind).map(|(size, bytes)| Rendered { kind: *kind, size, bytes }))
        .collect::<Result<Vec<_>, String>>()
        .map_err(Problem::Fatal)?;
    let book = if rewrite_book { Some(plan_book(volume, &status.book, &source)?) } else { None };
    Ok(CoverPlan { status, source, rendered, book })
}

pub fn cover_plan_lines(plan: &CoverPlan, apply: bool) -> Vec<String> {
    let mut lines = header_lines(&plan.status);
    lines.push(format!("圖片：{}（{}）", plan.source.path.display(), plan.source.size));
    lines.push(if apply { "已覆寫封面快取：" } else { "將覆寫封面快取：" }.to_owned());
    for (file, rendered) in plan.status.files.iter().zip(&plan.rendered) {
        lines.push(format!(
            "  {:<15} {:<10} → {:<10} {}",
            file.kind.name(),
            file.describe(),
            rendered.size.to_string(),
            file.relative
        ));
    }
    lines.push(match (&plan.status.backup, apply) {
        (Some(backup), _) => format!("原封面已有備份，沿用：{}（{}）", backup.directory.display(), backup.created),
        (None, false) => format!("寫入前會把目前的快取檔備份到 {}（還原時用）", backups_label(COVERS_BACKUP_DIR)),
        (None, true) => format!("已把原本的快取檔備份到 {}（還原時用）", backups_label(COVERS_BACKUP_DIR)),
    });
    lines.extend(notice_lines(plan.status.book.format, plan.book.is_some()));
    if let Some(book) = &plan.book {
        lines.extend(book_plan_lines(book, apply));
    }
    lines
}

/// 寫一個快取檔：暫存檔的雜湊要等於來源才 rename
fn put_file(source: &Path, target: &Path) -> Result<(), String> {
    let expected = digest(source).map_err(|error| format!("讀取 {}：{error}", source.display()))?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("建立 {}：{error}", parent.display()))?;
    }
    replace_with(source, target, || {
        let written = digest(&staging_path(target)).map_err(|error| format!("重讀暫存檔：{error}"))?;
        if written == expected { Ok(()) } else { Err("寫到 Kobo 的內容跟預期不同".to_owned()) }
    })
}

/// 把 target 換成 source 的內容；source 是 None 時刪掉 target
fn put_or_remove(source: Option<&Path>, target: &Path) -> Result<(), String> {
    source.map_or_else(
        || remove_if_exists(target).map_err(|error| format!("刪除 {}：{error}", target.display())),
        |source| put_file(source, target),
    )
}

/// 依序寫入 (來源, 目標)；中途失敗時把寫過的目標換回 originals 的內容（None＝原本不存在、刪掉）
fn write_all_or_roll_back(steps: &[(Option<PathBuf>, PathBuf)], originals: &[Option<PathBuf>]) -> Outcome {
    for (index, (source, target)) in steps.iter().enumerate() {
        if let Err(reason) = put_or_remove(source.as_deref(), target) {
            let rolled_back: Result<(), String> = steps
                .iter()
                .zip(originals)
                .take(index.saturating_add(1))
                .try_for_each(|((_, written), original)| put_or_remove(original.as_deref(), written));
            let message = format!("寫入 {} 失敗：{reason}", target.display());
            return Err(match rolled_back {
                Ok(()) => Problem::Restored(format!("{message}\n已把這次寫過的快取檔換回寫入前的內容。")),
                Err(again) => Problem::RestoreFailed(format!(
                    "{message}\n換回寫入前的內容也失敗：{again}\n原封面的備份在 {}，可用 cover restore 換回。",
                    backups_label(COVERS_BACKUP_DIR)
                )),
            });
        }
    }
    Ok(())
}

/// 把 Kobo 上目前的快取檔複製到本機暫存目錄（失敗時換回用）
fn snapshot_current(files: &[CacheFile], directory: &Path) -> Outcome<Vec<Option<PathBuf>>> {
    files
        .iter()
        .map(|file| {
            if !file.path.is_file() {
                return Ok(None);
            }
            let copy = directory.join(file.kind.name());
            fs::copy(&file.path, &copy)
                .map_err(|error| Problem::Fatal(format!("讀取 {}：{error}（Kobo 沒被改動）", file.path.display())))?;
            Ok(Some(copy))
        })
        .collect()
}

fn local_directory() -> Outcome<tempfile::TempDir> {
    tempfile::tempdir().map_err(|error| Problem::Fatal(format!("建立暫存目錄失敗：{error}")))
}

/// 備份原封面（還沒有備份時）、改寫書檔（有選時）、寫入三種尺寸。回傳寫入後的狀態。
/// 書檔改好之後快取才失敗時，訊息註明「書檔已改、快取未改」，可以只換快取重試
pub fn apply_cover(volume: &Path, backup_root: &Path, plan: &CoverPlan) -> Outcome<CoverStatus> {
    check_space(volume, plan.needed_bytes())?;
    let status = &plan.status;
    if status.backup.is_none() {
        create_backup(backup_root, volume, &status.image_id, &status.book.content_id).map_err(|error| {
            Problem::Fatal(format!(
                "備份原本的快取檔到 {} 失敗：{error}（Kobo 沒被改動）",
                backups_label(COVERS_BACKUP_DIR)
            ))
        })?;
    }
    let Some(book) = &plan.book else { return write_caches(volume, backup_root, plan) };
    let book_backup = apply_book(book)?;
    write_caches(volume, backup_root, plan).map_err(|problem| {
        problem.with_note(&format!(
            "書檔已改寫（原書檔備份在 {}），但封面快取沒有改；可以再換一次封面（不改寫書檔）重試。",
            book_backup.display()
        ))
    })
}

fn write_caches(volume: &Path, backup_root: &Path, plan: &CoverPlan) -> Outcome<CoverStatus> {
    let status = &plan.status;
    let local = local_directory()?;
    let originals = snapshot_current(&status.files, local.path())?;
    let mut steps = Vec::new();
    for (file, rendered) in status.files.iter().zip(&plan.rendered) {
        let source = local.path().join(format!("{}.new", file.kind.name()));
        fs::write(&source, &rendered.bytes)
            .map_err(|error| Problem::Fatal(format!("寫入暫存檔 {}：{error}（Kobo 沒被改動）", source.display())))?;
        steps.push((Some(source), file.path.clone()));
    }
    write_all_or_roll_back(&steps, &originals)?;
    Ok(cover_status(volume, backup_root, &status.book))
}

/// 還原：有備份的種類換回備份，原本不存在的刪掉（Kobo 會自己重新產生）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    pub status: CoverStatus,
    pub backup: CoverBackup,
}

pub fn plan_restore(status: CoverStatus) -> Outcome<RestorePlan> {
    let backup = status.backup.clone().ok_or_else(|| {
        Problem::Fatal(format!("{}：沒有原封面的備份（還沒換過封面，或已經還原）", book_label(&status.book)))
    })?;
    Ok(RestorePlan { status, backup })
}

pub fn restore_lines(plan: &RestorePlan, apply: bool) -> Vec<String> {
    let mut lines = header_lines(&plan.status);
    lines.push(format!(
        "{}（備份時間 {}）：",
        if apply { "已換回原封面" } else { "將換回原封面" },
        plan.backup.created
    ));
    for file in &plan.status.files {
        let action = if plan.backup.file(file.kind).is_some() {
            "換回備份"
        } else {
            "刪除（換封面前不存在，Kobo 會自己重新產生）"
        };
        lines.push(format!("  {:<15} {action}", file.kind.name()));
    }
    lines.push(if apply { "已刪除這本書的原封面備份。" } else { "還原後刪除這本書的原封面備份。" }.to_owned());
    lines
}

/// 換回備份、刪掉備份。中途失敗時備份留著，可以再試一次
pub fn apply_restore(volume: &Path, backup_root: &Path, plan: &RestorePlan) -> Outcome<CoverStatus> {
    let local = local_directory()?;
    let originals = snapshot_current(&plan.status.files, local.path())?;
    let steps: Vec<(Option<PathBuf>, PathBuf)> =
        plan.status.files.iter().map(|file| (plan.backup.file(file.kind), file.path.clone())).collect();
    write_all_or_roll_back(&steps, &originals)?;
    fs::remove_dir_all(&plan.backup.directory).map_err(|error| {
        Problem::Fatal(format!(
            "已換回原封面，但刪除備份 {} 失敗：{error}（可以自己刪掉）",
            plan.backup.directory.display()
        ))
    })?;
    Ok(cover_status(volume, backup_root, &plan.status.book))
}
