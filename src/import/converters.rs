//! 外部轉檔工具（OpenCC、kaf-cli、kepubify）與 txt 編碼判斷。
//!
//! `OpenCC` 用官方 `opencc` 指令而不是純 Rust 的實作：2026-11-23 比對過 ferrous-opencc 0.4.0，
//! 單一詞條全部一致，但連續文字約一成的行斷詞不同（例：「小丑跳梁」被轉成「小醜跳樑」）。

use std::env;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, Write as _};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str;

use encoding_rs::{BIG5, Encoding, GB18030};

use crate::problem::{Outcome, Problem};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    Auto,
    /// UTF-8（可帶 BOM）
    Utf8,
    Gb18030,
    Big5,
}

impl TextEncoding {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Utf8, Self::Gb18030, Self::Big5];

    /// 命令列與輸出用的名稱（沿用 Python codec 名稱）
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Utf8 => "utf-8-sig",
            Self::Gb18030 => "gb18030",
            Self::Big5 => "big5",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|encoding| encoding.name() == name)
    }
}

impl fmt::Display for TextEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    OpenCc,
    KafCli,
    Kepubify,
}

impl Tool {
    pub const fn command(self) -> &'static str {
        match self {
            Self::OpenCc => "opencc",
            Self::KafCli => "kaf-cli",
            Self::Kepubify => "kepubify",
        }
    }

    /// 沒裝時怎麼安裝；kaf-cli 沒有 Homebrew 套件，從 GitHub 下載執行檔
    pub const fn install_hint(self) -> &'static str {
        match self {
            Self::OpenCc => "brew install opencc",
            Self::KafCli => {
                "從 https://github.com/ystyle/kaf-cli/releases 下載 darwin_arm64 版，解壓後把 kaf-cli 放進 /opt/homebrew/bin\
                 （沒有這個資料夾時放進 /usr/local/bin；只用命令列版時放在 PATH 上任一資料夾也可以）"
            }
            Self::Kepubify => "brew install kepubify",
        }
    }
}

/// 簡轉繁（台灣用字與慣用詞，例：软件 → 軟體）
const OPENCC_CONFIG: &str = "s2twp";
const KAF_OUTPUT_STEM: &str = "book";
const EPUB_SUFFIX: &str = ".epub";
const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";
const BIG5_FIRST_LEAD: u8 = 0xA1;
const BIG5_LAST_LEAD: u8 = 0xF9;
/// Python 的 big5 沒有定義、`encoding_rs` 卻能解碼的格子
const BIG5_UNDEFINED: [RangeInclusive<u16>; 3] = [0xA3C0..=0xA3FE, 0xC7FD..=0xC8FE, 0xF9D6..=0xF9FE];
/// GB18030 與 Big5 的位元組範圍大量重疊，兩者幾乎都能解碼成功；以常用字出現次數判斷哪個才是對的
const COMMON_CHARACTERS: &str = "的一是不了在人有我他這这個个們们中來来上大為为和國国到以說说時时要就出會会可也你";
const DOUBLE_BYTE_CANDIDATES: [TextEncoding; 2] = [TextEncoding::Gb18030, TextEncoding::Big5];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    pub text: String,
    pub encoding: TextEncoding,
}

/// PATH 上找得到的轉檔工具；None 表示沒有安裝
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    pub opencc: Option<PathBuf>,
    pub kaf_cli: Option<PathBuf>,
    pub kepubify: Option<PathBuf>,
}

pub fn common_character_count(text: &str) -> usize {
    text.chars().filter(|character| COMMON_CHARACTERS.contains(*character)).count()
}

fn decode_strict(data: &[u8], encoding: &'static Encoding) -> Option<String> {
    encoding.decode_without_bom_handling_and_without_replacement(data).map(std::borrow::Cow::into_owned)
}

/// `encoding_rs` 的 Big5 是 WHATWG 版（含 HKSCS），比 Python 的 big5 多收：前導位元組 0x81–0xA0、0xFA–0xFE，
/// 以及傳統 Big5 沒定義的三段格子。不擋掉的話 GBK 檔用 Big5 也解得開，只是變成亂碼，編碼判斷就會跟著變。
/// 2026-11-23 逐格比對過：擋掉這些之後，能解碼的格子跟 Python 完全相同；
/// 只有約 260 格符號對到的字不同（WHATWG／CP950 的對照，例：A1E3 是全形「～」而非「∼」）。
fn is_traditional_big5(data: &[u8]) -> bool {
    let mut index = 0;
    while let Some(lead) = data.get(index) {
        if *lead < 0x80 {
            index += 1;
            continue;
        }
        if !(BIG5_FIRST_LEAD..=BIG5_LAST_LEAD).contains(lead) {
            return false;
        }
        let code = u16::from_be_bytes([*lead, data.get(index + 1).copied().unwrap_or(0)]);
        if BIG5_UNDEFINED.iter().any(|range| range.contains(&code)) {
            return false;
        }
        index += 2;
    }
    true
}

