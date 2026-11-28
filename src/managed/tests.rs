use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::adding::{AddKind, add_plan_lines, apply_add, free_name, plan_add};
use super::fonts::{FontInfo, StyleSlot, family_notes, parse_font, removal_warning};
use super::removing::{apply_remove, plan_remove, remove_plan_lines};
use super::screensaver::{ImageInfo, cover_notes};
use super::*;
use crate::device::layout::DB_RELATIVE;
use crate::problem::{EXIT_FAILED, EXIT_REFUSED, EXIT_USAGE, Problem};

/// 最小的 TrueType：head、hhea、maxp、name（英文家族名）、OS/2（粗細、斜體）
fn font_bytes(family: &str, weight: u16, italic: bool) -> Vec<u8> {
    localized_font_bytes(&[(0x409, family)], weight, italic)
}

/// 同上，name 表的家族名稱（nameID 1）有多個語言：（Windows 語言代碼, 名稱）
fn localized_font_bytes(families: &[(u16, &str)], weight: u16, italic: bool) -> Vec<u8> {
    let be16 = |value: u16| value.to_be_bytes().to_vec();
    let count = u16::try_from(families.len()).unwrap();
    let mut name = [be16(0), be16(count), be16(6 + 12 * count)].concat();
    let mut strings = Vec::new();
    for (language, family) in families {
        let encoded: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let (length, offset) = (u16::try_from(encoded.len()).unwrap(), u16::try_from(strings.len()).unwrap());
        name.extend([be16(3), be16(1), be16(*language), be16(1), be16(length), be16(offset)].concat());
        strings.extend(encoded);
    }
    name.extend(strings);
    let mut os2 = vec![0; 78];
    os2[4..6].copy_from_slice(&weight.to_be_bytes());
    os2[62..64].copy_from_slice(&u16::from(italic).to_be_bytes());
    let mut head = vec![0; 54];
    head[12..16].copy_from_slice(&0x5F0F_3CF5_u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000_u16.to_be_bytes());
    let mut hhea = vec![0; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000_u32.to_be_bytes());
    hhea[34..36].copy_from_slice(&1_u16.to_be_bytes());
    let maxp = [0x0000_5000_u32.to_be_bytes().to_vec(), be16(1)].concat();
    let tables: [(&[u8; 4], Vec<u8>); 5] =
        [(b"OS/2", os2), (b"head", head), (b"hhea", hhea), (b"maxp", maxp), (b"name", name)];
    let mut offset = 12 + 16 * tables.len();
    let mut directory = [0x0001_0000_u32.to_be_bytes().to_vec(), be16(5), be16(64), be16(2), be16(16)].concat();
    let mut body = Vec::new();
    for (tag, data) in &tables {
        directory.extend_from_slice(*tag);
        directory.extend(0_u32.to_be_bytes());
        directory.extend(u32::try_from(offset).unwrap().to_be_bytes());
        directory.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
        let padded = data.len().div_ceil(4) * 4;
        body.extend(data);
        body.resize(body.len() + padded - data.len(), 0);
        offset += padded;
    }
    [directory, body].concat()
}

/// 只有檔頭的 PNG（讀尺寸夠用）
fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    data.extend(width.to_be_bytes());
    data.extend(height.to_be_bytes());
    data.extend([8, 0, 0, 0, 0, 0, 0, 0, 0]);
    data
}

/// 有資料庫（才算 Kobo）的假磁碟與放來源檔的資料夾
fn volume() -> (TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let volume = root.path().join("KOBOeReader");
    let sources = root.path().join("sources");
    fs::create_dir_all(volume.join(".kobo")).unwrap();
    fs::create_dir_all(&sources).unwrap();
    fs::write(volume.join(DB_RELATIVE), b"db").unwrap();
    (root, volume, sources)
}

fn write(path: &Path, data: &[u8]) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
    path.to_owned()
}

fn font(family: &str, weight: u16, italic: bool) -> FontInfo {
    FontInfo { families: vec![family.to_owned()], weight, italic }
}

#[test]
fn parses_family_weight_and_italic() {
    assert_eq!(parse_font(&font_bytes("Literata", 700, true)), Ok(font("Literata", 700, true)));
    let parsed = parse_font(&font_bytes("Literata", 400, false)).unwrap();
    assert_eq!((parsed.style(), parsed.slot()), ("Regular 400".to_owned(), StyleSlot::Regular));
    assert!(parse_font(b"not a font").is_err_and(|reason| reason.contains("不是有效的字型檔")));
}

#[test]
fn reading_font_matches_localized_family_and_qt_escapes() {
    // 思源宋體：conf 裡 Qt 把非 ASCII 字寫成 \x 跳脫
    let font =
        parse_font(&localized_font_bytes(&[(0x409, "Source Han Serif TC"), (0x404, "思源宋體")], 400, false)).unwrap();
    assert_eq!(font.families, ["Source Han Serif TC", "思源宋體"]);
    assert_eq!(font.family(), "Source Han Serif TC");
    let settings = Settings::parse("[Reading]\nreadingFontFamily=\\x601d\\x6e90\\x5b8b\\x9ad4\n");
    assert_eq!(settings.reading_font.as_deref(), Some("思源宋體"));
    assert!(removal_warning(&font, &settings).is_some_and(|warning| warning.contains("思源宋體")));
    assert_eq!(removal_warning(&font, &Settings::parse("readingFontFamily=\\x601d\\x6e90\n")), None);
}

