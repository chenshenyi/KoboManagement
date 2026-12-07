//! 寫出最佳化後的 PDF：每頁一張 4 位元灰階圖（Kobo 的電子紙是 16 階灰），FlateDecode 壓縮；
//! 並記下每頁對應原始 PDF 的哪一頁、哪個範圍，之後手寫筆記才對得回原檔。
//!
//! 頁面對應（給 Plato 等閱讀器讀）：
//! - 目錄（Catalog）的 `/KoboManagement`：`/Version 1`、`/SourceSHA256`（原檔的 SHA-256，十六進位小寫）、`/SourcePages`（原檔頁數）。
//! - 每頁的 `/KoboManagementSource`：`/Page`（原檔的頁碼，從 0 起算）、`/Box [x0 y0 x1 y1]`（原頁的顯示座標，點，
//!   左上為原點、向下為正，已套用 `/Rotate` 與 `CropBox`）。輸出頁的 `MediaBox` 是 `[0 0 寬 高]`，寬高等於 `Box` 的寬高，
//!   所以輸出頁顯示座標的 (u, v) 對到原頁的 (x0 + u, y0 + v)，不用縮放。

use hayro::kurbo::Rect;
use miniz_oxide::deflate::compress_to_vec_zlib;
use pdf_writer::{Content, Filter, Finish as _, Name, Pdf, Ref, Str, TextStr};

use super::render::Gray;

const IMAGE_NAME: Name<'static> = Name(b"Im0");
const PRODUCER: &str = "Kobo 管理";
const FORMAT_VERSION: i32 = 1;
/// zlib 的壓縮等級（0–10）：6 是速度與大小的折衷
const COMPRESSION_LEVEL: u8 = 6;

/// 輸出的一頁：原頁的保留範圍與畫好的圖
#[derive(Debug, Clone, PartialEq)]
pub struct OutputPage {
    /// 原檔的頁碼（從 0 起算）
    pub source_page: usize,
    /// 原頁的保留範圍（顯示座標，點）
    pub source_box: Rect,
    pub image: EncodedImage,
}

/// 壓縮好的 4 位元灰階圖：每頁畫完就壓縮，整本書不用同時留著未壓縮的點陣
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedImage {
    pub width: u16,
    pub height: u16,
    /// zlib 壓縮（`FlateDecode`）的 16 階灰
    pub data: Vec<u8>,
}

impl EncodedImage {
    pub fn encode(gray: &Gray) -> Self {
        Self {
            width: gray.width,
            height: gray.height,
            data: compress_to_vec_zlib(&pack_gray4(gray), COMPRESSION_LEVEL),
        }
    }
}

/// 原檔的書籍資料（照原本的位元組寫回）與雜湊
#[derive(Debug, Clone, Copy)]
pub struct SourceInfo<'a> {
    pub title: Option<&'a [u8]>,
    pub author: Option<&'a [u8]>,
    pub sha256: &'a str,
    pub pages: usize,
}

/// 0–255 的灰階轉成 16 階，兩個像素擠一個位元組；每列從新的位元組開始（奇數寬度最後補白）
pub fn pack_gray4(gray: &Gray) -> Vec<u8> {
    let width = usize::from(gray.width).max(1);
    let mut packed = Vec::with_capacity(width.div_ceil(2) * usize::from(gray.height));
    for row in gray.pixels.chunks(width) {
        for pair in row.chunks(2) {
            let mut levels = pair.iter().map(|pixel| pixel >> 4);
            let high = levels.next().unwrap_or(0x0f);
            let low = levels.next().unwrap_or(0x0f);
            packed.push(high << 4 | low);
        }
    }
    packed
}

#[expect(clippy::as_conversions, clippy::cast_possible_truncation, reason = "頁面大小（點）f32 足夠")]
const fn to_f32(value: f64) -> f32 {
    value as f32
}

