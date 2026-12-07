use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use image::{Rgb, RgbImage};
use jiff::Timestamp;
use miniz_oxide::deflate::compress_to_vec;

use super::archive::Archive;
use super::package::{CoverFormat, resolve};
use super::store::{BookWriter, EPUB_SUFFIX, book_backup_directory, intermediate_backups, original_backup};
use super::*;
use crate::covers::rendering::load_source;
use crate::device::database::fault::FaultPoint;
use crate::device::database::staging_path;
use crate::fixtures::titled;

const CONTENT_ID: &str = "file:///mnt/onboard/Books/小說/封面測試.epub";
const DRIVE_ID: &str = "file:///mnt/onboard/.kobo/google_drive/雲端小說.epub";
const RELATIVE: &str = "Books/小說/封面測試.epub";
const CONTAINER: &str = r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
const EPUB3_OPF: &str = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier>urn:uuid:1</dc:identifier></metadata><manifest><item id="c" href="../images/cover%20art.png" media-type="image/png" properties="cover-image"/><item id="t" href="text.xhtml" media-type="application/xhtml+xml"/></manifest></package>"#;
const EPUB2_OPF: &str = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata><meta name="cover" content="img"/></metadata><manifest><item id="img" href="cover.jpg" media-type="image/jpeg"/><item id="t" href="text.xhtml" media-type="application/xhtml+xml"/></manifest></package>"#;
const OLD_IMAGE: &[u8] = b"old cover bytes";
const TEXT: &[u8] = b"<html><body>\xe5\x85\xa7\xe6\x96\x87 text text text text text text</body></html>";

/// 測試用的 zip 項目：名稱、內容、是否 deflate、是否用資料描述
struct Item<'a>(&'a str, &'a [u8], bool, bool);

