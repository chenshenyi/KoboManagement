use std::fs;
use std::path::Path;
use std::str;

use image::{ImageFormat, Rgba, RgbaImage};

use super::pdf::pdf_bytes;
use super::*;
use crate::device::reading::Annotation;

const SQUARE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="5"><rect x="0" y="0" width="5" height="5" fill="black"/></svg>"#;
const BLACK: [u8; 3] = [0, 0, 0];
const WHITE: [u8; 3] = [255, 255, 255];

fn item(book: &str, kind: AnnotationKind, bookmark_id: &str) -> NoteItem {
    NoteItem {
        book_id: format!("file:///mnt/onboard/Books/{book}.epub"),
        book_title: book.to_owned(),
        author: String::new(),
        bookmark_id: bookmark_id.to_owned(),
        stored_text: String::new(),
        annotation: Annotation {
            kind,
            chapter: String::new(),
            chapter_percent: None,
            text: String::new(),
            note: String::new(),
            created: String::new(),
        },
    }
}

fn page(book: &str) -> MarkupPage {
    MarkupPage { item: item(book, AnnotationKind::Markup, "id"), image: None, strokes: None }
}

fn tree(svg: &str) -> Tree {
    Tree::from_data(svg.as_bytes(), &strokes_options()).unwrap()
}

/// 寫一頁合成樣本到 Kobo 的 .kobo/markups：20×10 的白色 JPEG 與左半黑色方塊的筆跡
fn write_sample(volume: &Path, bookmark_id: &str) {
    let folder = volume.join(MARKUPS_RELATIVE);
    fs::create_dir_all(&folder).unwrap();
    // JPEG 沒有透明度，存 RGB
    RgbImage::from_pixel(20, 10, image::Rgb(WHITE))
        .save_with_format(folder.join(format!("{bookmark_id}.jpg")), ImageFormat::Jpeg)
        .unwrap();
    fs::write(folder.join(format!("{bookmark_id}.svg")), SQUARE).unwrap();
}

#[test]
fn pages_find_files_by_bookmark_id_and_skip_other_kinds() {
    let volume = tempfile::tempdir().unwrap();
    write_sample(volume.path(), "markup-1");
    fs::write(volume.path().join(MARKUPS_RELATIVE).join("only-strokes.svg"), SQUARE).unwrap();
    let items = [
        item("甲", AnnotationKind::Markup, "markup-1"),
        item("甲", AnnotationKind::Highlight, "markup-1"),
        item("甲", AnnotationKind::Markup, "only-strokes"),
        item("甲", AnnotationKind::Markup, "missing"),
        // 會跑出資料夾的 BookmarkID 不當檔名用
        item("甲", AnnotationKind::Markup, "../markups/markup-1"),
        item("甲", AnnotationKind::Markup, ""),
    ];
    let references: Vec<&NoteItem> = items.iter().collect();
    let pages = markup_pages(volume.path(), &references);
    let labels: Vec<(&str, &str)> =
        pages.iter().map(|page| (page.item.bookmark_id.as_str(), page.files_label())).collect();
    assert_eq!(
        labels,
        [
            ("markup-1", "頁面＋筆跡"),
            ("only-strokes", "只有筆跡"),
            ("missing", "找不到檔案"),
            ("../markups/markup-1", "找不到檔案"),
            ("", "找不到檔案"),
        ]
    );
}

#[test]
fn strokes_scale_to_the_page_image() {
    let background = RgbaImage::from_pixel(20, 10, Rgba([255, 255, 255, 255]));
    let composed = compose(Some(background), Some(&tree(SQUARE))).unwrap();
    assert_eq!(composed.dimensions(), (20, 10));
    // SVG 是 10×5、方塊在左半；放大兩倍後左半是黑的、右半還是白的
    assert_eq!(composed.get_pixel(3, 3).0, BLACK);
    assert_eq!(composed.get_pixel(15, 5).0, WHITE);
}

#[test]
fn strokes_without_page_image_are_on_white_and_image_alone_is_kept() {
    let composed = compose(None, Some(&tree(SQUARE))).unwrap();
    assert_eq!(composed.dimensions(), (10, 5));
    assert_eq!((composed.get_pixel(1, 1).0, composed.get_pixel(8, 1).0), (BLACK, WHITE));
    let gray = RgbaImage::from_pixel(4, 3, Rgba([90, 90, 90, 255]));
    assert_eq!(compose(Some(gray), None).unwrap().get_pixel(2, 2).0, [90, 90, 90]);
}

#[test]
fn compose_refuses_missing_and_oversized_pages() {
    assert!(compose(None, None).unwrap_err().contains("找不到"));
    let huge = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100000" height="100000"></svg>"#;
    assert!(compose(None, Some(&tree(huge))).unwrap_err().contains("太大"));
}

#[test]
fn png_names_number_pages_per_book() {
    let pages = [page("甲/乙: 上"), page("甲/乙: 上"), page("丙")];
    let references: Vec<&MarkupPage> = pages.iter().collect();
    assert_eq!(png_names(&references), ["甲_乙_ 上 手寫 01.png", "甲_乙_ 上 手寫 02.png", "丙 手寫 01.png"]);
}