#[test]
fn qt_escapes_are_decoded() {
    for (raw, expected) in [
        ("Literata", "Literata"),
        ("\"Georgia\"", "Georgia"),
        ("\\x601d\\x6e90 Serif", "思源 Serif"),
        // \x 後面連續的十六進位數字都算同一個字，Qt 寫入時會把接著的十六進位字母也跳脫
        ("\\x5b8b\\x41", "宋A"),
        ("\\xd83d\\xdcd6", "📖"),
        ("a\\\\b\\\"c", "a\\b\"c"),
    ] {
        assert_eq!(qt_unescape(raw), expected, "{raw}");
    }
}

#[test]
fn style_names_follow_nearest_weight() {
    for (weight, italic, style, slot) in [
        (300, false, "Light 300", StyleSlot::Regular),
        (450, false, "Regular 450", StyleSlot::Regular),
        (600, true, "SemiBold Italic 600", StyleSlot::BoldItalic),
        (900, false, "Black 900", StyleSlot::Bold),
    ] {
        let info = font("A", weight, italic);
        assert_eq!((info.style(), info.slot()), (style.to_owned(), slot), "{weight} {italic}");
    }
}

#[test]
fn accepts_only_listed_suffixes() {
    for (folder, name, expected) in [
        (Folder::Fonts, "A.TTF", true),
        (Folder::Fonts, "A.otf", true),
        (Folder::Fonts, "A.woff", false),
        (Folder::Fonts, "._A.ttf", false),
        (Folder::Fonts, "A.ttf.kobo-writing", false),
        (Folder::Screensaver, "a.JPEG", true),
        (Folder::Screensaver, "a.gif", false),
    ] {
        assert_eq!(folder.accepts(name), expected, "{folder:?} {name}");
    }
}

#[test]
fn settings_read_reading_font_and_cover() {
    let settings = Settings::parse("[PowerOptions]\nShowBookCover=false\n[Reading]\nreadingFontFamily=\"Literata\"\n");
    assert_eq!(settings, Settings { reading_font: Some("Literata".to_owned()), show_book_cover: Some(false) });
    assert_eq!(
        Settings::parse("ShowBookCover=true\nreadingFontFamily=\n"),
        Settings { reading_font: None, show_book_cover: Some(true) }
    );
    assert_eq!(cover_notes(&settings).len(), 1);
    assert_eq!(cover_notes(&Settings::default()), Vec::<String>::new());
    let warning = removal_warning(&font("literata", 400, false), &settings).unwrap();
    assert!(warning.contains("目前的閱讀字型"), "{warning}");
    assert_eq!(removal_warning(&font("Other", 400, false), &settings), None);
}

#[test]
fn family_notes_list_missing_styles_only() {
    let entry = |info: FontInfo| Entry {
        name: String::new(),
        path: PathBuf::new(),
        size: 0,
        details: Details::Font(Some(info)),
    };
    let complete = [(400, false), (700, false), (400, true), (700, true)]
        .map(|(weight, italic)| entry(font("全", weight, italic)));
    assert_eq!(family_notes(&complete), Vec::<String>::new());
    let notes = family_notes(&[entry(font("缺", 400, false)), entry(font("缺", 700, false))]);
    assert_eq!(notes, ["缺 沒有 Italic、Bold Italic（Kobo 會用其他樣式代替，不影響使用）"]);
}

#[test]
fn oversized_means_twice_the_largest_screen() {
    let image = |width, height| ImageInfo { width, height };
    assert!(!image(1440, 1920).is_oversized());
    assert!(!image(3840, 2880).is_oversized());
    assert!(image(2000, 4000).is_oversized());
    assert!(image(3000, 3000).is_oversized());
}

#[test]
fn free_names_skip_taken_ones_case_insensitively() {
    let taken: HashSet<String> = ["a.ttf", "a (2).ttf"].map(str::to_owned).into();
    assert_eq!(free_name("A.ttf", &taken), "A (3).ttf");
}

