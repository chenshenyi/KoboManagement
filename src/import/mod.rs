//! 把書放進 Kobo 的 `Books/<書櫃>/`：txt 轉成繁體 epub，有 kepubify 時 epub 轉成 kepub。

pub mod converters;
pub mod pending;
pub mod tools;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::covers::rendering::load_source;
use crate::device::info::device_serial;
use crate::device::layout::{BOOKS_DIR, HIDDEN_PREFIX, posix_stem, posix_suffix, relative_path};
use crate::device::library::Library;
use crate::import::converters::{
    TextEncoding, convert_file_to_traditional, decode_text, install_epub, to_traditional, to_utf8, txt_to_epub,
};
use crate::import::pending::{BookInfo, content_id_of, load, pending_path, remember};
use crate::import::tools::{Tool, Tools, find_tools, require_tool};
use crate::maintenance::junk::walk_files;
use crate::problem::{Outcome, Problem};

const TXT_SUFFIX: &str = ".txt";
const EPUB_SUFFIX: &str = ".epub";
const KEPUB_SUFFIX: &str = ".kepub.epub";
const BOOK_SUFFIXES: [&str; 9] = [".epub", ".kepub", ".pdf", ".cbz", ".cbr", ".txt", ".html", ".rtf", ".mobi"];
const SOURCE_TEXT_NAME: &str = "source.txt";
const TRADITIONAL_TEXT_NAME: &str = "traditional.txt";
const KEPUBIFY_MISSING_HINT: &str =
    "（未安裝 kepubify，epub 會直接複製；轉成 kepub 排版與翻頁速度較好，可用 `brew install kepubify` 安裝）";
pub const IMPORT_NEXT_STEP: &str =
    "下一步：退出 USB 讓 Kobo 匯入，重新連線後到視窗的「整理」頁歸櫃（命令列：`mise run kobo -- shelve --apply`）。";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    Copy,
    Kepubify,
    TxtToEpub,
}

impl ImportKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Copy => "複製",
            Self::Kepubify => "轉檔",
            Self::TxtToEpub => "轉繁體 epub",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportAction {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub kind: ImportKind,
    /// 書名（txt 轉 epub 時寫進 epub）
    pub title: String,
}

/// 書櫃名稱錯誤訊息裡的用語：命令列跟視窗指的欄位與「之後再加入書櫃」的做法不同
#[derive(Debug, Clone, Copy)]
pub struct ShelfWording {
    /// 書櫃欄位的名稱
    pub field: &'static str,
    /// 匯入後把書加入書櫃的做法
    pub add_later: &'static str,
}

pub const CLI_SHELF_WORDING: ShelfWording =
    ShelfWording { field: "--shelf", add_later: "move <書> --to <書櫃> --keep" };

/// 書櫃名稱會成為 Books/ 底下的資料夾名稱，所以不能含「/」（會變成子資料夾，依資料夾歸櫃對不回同一個書櫃）、
/// 不能以「.」開頭（隱藏資料夾）；空字串視為不放書櫃
pub fn validate_shelf(shelf: Option<&str>, wording: ShelfWording) -> Result<Option<String>, String> {
    let ShelfWording { field, add_later } = wording;
    let name = shelf.unwrap_or_default().trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.contains('/') {
        return Err(format!(
            "{field} 不能含「/」：匯入的書櫃要對應 {BOOKS_DIR}/<書櫃>/ 資料夾，「/」會變成子資料夾。\n\
             可改用全形「／」，或先不指定書櫃匯入，等 Kobo 匯入後再用 {add_later} 加入名稱含「/」的書櫃"
        ));
    }
    if name.starts_with(HIDDEN_PREFIX) {
        return Err(format!("{field} 不能以「.」開頭：{BOOKS_DIR}/ 底下以「.」開頭的資料夾是隱藏資料夾"));
    }
    Ok(Some(name.to_owned()))
}