fn try_decode(data: &[u8], encoding: TextEncoding) -> Option<String> {
    match encoding {
        TextEncoding::Auto => None,
        TextEncoding::Utf8 => str::from_utf8(data.strip_prefix(UTF8_BOM).unwrap_or(data)).ok().map(str::to_owned),
        TextEncoding::Gb18030 => decode_strict(data, GB18030),
        TextEncoding::Big5 => is_traditional_big5(data).then(|| decode_strict(data, BIG5)).flatten(),
    }
}

/// 指定編碼就照用；auto 依序試 UTF-8，再從 GB18030／Big5 中挑常用字較多的
pub fn decode_text(data: &[u8], encoding: TextEncoding) -> Result<DecodedText, String> {
    if encoding != TextEncoding::Auto {
        return try_decode(data, encoding)
            .map(|text| DecodedText { text, encoding })
            .ok_or_else(|| format!("無法以 {encoding} 解碼"));
    }
    if let Some(text) = try_decode(data, TextEncoding::Utf8) {
        return Ok(DecodedText { text, encoding: TextEncoding::Utf8 });
    }
    // 常用字一樣多時取先試的（GB18030），同 Python 的 max()
    DOUBLE_BYTE_CANDIDATES
        .into_iter()
        .filter_map(|candidate| try_decode(data, candidate).map(|text| DecodedText { text, encoding: candidate }))
        .rev()
        .max_by_key(|decoded| common_character_count(&decoded.text))
        .ok_or_else(|| "無法判斷編碼（UTF-8、GB18030、Big5 都解不開），請用 --encoding 指定".to_owned())
}

/// 不論原始編碼，一律轉成不帶 BOM 的 UTF-8
pub fn to_utf8(data: &[u8], encoding: TextEncoding) -> Result<Vec<u8>, String> {
    decode_text(data, encoding).map(|decoded| decoded.text.into_bytes())
}

/// Homebrew 的安裝位置（Apple 晶片、Intel）：從 Finder 開的 .app 的 PATH 只有系統目錄，要自己補上
const COMMON_TOOL_DIRECTORIES: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// 找工具的目錄：PATH 的每一段，再接 Homebrew 的位置
fn search_path(path: Option<&OsStr>) -> OsString {
    let directories = path.map(env::split_paths).into_iter().flatten();
    let common = COMMON_TOOL_DIRECTORIES.iter().map(PathBuf::from);
    env::join_paths(directories.chain(common)).unwrap_or_default()
}

fn find_tool_in(tool: Tool, search: &OsStr) -> Option<PathBuf> {
    which::which_in(tool.command(), Some(search), Path::new("/")).ok()
}

/// 執行時在 PATH 與 Homebrew 的位置找；找不到的工具是 None（只停用需要它的轉檔）
pub fn find_tools() -> Tools {
    let search = search_path(env::var_os("PATH").as_deref());
    Tools {
        opencc: find_tool_in(Tool::OpenCc, &search),
        kaf_cli: find_tool_in(Tool::KafCli, &search),
        kepubify: find_tool_in(Tool::Kepubify, &search),
    }
}

pub fn require_tool(path: Option<&Path>, tool: Tool) -> Outcome<&Path> {
    path.ok_or_else(|| {
        Problem::Fatal(format!(
            "找不到 {}，txt 轉 epub 需要它（其他格式用不到，先拿掉 txt 就能匯入）。安裝方式：{}。裝好後再試一次（找的位置：PATH、{}）。",
            tool.command(),
            tool.install_hint(),
            COMMON_TOOL_DIRECTORIES.join("、"),
        ))
    })
}

fn tool_name(program: &Path) -> String {
    program.file_name().unwrap_or(program.as_os_str()).to_string_lossy().into_owned()
}

