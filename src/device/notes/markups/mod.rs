//! 手寫註解（唯讀）：在頁面上手寫時，`Bookmark` 多一列 `Type = 'markup'`，頁面截圖存成
//! `.kobo/markups/<BookmarkID>.jpg`、筆跡存成同名的 `.svg`（依研究與合成樣本，未在真機驗證）。
//!
//! 這裡找出每則手寫對應的檔案（`markup_pages`，順序跟 `query_notes` 一樣：書、章節、章節內位置）、
//! 把筆跡疊到頁面上（`render_page`）、匯出成 PNG 或合成一份 PDF（`pdf`）。只讀 Kobo 上的檔案，
//! 匯出檔照 `export::check_output` 的規則存在電腦上（不能存到 Kobo、既有檔要明確選擇才覆寫）。

pub mod pdf;

#[cfg(test)]
mod tests;

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::slice;

use image::{ImageFormat, ImageReader, RgbImage, RgbaImage};
use resvg::tiny_skia::{Color, IntSize, Pixmap, Transform};
use resvg::usvg::{ImageHrefResolver, Options, Tree};

use super::export::{check_output, write_output};
use super::{NoteItem, location};
use crate::device::layout::sidecar;
use crate::device::reading::{AnnotationKind, kobo_time};
use crate::problem::{Outcome, Problem};

pub const MARKUPS_RELATIVE: &str = ".kobo/markups";
const IMAGE_SUFFIX: &str = ".jpg";
const STROKES_SUFFIX: &str = ".svg";
const PNG_EXTENSION: &str = "png";
/// 合成後的頁面最多這麼多像素（Kobo 的螢幕約 2–5 百萬）：擋掉尺寸寫錯的 SVG 吃光記憶體
const MAX_PIXELS: u64 = 40_000_000;
pub const SOURCE_NOTICE: &str = "手寫註解的檔案位置與格式依研究與合成樣本。";
const NO_MARKUPS: &str = "沒有符合的手寫註解。";
const NO_PAGES: &str = "沒有可以匯出的手寫頁（Kobo 上找不到對應的 .kobo/markups 檔案）。";

/// 一頁手寫：書籤列與 Kobo 上的檔案（找不到的是 None）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkupPage {
    pub item: NoteItem,
    /// 頁面截圖（`<BookmarkID>.jpg`）
    pub image: Option<PathBuf>,
    /// 筆跡（`<BookmarkID>.svg`）
    pub strokes: Option<PathBuf>,
}

impl MarkupPage {
    /// 至少有截圖或筆跡其中一個，才畫得出來
    pub const fn is_available(&self) -> bool {
        self.image.is_some() || self.strokes.is_some()
    }

    /// 檔案狀態（列表與側欄顯示）
    pub const fn files_label(&self) -> &'static str {
        match (&self.image, &self.strokes) {
            (Some(_), Some(_)) => "頁面＋筆跡",
            (Some(_), None) => "只有頁面截圖",
            (None, Some(_)) => "只有筆跡",
            (None, None) => "找不到檔案",
        }
    }
}

