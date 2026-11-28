//! 解析、找封面、改寫 zip 的測試

use super::*;

#[test]
fn epub3_cover_is_replaced_and_everything_else_kept() {
    let setup = Setup::new(&epub3(&[]));
    let plan = setup.plan().unwrap();
    assert_eq!(plan.covers.len(), 1);
    assert_eq!(plan.covers[0].item.path, "images/cover art.png");
    assert_eq!(plan.covers[0].item.format, CoverFormat::Png);
    assert_eq!((plan.covers[0].size.width, plan.covers[0].size.height), (30, 45));
    let original = Archive::parse(fs::read(setup.path()).unwrap()).unwrap();
    let rewritten = Archive::parse(plan.rewritten.clone()).unwrap();
    assert!(rewritten.mimetype_first());
    for name in ["mimetype", "META-INF/container.xml", "OEBPS/content.opf", "OEBPS/text.xhtml"] {
        assert_eq!(rewritten.read(name).unwrap(), original.read(name).unwrap(), "{name}");
        let (before, after) = (original.entry(name).unwrap(), rewritten.entry(name).unwrap());
        assert_eq!(original.raw_data(before), rewritten.raw_data(after), "{name}");
    }
    let cover = rewritten.read("images/cover art.png").unwrap();
    assert!(cover.starts_with(b"\x89PNG"), "新封面是 PNG");
    assert_eq!(entry_names(plan.rewritten).len(), 4);
}

#[test]
fn epub2_meta_cover_is_written_as_jpeg() {
    let setup = Setup::new(&epub2());
    let plan = setup.plan().unwrap();
    assert_eq!(plan.covers[0].item.path, "OEBPS/cover.jpg");
    let rewritten = Archive::parse(plan.rewritten).unwrap();
    assert!(rewritten.read("OEBPS/cover.jpg").unwrap().starts_with(b"\xff\xd8"));
}

#[test]
fn unsupported_books_are_refused_with_reason() {
    let cases: [(&str, Vec<u8>, &str); 7] = [
        ("字型混淆", epub3(&[Item("META-INF/encryption.xml", b"<encryption/>", false, false)]), "encryption.xml"),
        ("DRM", epub3(&[Item("META-INF/rights.xml", b"<rights/>", false, false)]), "rights.xml"),
        ("重複名稱", epub3(&[Item("OEBPS/text.xhtml", b"again", false, false)]), "重複的檔名"),
        (
            "沒標 UTF-8 的中文檔名",
            zip(&[Item("mimetype", b"application/epub+zip", false, false), Item("圖.png", b"x", false, false)], 0),
            "沒有標示 UTF-8",
        ),
        (
            "沒宣告封面、OPF 擠在同一行",
            zip(
                &[
                    Item("mimetype", b"application/epub+zip", false, false),
                    Item("META-INF/container.xml", CONTAINER.as_bytes(), false, false),
                    Item(
                        "OEBPS/content.opf",
                        EPUB2_OPF.replace("name=\"cover\"", "name=\"x\"").as_bytes(),
                        false,
                        false,
                    ),
                ],
                0,
            ),
            "同一行",
        ),
        ("mimetype 被壓縮", zip(&[Item("mimetype", b"application/epub+zip", true, false)], 0), "mimetype"),
        ("不是 zip", b"not a zip at all, definitely not".to_vec(), "不是 zip"),
    ];
    for (label, content, needle) in cases {
        let setup = Setup::new(&content);
        let message = setup.plan().unwrap_err().message().to_owned();
        assert!(message.contains(needle), "{label}：{message}");
    }
}

#[test]
fn zip64_is_refused() {
    let mut content = epub3(&[]);
    let end = content.len() - 22;
    let mut locator = vec![0x50, 0x4b, 0x06, 0x07];
    locator.extend_from_slice(&[0; 16]);
    content.splice(end..end, locator);
    let message = Archive::parse(content).unwrap_err();
    assert!(message.contains("Zip64"), "{message}");
}

#[test]
fn pdf_and_store_books_are_refused() {
    let setup = Setup::new(&epub3(&[]));
    let pdf = Book { format: BookFormat::Pdf, ..setup.book };
    assert!(book_refusal(&pdf).unwrap().contains("PDF"));
    let store = Book { downloaded: true, format: BookFormat::Epub, ..titled("abc-store-id", "書城") };
    assert!(book_refusal(&store).unwrap().contains("書城"));
}

#[test]
fn href_resolution() {
    for (opf, href, expected) in [
        ("OEBPS/content.opf", "../images/cover%20art.png", Ok("images/cover art.png")),
        ("content.opf", "./img/c.jpg#frag", Ok("img/c.jpg")),
        ("OEBPS/content.opf", "%E5%B0%81%E9%9D%A2.jpg", Ok("OEBPS/封面.jpg")),
        ("content.opf", "../../x.jpg", Err("根目錄")),
        ("content.opf", "/abs.jpg", Err("相對路徑")),
    ] {
        match (resolve(opf, href), expected) {
            (Ok(found), Ok(wanted)) => assert_eq!(found, wanted, "{href}"),
            (Err(reason), Err(needle)) => assert!(reason.contains(needle), "{href}：{reason}"),
            (other, _) => panic!("{href}：{other:?}"),
        }
    }
}

#[test]
fn central_directory_must_meet_the_end_record() {
    let mut content = epub3(&[]);
    let end = content.len() - 22;
    content.splice(end..end, b"junk".iter().copied());
    let message = Archive::parse(content).unwrap_err();
    assert!(message.contains("中央目錄"), "{message}");
}

#[test]
fn plan_lines_mention_drive_and_backup() {
    let setup = Setup::with_id(DRIVE_ID, &epub3(&[]));
    assert!(is_drive_book(&setup.book));
    let lines = book_plan_lines(&setup.plan().unwrap(), false).join("\n");
    for needle in
        ["將改寫書檔裡的封面", "images/cover art.png（PNG）→ 30×45", "backups/books/", "Google Drive", "資料庫不動"]
    {
        assert!(lines.contains(needle), "{needle}\n{lines}");
    }
    let normal = Setup::new(&epub3(&[]));
    assert!(!book_plan_lines(&normal.plan().unwrap(), false).join("\n").contains("Google Drive"));
}
