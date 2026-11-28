//! 筆記頁的「手寫」清單與書庫側欄的手寫頁：讀取時合成預覽（`device::notes::markups`，跟 CLI 的 `markups` 同一組函式）、
//! 篩選、寫到畫面，與匯出（單頁 PNG、資料夾 PNG、合成 PDF；存檔規則同 `save_export`，不能存到 Kobo）。

use std::path::Path;
use std::rc::Rc;

use image::DynamicImage;
use image::RgbImage;
use image::imageops::FilterType;
use rfd::FileDialog;
use slint::{Image, ModelRc, Rgb8Pixel, SharedPixelBuffer};

use super::NoteFilter;
use super::view::single_book;
use crate::device::notes::markups::{
    MarkupPage, export_pdf, export_png, export_pngs, file_stem, markup_pages, render_page,
};
use crate::device::notes::{NoteItem, location};
use crate::device::reading::{AnnotationKind, kobo_time};
use crate::gui::shell::Gui;
use crate::gui::ui::{DialogKind, MarkupRow};
use crate::gui::view::{model, shared};

/// 預覽的寬度（像素）；清單裡縮小顯示，筆跡還看得清楚
const PREVIEW_WIDTH: u32 = 480;
const PREVIEW_MAX_HEIGHT: u32 = 2_000;
const PDF_FILE: &str = "Kobo 手寫";
const PDF_FILTER: &str = "PDF";
const PDF_EXTENSION: &str = "pdf";
const PNG_FILTER: &str = "PNG";
const PNG_EXTENSION: &str = "png";
const SAVE_TITLE: &str = "匯出手寫";
const FOLDER_TITLE: &str = "選擇存放 PNG 的資料夾";
const PDF_BUSY: &str = "正在合成手寫 PDF…";
const PNG_BUSY: &str = "正在匯出手寫 PNG…";

/// 一頁手寫與它的預覽（縮小過的合成圖，合成失敗時是原因）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkupEntry {
    pub page: MarkupPage,
    pub preview: Result<RgbImage, String>,
}

fn preview(page: &MarkupPage) -> Result<RgbImage, String> {
    let image = render_page(page)?;
    if image.width() <= PREVIEW_WIDTH {
        return Ok(image);
    }
    // 等比例縮到寬 PREVIEW_WIDTH 以內（高度上限只是防呆）
    Ok(DynamicImage::ImageRgb8(image).resize(PREVIEW_WIDTH, PREVIEW_MAX_HEIGHT, FilterType::Triangle).to_rgb8())
}

/// 標註裡的手寫頁，合成好預覽（找不到檔案的也列出，預覽是原因）
pub fn load_entries(volume: &Path, items: &[NoteItem]) -> Vec<MarkupEntry> {
    let markups: Vec<&NoteItem> = items.iter().filter(|item| item.annotation.kind == AnnotationKind::Markup).collect();
    markup_pages(volume, &markups)
        .into_iter()
        .map(|page| {
            let preview = preview(&page);
            MarkupEntry { page, preview }
        })
        .collect()
}

/// 篩選後的手寫頁（保持原本的順序）
pub fn filter_entries(entries: &[MarkupEntry], keep: impl Fn(&MarkupEntry) -> bool) -> Vec<&MarkupEntry> {
    entries.iter().filter(|entry| keep(entry)).collect()
}

fn slint_image(image: &RgbImage) -> Image {
    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(image.as_raw(), image.width(), image.height()))
}

/// 畫面上符合篩選的手寫頁；`index` 是在全部手寫頁裡的位置（匯出單頁時用）
pub fn markup_rows(entries: &[MarkupEntry], keep: impl Fn(&MarkupEntry) -> bool) -> ModelRc<MarkupRow> {
    model(
        entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| keep(entry))
            .map(|(index, entry)| {
                let annotation = &entry.page.item.annotation;
                MarkupRow {
                    index: i32::try_from(index).unwrap_or_default(),
                    book: shared(&entry.page.item.book_title),
                    location: shared(&location(&annotation.chapter, annotation.chapter_percent)),
                    created: shared(&kobo_time(&annotation.created)),
                    files: shared(entry.page.files_label()),
                    preview: entry.preview.as_ref().map_or_default(slint_image),
                    problem: shared(entry.preview.as_ref().err().map_or("", String::as_str)),
                }
            })
            .collect(),
    )
}