/// `BookmarkID` 當檔名用之前檢查：只收英數、`-`、`_`（擋掉 `/`、`..` 這類會跑出資料夾的值）
fn is_safe_id(bookmark_id: &str) -> bool {
    !bookmark_id.is_empty()
        && bookmark_id.chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

/// 手寫註解的檔案；`BookmarkID` 不能當檔名或檔案不存在時是 None
fn markup_file(volume: &Path, bookmark_id: &str, suffix: &str) -> Option<PathBuf> {
    if !is_safe_id(bookmark_id) {
        return None;
    }
    let path = sidecar(&volume.join(MARKUPS_RELATIVE).join(bookmark_id), suffix);
    path.is_file().then_some(path)
}

/// 標註裡的手寫，連同 Kobo 上對應的檔案（保持原本的順序）
pub fn markup_pages(volume: &Path, items: &[&NoteItem]) -> Vec<MarkupPage> {
    items
        .iter()
        .filter(|item| item.annotation.kind == AnnotationKind::Markup)
        .map(|item| MarkupPage {
            item: (*item).clone(),
            image: markup_file(volume, &item.bookmark_id, IMAGE_SUFFIX),
            strokes: markup_file(volume, &item.bookmark_id, STROKES_SUFFIX),
        })
        .collect()
}

/// 這頁的位置、時間與檔案狀態（例：「第二章 星港，章節 50% · 2026-03-05 08:00 · 頁面＋筆跡」）
pub fn page_line(page: &MarkupPage) -> String {
    let annotation = &page.item.annotation;
    [location(&annotation.chapter, annotation.chapter_percent), kobo_time(&annotation.created)]
        .into_iter()
        .filter(|part| !part.is_empty())
        .chain([page.files_label().to_owned()])
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 命令列的清單：依書分組、書內依順序編號，最後是檔案位置與格式來源的說明
pub fn markup_lines(pages: &[MarkupPage], missing: Option<&str>) -> Vec<String> {
    let mut lines = vec![format!("手寫註解 {} 頁", pages.len())];
    if pages.is_empty() {
        lines.push(missing.unwrap_or(NO_MARKUPS).to_owned());
    }
    let mut previous: Option<&str> = None;
    let mut number = 0;
    for page in pages {
        if previous != Some(page.item.book_id.as_str()) {
            previous = Some(&page.item.book_id);
            number = 0;
            lines.extend([String::new(), page.item.book_title.clone()]);
        }
        number += 1;
        lines.push(format!("  {number}. {}", page_line(page)));
    }
    lines.extend([String::new(), SOURCE_NOTICE.to_owned()]);
    lines
}

fn read_image(path: &Path) -> Result<RgbaImage, String> {
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|error| format!("讀不到頁面截圖 {}：{error}", path.display()))?;
    let image = reader.decode().map_err(|error| format!("頁面截圖 {} 解不開：{error}", path.display()))?;
    Ok(image.to_rgba8())
}

/// 解析筆跡的選項：`<image>` 只收內嵌的 `data:`，其他（檔案路徑、網址）一律不讀，
/// SVG 才不能讓我們去讀電腦或 Kobo 上的其他檔案
pub fn strokes_options() -> Options<'static> {
    Options {
        image_href_resolver: ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..ImageHrefResolver::default()
        },
        ..Options::default()
    }
}

fn read_strokes(path: &Path) -> Result<Tree, String> {
    let data = fs::read(path).map_err(|error| format!("讀不到筆跡 {}：{error}", path.display()))?;
    Tree::from_data(&data, &strokes_options())
        .map_err(|error| format!("筆跡 {} 不是可讀的 SVG：{error}", path.display()))
}

fn checked_size(width: u32, height: u32) -> Result<IntSize, String> {
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!("頁面太大（{width}×{height}），不合成"));
    }
    IntSize::from_wh(width, height).ok_or_else(|| format!("頁面尺寸不對（{width}×{height}）"))
}

/// 把筆跡疊到頁面上：大小以截圖為準，筆跡依 SVG 的尺寸縮放到截圖大小；沒有截圖時是白底、SVG 的大小
pub fn compose(background: Option<RgbaImage>, strokes: Option<&Tree>) -> Result<RgbImage, String> {
    let mut pixmap = match (background, strokes) {
        (Some(image), _) => {
            let size = checked_size(image.width(), image.height())?;
            // JPEG 沒有透明度，RGBA 直接就是 tiny-skia 要的預乘格式
            Pixmap::from_vec(image.into_raw(), size).ok_or("頁面截圖的像素資料不完整")?
        }
        (None, Some(tree)) => {
            let size = tree.size().to_int_size();
            let size = checked_size(size.width(), size.height())?;
            let mut pixmap = Pixmap::new(size.width(), size.height()).ok_or("筆跡的尺寸不對")?;
            pixmap.fill(Color::WHITE);
            pixmap
        }
        (None, None) => return Err("找不到這頁的頁面截圖與筆跡".to_owned()),
    };
    if let Some(tree) = strokes {
        let target = IntSize::from_wh(pixmap.width(), pixmap.height()).ok_or("頁面尺寸不對")?.to_size();
        let source = tree.size();
        let transform = Transform::from_scale(target.width() / source.width(), target.height() / source.height());
        resvg::render(tree, transform, &mut pixmap.as_mut());
    }
    let (width, height) = (pixmap.width(), pixmap.height());
    let rgb: Vec<u8> =
        pixmap.take().as_chunks::<4>().0.iter().flat_map(|pixel| pixel.iter().take(3).copied()).collect();
    RgbImage::from_raw(width, height, rgb).ok_or_else(|| "合成後的像素資料不完整".to_owned())
}

