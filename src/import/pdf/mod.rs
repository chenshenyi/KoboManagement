//! PDF 最佳化：在 Mac 上先把每頁裁掉白邊、畫成螢幕大小的灰階圖，放進 Kobo 的是「每頁一張圖」的 PDF，
//! 翻頁時不用再算字型與向量。頁數、頁序跟原檔一樣，每頁記下對應原檔的哪個範圍（`writing` 的頁面對應），
//! 手寫筆記之後才對得回原檔。不改原檔；代價是不能選字、搜尋，目錄（書籤）也不會帶過去。

mod geometry;
mod render;
mod writing;

use std::fs;
use std::io;
use std::num::NonZero;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use hayro::RenderCache;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{LoadPdfError, Pdf, PdfData};
use sha2::{Digest as _, Sha256};

use crate::covers::book::store::hex;
use crate::device::layout::HIDDEN_PREFIX;
use crate::problem::{Outcome, Problem};
use geometry::{crop_boxes, round_to};
use render::{interpreter_settings, render_region, scan_page};
use writing::{EncodedImage, OutputPage, SourceInfo, write_pdf};

/// 輸出圖的最大寬高（像素）：Kobo Sage 的螢幕（1440×1920，300 ppi）
pub const SCREEN_PIXELS: (u16, u16) = (1440, 1920);
/// 寫到一半的輸出檔：以「.」開頭，Kobo 不會匯入
const PARTIAL_SUFFIX: &str = ".part";
/// 最佳化過的 PDF 目錄裡的鍵（`writing` 寫出）
const OPTIMIZED_MARKER: &[u8] = b"/KoboManagement";

/// 最佳化的結果，印在匯入結果裡
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptimizedPdf {
    pub pages: usize,
    pub source_bytes: u64,
    pub output_bytes: u64,
}

fn load_error(source: &Path, error: LoadPdfError) -> Problem {
    let reason = match error {
        LoadPdfError::Decryption(_) => "有加密或密碼保護，不能最佳化",
        LoadPdfError::Invalid => "讀不懂這個 PDF，不能最佳化",
    };
    Problem::Fatal(format!("{}：{reason}", source.display()))
}

fn open(data: &PdfData, source: &Path) -> Outcome<Pdf> {
    Pdf::new(data.clone()).map_err(|error| load_error(source, error))
}

/// 一個執行緒的工作：自己開一份 PDF 與快取（hayro 的快取不能跨執行緒），依序領下一頁來算
fn work_pages<T>(
    data: &PdfData,
    source: &Path,
    next: &AtomicUsize,
    work: &(dyn for<'a> Fn(usize, &'a Page<'a>, &RenderCache<'a>, &InterpreterSettings) -> T + Sync),
) -> Outcome<Vec<(usize, T)>> {
    let pdf = open(data, source)?;
    let cache = RenderCache::new();
    let settings = interpreter_settings();
    let mut done = Vec::new();
    loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(page) = pdf.pages().get(index) else { return Ok(done) };
        done.push((index, work(index, page, &cache, &settings)));
    }
}

/// 用所有 CPU 核心算每一頁，結果照頁序排好
fn each_page<T: Send>(
    data: &PdfData,
    source: &Path,
    pages: usize,
    work: &(dyn for<'a> Fn(usize, &'a Page<'a>, &RenderCache<'a>, &InterpreterSettings) -> T + Sync),
) -> Outcome<Vec<T>> {
    let workers = thread::available_parallelism().map_or(1, NonZero::get).clamp(1, pages.max(1));
    let next = AtomicUsize::new(0);
    let crashed = || Problem::Fatal(format!("{}：畫 PDF 頁面時出錯，這個檔案不能最佳化", source.display()));
    let finished: Vec<Outcome<Vec<(usize, T)>>> = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers).map(|_| scope.spawn(|| work_pages(data, source, &next, work))).collect();
        handles.into_iter().map(|handle| handle.join().map_err(|_panic| crashed()).and_then(|result| result)).collect()
    });
    let mut slots: Vec<Option<T>> = (0..pages).map(|_| None).collect();
    for result in finished {
        for (index, value) in result? {
            if let Some(slot) = slots.get_mut(index) {
                *slot = Some(value);
            }
        }
    }
    slots.into_iter().map(|slot| slot.ok_or_else(crashed)).collect()
}

/// 保留範圍縮放到螢幕裡（等比例、不放大超過螢幕）的像素大小
fn output_pixels(width: f64, height: f64) -> (u16, u16) {
    let (screen_width, screen_height) = SCREEN_PIXELS;
    let scale = (f64::from(screen_width) / width).min(f64::from(screen_height) / height);
    (round_to(width * scale, screen_width).max(1), round_to(height * scale, screen_height).max(1))
}

