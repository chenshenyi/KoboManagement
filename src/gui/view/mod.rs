//! 把狀態寫到畫面（`AppState` global）：每次狀態變了就整個重寫一次，清單只有幾十到幾百列。書庫頁在 `library`。

use slint::{ModelRc, SharedString, VecModel};

mod library;
mod plato;
mod sidebar;
#[cfg(test)]
pub mod testing;

use super::pages::tidy::{clean_preview, shelve_preview};
use super::rows::changes::ChangeItem;
use super::rows::{file_kind, file_parts};
use super::shell::State;
use super::survey::{Figure, Survey, drive_pending, junk_summary, library_figures};
use super::ui::{AppState, ChangeRow, DialogKind, FigureItem, FileRow, JunkRow, ManagedRow, ResultKind, SidebarMeta};
use crate::device::eject::for_window;
use crate::device::info::device_rows;
use crate::device::layout::disk_usage;
use crate::device::report::{format_size, is_sideloaded, live_shelves};
use crate::gui::pages::managed::{MANAGED_PAGE, ScreensaverSession, selected_stem};
use crate::managed::{Entry, Listing};
use crate::paths::{backups_dir, display};
use library::refresh_library;
pub use plato::refresh_plato;

const NOTHING: &str = "0B";

/// 畫面上的文字一律經過這裡：CLI 與視窗共用的「按鈕＋命令列」說法換成只寫按鈕（`device::eject::for_window`）
pub fn shared(text: &str) -> SharedString {
    SharedString::from(for_window(text).as_ref())
}

pub fn string_model<T: AsRef<str>>(items: impl IntoIterator<Item = T>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(|item| shared(item.as_ref())).collect::<Vec<_>>()))
}

pub fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// 「舊值 → 新值」預覽的列（批次改標題、側欄儲存的對話框）
pub fn change_rows(items: &[ChangeItem]) -> ModelRc<ChangeRow> {
    model(
        items
            .iter()
            .map(|item| ChangeRow {
                label: shared(&item.label),
                detail: shared(&item.detail),
                before: shared(&item.before),
                after: shared(&item.after),
                changed: item.changed,
                note: shared(&item.note),
            })
            .collect(),
    )
}

