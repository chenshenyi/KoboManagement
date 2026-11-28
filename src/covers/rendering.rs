//! 把使用者選的圖片做成 Kobo 封面快取的 JPEG：等比例縮放到每種尺寸的框（`CacheKind::bounds`），
//! 透明的地方鋪白色，存成 300 DPI 的 JFIF（跟真機快照的快取檔一樣）。

use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::{JpegEncoder, PixelDensity};
use image::codecs::png::PngEncoder;
use image::imageops::{FilterType, resize};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, Rgb, RgbImage};

use super::book::package::CoverFormat;
use super::{CacheKind, Size, fit_within};

const JPEG_QUALITY: u8 = 90;
const JPEG_DENSITY_DPI: u16 = 300;
const OPAQUE: u16 = 255;
const WHITE: u16 = 255;
/// 只接受這兩種格式（Kobo 的快取本身是 JPEG）
const ACCEPTED: [ImageFormat; 2] = [ImageFormat::Jpeg, ImageFormat::Png];
pub const ACCEPTED_LABEL: &str = "JPEG、PNG";

/// 解碼好的來源圖片
#[derive(Debug, Clone)]
pub struct SourceImage {
    pub path: PathBuf,
    pub size: Size,
    pixels: RgbImage,
}

impl SourceImage {
    pub const fn pixels(&self) -> &RgbImage {
        &self.pixels
    }
}

/// 透明像素鋪在白底上（直接丟掉 alpha 會變黑）
fn flatten_on_white(image: &DynamicImage) -> RgbImage {
    let rgba = image.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [red, green, blue, alpha] = rgba.get_pixel(x, y).0;
        let blend = |channel: u8| {
            let mixed = u16::from(channel) * u16::from(alpha) + WHITE * (OPAQUE - u16::from(alpha));
            u8::try_from(mixed.div_euclid(OPAQUE)).unwrap_or(u8::MAX)
        };
        Rgb([blend(red), blend(green), blend(blue)])
    })
}

/// 讀圖片並解碼。不是 JPEG／PNG、壞掉的檔案回傳原因
pub fn load_source(path: &Path) -> Result<SourceImage, String> {
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|error| format!("讀取圖片 {}：{error}", path.display()))?;
    if !reader.format().is_some_and(|format| ACCEPTED.contains(&format)) {
        return Err(format!("{} 不是 {ACCEPTED_LABEL} 圖片", path.display()));
    }
    let image = reader.decode().map_err(|error| format!("解碼圖片 {}：{error}", path.display()))?;
    let pixels = if image.color().has_alpha() { flatten_on_white(&image) } else { image.to_rgb8() };
    Ok(SourceImage { path: path.to_path_buf(), size: Size { width: pixels.width(), height: pixels.height() }, pixels })
}

/// 等比例縮放成這種尺寸（視窗的預覽也用這個）
pub fn resized(source: &SourceImage, kind: CacheKind) -> RgbImage {
    let size = fit_within(source.size, kind.bounds());
    resize(&source.pixels, size.width, size.height, FilterType::Lanczos3)
}

/// 這種尺寸的快取檔內容（JPEG）與它的尺寸
pub fn render(source: &SourceImage, kind: CacheKind) -> Result<(Size, Vec<u8>), String> {
    let resized = resized(source, kind);
    let size = Size { width: resized.width(), height: resized.height() };
    let mut bytes = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
    encoder.set_pixel_density(PixelDensity::dpi(JPEG_DENSITY_DPI));
    encoder.encode_image(&resized).map_err(|error| format!("產生 {} 的封面：{error}", kind.name()))?;
    Ok((size, bytes.into_inner()))
}

/// 書檔裡的封面圖要寫的內容：比全螢幕框大時等比例縮小（不放大），轉成原本的格式
pub fn encode_book_cover(source: &SourceImage, format: CoverFormat) -> Result<(Size, Vec<u8>), String> {
    let bounds = CacheKind::Full.bounds();
    let fits = source.size.width <= bounds.width && source.size.height <= bounds.height;
    let pixels = if fits { source.pixels.clone() } else { resized(source, CacheKind::Full) };
    let size = Size { width: pixels.width(), height: pixels.height() };
    let mut bytes = Cursor::new(Vec::new());
    let encoded = match format {
        CoverFormat::Png => {
            PngEncoder::new(&mut bytes).write_image(pixels.as_raw(), size.width, size.height, ExtendedColorType::Rgb8)
        }
        CoverFormat::Jpeg => {
            let mut encoder = JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
            encoder.set_pixel_density(PixelDensity::dpi(JPEG_DENSITY_DPI));
            encoder.encode_image(&pixels)
        }
    };
    encoded.map_err(|error| format!("產生書檔裡的封面圖：{error}"))?;
    Ok((size, bytes.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn transparent_pixels_become_white() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("半透明.png");
        RgbaImage::from_fn(2, 1, |x, _| Rgba([0, 0, 0, if x == 0 { 0 } else { 255 }])).save(&path).unwrap();
        let source = load_source(&path).unwrap();
        assert_eq!(source.pixels.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(source.pixels.get_pixel(1, 0).0, [0, 0, 0]);
    }
}