fn push16(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn push32(output: &mut Vec<u8>, value: usize) {
    output.extend_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
}

/// 最小的 zip 寫入器（測試資料用）：不壓縮或 deflate，可選資料描述
fn zip(items: &[Item<'_>], flag: u16) -> Vec<u8> {
    let mut output = Vec::new();
    let mut central = Vec::new();
    for Item(name, content, deflate, descriptor) in items {
        let data = if *deflate { compress_to_vec(content, 6) } else { content.to_vec() };
        let crc = usize::try_from(crc32fast::hash(content)).unwrap();
        let flags = flag | if *descriptor { 0x0008 } else { 0 };
        let method = if *deflate { 8 } else { 0 };
        let offset = output.len();
        push32(&mut output, 0x0403_4b50);
        push16(&mut output, 20);
        push16(&mut output, flags);
        push16(&mut output, method);
        push32(&mut output, 0x5a21_6c00);
        let (local_crc, local_compressed, local_size) =
            if *descriptor { (0, 0, 0) } else { (crc, data.len(), content.len()) };
        push32(&mut output, local_crc);
        push32(&mut output, local_compressed);
        push32(&mut output, local_size);
        push16(&mut output, u16::try_from(name.len()).unwrap());
        push16(&mut output, 0);
        output.extend_from_slice(name.as_bytes());
        output.extend_from_slice(&data);
        if *descriptor {
            push32(&mut output, 0x0807_4b50);
            push32(&mut output, crc);
            push32(&mut output, data.len());
            push32(&mut output, content.len());
        }
        push32(&mut central, 0x0201_4b50);
        push16(&mut central, 20);
        push16(&mut central, 20);
        push16(&mut central, flags);
        push16(&mut central, method);
        push32(&mut central, 0x5a21_6c00);
        push32(&mut central, crc);
        push32(&mut central, data.len());
        push32(&mut central, content.len());
        push16(&mut central, u16::try_from(name.len()).unwrap());
        for _ in 0..4 {
            push16(&mut central, 0);
        }
        push32(&mut central, 0);
        push32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let central_start = output.len();
    output.extend_from_slice(&central);
    push32(&mut output, 0x0605_4b50);
    push16(&mut output, 0);
    push16(&mut output, 0);
    push16(&mut output, u16::try_from(items.len()).unwrap());
    push16(&mut output, u16::try_from(items.len()).unwrap());
    push32(&mut output, central.len());
    push32(&mut output, central_start);
    push16(&mut output, 0);
    output
}

fn epub3(extra: &[Item<'_>]) -> Vec<u8> {
    let mut items = vec![
        Item("mimetype", b"application/epub+zip", false, false),
        Item("META-INF/container.xml", CONTAINER.as_bytes(), true, false),
        Item("OEBPS/content.opf", EPUB3_OPF.as_bytes(), true, true),
        Item("images/cover art.png", OLD_IMAGE, false, false),
        Item("OEBPS/text.xhtml", TEXT, true, true),
    ];
    items.extend(
        extra.iter().map(|Item(name, content, deflate, descriptor)| Item(name, content, *deflate, *descriptor)),
    );
    zip(&items, 0x0800)
}

fn epub2() -> Vec<u8> {
    zip(
        &[
            Item("mimetype", b"application/epub+zip", false, false),
            Item("META-INF/container.xml", CONTAINER.as_bytes(), false, false),
            Item("OEBPS/content.opf", EPUB2_OPF.as_bytes(), true, false),
            Item("OEBPS/cover.jpg", OLD_IMAGE, true, false),
            Item("OEBPS/text.xhtml", TEXT, true, false),
        ],
        0,
    )
}

struct Setup {
    root: tempfile::TempDir,
    book: Book,
    source: SourceImage,
}

impl Setup {
    fn new(content: &[u8]) -> Self {
        Self::with_id(CONTENT_ID, content)
    }

    fn with_id(content_id: &str, content: &[u8]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let volume = root.path().join("volume");
        let path = volume.join(relative_path(content_id).unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        let image = root.path().join("新封面.png");
        RgbImage::from_pixel(30, 45, Rgb([200, 10, 10])).save(&image).unwrap();
        let source = load_source(&image).unwrap();
        let book = Book { downloaded: true, format: BookFormat::Epub, ..titled(content_id, "封面測試") };
        Self { root, book, source }
    }

    fn volume(&self) -> PathBuf {
        self.root.path().join("volume")
    }

    fn path(&self) -> PathBuf {
        self.volume().join(relative_path(&self.book.content_id).unwrap())
    }

    fn backups(&self) -> PathBuf {
        self.root.path().join("kobo-backup-db")
    }

    fn writer(&self, faults: &[FaultPoint]) -> BookWriter {
        BookWriter {
            backup_root: self.backups(),
            now: "2026-11-25T05:00:00Z".parse::<Timestamp>().unwrap(),
            faults: faults.to_vec(),
            suffix: EPUB_SUFFIX,
        }
    }

    fn plan(&self) -> Outcome<BookPlan> {
        plan_book(&self.volume(), &self.book, &self.source)
    }

    fn directory(&self) -> PathBuf {
        book_backup_directory(&self.backups(), &self.book.content_id)
    }

    /// 最初的原書檔備份（沒有時 None）與中間版本
    fn backup_files(&self) -> (Option<PathBuf>, Vec<PathBuf>) {
        let original = original_backup(&self.directory(), &self.book.content_id, EPUB_SUFFIX).map(|backup| backup.path);
        (original, intermediate_backups(&self.directory(), EPUB_SUFFIX))
    }

    /// 用另一種顏色的圖規劃（每次寫出不同的內容）
    fn plan_in(&self, red: u8) -> BookPlan {
        let image = self.root.path().join(format!("封面{red}.png"));
        RgbImage::from_pixel(30, 45, Rgb([red, 10, 10])).save(&image).unwrap();
        plan_book(&self.volume(), &self.book, &load_source(&image).unwrap()).unwrap()
    }
}

fn entry_names(bytes: Vec<u8>) -> Vec<String> {
    let archive = Archive::parse(bytes).unwrap();
    ["mimetype", "META-INF/container.xml", "OEBPS/content.opf", "OEBPS/text.xhtml"]
        .iter()
        .filter(|name| archive.entry(name).is_some())
        .map(|name| (*name).to_owned())
        .collect()
}

mod adding;
mod parsing;
mod writing;