/// 畫面上的數字（Slint 的 int 是 i32）
pub fn count(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// 容量條的比例（0–1）
fn usage_ratio(used: u64, total: u64) -> f32 {
    let mut scaled = used;
    let mut scaled_total = total;
    // u64 轉 f32 會失去精度，先縮到 u32 範圍內再轉
    while scaled_total > u64::from(u32::MAX) {
        scaled >>= 1;
        scaled_total >>= 1;
    }
    let (Ok(used32), Ok(total32)) = (u32::try_from(scaled), u32::try_from(scaled_total)) else { return 0.0 };
    if total32 == 0 {
        return 0.0;
    }
    let ratio = f64::from(used32) / f64::from(total32);
    #[expect(clippy::cast_possible_truncation, clippy::as_conversions, reason = "0–1 之間的比例，f32 夠用")]
    let narrowed = ratio as f32;
    narrowed
}

pub fn refresh_all(state: &State, globals: &AppState<'_>, meta: &SidebarMeta<'_>) {
    refresh_device(state, globals);
    refresh_overview(state, globals);
    refresh_tidy(state, globals);
    refresh_import(state, globals);
    refresh_library(state, globals, meta);
    refresh_managed(state, globals);
    refresh_overlays(state, globals);
}

fn refresh_device(state: &State, globals: &AppState<'_>) {
    globals.set_volume(shared(&state.volume.display().to_string()));
    globals.set_status(shared(&state.status));
    // 側欄只放第一行，完整的訊息（可能含多行步驟）在總覽頁
    globals.set_status_summary(shared(state.status.lines().next().unwrap_or_default()));
    globals.set_blocked(state.blocked);
    let library = state.library.as_ref().map(|(_, library)| library);
    globals.set_connected(library.is_some());
    let sideloaded = library.map_or(0, |library| library.books.iter().filter(|book| is_sideloaded(book)).count());
    let total = library.map_or(0, |library| library.books.len());
    globals.set_sideloaded_count(count(sideloaded));
    globals.set_store_count(count(total.saturating_sub(sideloaded)));
    let shelves = library.map_or_default(live_shelves);
    globals.set_shelf_count(count(shelves.len()));
    if let Some(usage) = library.and_then(|_| disk_usage(&state.volume).ok()) {
        globals.set_storage_ratio(usage_ratio(usage.used, usage.total));
        globals.set_storage_text(shared(&format!(
            "已用 {} / {}，剩餘 {}",
            format_size(usage.used),
            format_size(usage.total),
            format_size(usage.free)
        )));
    }
}

fn stats(figures: Vec<Figure>) -> ModelRc<FigureItem> {
    model(
        figures.into_iter().map(|item| FigureItem { value: shared(&item.value), label: shared(&item.label) }).collect(),
    )
}

fn refresh_overview(state: &State, globals: &AppState<'_>) {
    globals.set_backups_path(shared(&backups_dir().map_or_default(|directory| display(&directory))));
    let library = state.library.as_ref().map(|(_, library)| library);
    let usage = library.and_then(|_| disk_usage(&state.volume).ok());
    let device = state.survey.as_ref().zip(library).map_or_default(|(survey, library)| {
        device_rows(&survey.device, library, usage.as_ref())
            .into_iter()
            .map(|(label, value)| FigureItem { label: shared(label), value: shared(&value) })
            .collect()
    });
    globals.set_device_rows(model(device));
    globals.set_library_stats(stats(library.map_or_default(library_figures)));
    globals.set_drive_pending(string_model(library.map_or_default(drive_pending)));
    let survey = state.survey.as_ref();
    globals.set_unindexed(string_model(survey.map_or_default(|survey| survey.unindexed.clone())));
    globals.set_changes_summary(shared(survey.map_or_default(|survey| survey.changes.0.as_str())));
    globals.set_changes(string_model(survey.map_or_default(|survey| survey.changes.1.clone())));
    let junk = survey.map_or_default(|survey| junk_summary(&survey.clean));
    globals.set_junk_rows(model(
        junk.into_iter()
            .map(|(label, items, size)| JunkRow { label: shared(&label), count: count(items), size: shared(&size) })
            .collect(),
    ));
    let total = survey.map_or_else(|| NOTHING.to_owned(), |survey| format_size(survey.clean.total_junk_size()));
    globals.set_junk_total(shared(&total));
}

fn refresh_tidy(state: &State, globals: &AppState<'_>) {
    let survey = state.survey.as_ref();
    globals.set_shelve_count(count(survey.map_or(0, |survey| survey.shelve.len())));
    globals.set_shelve_lines(string_model(survey.map_or_default(|survey| shelve_preview(&survey.shelve))));
    globals.set_clean_count(count(survey.map_or(0, Survey::clean_count)));
    globals.set_clean_needs_reload(survey.is_some_and(|survey| survey.clean.volume_changed(&state.volume)));
    let (pending_all, pending_stale) = state.pending_imports.counts();
    globals.set_pending_lines(string_model(state.pending_imports.lines()));
    globals.set_pending_count(count(pending_all));
    globals.set_pending_stale_count(count(pending_stale));
    globals.set_clean_lines(string_model(
        survey.map_or_default(|survey| clean_preview(&survey.clean, survey.missing_markers)),
    ));
}

fn refresh_import(state: &State, globals: &AppState<'_>) {
    let files: Vec<FileRow> = state
        .files
        .iter()
        .map(|path| {
            let (name, folder) = file_parts(path);
            FileRow {
                path: shared(&path.display().to_string()),
                name: shared(&name),
                folder: shared(&folder),
                kind: shared(&file_kind(path)),
                selected: state.import_draft.selected.contains(path),
                marked: state.import_draft.has_extras(path),
            }
        })
        .collect();
    globals.set_files(model(files));
    match &state.import_result {
        Some(result) => {
            globals.set_import_result(result.kind);
            globals.set_import_result_title(shared(&result.title));
            globals.set_import_result_lines(string_model(&result.lines));
        }
        None => globals.set_import_result(ResultKind::None),
    }
}

/// 一個資料夾的列、說明與摘要（「2 個檔案，880B」）；Kobo 沒接上時是空的。
/// 螢幕保護程式圖片帶縮圖（`pictures`）與選取狀態
fn managed_parts(
    listing: Option<&Listing>,
    pictures: Option<&ScreensaverSession>,
) -> (ModelRc<ManagedRow>, ModelRc<SharedString>, SharedString) {
    let Some(listing) = listing else { return (model(Vec::new()), string_model(Vec::<String>::new()), shared("")) };
    let rows = listing
        .entries
        .iter()
        .map(|entry| {
            let thumbnail = pictures.and_then(|session| session.pictures(&entry.path, entry.size));
            ManagedRow {
                name: shared(&entry.name),
                detail: shared(&entry.summary()),
                note: shared(&listing.entry_note(entry).unwrap_or_default()),
                has_thumbnail: thumbnail.is_some(),
                thumbnail: thumbnail.map_or_default(|(small, _)| small),
                selected: pictures.is_some_and(|session| session.selected.as_deref() == Some(entry.name.as_str())),
            }
        })
        .collect();
    let summary = format!("{} 個檔案，{}", listing.entries.len(), format_size(listing.total_size()));
    (model(rows), string_model(listing.notes()), shared(&summary))
}

fn refresh_managed(state: &State, globals: &AppState<'_>) {
    let survey = state.survey.as_ref();
    let (font_rows, font_notes, font_summary) = managed_parts(survey.map(|survey| &survey.fonts), None);
    globals.set_font_rows(font_rows);
    globals.set_font_notes(font_notes);
    globals.set_font_summary(font_summary);
    let screensaver = survey.map(|survey| &survey.screensaver);
    // 縮圖要解碼圖片：只在「字型與螢幕保護」頁顯示時才做（其他頁的重畫不碰圖片）
    let shown = globals.get_page() == MANAGED_PAGE;
    let session = shown.then_some(&state.screensaver);
    let (image_rows, image_notes, image_summary) = managed_parts(screensaver, session);
    globals.set_screensaver_rows(image_rows);
    globals.set_screensaver_notes(image_notes);
    globals.set_screensaver_summary(image_summary);
    // 選的那張已經不在清單裡（移除了、重新讀取後不見了）時不顯示預覽
    let selected = state
        .screensaver
        .selected
        .as_deref()
        .and_then(|name| screensaver.and_then(|listing| listing.entries.iter().find(|entry| entry.name == name)));
    globals.set_screensaver_selected(shared(selected.map_or("", |entry| entry.name.as_str())));
    globals.set_screensaver_selected_stem(shared(&selected.map_or_default(|entry| selected_stem(&entry.name))));
    globals.set_screensaver_preview_caption(shared(&selected.map_or_default(Entry::summary)));
    let preview = selected.filter(|_| shown).and_then(|entry| state.screensaver.pictures(&entry.path, entry.size));
    globals.set_screensaver_has_preview(preview.is_some());
    globals.set_screensaver_preview(preview.map_or_default(|(_, large)| large));
}

fn refresh_overlays(state: &State, globals: &AppState<'_>) {
    globals.set_busy(state.busy.is_some());
    globals.set_busy_text(shared(state.busy.as_deref().unwrap_or("")));
    let dialog = &state.dialog;
    globals.set_dialog_visible(dialog.visible);
    globals.set_dialog_kind(dialog.kind.unwrap_or(DialogKind::Info));
    globals.set_dialog_title(shared(&dialog.title));
    // 有可收合清單時，內容在清單的位置切成前後兩段
    let split = dialog.details.as_ref().map_or(dialog.lines.len(), |details| details.position.min(dialog.lines.len()));
    let (before, after) = dialog.lines.split_at(split);
    globals.set_dialog_lines(string_model(before));
    globals.set_dialog_lines_after(string_model(after));
    globals.set_dialog_confirm_text(shared(&dialog.confirm_text));
    globals.set_dialog_discard_text(shared(&dialog.discard_text));
    globals.set_dialog_cancel_text(shared(&dialog.cancel_text));
    globals.set_dialog_destructive(dialog.destructive);
    let details = dialog.details.as_ref();
    globals.set_dialog_details_title(shared(details.map_or("", |details| details.title.as_str())));
    globals.set_dialog_details(string_model(details.map_or(&[][..], |details| details.items.as_slice())));
    globals.set_dialog_details_expanded(details.is_some_and(|details| details.expanded));
    let preview = dialog.preview.as_ref();
    globals.set_dialog_preview_rows(change_rows(preview.map_or(&[][..], |preview| preview.items.as_slice())));
    globals.set_dialog_preview_warnings(string_model(preview.map_or(&[][..], |preview| preview.warnings.as_slice())));
    globals.set_dialog_preview_summary(shared(preview.map_or("", |preview| preview.summary.as_str())));
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::{Rgb, RgbImage};
    use slint::{ComponentHandle, Model};

    use super::*;
    use crate::fixtures::make_library;
    use crate::gui::nav::NavPage;
    use crate::gui::ui::AppWindow;

    /// 縮圖只在「字型與螢幕保護」頁產生：切到那一頁後的那次畫面更新（`Leave::Page` 會呼叫 refresh、
    /// `gui --tab fonts` 在第一次重新讀取前就設好頁碼）要把縮圖帶出來
    #[test]
    fn thumbnails_appear_once_the_managed_page_is_shown() {
        i_slint_backend_testing::init_no_event_loop();
        let volume = tempfile::tempdir().unwrap();
        let directory = volume.path().join(".kobo/screensaver");
        fs::create_dir_all(&directory).unwrap();
        RgbImage::from_pixel(60, 80, Rgb([1, 2, 3])).save(directory.join("夜空.png")).unwrap();
        let mut state = State::new(volume.path().to_path_buf());
        state.survey = Some(Survey::scan(volume.path(), &make_library(&[], &[], &[]), (String::new(), Vec::new())));
        let window = AppWindow::new().unwrap();
        let globals = window.global::<AppState<'_>>();
        let thumbnails =
            |shown: &AppState<'_>| shown.get_screensaver_rows().iter().map(|row| row.has_thumbnail).collect::<Vec<_>>();
        globals.set_page(NavPage::Overview.index());
        refresh_managed(&state, &globals);
        assert_eq!(thumbnails(&globals), [false], "別頁不解碼圖片");
        globals.set_page(MANAGED_PAGE);
        refresh_managed(&state, &globals);
        assert_eq!(thumbnails(&globals), [true], "切到這一頁後的畫面更新帶出縮圖");
    }

    #[test]
    fn usage_ratio_handles_large_and_empty_disks() {
        assert!((usage_ratio(1, 4) - 0.25).abs() < f32::EPSILON);
        assert!((usage_ratio(u64::MAX >> 1, u64::MAX) - 0.5).abs() < 0.001);
        assert!(usage_ratio(0, 0).abs() < f32::EPSILON);
    }
}
