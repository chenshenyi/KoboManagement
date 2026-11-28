use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use image::{ImageBuffer, Rgba, RgbaImage};

use super::backup::find_backup;
use super::rendering::load_source;
use super::writing::{apply_cover, apply_restore, cover_status, plan_cover, plan_restore};
use super::*;
use crate::device::library::Book;
use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, titled};

const NOVEL_IMAGE_ID: &str = "file____mnt_onboard_Books_小說_書海奇航_kepub_epub";

fn book(content_id: &str) -> Book {
    Book { downloaded: true, format: BookFormat::Epub, ..titled(content_id, "書") }
}

#[test]
fn image_id_replaces_separators_and_prefers_database_value() {
    assert_eq!(derived_image_id(NOVEL_EPUB), NOVEL_IMAGE_ID);
    assert_eq!(derived_image_id("file:///mnt/onboard/a b,c.pdf"), "file____mnt_onboard_a_b,c_pdf");
    let stored = Book { image_id: "從資料庫".to_owned(), ..book(NOVEL_EPUB) };
    assert_eq!(image_id_of(&stored), "從資料庫");
    assert_eq!(image_id_of(&book(NOVEL_EPUB)), NOVEL_IMAGE_ID);
}

#[test]
fn hash_uses_utf16_code_units() {
    for (image_id, expected) in [("", 0), ("abc", 26_499), (NOVEL_IMAGE_ID, 132_584_690)] {
        assert_eq!(cover_hash(image_id), expected, "{image_id}");
    }
}

#[test]
fn cache_path_uses_low_two_bytes_of_hash() {
    assert_eq!(
        cache_relative(NOVEL_IMAGE_ID, CacheKind::LibraryGrid),
        format!(".kobo-images/242/20/{NOVEL_IMAGE_ID} - N3_LIBRARY_GRID.parsed")
    );
    assert_eq!(cache_relative("abc", CacheKind::Full), ".kobo-images/131/103/abc - N3_FULL.parsed");
}

#[test]
fn fit_matches_sizes_kobo_produced() {
    // 真機快照裡同一張原圖的三種尺寸（只有數字）
    for (source, kind, expected) in [
        ((1324, 1872), CacheKind::LibraryFull, (355, 502)),
        ((1324, 1872), CacheKind::LibraryGrid, (149, 211)),
        ((1404, 1816), CacheKind::LibraryFull, (355, 459)),
        ((1203, 1872), CacheKind::LibraryGrid, (143, 223)),
        ((600, 800), CacheKind::Full, (1404, 1872)),
        ((3000, 1000), CacheKind::LibraryGrid, (149, 50)),
        ((1, 10_000), CacheKind::LibraryGrid, (1, 223)),
    ] {
        let fitted = fit_within(Size { width: source.0, height: source.1 }, kind.bounds());
        assert_eq!((fitted.width, fitted.height), expected, "{source:?} {kind:?}");
    }
}

#[test]
fn refusals() {
    assert!(refusal(&titled(STORE_ID, "書城")).is_some_and(|reason| reason.contains("書城")));
    let pending = Book { downloaded: false, ..book(TOUR_PDF) };
    assert!(refusal(&pending).is_some_and(|reason| reason.contains("下載")));
    let other = Book { format: BookFormat::Other, ..book(TOUR_PDF) };
    assert!(refusal(&other).is_some());
    assert_eq!(refusal(&book(TOUR_PDF)), None);
}

fn write_png(path: &Path, width: u32, height: u32) {
    let image: RgbaImage =
        ImageBuffer::from_fn(width, height, |x, _| Rgba([200, 10, 10, if x == 0 { 0 } else { 255 }]));
    image.save(path).unwrap();
}

#[test]
fn images_load_and_non_images_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let png = directory.path().join("圖.png");
    write_png(&png, 4, 6);
    let source = load_source(&png).unwrap();
    assert_eq!(source.size, Size { width: 4, height: 6 });
    let text = directory.path().join("不是圖.txt");
    fs::write(&text, b"hello").unwrap();
    assert!(load_source(&text).is_err_and(|reason| reason.contains("JPEG、PNG")));
    let broken = directory.path().join("壞掉.png");
    fs::write(&broken, b"\x89PNG broken").unwrap();
    assert!(load_source(&broken).is_err_and(|reason| reason.contains("解碼圖片")));
}

#[test]
fn apply_backs_up_once_and_restore_puts_everything_back() {
    let root = tempfile::tempdir().unwrap();
    let volume = root.path().join("KOBOeReader");
    let backups = root.path().join("covers");
    let novel = book(NOVEL_EPUB);
    // 原本只有書庫清單那一種
    let original = cache_path(&volume, NOVEL_IMAGE_ID, CacheKind::LibraryFull);
    fs::create_dir_all(original.parent().unwrap()).unwrap();
    fs::write(&original, b"original cover").unwrap();
    let image = root.path().join("新封面.png");
    write_png(&image, 60, 80);

    let plan = plan_cover(&volume, cover_status(&volume, &backups, &novel), &image, false).unwrap();
    let after = apply_cover(&volume, &backups, &plan).unwrap();
    let sizes: Vec<Option<Size>> = after.files.iter().map(|file| file.size).collect();
    assert_eq!(
        sizes,
        [
            Some(Size { width: 1404, height: 1872 }),
            Some(Size { width: 355, height: 473 }),
            Some(Size { width: 149, height: 199 })
        ]
    );
    let backup = after.backup.clone().unwrap();
    assert_eq!(fs::read(backup.file(CacheKind::LibraryFull).unwrap()).unwrap(), b"original cover");
    assert_eq!(backup.file(CacheKind::Full), None);
    let mode = fs::metadata(backup.file(CacheKind::LibraryFull).unwrap()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // 再換一次：備份不覆蓋，還是原封面
    let again = plan_cover(&volume, after, &image, false).unwrap();
    let after_again = apply_cover(&volume, &backups, &again).unwrap();
    assert_eq!(
        fs::read(after_again.backup.as_ref().unwrap().file(CacheKind::LibraryFull).unwrap()).unwrap(),
        b"original cover"
    );

    let restored = apply_restore(&volume, &backups, &plan_restore(after_again).unwrap()).unwrap();
    assert_eq!(fs::read(&original).unwrap(), b"original cover");
    let existing: Vec<bool> = restored.files.iter().map(|file| file.exists).collect();
    assert_eq!(existing, [false, true, false]);
    assert_eq!(restored.backup, None);
    assert_eq!(find_backup(&backups, NOVEL_IMAGE_ID, NOVEL_EPUB), None);
    assert!(plan_restore(restored).is_err_and(|problem| problem.message().contains("沒有原封面的備份")));
}

#[test]
fn store_books_are_refused_before_reading_the_image() {
    let root = tempfile::tempdir().unwrap();
    let status = cover_status(root.path(), root.path(), &titled(STORE_ID, "書城"));
    let refused = plan_cover(root.path(), status, &root.path().join("不存在.png"), false);
    assert!(refused.is_err_and(|problem| problem.message().contains("書城")));
}