pub fn kepub_name(file_name: &str) -> String {
    format!("{}{KEPUB_SUFFIX}", file_name.strip_suffix(EPUB_SUFFIX).unwrap_or(file_name))
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn file_stem(path: &Path) -> String {
    posix_stem(&file_name(path)).to_owned()
}

pub fn is_txt(path: &Path) -> bool {
    file_name(path).to_lowercase().ends_with(TXT_SUFFIX)
}

/// titles：txt 的書名（已轉繁體）；沒給的用檔名
pub fn plan_import(
    files: &[PathBuf],
    destination_dir: &Path,
    can_kepubify: bool,
    titles: &HashMap<PathBuf, String>,
) -> Vec<ImportAction> {
    files
        .iter()
        .map(|source| {
            let name = file_name(source);
            let lower = name.to_lowercase();
            if is_txt(source) {
                let title = titles.get(source).cloned().unwrap_or_else(|| file_stem(source));
                let epub_name = format!("{title}{EPUB_SUFFIX}");
                let destination = destination_dir.join(if can_kepubify { kepub_name(&epub_name) } else { epub_name });
                ImportAction { source: source.clone(), destination, kind: ImportKind::TxtToEpub, title }
            } else if can_kepubify && lower.ends_with(EPUB_SUFFIX) && !lower.ends_with(KEPUB_SUFFIX) {
                ImportAction {
                    source: source.clone(),
                    destination: destination_dir.join(kepub_name(&name)),
                    kind: ImportKind::Kepubify,
                    title: file_stem(source),
                }
            } else {
                ImportAction {
                    source: source.clone(),
                    destination: destination_dir.join(&name),
                    kind: ImportKind::Copy,
                    title: file_stem(source),
                }
            }
        })
        .collect()
}

/// 還沒被 Kobo 匯入（`content` 沒有紀錄）、退出 USB 後會自動匯入的書檔，以「/」分隔的相對路徑
pub fn scan_unindexed(volume: &Path, library: &Library) -> Vec<String> {
    let known: HashSet<&str> = library.books.iter().filter_map(|book| relative_path(&book.content_id)).collect();
    let mut paths = walk_files(volume);
    paths.sort();
    paths
        .iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(volume).ok()?;
            let parts: Vec<&str> = relative.components().filter_map(|part| part.as_os_str().to_str()).collect();
            let joined = parts.join("/");
            (!known.contains(joined.as_str()) && is_importable(&parts)).then_some(joined)
        })
        .collect()
}

/// Kobo 會自動匯入的書檔：不在隱藏資料夾內、副檔名是書籍格式
pub fn is_importable(parts: &[&str]) -> bool {
    let Some(last) = parts.last() else {
        return false;
    };
    !parts.iter().any(|part| part.starts_with(HIDDEN_PREFIX))
        && BOOK_SUFFIXES.contains(&posix_suffix(last).to_lowercase().as_str())
}

/// txt 轉 epub 時另外指定的封面圖、書名（沒指定用檔名轉繁體）與作者（沒指定用整批的作者）
#[derive(Debug, Clone, Copy, Default)]
pub struct TxtOptions<'a> {
    pub cover: Option<&'a Path>,
    pub title: Option<&'a str>,
    pub author: Option<&'a str>,
}

fn import_txt(
    action: &ImportAction,
    tools: &Tools,
    author: &str,
    encoding: TextEncoding,
    options: TxtOptions<'_>,
) -> Outcome {
    let opencc = require_tool(tools.opencc.as_deref(), Tool::OpenCc)?;
    let kaf_cli = require_tool(tools.kaf_cli.as_deref(), Tool::KafCli)?;
    let failed = |error: io::Error| Problem::Fatal(format!("轉換 {} 失敗：{error}", action.source.display()));
    let directory = tempfile::tempdir().map_err(failed)?;
    let work_dir = directory.path();
    let data = fs::read(&action.source).map_err(failed)?;
    let utf8 = to_utf8(&data, encoding)
        .map_err(|message| Problem::Fatal(format!("{}：{message}", action.source.display())))?;
    let source_text = work_dir.join(SOURCE_TEXT_NAME);
    fs::write(&source_text, utf8).map_err(failed)?;
    let traditional = work_dir.join(TRADITIONAL_TEXT_NAME);
    convert_file_to_traditional(opencc, &source_text, &traditional)?;
    let title = options.title.unwrap_or(&action.title);
    let epub = txt_to_epub(kaf_cli, &traditional, title, options.author.unwrap_or(author), options.cover)?;
    install_epub(tools.kepubify.as_deref(), &epub, &action.destination)
}