/// 執行外部工具，回傳 stdout；結束碼不是 0 時以 stderr（沒有的話 stdout）當原因
pub fn run_tool(program: &Path, args: &[&OsStr], stdin: Option<&str>, cwd: Option<&Path>) -> Outcome<String> {
    let cannot_run = |error: io::Error| Problem::Fatal(format!("無法執行 {}：{error}", program.display()));
    let mut command = Command::new(program);
    command.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    if let Some(directory) = cwd {
        command.current_dir(directory);
    }
    let mut child = command.spawn().map_err(cannot_run)?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(text.as_bytes()).map_err(cannot_run)?;
    }
    let output = child.wait_with_output().map_err(cannot_run)?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = if stderr.is_empty() { stdout.trim() } else { stderr.trim() };
    Err(Problem::Fatal(format!(
        "{} 失敗（結束碼 {}）：{detail}",
        tool_name(program),
        output.status.code().unwrap_or(-1)
    )))
}

pub fn to_traditional(opencc: &Path, text: &str) -> Outcome<String> {
    let converted = run_tool(opencc, &["-c".as_ref(), OPENCC_CONFIG.as_ref()], Some(text), None)?;
    Ok(converted.trim_end_matches('\n').to_owned())
}

pub fn convert_file_to_traditional(opencc: &Path, source: &Path, destination: &Path) -> Outcome {
    let args = [
        "-c".as_ref(),
        OPENCC_CONFIG.as_ref(),
        "-i".as_ref(),
        source.as_os_str(),
        "-o".as_ref(),
        destination.as_os_str(),
    ];
    run_tool(opencc, &args, None, None).map(|_| ())
}

/// 在 source 所在目錄產生 epub（kaf-cli 的預設封面路徑以工作目錄為準）；一律明確帶 -author、-tips=false。
/// 有指定封面圖時帶 -cover（放進新產生的 epub，不改使用者的任何檔案）
pub fn txt_to_epub(kaf_cli: &Path, source: &Path, title: &str, author: &str, cover: Option<&Path>) -> Outcome<PathBuf> {
    let work_dir = source.parent().unwrap_or_else(|| Path::new("."));
    let mut args: Vec<&OsStr> = vec![
        "-filename".as_ref(),
        source.file_name().unwrap_or_default(),
        "-bookname".as_ref(),
        title.as_ref(),
        "-author".as_ref(),
        author.as_ref(),
        "-format".as_ref(),
        "epub".as_ref(),
        "-tips=false".as_ref(),
        "-out".as_ref(),
        KAF_OUTPUT_STEM.as_ref(),
    ];
    if let Some(cover) = cover {
        args.extend(["-cover".as_ref(), cover.as_os_str()]);
    }
    run_tool(kaf_cli, &args, None, Some(work_dir))?;
    let output = work_dir.join(format!("{KAF_OUTPUT_STEM}{EPUB_SUFFIX}"));
    if output.is_file() {
        Ok(output)
    } else {
        Err(Problem::Fatal(format!("kaf-cli 沒有產生 {KAF_OUTPUT_STEM}{EPUB_SUFFIX}")))
    }
}