#[test]
fn pdf_has_one_page_per_image_and_a_valid_cross_reference_table() {
    let images = [RgbImage::from_pixel(300, 600, image::Rgb(WHITE)), RgbImage::from_pixel(30, 60, image::Rgb(BLACK))];
    let bytes = pdf_bytes(images.len(), images.iter().cloned().map(Ok::<_, ()>)).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(bytes.starts_with(b"%PDF-1.4\n"));
    assert!(text.ends_with("%%EOF\n"));
    assert_eq!(text.matches("/Type /Page ").count(), 2);
    assert!(text.contains("/Count 2"));
    // 300 DPI：300×600 像素是 72×144 點
    assert!(text.contains("/MediaBox [0 0 72.00 144.00]"), "{text}");
    // 圖是壓縮過的二進位資料，位移要用位元組算
    // 「startxref」裡也有 xref，找行首的
    let xref = bytes.windows(6).rposition(|window| window == b"\nxref\n").unwrap() + 1;
    let table = str::from_utf8(&bytes[xref..]).unwrap();
    let start: usize = table.lines().rev().nth(1).unwrap().parse().unwrap();
    assert_eq!(start, xref);
    let offsets: Vec<usize> = table
        .lines()
        .skip(3)
        .take_while(|line| line.ends_with(" n "))
        .map(|line| line.get(..10).unwrap().parse().unwrap())
        .collect();
    assert_eq!(offsets.len(), 2 + 3 * images.len());
    for (index, offset) in offsets.iter().enumerate() {
        let expected = format!("{} 0 obj\n", index + 1);
        assert!(bytes[*offset..].starts_with(expected.as_bytes()), "物件 {} 的位移不對", index + 1);
    }
}

#[test]
fn exports_write_png_and_pdf_and_do_not_overwrite() {
    let volume = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    write_sample(volume.path(), "markup-1");
    let marked = item("星河旅人", AnnotationKind::Markup, "markup-1");
    let pages = markup_pages(volume.path(), &[&marked, &marked]);
    let written = export_pngs(volume.path(), &pages, output.path(), false).unwrap();
    assert_eq!(written.len(), 2);
    let decoded = image::open(&written[0]).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (20, 10));
    // 已存在：一個都不寫（第二個檔刪掉後重跑，不會補寫出來）
    fs::remove_file(&written[1]).unwrap();
    let refused = export_pngs(volume.path(), &pages, output.path(), false).unwrap_err();
    assert!(refused.message().contains("已經存在"), "{}", refused.message());
    assert!(!written[1].exists());
    let pdf = output.path().join("手寫.pdf");
    assert_eq!(export_pdf(volume.path(), &pages, &pdf, false).unwrap(), 2);
    assert!(fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
    assert!(export_pdf(volume.path(), &pages, &pdf, false).is_err());
    assert_eq!(export_pdf(volume.path(), &pages, &pdf, true).unwrap(), 2);
}

#[test]
fn exports_refuse_kobo_and_pages_without_files() {
    let volume = tempfile::tempdir().unwrap();
    write_sample(volume.path(), "markup-1");
    let marked = item("星河旅人", AnnotationKind::Markup, "markup-1");
    let pages = markup_pages(volume.path(), &[&marked]);
    let on_kobo = export_pdf(volume.path(), &pages, &volume.path().join("手寫.pdf"), true).unwrap_err();
    assert!(on_kobo.message().contains("不能存到 Kobo"), "{}", on_kobo.message());
    let missing = item("星河旅人", AnnotationKind::Markup, "missing");
    let output = tempfile::tempdir().unwrap();
    let empty = markup_pages(volume.path(), &[&missing]);
    let refused = export_pdf(volume.path(), &empty, &output.path().join("手寫.pdf"), false).unwrap_err();
    assert!(refused.message().contains("沒有可以匯出的手寫頁"), "{}", refused.message());
}

#[test]
fn pdf_stops_at_the_first_failed_page() {
    let pages = [Ok(RgbImage::new(2, 2)), Err("第 2 頁壞了"), Ok(RgbImage::new(2, 2))];
    assert_eq!(pdf_bytes(pages.len(), pages), Err("第 2 頁壞了"));
}

#[test]
fn strokes_ignore_external_images() {
    // 一張存在的紅色 PNG，蓋滿整頁
    let folder = tempfile::tempdir().unwrap();
    let picture = folder.path().join("red.png");
    RgbImage::from_pixel(10, 5, image::Rgb([255, 0, 0])).save(&picture).unwrap();
    let element = format!(r#"<image href="{}" x="0" y="0" width="10" height="5"/>"#, picture.display());
    let with_image = SQUARE.replace("<rect", &format!("{element}<rect"));
    let background = || Some(RgbaImage::from_pixel(20, 10, Rgba([255, 255, 255, 255])));
    // 照預設的選項會讀進來（確認這個測試抓得到）
    let loaded = Tree::from_data(with_image.as_bytes(), &Options::default()).unwrap();
    assert_eq!(compose(background(), Some(&loaded)).unwrap().get_pixel(15, 5).0, [255, 0, 0]);
    // 筆跡的選項不讀外部檔案：跟沒有這個元素時一樣；從 Kobo 上的檔案讀（render_page）也一樣
    let expected = compose(background(), Some(&tree(SQUARE))).unwrap();
    assert_eq!(compose(background(), Some(&tree(&with_image))).unwrap(), expected);
    let volume = tempfile::tempdir().unwrap();
    write_sample(volume.path(), "markup-1");
    fs::write(volume.path().join(MARKUPS_RELATIVE).join("markup-1.svg"), &with_image).unwrap();
    let marked = item("甲", AnnotationKind::Markup, "markup-1");
    let page = markup_pages(volume.path(), &[&marked]).remove(0);
    let plain = tempfile::tempdir().unwrap();
    write_sample(plain.path(), "markup-1");
    let plain_page = markup_pages(plain.path(), &[&marked]).remove(0);
    assert_eq!(render_page(&page).unwrap(), render_page(&plain_page).unwrap());
}
