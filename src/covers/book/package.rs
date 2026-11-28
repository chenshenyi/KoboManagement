//! 從 epub 找出封面圖：`META-INF/container.xml` 指到 OPF，OPF 的 manifest 裡
//! EPUB3 的 `properties="cover-image"` 與 EPUB2 的 `<meta name="cover" content="<id>">` 指到的項目都算。
//! 已宣告的封面只認 JPEG／PNG、書檔裡要找得到；換的時候不改 OPF。
//! 完全沒宣告封面時（例：kaf-cli 沒帶 `-cover` 轉出的書）新增一張（[`plan_added_cover`]）：圖放在 OPF 同層，
//! OPF 只插入兩行（manifest 的 item、metadata 的 `<meta name="cover">`），其餘位元組不動。

use std::cmp::Reverse;
use std::collections::BTreeSet;

use roxmltree::{Document, Node};

use super::archive::Archive;

const CONTAINER_PATH: &str = "META-INF/container.xml";
/// 有這兩個檔就是 DRM 或字型混淆（混淆金鑰由 dc:identifier 算出）；一律不改寫
const PROTECTION_FILES: [(&str, &str); 2] = [
    ("META-INF/encryption.xml", "書檔有 META-INF/encryption.xml（DRM 或字型混淆），不改寫書檔"),
    ("META-INF/rights.xml", "書檔有 META-INF/rights.xml（DRM），不改寫書檔"),
];
const COVER_PROPERTY: &str = "cover-image";
const COVER_META_NAME: &str = "cover";
const PATH_SEPARATOR: char = '/';

/// 封面圖的格式（換圖時轉成原本的格式，寫回原本的路徑）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CoverFormat {
    Jpeg,
    Png,
}

impl CoverFormat {
    fn from_media_type(media_type: &str) -> Option<Self> {
        match media_type.to_ascii_lowercase().as_str() {
            "image/jpeg" | "image/jpg" => Some(Self::Jpeg),
            "image/png" => Some(Self::Png),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
        }
    }
}

/// 書檔裡的一個封面圖
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CoverItem {
    /// zip 裡的路徑
    pub path: String,
    pub format: CoverFormat,
}

/// 有 DRM／字型混淆時回傳原因
pub fn protection(archive: &Archive) -> Option<&'static str> {
    PROTECTION_FILES.iter().find(|(path, _)| archive.entry(path).is_some()).map(|(_, reason)| *reason)
}

fn parse_xml<'input>(text: &'input str, name: &str) -> Result<Document<'input>, String> {
    Document::parse(text).map_err(|error| format!("{name} 不是合法的 XML：{error}"))
}

fn read_text(archive: &Archive, path: &str) -> Result<String, String> {
    String::from_utf8(archive.read(path)?).map_err(|error| format!("{path} 不是 UTF-8：{error}"))
}

fn elements<'a, 'input>(document: &'a Document<'input>, name: &'a str) -> impl Iterator<Item = Node<'a, 'input>> {
    document.descendants().filter(move |node| node.is_element() && node.tag_name().name() == name)
}

/// container.xml 裡第一個 rootfile 的 full-path
pub fn opf_path(archive: &Archive) -> Result<String, String> {
    let text = read_text(archive, CONTAINER_PATH)?;
    let document = parse_xml(&text, CONTAINER_PATH)?;
    elements(&document, "rootfile")
        .find_map(|node| node.attribute("full-path"))
        .map(str::to_owned)
        .ok_or_else(|| format!("{CONTAINER_PATH} 沒有指到 OPF"))
}

fn hex_value(digit: u8) -> Option<u8> {
    char::from(digit).to_digit(16).and_then(|value| u8::try_from(value).ok())
}

/// href 是 URL：去掉 `#…`、解開 `%XX`
fn decode_href(href: &str) -> Result<String, String> {
    let without_fragment = href.split('#').next().unwrap_or_default();
    let mut bytes = Vec::with_capacity(without_fragment.len());
    let mut input = without_fragment.bytes();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let decoded = input.next().and_then(hex_value).zip(input.next().and_then(hex_value));
            let (high, low) = decoded.ok_or_else(|| format!("封面路徑「{href}」的 % 編碼不對"))?;
            bytes.push(high * 16 + low);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).map_err(|error| format!("封面路徑「{href}」不是 UTF-8：{error}"))
}