fn to_i32(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn write_page(pdf: &mut Pdf, ids: [Ref; 4], page: &OutputPage) {
    let [tree, page_id, content_id, image_id] = ids;
    let (width, height) = (to_f32(page.source_box.width()), to_f32(page.source_box.height()));
    let mut writer = pdf.page(page_id);
    writer.parent(tree).media_box(pdf_writer::Rect::new(0.0, 0.0, width, height)).contents(content_id);
    writer.resources().x_objects().pair(IMAGE_NAME, image_id);
    let source = &page.source_box;
    writer
        .insert(Name(b"KoboManagementSource"))
        .dict()
        .pair(Name(b"Page"), to_i32(page.source_page))
        .insert(Name(b"Box"))
        .array()
        .items([source.x0, source.y0, source.x1, source.y1].map(to_f32));
    writer.finish();

    let mut content = Content::new();
    content.save_state().transform([width, 0.0, 0.0, height, 0.0, 0.0]).x_object(IMAGE_NAME).restore_state();
    pdf.stream(content_id, &content.finish());

    let mut image = pdf.image_xobject(image_id, &page.image.data);
    image.filter(Filter::FlateDecode);
    image.width(i32::from(page.image.width)).height(i32::from(page.image.height));
    image.color_space().device_gray();
    image.bits_per_component(4);
}

pub fn write_pdf(pages: &[OutputPage], source: &SourceInfo<'_>) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let mut next = Ref::new(1);
    let catalog = next.bump();
    let tree = next.bump();
    let info = next.bump();
    let page_ids: Vec<[Ref; 3]> = pages.iter().map(|_| [next.bump(), next.bump(), next.bump()]).collect();

    let mut writer = pdf.catalog(catalog);
    writer.pages(tree);
    writer
        .insert(Name(b"KoboManagement"))
        .dict()
        .pair(Name(b"Version"), FORMAT_VERSION)
        .pair(Name(b"SourceSHA256"), Str(source.sha256.as_bytes()))
        .pair(Name(b"SourcePages"), to_i32(source.pages));
    writer.finish();
    pdf.pages(tree).kids(page_ids.iter().map(|[page, _, _]| *page)).count(to_i32(pages.len()));
    for (page, [page_id, content_id, image_id]) in pages.iter().zip(&page_ids) {
        write_page(&mut pdf, [tree, *page_id, *content_id, *image_id], page);
    }

    let mut document = pdf.document_info(info);
    if let Some(title) = source.title {
        document.pair(Name(b"Title"), Str(title));
    }
    if let Some(author) = source.author {
        document.pair(Name(b"Author"), Str(author));
    }
    document.producer(TextStr(PRODUCER));
    document.finish();
    pdf.finish()
}

#[cfg(test)]
mod tests {
    use hayro::hayro_syntax::Pdf as ReadPdf;
    use hayro::hayro_syntax::object::{Array, Dict};

    use super::*;

    #[test]
    fn packs_two_pixels_per_byte_and_pads_odd_rows() {
        let gray = Gray { width: 3, height: 2, pixels: vec![0x00, 0xff, 0x80, 0x10, 0x20, 0x30] };
        assert_eq!(pack_gray4(&gray), [0x0f, 0x8f, 0x12, 0x3f]);
    }

    #[test]
    fn written_pdf_reads_back_with_the_page_mapping() {
        let image = EncodedImage::encode(&Gray { width: 2, height: 2, pixels: vec![0, 255, 255, 0] });
        let page = OutputPage { source_page: 4, source_box: Rect::new(30.0, 40.0, 330.0, 440.0), image };
        let source = SourceInfo { title: Some("書名".as_bytes()), author: None, sha256: "ab12", pages: 9 };
        let pdf = ReadPdf::new(write_pdf(&[page], &source)).unwrap();
        let pages = pdf.pages();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].render_dimensions(), (300.0, 400.0), "頁面大小等於保留範圍");
        let mapping = pages[0].raw().get::<Dict<'_>>(Name(b"KoboManagementSource").0).unwrap();
        assert_eq!(mapping.get::<i32>(b"Page".as_slice()), Some(4));
        let corners: Vec<f32> = mapping.get::<Array<'_>>(b"Box".as_slice()).unwrap().iter::<f32>().collect();
        assert_eq!(corners, [30.0, 40.0, 330.0, 440.0]);
        assert_eq!(pdf.metadata().title.as_deref(), Some("書名".as_bytes()));
    }
}
