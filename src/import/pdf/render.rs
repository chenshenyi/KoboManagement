//! 用 hayro 把 PDF 頁面畫成灰階點陣：掃描內容範圍用的小圖，以及裁好、縮放到螢幕大小的成品。

use std::fs;
use std::sync::{Arc, OnceLock};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_interpret::hayro_cmap::CidFamily;
use hayro::hayro_interpret::util::TransformExt as _;
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::{Affine, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{RenderCache, RenderSettings, render_into};

use super::geometry::{PageScan, round_to};

/// PDF 沒有內嵌中日文字型時改用 macOS 內建的黑體（依序找第一個存在的）；hayro 內建的只有西文標準字型
const CJK_FALLBACK_FONTS: [&str; 2] =
    ["/System/Library/Fonts/STHeiti Medium.ttc", "/System/Library/Fonts/Hiragino Sans GB.ttc"];
/// 掃描內容範圍時的小圖長邊（像素）
const SCAN_LONG_SIDE: f64 = 400.0;
/// 比這個暗的像素算內容（0 黑、255 白）
const DARK: u8 = 200;
/// 一列（一行）至少要有這麼多個暗像素才算內容：略過掃描書的零星雜點
const MIN_DARK_PIXELS: usize = 3;

/// 灰階點陣，一個像素一個位元組，逐列由上而下
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gray {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u8>,
}

fn cjk_font() -> Option<FontData> {
    static FONT: OnceLock<Option<FontData>> = OnceLock::new();
    FONT.get_or_init(|| {
        CJK_FALLBACK_FONTS.iter().find_map(|path| fs::read(path).ok()).map(|data| -> FontData { Arc::new(data) })
    })
    .clone()
}

/// hayro 的預設設定，只多了中日文字型的替代
pub fn interpreter_settings() -> InterpreterSettings {
    InterpreterSettings {
        font_resolver: Arc::new(|query| match query {
            FontQuery::Standard(font) => Some(font.get_font_data()),
            FontQuery::Fallback(fallback) => {
                let cjk = fallback.character_collection.as_ref().is_some_and(|collection| {
                    matches!(collection.family, CidFamily::AdobeCNS1 | CidFamily::AdobeGB1 | CidFamily::AdobeJapan1)
                });
                cjk.then(cjk_font)
                    .flatten()
                    .map(|data| (data, 0))
                    .or_else(|| Some(fallback.pick_standard_font().get_font_data()))
            }
        }),
        ..InterpreterSettings::default()
    }
}

/// 把頁面上的 region（顯示座標，點）畫成 width×height 的灰階，背景白色
pub fn render_region<'a>(
    page: &'a Page<'a>,
    cache: &RenderCache<'a>,
    settings: &InterpreterSettings,
    region: Rect,
    (width, height): (u16, u16),
) -> Gray {
    let mut context = RenderContext::new(width, height);
    let transform = Affine::scale_non_uniform(f64::from(width) / region.width(), f64::from(height) / region.height())
        * Affine::translate((-region.x0, -region.y0))
        * page.initial_transform(true).to_kurbo();
    render_into(page, cache, settings, &RenderSettings::default(), &mut context, transform);
    context.flush();
    let mut pixmap = Pixmap::new(width, height);
    let rasterizer = RasterizerSettings { target_init: TargetInit::Clear(WHITE), ..RasterizerSettings::default() };
    context.render_with(&mut pixmap, &mut Resources::default(), rasterizer);
    // 背景不透明，premultiplied 跟一般的 RGB 相同；亮度用 BT.601 的整數近似
    let pixels = pixmap
        .data()
        .iter()
        .map(|pixel| {
            let luma = u32::from(pixel.r) * 77 + u32::from(pixel.g) * 150 + u32::from(pixel.b) * 29;
            u8::try_from(luma >> 8).unwrap_or(u8::MAX)
        })
        .collect();
    Gray { width, height, pixels }
}

/// 頁面的顯示大小（點）
pub fn page_size(page: &Page<'_>) -> (f64, f64) {
    let (width, height) = page.render_dimensions();
    (f64::from(width), f64::from(height))
}

/// 第一個與最後一個至少有 `MIN_DARK_PIXELS` 個暗像素的位置（最後一個不含）
fn dark_span(counts: &[usize]) -> Option<(usize, usize)> {
    let first = counts.iter().position(|count| *count >= MIN_DARK_PIXELS)?;
    let last = counts.iter().rposition(|count| *count >= MIN_DARK_PIXELS)?;
    Some((first, last + 1))
}

/// 有內容的範圍（像素）：x0、y0、x1、y1，右、下不含
pub fn content_pixels(gray: &Gray) -> Option<(usize, usize, usize, usize)> {
    let width = usize::from(gray.width);
    let mut columns = vec![0; width];
    let mut rows = Vec::with_capacity(usize::from(gray.height));
    for row in gray.pixels.chunks(width.max(1)) {
        let mut dark = 0;
        for (column, pixel) in columns.iter_mut().zip(row) {
            if *pixel < DARK {
                *column += 1;
                dark += 1;
            }
        }
        rows.push(dark);
    }
    let (x0, x1) = dark_span(&columns)?;
    let (y0, y1) = dark_span(&rows)?;
    Some((x0, y0, x1, y1))
}

fn to_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

/// 用長邊 `SCAN_LONG_SIDE` 像素的小圖找出頁面有內容的範圍（點）
pub fn scan_page<'a>(page: &'a Page<'a>, cache: &RenderCache<'a>, settings: &InterpreterSettings) -> PageScan {
    let (width, height) = page_size(page);
    let scale = SCAN_LONG_SIDE / width.max(height).max(1.0);
    let pixels = (round_to(width * scale, u16::MAX).max(1), round_to(height * scale, u16::MAX).max(1));
    let gray = render_region(page, cache, settings, Rect::new(0.0, 0.0, width, height), pixels);
    let x_scale = width / f64::from(pixels.0);
    let y_scale = height / f64::from(pixels.1);
    let content = content_pixels(&gray).map(|(x0, y0, x1, y1)| {
        Rect::new(to_f64(x0) * x_scale, to_f64(y0) * y_scale, to_f64(x1) * x_scale, to_f64(y1) * y_scale)
    });
    PageScan { width, height, content }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(width: u16, rows: &[&str]) -> Gray {
        let pixels = rows.iter().flat_map(|row| row.chars().map(|cell| if cell == '#' { 0 } else { 255 })).collect();
        Gray { width, height: u16::try_from(rows.len()).unwrap(), pixels }
    }

    #[test]
    fn content_ignores_isolated_specks() {
        let page = gray(8, &["#.......", "........", "..###...", "..###...", "..###...", "........"]);
        assert_eq!(content_pixels(&page), Some((2, 2, 5, 5)), "左上角的雜點不算");
        assert_eq!(content_pixels(&gray(4, &["....", "...."])), None);
    }
}