/// OPF 裡的相對路徑換成 zip 裡的路徑（處理 `.`、`..`）；跑出 zip 根目錄或是絕對路徑時失敗
pub fn resolve(opf: &str, href: &str) -> Result<String, String> {
    let decoded = decode_href(href)?;
    if decoded.starts_with(PATH_SEPARATOR) || decoded.contains("://") {
        return Err(format!("封面路徑「{href}」不是書檔裡的相對路徑"));
    }
    let mut parts: Vec<&str> = opf.split(PATH_SEPARATOR).collect();
    parts.pop();
    for part in decoded.split(PATH_SEPARATOR) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or_else(|| format!("封面路徑「{href}」跑出書檔的根目錄"))?;
            }
            name => parts.push(name),
        }
    }
    Ok(parts.join("/"))
}

/// OPF 宣告的封面 manifest 項目（去重複）
fn declared_covers<'a>(document: &'a Document<'_>) -> Vec<Node<'a, 'a>> {
    let cover_ids: BTreeSet<&str> = elements(document, "meta")
        .filter(|node| node.attribute("name") == Some(COVER_META_NAME))
        .filter_map(|node| node.attribute("content"))
        .collect();
    elements(document, "item")
        .filter(|item| {
            let by_property = item
                .attribute("properties")
                .is_some_and(|properties| properties.split_ascii_whitespace().any(|token| token == COVER_PROPERTY));
            by_property || item.attribute("id").is_some_and(|id| cover_ids.contains(id))
        })
        .collect()
}

/// 書檔裡宣告的封面圖；完全沒宣告時是空的。宣告了卻找不到、格式不是 JPEG／PNG 時回傳原因
pub fn cover_items(archive: &Archive) -> Result<Vec<CoverItem>, String> {
    let opf = opf_path(archive)?;
    let text = read_text(archive, &opf)?;
    let document = parse_xml(&text, &opf)?;
    let mut found = BTreeSet::new();
    for item in declared_covers(&document) {
        let Some(href) = item.attribute("href") else { continue };
        let path = resolve(&opf, href)?;
        if archive.entry(&path).is_none() {
            return Err(format!("OPF 宣告的封面 {path} 不在書檔裡，不改寫"));
        }
        let media_type = item.attribute("media-type").unwrap_or_default();
        let format = CoverFormat::from_media_type(media_type)
            .ok_or_else(|| format!("書檔的封面 {path} 是 {media_type}，只能換 JPEG、PNG 的封面"))?;
        found.insert(CoverItem { path, format });
    }
    Ok(found.into_iter().collect())
}

const ADDED_STEM: &str = "cover";
const ADDED_EXTENSION: &str = ".jpg";
const ADDED_ID: &str = "cover-image";
const ADDED_MEDIA_TYPE: &str = "image/jpeg";
const EPUB3_PREFIX: &str = "3";
const CLOSING_START: &str = "</";
const INDENT_STEP: &str = "  ";

/// 新增封面的計畫：新圖的位置與插入兩行後的 OPF
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedCover {
    pub item: CoverItem,
    pub opf_path: String,
    pub opf: Vec<u8>,
    /// 插入的兩行（不含縮排與換行）
    pub lines: [String; 2],
}

/// 第一個沒被用掉的名稱：`base`、`base-1`、`base-2`…
fn unused(base: &str, suffix: &str, taken: impl Fn(&str) -> bool) -> String {
    (0..=u32::MAX)
        .map(|counter| if counter == 0 { format!("{base}{suffix}") } else { format!("{base}-{counter}{suffix}") })
        .find(|candidate| !taken(candidate))
        .unwrap_or_default()
}

/// 一行的縮排（開頭的空白）
fn indentation(line: &str) -> &str {
    line.get(..line.len() - line.trim_start().len()).unwrap_or_default()
}

/// 在 element 的結束標籤那一行之前插入一行（縮排比照最後一個子元素，或結束標籤多一層）。
/// 結束標籤前面同一行還有其他內容時失敗：那樣就不是只多一行
fn insertion(text: &str, element: Node<'_, '_>) -> Result<(usize, String), String> {
    let name = element.tag_name().name();
    let range = element.range();
    let inner = text.get(range.clone()).unwrap_or_default();
    let closing = range.start + inner.rfind(CLOSING_START).ok_or_else(|| format!("OPF 的 <{name}> 沒有結束標籤"))?;
    let line_start = text.get(..closing).and_then(|before| before.rfind('\n')).map_or(0, |at| at + 1);
    let closing_indent = text.get(line_start..closing).unwrap_or_default();
    if !closing_indent.trim().is_empty() {
        return Err(format!("OPF 的 </{name}> 跟其他內容在同一行，無法只插入一行，不新增封面"));
    }
    let child_indent = element
        .children()
        .rfind(Node::is_element)
        .and_then(|child| text.get(..child.range().start)?.rsplit('\n').next().map(indentation))
        .filter(|indent| indent.len() > closing_indent.len())
        .map_or_else(|| format!("{closing_indent}{INDENT_STEP}"), str::to_owned);
    Ok((line_start, child_indent))
}

