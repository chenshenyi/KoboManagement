//! 匯入計畫（`plan_import`）與書櫃名稱的測試。

use super::*;

const DESTINATION: &str = "/Volumes/KOBOeReader/Books/小說";

fn files() -> Vec<PathBuf> {
    ["/in/a.epub", "/in/b.kepub.epub", "/in/c.pdf", "/in/星海漫游.TXT"].into_iter().map(PathBuf::from).collect()
}

fn titles() -> HashMap<PathBuf, String> {
    HashMap::from([(PathBuf::from("/in/星海漫游.TXT"), "星海漫遊".to_owned())])
}

#[test]
fn kepub_names() {
    assert_eq!(kepub_name("v1.2 小說.epub"), "v1.2 小說.kepub.epub");
}

#[test]
fn with_kepubify() {
    let actions =
        plan_import(&files(), Path::new(DESTINATION), Conversions { kepubify: true, optimize_pdf: false }, &titles());
    assert_eq!(
        actions.iter().map(|action| file_name(&action.destination)).collect::<Vec<_>>(),
        ["a.kepub.epub", "b.kepub.epub", "c.pdf", "星海漫遊.kepub.epub"]
    );
    assert_eq!(
        actions.iter().map(|action| action.kind).collect::<Vec<_>>(),
        [ImportKind::Kepubify, ImportKind::Copy, ImportKind::Copy, ImportKind::TxtToEpub]
    );
    assert_eq!(actions[3].title, "星海漫遊");
}

#[test]
fn without_kepubify() {
    let actions = plan_import(&files(), Path::new(DESTINATION), Conversions::default(), &titles());
    let destination = Path::new(DESTINATION);
    assert_eq!(
        actions.iter().map(|action| action.destination.clone()).collect::<Vec<_>>(),
        [
            destination.join("a.epub"),
            destination.join("b.kepub.epub"),
            destination.join("c.pdf"),
            destination.join("星海漫遊.epub")
        ]
    );
    assert_eq!(actions[0].kind, ImportKind::Copy);
}

#[test]
fn pdf_is_optimized_only_when_asked() {
    let files = [PathBuf::from("/in/a.PDF"), PathBuf::from("/in/b.cbz")];
    let kinds = |optimize_pdf| {
        plan_import(&files, Path::new(DESTINATION), Conversions { kepubify: true, optimize_pdf }, &HashMap::new())
            .into_iter()
            .map(|action| (action.kind, file_name(&action.destination)))
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds(true), [(ImportKind::OptimizePdf, "a.PDF".to_owned()), (ImportKind::Copy, "b.cbz".to_owned())]);
    assert_eq!(kinds(false)[0].0, ImportKind::Copy);
}

#[test]
fn txt_without_title_uses_file_name() {
    let actions =
        plan_import(&[PathBuf::from("/in/書.txt")], Path::new(DESTINATION), Conversions::default(), &HashMap::new());
    assert_eq!((actions[0].title.as_str(), file_name(&actions[0].destination).as_str()), ("書", "書.epub"));
}

#[test]
fn importable_files() {
    let cases: [(&[&str], bool); 4] = [
        (&["Books", "小說", "a.EPUB"], true),
        (&[".kobo", "google_drive", "a.pdf"], false),
        (&["Books", "a.txt"], true),
        (&["Books", "cover.jpg"], false),
    ];
    for (parts, expected) in cases {
        assert_eq!(is_importable(parts), expected, "{parts:?}");
    }
}

#[test]
fn shelf_rejects_slash_or_hidden() {
    let validate = |shelf| validate_shelf(Some(shelf), CLI_SHELF_WORDING);
    assert_eq!(validate("  "), Ok(None));
    assert_eq!(validate(" 小說 "), Ok(Some("小說".to_owned())));
    assert_eq!(validate("旅行／美術"), Ok(Some("旅行／美術".to_owned())));
    let slash = validate("旅行/美術").unwrap_err();
    for needle in ["--shelf", "Books/<書櫃>/", "全形「／」", "move <書> --to <書櫃> --keep"] {
        assert!(slash.contains(needle), "{needle}：{slash}");
    }
    assert!(validate(".x").is_err_and(|error| error.contains("「.」開頭")));
}