#[test]
fn add_plans_collisions_and_skips_identical_files() {
    let (_root, volume, sources) = volume();
    let directory = Folder::Screensaver.directory(&volume);
    write(&directory.join("same.png"), &png_bytes(10, 10));
    write(&directory.join("Clash.png"), &png_bytes(10, 10));
    let files = [
        write(&sources.join("same.png"), &png_bytes(10, 10)),
        write(&sources.join("clash.png"), &png_bytes(20, 20)),
        write(&sources.join("new.png"), &png_bytes(30, 30)),
    ];
    let plan = plan_add(&volume, Folder::Screensaver, &files).unwrap();
    let kinds: Vec<(&str, &AddKind)> = plan.actions.iter().map(|action| (action.name.as_str(), &action.kind)).collect();
    assert_eq!(
        kinds,
        [
            ("same.png", &AddKind::AlreadyThere),
            ("clash (2).png", &AddKind::KeepBoth { existing: "Clash.png".to_owned() }),
            ("new.png", &AddKind::Copy)
        ]
    );
    assert_eq!(plan.collisions(), ["Clash.png"]);
    let lines = add_plan_lines(&plan, false);
    assert!(lines[1].contains("不覆蓋"), "{lines:?}");
    apply_add(&volume, &plan).unwrap();
    assert_eq!(fs::read(directory.join("clash (2).png")).unwrap(), png_bytes(20, 20));
    assert_eq!(fs::read(directory.join("Clash.png")).unwrap(), png_bytes(10, 10));
    assert_eq!(fs::read(directory.join("new.png")).unwrap(), png_bytes(30, 30));
    let leftovers = files_in(&directory).into_iter().filter(|(name, _)| name.ends_with(STAGING_SUFFIX)).count();
    assert_eq!(leftovers, 0);
}

#[test]
fn add_rejects_wrong_formats_and_unreadable_contents() {
    let (_root, volume, sources) = volume();
    let woff = write(&sources.join("a.woff"), b"wOFF");
    let broken = write(&sources.join("a.ttf"), b"broken");
    let usage = plan_add(&volume, Folder::Fonts, &[woff]).unwrap_err();
    assert_eq!(usage.exit_code(), EXIT_USAGE);
    assert!(usage.message().contains(".ttf、.otf"), "{usage}");
    let broken = plan_add(&volume, Folder::Fonts, &[broken]).unwrap_err();
    assert_eq!(broken.exit_code(), EXIT_FAILED);
    let missing = tempfile::tempdir().unwrap();
    let png = write(&sources.join("a.png"), &png_bytes(1, 1));
    assert!(matches!(plan_add(missing.path(), Folder::Screensaver, &[png]), Err(Problem::Fatal(_))));
}

#[test]
fn removal_refuses_firmware_fonts() {
    let (root, volume, _) = volume();
    let directory = Folder::Fonts.directory(&volume);
    write(&directory.join(FIRMWARE_FONT_DIR).join("Kobo.ttf"), &font_bytes("Kobo", 400, false));
    let destination = (root.path().join("removed"), "~/removed".to_owned());
    for name in ["Kobo.ttf", "kobo/Kobo.ttf", "fonts/kobo/Kobo.ttf", "kobo"] {
        let refused = plan_remove(&volume, Folder::Fonts, &[name.to_owned()], destination.clone()).unwrap_err();
        assert_eq!(refused.exit_code(), EXIT_REFUSED, "{name}");
        assert!(refused.message().contains("內建"), "{name}：{refused}");
    }
    assert_eq!(scan(&volume, Folder::Fonts).entries, Vec::new());
}

#[test]
fn removal_moves_to_mac_without_overwriting() {
    let (root, volume, _) = volume();
    let directory = Folder::Fonts.directory(&volume);
    let data = font_bytes("Literata", 400, false);
    write(&directory.join("Literata.ttf"), &data);
    write(&directory.join("._Literata.ttf"), b"meta");
    let destination = root.path().join("removed");
    write(&destination.join("Literata.ttf"), b"earlier");
    let plan = plan_remove(
        &volume,
        Folder::Fonts,
        &["fonts/Literata.ttf".to_owned()],
        (destination.clone(), "~/removed".to_owned()),
    )
    .unwrap();
    assert_eq!(remove_plan_lines(&plan, false)[1], "  將移回 Mac fonts/Literata.ttf（Literata，Regular 400，308B）");
    let messages = apply_remove(&volume, &plan).unwrap();
    assert!(!directory.join("Literata.ttf").exists());
    assert!(!directory.join("._Literata.ttf").exists());
    assert_eq!(fs::read(destination.join("Literata (2).ttf")).unwrap(), data);
    assert_eq!(fs::read(destination.join("Literata.ttf")).unwrap(), b"earlier");
    assert_eq!(messages, ["Mac 上已有同名的 Literata.ttf，存成 Literata (2).ttf"]);
}

#[test]
fn leftovers_are_listed_and_removed() {
    let (_root, volume, _) = volume();
    let directory = Folder::Screensaver.directory(&volume);
    write(&directory.join(format!("a.png{STAGING_SUFFIX}")), b"partial");
    let listing = scan(&volume, Folder::Screensaver);
    assert_eq!(listing.leftovers.len(), 1);
    assert!(listing_lines(&listing).iter().any(|line| line.contains("上次中斷留下的暫存檔")));
    assert_eq!(remove_leftovers(&directory), [format!("已刪除上次中斷留下的暫存檔：a.png{STAGING_SUFFIX}")]);
    assert_eq!(scan(&volume, Folder::Screensaver).leftovers, Vec::<PathBuf>::new());
}