/// txt → 偵測編碼轉 UTF-8 → `OpenCC` 轉繁體 → kaf-cli 產生 epub → 放到 Kobo；中間的 txt 一律存成 UTF-8
pub fn perform_import(
    action: &ImportAction,
    tools: &Tools,
    author: &str,
    encoding: TextEncoding,
    options: TxtOptions<'_>,
) -> Outcome {
    match action.kind {
        ImportKind::TxtToEpub => import_txt(action, tools, author, encoding, options),
        ImportKind::Kepubify => install_epub(tools.kepubify.as_deref(), &action.source, &action.destination),
        ImportKind::Copy => {
            let failed = |error: io::Error| Problem::Fatal(format!("複製 {} 失敗：{error}", action.source.display()));
            if let Some(parent) = action.destination.parent() {
                fs::create_dir_all(parent).map_err(failed)?;
            }
            fs::copy(&action.source, &action.destination).map(|_| ()).map_err(failed)
        }
    }
}

/// txt 的繁體書名與偵測到的編碼
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TxtDetails {
    pub titles: HashMap<PathBuf, String>,
    pub encodings: HashMap<PathBuf, TextEncoding>,
}

/// dry-run 也要算，印出來的才是實際結果
pub fn txt_details(files: &[PathBuf], tools: &Tools, encoding: TextEncoding) -> Outcome<TxtDetails> {
    let mut details = TxtDetails::default();
    let txt_files: Vec<&PathBuf> = files.iter().filter(|path| is_txt(path)).collect();
    if txt_files.is_empty() {
        return Ok(details);
    }
    let opencc = require_tool(tools.opencc.as_deref(), Tool::OpenCc)?;
    require_tool(tools.kaf_cli.as_deref(), Tool::KafCli)?;
    for path in txt_files {
        let data = fs::read(path).map_err(|error| Problem::Fatal(format!("讀取 {} 失敗：{error}", path.display())))?;
        let decoded =
            decode_text(&data, encoding).map_err(|message| Problem::Fatal(format!("{}：{message}", path.display())))?;
        details.encodings.insert(path.clone(), decoded.encoding);
        details.titles.insert(path.clone(), to_traditional(opencc, &file_stem(path))?);
    }
    Ok(details)
}

fn describe_import(action: &ImportAction, volume: &Path, encoding: Option<TextEncoding>, apply: bool) -> String {
    let verb = if apply { action.kind.label().to_owned() } else { format!("將{}", action.kind.label()) };
    let detail = match encoding {
        Some(encoding) if action.kind == ImportKind::TxtToEpub => format!("（{encoding}）"),
        _ => String::new(),
    };
    let destination = action.destination.strip_prefix(volume).unwrap_or(&action.destination);
    format!("  {verb} {} → {}{detail}", file_name(&action.source), destination.display())
}

/// 匯入時另外指定的：每本的書籍資料（歸櫃時寫進資料庫）、txt 轉 epub 的封面圖
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportExtras {
    /// 來源檔 → 書籍資料
    pub infos: HashMap<PathBuf, BookInfo>,
    /// 來源 txt → 封面圖（kaf-cli 的 -cover，放進新產生的 epub）
    pub covers: HashMap<PathBuf, PathBuf>,
}

impl ImportExtras {
    /// 格式不對的書籍資料、不是 txt 卻指定封面、封面不是 JPEG／PNG：全部問題一次列出
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (source, info) in &self.infos {
            problems.extend(info.problems().into_iter().map(|problem| format!("{}：{problem}", file_name(source))));
        }
        for (source, cover) in &self.covers {
            if !is_txt(source) {
                problems.push(format!("{}：只有 txt 轉 epub 時可以指定封面（其他書檔不改）", file_name(source)));
            } else if let Err(reason) = load_source(cover) {
                problems.push(format!("{}：封面圖片 {reason}", file_name(source)));
            }
        }
        problems.sort();
        problems
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    pub actions: Vec<ImportAction>,
    /// txt 偵測到的編碼（印在計畫裡）
    pub encodings: HashMap<PathBuf, TextEncoding>,
    pub tools: Tools,
    pub extras: ImportExtras,
    pub volume: PathBuf,
}