/// 有 kepubify 就轉成 kepub 寫到 destination，否則直接複製
pub fn install_epub(kepubify: Option<&Path>, epub: &Path, destination: &Path) -> Outcome {
    let copy_failed = |error: io::Error| Problem::Fatal(format!("複製 {} 失敗：{error}", epub.display()));
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(copy_failed)?;
    }
    kepubify.map_or_else(
        || fs::copy(epub, destination).map(|_| ()).map_err(copy_failed),
        |kepubify| {
            run_tool(kepubify, &["-o".as_ref(), destination.as_os_str(), epub.as_os_str()], None, None).map(|_| ())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLIFIED: &str = "第一章 开始\n这是我们的故事，他说时间不多了。\n";
    const TRADITIONAL: &str = "第一章 開始\n這是我們的故事，他說時間不多了。\n";

    fn encode(text: &str, encoding: &'static Encoding) -> Vec<u8> {
        let (bytes, _, unmappable) = encoding.encode(text);
        assert!(!unmappable);
        bytes.into_owned()
    }

    fn with_bom(text: &str) -> Vec<u8> {
        [UTF8_BOM, text.as_bytes()].concat()
    }

    #[test]
    fn auto_detects_each_encoding() {
        for (data, expected_text, expected_encoding) in [
            (SIMPLIFIED.as_bytes().to_vec(), SIMPLIFIED, TextEncoding::Utf8),
            (with_bom(SIMPLIFIED), SIMPLIFIED, TextEncoding::Utf8),
            (encode(SIMPLIFIED, GB18030), SIMPLIFIED, TextEncoding::Gb18030),
            (encode(TRADITIONAL, BIG5), TRADITIONAL, TextEncoding::Big5),
        ] {
            assert_eq!(
                decode_text(&data, TextEncoding::Auto),
                Ok(DecodedText { text: expected_text.to_owned(), encoding: expected_encoding })
            );
        }
    }

    #[test]
    fn explicit_encoding() {
        let decoded = decode_text(&encode(TRADITIONAL, BIG5), TextEncoding::Big5);
        assert_eq!(decoded.map(|decoded| decoded.text), Ok(TRADITIONAL.to_owned()));
    }

    #[test]
    fn explicit_encoding_failure_names_encoding() {
        let decoded = decode_text(&encode(SIMPLIFIED, GB18030), TextEncoding::Utf8);
        assert!(decoded.is_err_and(|error| error.contains("utf-8-sig")));
    }

    #[test]
    fn simplified_text_is_not_big5() {
        // 「软」的 GBK 是 C8ED，落在傳統 Big5 沒定義的格子
        assert!(decode_text(&encode("软件", GB18030), TextEncoding::Big5).is_err_and(|error| error.contains("big5")));
        // HKSCS 擴充字（前導位元組 0x87）不算傳統 Big5
        assert!(decode_text(b"\x87\x40", TextEncoding::Big5).is_err());
    }

    #[test]
    fn counts_common_characters() {
        assert_eq!(common_character_count("的我abc驫"), 2);
    }

    #[test]
    fn any_source_encoding_becomes_utf8_without_bom() {
        for (data, text) in [
            (encode(SIMPLIFIED, GB18030), SIMPLIFIED),
            (encode(TRADITIONAL, BIG5), TRADITIONAL),
            (with_bom(SIMPLIFIED), SIMPLIFIED),
            (SIMPLIFIED.as_bytes().to_vec(), SIMPLIFIED),
        ] {
            let converted = to_utf8(&data, TextEncoding::Auto);
            assert_eq!(converted.as_deref(), Ok(text.as_bytes()));
            assert!(!converted.is_ok_and(|bytes| bytes.starts_with(UTF8_BOM)));
        }
    }

    #[test]
    fn undecodable_explicit_encoding_fails() {
        assert!(
            to_utf8(&encode(SIMPLIFIED, GB18030), TextEncoding::Utf8).is_err_and(|error| error.contains("utf-8-sig"))
        );
    }

    #[test]
    fn missing_tool_explains_how_to_install() {
        for (tool, hint) in
            [(Tool::OpenCc, "brew install opencc"), (Tool::KafCli, "github.com/ystyle/kaf-cli/releases")]
        {
            let message = require_tool(None, tool).err().map_or_else(String::new, |problem| problem.to_string());
            assert!(message.contains(tool.command()) && message.contains(hint), "{tool:?}：{message}");
            assert!(message.contains("/opt/homebrew/bin"), "{tool:?}：{message}");
        }
    }

    /// 從 Finder 開的 .app 的 PATH 沒有 Homebrew：PATH 之後一定接上 Homebrew 的位置
    #[test]
    fn search_path_appends_homebrew_after_path() {
        let joined = |directories: &[&str]| env::join_paths(directories).unwrap();
        assert_eq!(
            search_path(Some(&joined(&["/usr/bin", "/bin"]))),
            joined(&["/usr/bin", "/bin", "/opt/homebrew/bin", "/usr/local/bin"])
        );
        assert_eq!(search_path(None), joined(&["/opt/homebrew/bin", "/usr/local/bin"]));
    }

    #[test]
    fn tools_are_found_only_where_an_executable_exists() {
        use std::os::unix::fs::PermissionsExt as _;

        let installed = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let program = installed.path().join("kepubify");
        fs::write(&program, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let search = env::join_paths([empty.path(), installed.path()]).unwrap();
        assert_eq!(find_tool_in(Tool::Kepubify, &search), Some(program.clone()), "找得到");
        assert_eq!(find_tool_in(Tool::OpenCc, &search), None, "沒裝的工具");
        assert_eq!(find_tool_in(Tool::Kepubify, empty.path().as_os_str()), None, "目錄裡沒有");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(find_tool_in(Tool::Kepubify, &search), None, "沒有執行權限的不算");
    }
}