/// OPF 的元素名稱前綴（`<opf:manifest>` 的 `opf:`）
fn prefix_of(text: &str, element: Node<'_, '_>) -> String {
    let tag = text.get(element.range().start + 1..).unwrap_or_default();
    let name = element.tag_name().name();
    tag.find(name)
        .and_then(|at| tag.get(..at))
        .filter(|prefix| prefix.is_empty() || prefix.ends_with(':'))
        .unwrap_or_default()
        .to_owned()
}

/// 沒宣告封面時新增：檔名與 id 避開書檔裡已有的（檔名不分大小寫，FAT 不分），EPUB3 另加 `properties="cover-image"`
pub fn plan_added_cover(archive: &Archive) -> Result<AddedCover, String> {
    let opf_path = opf_path(archive)?;
    let text = read_text(archive, &opf_path)?;
    let document = parse_xml(&text, &opf_path)?;
    let find = |name: &'static str| elements(&document, name).next().ok_or_else(|| format!("OPF 沒有 <{name}>"));
    let (manifest, metadata) = (find("manifest")?, find("metadata")?);
    // 已有 <meta name="cover">（就算指不到東西）時再加一行會變成兩個封面宣告
    if let Some(existing) = elements(&document, "meta").find(|node| node.attribute("name") == Some(COVER_META_NAME)) {
        return Err(format!(
            "OPF 已有 <meta name=\"cover\" content=\"{}\">（但指不到書檔裡的封面圖），不新增封面",
            existing.attribute("content").unwrap_or_default()
        ));
    }
    let ids: BTreeSet<&str> = document.descendants().filter_map(|node| node.attribute("id")).collect();
    let id = unused(ADDED_ID, "", |candidate| ids.contains(candidate));
    let file = unused(ADDED_STEM, ADDED_EXTENSION, |candidate| {
        resolve(&opf_path, candidate).is_ok_and(|path| archive.contains_ignoring_case(&path))
    });
    let path = resolve(&opf_path, &file)?;
    let epub3 = document.root_element().attribute("version").is_some_and(|version| version.starts_with(EPUB3_PREFIX));
    let properties = if epub3 { format!(" properties=\"{COVER_PROPERTY}\"") } else { String::new() };
    let item = format!(
        "<{}item id=\"{id}\" href=\"{file}\" media-type=\"{ADDED_MEDIA_TYPE}\"{properties}/>",
        prefix_of(&text, manifest)
    );
    let meta = format!("<{}meta name=\"{COVER_META_NAME}\" content=\"{id}\"/>", prefix_of(&text, metadata));
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut inserts = vec![(insertion(&text, manifest)?, &item), (insertion(&text, metadata)?, &meta)];
    // 從後面插回來，前面的位置才不會跑掉
    inserts.sort_by_key(|((at, _), _)| Reverse(*at));
    let mut updated = text.clone();
    for ((at, indent), line) in inserts {
        updated.insert_str(at, &format!("{indent}{line}{newline}"));
    }
    let lines = [item, meta];
    let mut added = added_lines(&text, &updated).unwrap_or_default();
    let mut expected = lines.to_vec();
    added.sort();
    expected.sort();
    if added != expected {
        return Err("插入後的 OPF 不是只多了這兩行".to_owned());
    }
    Ok(AddedCover { item: CoverItem { path, format: CoverFormat::Jpeg }, opf_path, opf: updated.into_bytes(), lines })
}

/// updated 比 original 多出來的行（去掉前後空白）；original 的每一行都要依序出現在 updated 裡，否則是 None
pub fn added_lines(original: &str, updated: &str) -> Option<Vec<String>> {
    let mut before = original.split('\n').peekable();
    let mut extra = Vec::new();
    for line in updated.split('\n') {
        if before.peek() == Some(&line) {
            before.next();
        } else {
            extra.push(line.trim().to_owned());
        }
    }
    before.next().is_none().then_some(extra)
}