/// 算出匯入計畫：txt 的繁體書名與編碼也先算好，dry-run 印出來的就是實際結果
/// 書籍資料或封面有問題時是用法錯誤（列出全部原因），還沒碰任何檔案
pub fn prepare_import(
    files: &[PathBuf],
    volume: &Path,
    shelf: Option<&str>,
    encoding: TextEncoding,
    extras: ImportExtras,
) -> Outcome<ImportPlan> {
    let problems = extras.problems();
    if !problems.is_empty() {
        return Err(Problem::Usage(problems.join("\n")));
    }
    // 匯入成功後要把書籍資料記進暫存檔：讀不懂就在碰任何檔案前擋下，不要書複製了才失敗
    if !extras.infos.is_empty() {
        load(&pending_path()?).map_err(|reason| {
            Problem::Fatal(format!("{reason}\n暫存的匯入資料讀不懂，還沒複製任何書；先修好或移走這個檔案再匯入"))
        })?;
    }
    let tools = find_tools();
    let details = txt_details(files, &tools, encoding)?;
    let destination_dir = volume.join(BOOKS_DIR).join(shelf.unwrap_or_default());
    let actions = plan_import(files, &destination_dir, tools.kepubify.is_some(), &details.titles);
    Ok(ImportPlan { actions, encodings: details.encodings, tools, extras, volume: volume.to_path_buf() })
}

pub fn import_plan_lines(plan: &ImportPlan, volume: &Path, apply: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for action in &plan.actions {
        lines.push(describe_import(action, volume, plan.encodings.get(&action.source).copied(), apply));
        if let Some(cover) = plan.extras.covers.get(&action.source) {
            lines.push(format!("      封面：{}（放進新產生的 epub）", file_name(cover)));
        }
        let info = plan.extras.infos.get(&action.source).map_or_default(BookInfo::lines);
        if !info.is_empty() {
            lines.push(format!("      書籍資料（Kobo 匯入後歸櫃時寫進資料庫）：{}", info.join("、")));
        }
    }
    if plan.tools.kepubify.is_none() {
        lines.push(KEPUBIFY_MISSING_HINT.to_owned());
    }
    lines
}

/// 依序匯入；成功的書有指定書籍資料時記下來（中途失敗也先記下已完成的那幾本）
pub fn execute_import(plan: &ImportPlan, author: &str, encoding: TextEncoding) -> Outcome {
    let mut done = Vec::new();
    let mut result = Ok(());
    for action in &plan.actions {
        let cover = plan.extras.covers.get(&action.source).map(PathBuf::as_path);
        let book = plan.extras.infos.get(&action.source);
        let title = book.and_then(|info| info.title.as_deref());
        let book_author = book.and_then(|info| info.author.as_deref()).filter(|text| !text.trim().is_empty());
        let options = TxtOptions { cover, title, author: book_author };
        result = perform_import(action, &plan.tools, author, encoding, options);
        if result.is_err() {
            break;
        }
        if let Some(filled) = book.filter(|info| !info.is_empty())
            && let Some(content_id) = content_id_of(&plan.volume, &action.destination)
        {
            done.push((content_id, filled.clone()));
        }
    }
    if !done.is_empty() {
        remember(&pending_path()?, done, device_serial(&plan.volume).as_deref())?;
    }
    result
}

#[cfg(test)]
mod tests {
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
        let actions = plan_import(&files(), Path::new(DESTINATION), true, &titles());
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
        let actions = plan_import(&files(), Path::new(DESTINATION), false, &titles());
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
    fn txt_without_title_uses_file_name() {
        let actions = plan_import(&[PathBuf::from("/in/書.txt")], Path::new(DESTINATION), false, &HashMap::new());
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
}
