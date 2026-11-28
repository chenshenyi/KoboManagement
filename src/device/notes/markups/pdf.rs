//! 把多張圖合成一份 PDF（純函式）：一頁一張圖，圖一張一張拿、拿到就壓縮（同時只有一張完整的圖在記憶體），RGB 以 FlateDecode（zlib）嵌入、不失真；頁面大小以 300 DPI
//! （Kobo 螢幕的密度）換算成點。只用到 PDF 1.4 最基本的物件，自己寫比多一個 PDF 套件省。

use image::RgbImage;
use miniz_oxide::deflate::compress_to_vec_zlib;

const HEADER: &[u8] = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n";
const DOTS_PER_INCH: f64 = 300.0;
const POINTS_PER_INCH: f64 = 72.0;
const COMPRESSION_LEVEL: u8 = 6;
const CATALOG: usize = 1;
const PAGES: usize = 2;
/// 每頁三個物件：頁面、內容、圖
const OBJECTS_PER_PAGE: usize = 3;
const IMAGE_NAME: &str = "Page";

fn points(pixels: u32) -> String {
    format!("{:.2}", f64::from(pixels) * POINTS_PER_INCH / DOTS_PER_INCH)
}

const fn page_object(index: usize) -> usize {
    PAGES + 1 + index * OBJECTS_PER_PAGE
}

/// 物件依編號順序寫出（1 目錄、2 頁面清單，接著每頁的頁面、內容、圖），位移依序記下
struct Writer {
    bytes: Vec<u8>,
    offsets: Vec<usize>,
}

impl Writer {
    fn object(&mut self, dictionary: &str, stream: Option<&[u8]>) {
        self.offsets.push(self.bytes.len());
        let number = self.offsets.len();
        self.bytes.extend_from_slice(format!("{number} 0 obj\n{dictionary}\n").as_bytes());
        if let Some(stream) = stream {
            self.bytes.extend_from_slice(b"stream\n");
            self.bytes.extend_from_slice(stream);
            self.bytes.extend_from_slice(b"\nendstream\n");
        }
        self.bytes.extend_from_slice(b"endobj\n");
    }

    fn finish(mut self) -> Vec<u8> {
        let start = self.bytes.len();
        let size = self.offsets.len() + 1;
        let entries = self.offsets.iter().map(|offset| format!("{offset:010} 00000 n \n")).collect::<Vec<_>>().concat();
        let table = format!(
            "xref\n0 {size}\n0000000000 65535 f \n{entries}trailer\n<< /Size {size} /Root {CATALOG} 0 R >>\n\
             startxref\n{start}\n%%EOF\n"
        );
        self.bytes.extend_from_slice(table.as_bytes());
        self.bytes
    }
}

/// 一頁一張圖的 PDF；`images` 要剛好 `page_count` 張（頁面清單先寫），拿到錯誤就停下回傳那個錯誤
pub fn pdf_bytes<Error>(
    page_count: usize,
    images: impl IntoIterator<Item = Result<RgbImage, Error>>,
) -> Result<Vec<u8>, Error> {
    let mut writer = Writer { bytes: HEADER.to_vec(), offsets: Vec::new() };
    writer.object(&format!("<< /Type /Catalog /Pages {PAGES} 0 R >>"), None);
    let kids: Vec<String> = (0..page_count).map(|index| format!("{} 0 R", page_object(index))).collect();
    writer.object(&format!("<< /Type /Pages /Kids [{}] /Count {page_count} >>", kids.join(" ")), None);
    for (index, image) in images.into_iter().take(page_count).enumerate() {
        let image = image?;
        let page = page_object(index);
        let (width, height) = (points(image.width()), points(image.height()));
        writer.object(
            &format!(
                "<< /Type /Page /Parent {PAGES} 0 R /MediaBox [0 0 {width} {height}] \
                 /Resources << /XObject << /{IMAGE_NAME} {} 0 R >> >> /Contents {} 0 R >>",
                page + 2,
                page + 1
            ),
            None,
        );
        let content = format!("q {width} 0 0 {height} 0 0 cm /{IMAGE_NAME} Do Q");
        writer.object(&format!("<< /Length {} >>", content.len()), Some(content.as_bytes()));
        let pixels = compress_to_vec_zlib(image.as_raw(), COMPRESSION_LEVEL);
        writer.object(
            &format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>",
                image.width(),
                image.height(),
                pixels.len()
            ),
            Some(&pixels),
        );
    }
    Ok(writer.finish())
}