/// 匯入時的最佳化：讀 source、寫到 destination（先寫成同資料夾的隱藏暫存檔再改名，Kobo 不會匯入寫到一半的檔）
pub fn optimize_pdf(source: &Path, destination: &Path) -> Outcome<OptimizedPdf> {
    let failed = |step: &str, error: io::Error| Problem::Fatal(format!("{step} 失敗：{error}"));
    let bytes = fs::read(source).map_err(|error| failed(&format!("讀取 {}", source.display()), error))?;
    let (output, optimized) = optimize_pdf_bytes(bytes, source).map_err(|problem| match problem {
        Problem::Fatal(message) => Problem::Fatal(format!("{message}（不勾「PDF 最佳化」就會照原樣複製）")),
        other @ (Problem::Usage(_) | Problem::Refused(_) | Problem::Restored(_) | Problem::RestoreFailed(_)) => other,
    })?;
    write_atomically(destination, &output)
        .map_err(|error| failed(&format!("寫入 {}", destination.display()), error))?;
    Ok(optimized)
}

/// 是這個工具最佳化過的 PDF（目錄有 `/KoboManagement`；目錄一律不壓縮寫出，直接找位元組就好）
pub fn is_optimized(bytes: &[u8]) -> bool {
    bytes.windows(OPTIMIZED_MARKER.len()).any(|window| window == OPTIMIZED_MARKER)
}

/// 最佳化 bytes（原檔的內容，source 只用在訊息裡），回傳輸出的內容
pub fn optimize_pdf_bytes(bytes: Vec<u8>, source: &Path) -> Outcome<(Vec<u8>, OptimizedPdf)> {
    let sha256 = hex(&Sha256::digest(&bytes));
    let source_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let data = PdfData::from(bytes);
    let pdf = open(&data, source)?;
    let page_count = pdf.pages().len();
    let scans = each_page(&data, source, page_count, &|_, page, cache, settings| scan_page(page, cache, settings))?;
    let boxes = crop_boxes(&scans);
    let pages = each_page(&data, source, page_count, &|index, page, cache, settings| {
        let source_box = boxes.get(index).copied().unwrap_or_default();
        let pixels = output_pixels(source_box.width(), source_box.height());
        let image = EncodedImage::encode(&render_region(page, cache, settings, source_box, pixels));
        OutputPage { source_page: index, source_box, image }
    })?;
    let metadata = pdf.metadata();
    let info = SourceInfo {
        title: metadata.title.as_deref(),
        author: metadata.author.as_deref(),
        sha256: &sha256,
        pages: page_count,
    };
    let output = write_pdf(&pages, &info);
    let output_bytes = u64::try_from(output.len()).unwrap_or(u64::MAX);
    Ok((output, OptimizedPdf { pages: page_count, source_bytes, output_bytes }))
}

fn write_atomically(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = destination.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory)?;
    let name = destination.file_name().unwrap_or_default().to_string_lossy();
    let partial = directory.join(format!("{HIDDEN_PREFIX}{name}{PARTIAL_SUFFIX}"));
    let written = fs::write(&partial, bytes).and_then(|()| fs::rename(&partial, destination));
    if written.is_err() {
        // 暫存檔可能沒建立或已改名，刪不到不影響回報原本的錯誤
        fs::remove_file(&partial).unwrap_or_default();
    }
    written
}

#[cfg(test)]
mod tests {
    use hayro::kurbo::Rect;

    use super::*;

    #[test]
    fn output_fits_the_screen_keeping_aspect_ratio() {
        let cases = [((300.0, 400.0), (1440, 1920)), ((600.0, 400.0), (1440, 960)), ((100.0, 400.0), (480, 1920))];
        for ((width, height), expected) in cases {
            assert_eq!(output_pixels(width, height), expected, "{width}×{height}");
        }
    }

    /// 用自己寫出的 PDF 當原檔再最佳化一次：頁數不變、頁面對應指回原檔、白邊被裁掉
    #[test]
    fn optimizes_a_pdf_end_to_end() {
        let mut pixels = vec![255; 60 * 80];
        for row in 20..60 {
            for column in 15..45 {
                pixels[row * 60 + column] = 0;
            }
        }
        let image = EncodedImage::encode(&render::Gray { width: 60, height: 80, pixels });
        let page = OutputPage { source_page: 0, source_box: Rect::new(0.0, 0.0, 600.0, 800.0), image };
        let info = SourceInfo { title: None, author: None, sha256: "", pages: 1 };
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("原檔.pdf");
        fs::write(&source, write_pdf(&[page.clone(), page], &info)).unwrap();
        let destination = directory.path().join("Books/原檔.pdf");

        let result = optimize_pdf(&source, &destination).unwrap();
        assert_eq!(result.pages, 2);
        let optimized = Pdf::new(fs::read(&destination).unwrap()).unwrap();
        let (width, height) = optimized.pages()[1].render_dimensions();
        assert!((300.0..=320.0).contains(&width) && (400.0..=420.0).contains(&height), "裁掉白邊：{width}×{height}");
        assert_eq!(fs::read_dir(directory.path().join("Books")).unwrap().count(), 1, "不留暫存檔");
        assert!(is_optimized(&fs::read(&destination).unwrap()) && !is_optimized(b"%PDF-1.7 not optimized"));
    }

    #[test]
    fn unreadable_pdf_is_refused_without_writing() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("壞掉.pdf");
        fs::write(&source, b"not a pdf").unwrap();
        let destination = directory.path().join("out.pdf");
        let message = optimize_pdf(&source, &destination).unwrap_err().to_string();
        assert!(message.contains("讀不懂") && message.contains("照原樣複製"), "{message}");
        assert!(!destination.exists());
    }
}