fn pages_of(entries: &[&MarkupEntry]) -> Vec<MarkupPage> {
    entries.iter().map(|entry| entry.page.clone()).collect()
}

/// 筆記頁「手寫」清單目前篩選的頁
fn filtered_pages(gui: &Gui) -> Vec<MarkupPage> {
    let state = gui.state.borrow();
    pages_of(&filter_entries(&state.notes.pages, |entry| state.notes.shows_page(entry)))
}

/// 書庫側欄選了一本時這本書的頁
fn book_pages(gui: &Gui) -> (String, Vec<MarkupPage>) {
    let state = gui.state.borrow();
    let Some(book) = single_book(&state).map(str::to_owned) else { return (String::new(), Vec::new()) };
    let filter = NoteFilter { book: Some(book), ..NoteFilter::default() };
    let pages = pages_of(&filter_entries(&state.notes.pages, |entry| filter.matches(&entry.page.item)));
    let title = pages.first().map_or_default(|page| page.item.book_title.clone());
    (title, pages)
}

/// 合成 PDF：存檔視窗選了既有的檔案時 macOS 會先問要不要取代，選了取代就是明確要覆寫
fn save_pdf(gui: &Rc<Gui>, stem: &str, pages: Vec<MarkupPage>) {
    let volume = gui.state.borrow().volume.clone();
    let Some(output) = FileDialog::new()
        .set_title(SAVE_TITLE)
        .set_file_name(format!("{}.{PDF_EXTENSION}", file_stem(stem)))
        .add_filter(PDF_FILTER, &[PDF_EXTENSION])
        .save_file()
    else {
        return;
    };
    gui.spawn(
        PDF_BUSY,
        move || export_pdf(&volume, &pages, &output, true).map(|count| (count, output)),
        |gui, result| match result {
            Ok((count, saved)) => gui.show(
                DialogKind::Info,
                "已匯出",
                vec![format!("{count} 頁手寫（PDF），存在："), saved.display().to_string()],
            ),
            Err(problem) => gui.show_error(problem.message()),
        },
    );
}

/// 筆記頁「合成 PDF…」：目前篩選的手寫頁
pub fn export_pdf_filtered(gui: &Rc<Gui>) {
    save_pdf(gui, PDF_FILE, filtered_pages(gui));
}

/// 書庫側欄「合成 PDF…」：這本書的手寫頁
pub fn export_pdf_book(gui: &Rc<Gui>) {
    let (title, pages) = book_pages(gui);
    save_pdf(gui, &format!("{title} 手寫"), pages);
}

/// 筆記頁「PNG 存到資料夾…」：每頁一個檔；選資料夾沒有取代的確認，已存在的檔一律拒絕、一個都不寫
pub fn export_pngs_filtered(gui: &Rc<Gui>) {
    let pages = filtered_pages(gui);
    let volume = gui.state.borrow().volume.clone();
    let Some(folder) = FileDialog::new().set_title(FOLDER_TITLE).pick_folder() else { return };
    gui.spawn(
        PNG_BUSY,
        move || export_pngs(&volume, &pages, &folder, false).map(|written| (written.len(), folder)),
        |gui, result| match result {
            Ok((count, saved)) => gui.show(
                DialogKind::Info,
                "已匯出",
                vec![format!("{count} 頁手寫（PNG），存在："), saved.display().to_string()],
            ),
            Err(problem) => gui.show_error(problem.message()),
        },
    );
}

/// 單頁「存成 PNG…」
pub fn export_page_png(gui: &Gui, index: i32) {
    let state = gui.state.borrow();
    let volume = state.volume.clone();
    let Some(page) =
        usize::try_from(index).ok().and_then(|index| state.notes.pages.get(index)).map(|entry| entry.page.clone())
    else {
        return;
    };
    drop(state);
    let name = format!("{} 手寫.{PNG_EXTENSION}", file_stem(&page.item.book_title));
    let Some(output) = FileDialog::new()
        .set_title(SAVE_TITLE)
        .set_file_name(name)
        .add_filter(PNG_FILTER, &[PNG_EXTENSION])
        .save_file()
    else {
        return;
    };
    match export_png(&volume, &page, &output, true) {
        Ok(()) => gui.show(
            DialogKind::Info,
            "已匯出",
            vec!["1 頁手寫（PNG），存在：".to_owned(), output.display().to_string()],
        ),
        Err(problem) => gui.show_error(problem.message()),
    }
}