/// 讀 Kobo 上的檔案並合成這一頁
pub fn render_page(page: &MarkupPage) -> Result<RgbImage, String> {
    let background = page.image.as_deref().map(read_image).transpose()?;
    let strokes = page.strokes.as_deref().map(read_strokes).transpose()?;
    compose(background, strokes.as_ref())
}

pub fn png_bytes(image: &RgbImage) -> Result<Vec<u8>, String> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).map_err(|error| format!("編碼 PNG 失敗：{error}"))?;
    Ok(bytes.into_inner())
}

/// 檔名不能有「/」「:」
pub fn file_stem(text: &str) -> String {
    text.trim().chars().map(|character| if matches!(character, '/' | ':') { '_' } else { character }).collect()
}

/// 每頁的 PNG 檔名：「<書名> 手寫 01.png」，同一本書依順序編號
pub fn png_names(pages: &[&MarkupPage]) -> Vec<String> {
    let mut previous: Option<&str> = None;
    let mut number = 0;
    pages
        .iter()
        .map(|page| {
            if previous != Some(page.item.book_id.as_str()) {
                previous = Some(&page.item.book_id);
                number = 0;
            }
            number += 1;
            format!("{} 手寫 {number:02}.{PNG_EXTENSION}", file_stem(&page.item.book_title))
        })
        .collect()
}

fn available(pages: &[MarkupPage]) -> Outcome<Vec<&MarkupPage>> {
    let pages: Vec<&MarkupPage> = pages.iter().filter(|page| page.is_available()).collect();
    if pages.is_empty() { Err(Problem::Usage(NO_PAGES.to_owned())) } else { Ok(pages) }
}

fn rendered(page: &MarkupPage) -> Outcome<RgbImage> {
    render_page(page)
        .map_err(|reason| Problem::Fatal(format!("「{}」的手寫頁合成失敗：{reason}", page.item.book_title)))
}

/// 每頁存成一個 PNG 到 `folder`（要在電腦上、已存在）；先檢查全部檔名，有一個不行就一個都不寫。
/// 合成一頁寫一頁（同時只有一頁的完整圖在記憶體）；中途失敗時已寫出的檔案留著，訊息寫出寫了幾頁。回傳寫出的檔案
pub fn export_pngs(volume: &Path, pages: &[MarkupPage], folder: &Path, overwrite: bool) -> Outcome<Vec<PathBuf>> {
    let pages = available(pages)?;
    if !folder.is_dir() {
        return Err(Problem::Usage(format!("要存放的資料夾不存在：{}", folder.display())));
    }
    let outputs: Vec<PathBuf> = png_names(&pages).into_iter().map(|name| folder.join(name)).collect();
    for output in &outputs {
        check_output(volume, output, overwrite)?;
    }
    for (written, (output, page)) in outputs.iter().zip(pages).enumerate() {
        rendered(page)
            .and_then(|image| png_bytes(&image).map_err(Problem::Fatal))
            .and_then(|bytes| write_output(output, bytes))
            .map_err(|problem| problem.with_note(&format!("前面已寫出的 {written} 頁留在 {}", folder.display())))?;
    }
    Ok(outputs)
}

/// 一頁存成一個 PNG（視窗的「存成 PNG…」）
pub fn export_png(volume: &Path, page: &MarkupPage, output: &Path, overwrite: bool) -> Outcome {
    available(slice::from_ref(page))?;
    check_output(volume, output, overwrite)?;
    write_output(output, png_bytes(&rendered(page)?).map_err(Problem::Fatal)?)
}

/// 全部合成一份 PDF（一頁一張圖，合成一頁就壓縮一頁，同時只有一頁的完整圖在記憶體）；回傳頁數。失敗時不寫出檔案
pub fn export_pdf(volume: &Path, pages: &[MarkupPage], output: &Path, overwrite: bool) -> Outcome<usize> {
    let pages = available(pages)?;
    check_output(volume, output, overwrite)?;
    let bytes = pdf::pdf_bytes(pages.len(), pages.iter().map(|page| rendered(page)))?;
    write_output(output, bytes)?;
    Ok(pages.len())
}
