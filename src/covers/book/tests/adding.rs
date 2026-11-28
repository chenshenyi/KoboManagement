//! 沒宣告封面時新增：圖放 OPF 同層、OPF 只多兩行、檔名與 id 避開既有的

use super::*;
use crate::covers::book::package::{added_lines, cover_items};

const PRETTY_EPUB3: &str = "<?xml version=\"1.0\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\">\n  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    <dc:identifier>urn:uuid:9</dc:identifier>\n  </metadata>\n  <manifest>\n    <item id=\"cover-image\" href=\"text.xhtml\" media-type=\"application/xhtml+xml\"></item>\n  </manifest>\n  <spine><itemref idref=\"cover-image\"/></spine>\n</package>\n";
const PRETTY_EPUB2: &str = "<?xml version=\"1.0\"?>\r\n<opf:package xmlns:opf=\"http://www.idpf.org/2007/opf\" version=\"2.0\">\r\n\t<opf:metadata>\r\n\t\t<dc:title xmlns:dc=\"http://purl.org/dc/elements/1.1/\">書</dc:title>\r\n\t</opf:metadata>\r\n\t<opf:manifest>\r\n\t\t<opf:item id=\"t\" href=\"text.xhtml\" media-type=\"application/xhtml+xml\"/>\r\n\t</opf:manifest>\r\n</opf:package>\r\n";

fn without_cover(opf: &str, extra: &[Item<'_>]) -> Vec<u8> {
    let mut items = vec![
        Item("mimetype", b"application/epub+zip", false, false),
        Item("META-INF/container.xml", CONTAINER.as_bytes(), true, true),
        Item("OEBPS/content.opf", opf.as_bytes(), true, true),
        Item("OEBPS/text.xhtml", TEXT, true, false),
    ];
    items.extend(
        extra.iter().map(|Item(name, content, deflate, descriptor)| Item(name, content, *deflate, *descriptor)),
    );
    zip(&items, 0x0800)
}

fn opf_of(bytes: &[u8]) -> String {
    String::from_utf8(Archive::parse(bytes.to_vec()).unwrap().read("OEBPS/content.opf").unwrap()).unwrap()
}

#[test]
fn epub3_without_cover_gets_one_and_opf_gains_only_two_lines() {
    // 已有檔案 OEBPS/Cover.JPG（不分大小寫撞名）與 id cover-image：新的要避開
    let setup = Setup::new(&without_cover(PRETTY_EPUB3, &[Item("OEBPS/Cover.JPG", b"x", false, false)]));
    let original = fs::read(setup.path()).unwrap();
    let plan = setup.plan().unwrap();
    assert_eq!(plan.covers.len(), 1);
    assert!(plan.covers[0].added);
    assert_eq!(plan.covers[0].item.path, "OEBPS/cover-1.jpg");
    let opf = opf_of(&plan.rewritten);
    let mut added = added_lines(PRETTY_EPUB3, &opf).unwrap();
    added.sort();
    assert_eq!(
        added,
        [
            "<item id=\"cover-image-1\" href=\"cover-1.jpg\" media-type=\"image/jpeg\" properties=\"cover-image\"/>",
            "<meta name=\"cover\" content=\"cover-image-1\"/>",
        ]
    );
    assert!(opf.contains("    <item id=\"cover-image-1\""), "縮排比照其他項目：{opf}");
    let rewritten = Archive::parse(plan.rewritten.clone()).unwrap();
    assert!(rewritten.mimetype_first());
    assert!(rewritten.read("OEBPS/cover-1.jpg").unwrap().starts_with(b"\xff\xd8"));
    assert_eq!(cover_items(&rewritten).unwrap().len(), 1);
    let before = Archive::parse(original).unwrap();
    for name in ["META-INF/container.xml", "OEBPS/text.xhtml", "OEBPS/Cover.JPG"] {
        assert_eq!(
            before.raw_data(before.entry(name).unwrap()),
            rewritten.raw_data(rewritten.entry(name).unwrap()),
            "{name}"
        );
    }
    assert!(book_plan_lines(&plan, false).join("\n").contains("新增 OEBPS/cover-1.jpg"));
}

#[test]
fn epub2_with_prefix_and_crlf_keeps_its_style() {
    let setup = Setup::new(&without_cover(PRETTY_EPUB2, &[]));
    let plan = setup.plan().unwrap();
    let opf = opf_of(&plan.rewritten);
    assert!(
        opf.contains("\t\t<opf:item id=\"cover-image\" href=\"cover.jpg\" media-type=\"image/jpeg\"/>\r\n"),
        "{opf}"
    );
    assert!(opf.contains("\t\t<opf:meta name=\"cover\" content=\"cover-image\"/>\r\n"), "{opf}");
    assert!(!opf.contains("properties="), "EPUB2 不加 properties");
    assert_eq!(added_lines(PRETTY_EPUB2, &opf).unwrap().len(), 2);
}

#[test]
fn added_cover_can_be_written_and_restored() {
    let setup = Setup::new(&without_cover(PRETTY_EPUB3, &[]));
    let original = fs::read(setup.path()).unwrap();
    apply_book_with(&setup.writer(&[]), &setup.plan().unwrap()).unwrap();
    assert_ne!(fs::read(setup.path()).unwrap(), original);
    let again = setup.plan().unwrap();
    assert!(!again.covers[0].added, "新增過之後再換就是替換");
    let restore = plan_book_restore(&setup.volume(), &setup.backups(), &setup.book).unwrap();
    setup.writer(&[]).restore(&restore.original, &restore.path).unwrap();
    assert_eq!(fs::read(setup.path()).unwrap(), original);
}

#[test]
fn declared_but_missing_cover_is_refused() {
    let setup = Setup::new(&without_cover(&EPUB2_OPF.replace("cover.jpg", "missing.jpg"), &[]));
    let message = setup.plan().unwrap_err().message().to_owned();
    assert!(message.contains("不在書檔裡"), "{message}");
}

#[test]
fn existing_cover_meta_blocks_adding() {
    let opf = PRETTY_EPUB3.replace("  </metadata>", "    <meta name=\"cover\" content=\"nothing\"/>\n  </metadata>");
    let setup = Setup::new(&without_cover(&opf, &[]));
    let message = setup.plan().unwrap_err().message().to_owned();
    assert!(message.contains("已有 <meta name=\"cover\""), "{message}");
}

#[test]
fn added_cover_lines_say_no_extra_page() {
    let setup = Setup::new(&without_cover(PRETTY_EPUB3, &[]));
    let lines = book_plan_lines(&setup.plan().unwrap(), false).join("\n");
    assert!(lines.contains("書裡不會多一頁封面"), "{lines}");
}

#[test]
fn line_comparison() {
    assert_eq!(added_lines("a\nb\nc", "a\n x \nb\nc"), Some(vec!["x".to_owned()]));
    assert_eq!(added_lines("a\nb", "a\nB"), None, "改到原本的行");
    assert_eq!(added_lines("a\nb", "a"), None);
}
