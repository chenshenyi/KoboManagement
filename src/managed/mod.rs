//! Kobo 上由使用者管理的資料夾：自訂字型（`fonts/`）與螢幕保護程式圖片（`.kobo/screensaver/`）。
//!
//! 列出、從 Mac 複製進來（`adding`）、移回 Mac 的 `~/kobo-removed/<日期>/`（`removing`），CLI 與視窗共用。
//! `fonts/kobo/` 是韌體內建字型：不列出、不能移除、不寫入。`.kobo/fonts.sqlite` 由 Kobo 退出 USB 後自己重新掃描，
//! 這裡不寫；`Kobo eReader.conf` 在這裡只讀來提示（改設定在 `device::conf`）。

pub mod adding;
pub mod fonts;
pub mod removing;
pub mod renaming;
pub mod screensaver;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};

use crate::device::database::{STAGING_SUFFIX, remove_if_exists};
use crate::device::eject::eject_how;
use crate::device::layout::{APPLEDOUBLE_PREFIX, CONF_RELATIVE, HIDDEN_PREFIX};
use crate::device::report::format_size;
use fonts::{FontInfo, family_notes, read_font};
use renaming::RENAMING_SUFFIX;
use screensaver::{ImageInfo, cover_notes, read_image};

/// 韌體內建字型的資料夾（相對於 `fonts/`）
pub const FIRMWARE_FONT_DIR: &str = "kobo";
const FONT_SUFFIXES: [&str; 2] = [".ttf", ".otf"];
const IMAGE_SUFFIXES: [&str; 3] = [".png", ".jpg", ".jpeg"];
/// 同名時「名稱 (2)」最多試到這個號碼
pub const MAX_COPY_NUMBER: u32 = 999;
const LEFTOVER_HINT: &str = "（下次加入或移除時會刪掉）";

/// 受管理的資料夾
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Fonts,
    Screensaver,
}

impl Folder {
    /// 相對於磁碟根目錄
    pub const fn relative(self) -> &'static str {
        match self {
            Self::Fonts => "fonts",
            Self::Screensaver => ".kobo/screensaver",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fonts => "字型",
            Self::Screensaver => "螢幕保護程式圖片",
        }
    }

    /// CLI 的子命令名稱，也是 `~/kobo-removed/<日期>/` 底下的資料夾名稱
    pub const fn command(self) -> &'static str {
        match self {
            Self::Fonts => "fonts",
            Self::Screensaver => "screensaver",
        }
    }

    pub const fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Fonts => &FONT_SUFFIXES,
            Self::Screensaver => &IMAGE_SUFFIXES,
        }
    }

    /// 副檔名（不分大小寫）是這個資料夾接受的格式，且不是隱藏檔（`._*` 等）
    pub fn accepts(self, name: &str) -> bool {
        let lower = name.to_lowercase();
        !name.starts_with(HIDDEN_PREFIX) && self.suffixes().iter().any(|suffix| lower.ends_with(suffix))
    }

    pub fn directory(self, volume: &Path) -> PathBuf {
        volume.join(self.relative())
    }

    /// 「.ttf、.otf」
    pub fn suffix_list(self) -> String {
        self.suffixes().join("、")
    }
}

/// 檔案的內容資訊；讀不出來時是 None
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Details {
    Font(Option<FontInfo>),
    Image(Option<ImageInfo>),
}

impl Details {
    /// 讀取檔案內容（字型整個讀進來解析，圖片只讀檔頭）
    pub fn read(folder: Folder, path: &Path) -> Self {
        Self::try_read(folder, path).unwrap_or(match folder {
            Folder::Fonts => Self::Font(None),
            Folder::Screensaver => Self::Image(None),
        })
    }

    /// 同 [`Details::read`]，讀不出來時回傳原因
    pub fn try_read(folder: Folder, path: &Path) -> Result<Self, String> {
        match folder {
            Folder::Fonts => read_font(path).map(|font| Self::Font(Some(font))),
            Folder::Screensaver => read_image(path).map(|image| Self::Image(Some(image))),
        }
    }

    /// 「Literata，Bold 700」「1264×1680」
    pub fn summary(&self) -> String {
        match self {
            Self::Font(Some(font)) => format!("{}，{}", font.family(), font.style()),
            Self::Image(Some(image)) => image.dimensions(),
            Self::Font(None) => "讀不出字型資訊".to_owned(),
            Self::Image(None) => "讀不出圖片尺寸".to_owned(),
        }
    }
}

/// 資料夾裡的一個檔案
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub details: Details,
}

impl Entry {
    /// 「Literata，Bold 700，120KB」
    pub fn summary(&self) -> String {
        format!("{}，{}", self.details.summary(), format_size(self.size))
    }
}

/// `Kobo eReader.conf` 裡跟這兩個資料夾有關的設定（只讀）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// 目前的閱讀字型（`readingFontFamily`）
    pub reading_font: Option<String>,
    /// 休眠時顯示書封（`ShowBookCover`）
    pub show_book_cover: Option<bool>,
}

const READING_FONT_KEY: &str = "readingFontFamily";
const SHOW_BOOK_COVER_KEY: &str = "ShowBookCover";

/// 第一個 `key=value` 的值（不分段落；值的前後空白去掉，再解 Qt 的跳脫）
fn conf_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| qt_unescape(value.trim()))
    })
}

/// `Kobo eReader.conf` 是 Qt 的 QSettings（ini）格式：非 ASCII 字寫成 `\x` 加 UTF-16 的十六進位
/// （連續的十六進位數字都算同一個；超出 BMP 的字是兩個 surrogate），另有 `\\`、`\"`、`\n` 等跳脫，引號只是包住值
pub fn qt_unescape(raw: &str) -> String {
    let mut units: Vec<u16> = Vec::new();
    let mut buffer = [0; 2];
    let mut characters = raw.chars().peekable();
    while let Some(character) = characters.next() {
        let literal = match character {
            '"' => continue,
            '\\' => match characters.next() {
                Some('x') => {
                    let mut value: u32 = 0;
                    while let Some(digit) = characters.peek().and_then(|next| next.to_digit(16)) {
                        value = value.saturating_mul(16).saturating_add(digit);
                        characters.next();
                    }
                    units.push(u16::try_from(value).unwrap_or(u16::MAX));
                    continue;
                }
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some(other) => other,
                None => continue,
            },
            other => other,
        };
        units.extend_from_slice(literal.encode_utf16(&mut buffer));
    }
    char::decode_utf16(units).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        Self {
            reading_font: conf_value(text, READING_FONT_KEY).filter(|value| !value.is_empty()),
            show_book_cover: conf_value(text, SHOW_BOOK_COVER_KEY).map(|value| !value.eq_ignore_ascii_case("false")),
        }
    }

    /// 讀不到設定檔時當成沒有設定
    pub fn read(volume: &Path) -> Self {
        fs::read(volume.join(CONF_RELATIVE)).map_or_default(|data| Self::parse(&String::from_utf8_lossy(&data)))
    }
}

/// 一個資料夾目前的內容
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub folder: Folder,
    /// 依檔名排序；只有資料夾第一層、副檔名符合的檔案（`fonts/kobo/` 不在內）
    pub entries: Vec<Entry>,
    /// 上次寫入中斷留下的暫存檔
    pub leftovers: Vec<PathBuf>,
    /// 上次只改大小寫時中斷、還停在暫存名稱的圖片（不會自動刪，要改回原名）
    pub interrupted_renames: Vec<String>,
    pub settings: Settings,
}

/// 資料夾第一層的檔案（依名稱排序）；資料夾不存在或讀不到時是空的
pub fn files_in(directory: &Path) -> Vec<(String, PathBuf)> {
    let mut files: Vec<(String, PathBuf)> = fs::read_dir(directory).map_or_default(|entries| {
        entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_dir()))
            .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
            .collect()
    });
    files.sort();
    files
}

pub fn scan(volume: &Path, folder: Folder) -> Listing {
    let files = files_in(&folder.directory(volume));
    let entries = files
        .iter()
        .filter(|(name, _)| folder.accepts(name))
        .map(|(name, path)| Entry {
            name: name.clone(),
            path: path.clone(),
            size: fs::metadata(path).map_or(0, |metadata| metadata.len()),
            details: Details::read(folder, path),
        })
        .collect();
    let leftovers =
        files.into_iter().filter(|(name, _)| name.ends_with(STAGING_SUFFIX)).map(|(_, path)| path).collect();
    let interrupted_renames = files_in(&folder.directory(volume))
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| name.ends_with(RENAMING_SUFFIX) && !name.starts_with(APPLEDOUBLE_PREFIX))
        .collect();
    Listing { folder, entries, leftovers, interrupted_renames, settings: Settings::read(volume) }
}

impl Listing {
    pub fn total_size(&self) -> u64 {
        self.entries.iter().map(|entry| entry.size).sum()
    }

    /// 這個檔案旁邊要加的提醒（目前的閱讀字型、圖片太大）
    pub fn entry_note(&self, entry: &Entry) -> Option<String> {
        match &entry.details {
            Details::Font(Some(font)) => fonts::reading_font_note(font, &self.settings),
            Details::Image(Some(image)) => screensaver::oversize_note(image),
            Details::Font(None) | Details::Image(None) => None,
        }
    }

    /// 清單下方的說明：字型家族缺哪些樣式、休眠畫面的設定、上次中斷的暫存檔
    pub fn notes(&self) -> Vec<String> {
        let mut notes = match self.folder {
            Folder::Fonts => family_notes(&self.entries),
            Folder::Screensaver => cover_notes(&self.settings),
        };
        notes.extend(self.interrupted_renames.iter().map(|name| {
            let original = name.strip_suffix(RENAMING_SUFFIX).unwrap_or(name);
            format!(
                "上次改檔名中斷：{name} 就是 {original}，請手動把名稱改回 {original}（去掉 {RENAMING_SUFFIX}；\
                 這個資料夾在 Finder 看不到，可以用終端機 mv）"
            )
        }));
        notes.extend(self.leftovers.iter().map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            format!("上次中斷留下的暫存檔：{name}{LEFTOVER_HINT}")
        }));
        notes
    }
}

/// 刪掉上次寫入中斷留下的暫存檔（寫入時的暫存檔在目標旁邊、名稱接上 `STAGING_SUFFIX`），回傳說明
pub fn remove_leftovers(directory: &Path) -> Vec<String> {
    files_in(directory)
        .into_iter()
        .filter(|(name, _)| name.ends_with(STAGING_SUFFIX))
        .map(|(name, path)| match remove_if_exists(&path) {
            Ok(()) => format!("已刪除上次中斷留下的暫存檔：{name}"),
            Err(error) => format!("上次中斷留下的暫存檔 {name} 刪不掉：{error}"),
        })
        .collect()
}

/// 檔案旁 macOS 的 `._` 檔（FAT 上刪主檔會一起消失；其他檔案系統要自己刪）
pub fn appledouble_of(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{APPLEDOUBLE_PREFIX}{name}"))
}

/// CLI 的 `list`：標題、每個檔案一行、說明
pub fn listing_lines(listing: &Listing) -> Vec<String> {
    let folder = listing.folder;
    let mut lines = vec![format!(
        "== {}（{}/，{} 個檔案，{}）",
        folder.label(),
        folder.relative(),
        listing.entries.len(),
        format_size(listing.total_size())
    )];
    if listing.entries.is_empty() {
        lines.push("  （沒有）".to_owned());
    }
    for entry in &listing.entries {
        let note = listing.entry_note(entry).map_or_default(|note| format!("  ← {note}"));
        lines.push(format!("  {}（{}）{note}", entry.name, entry.summary()));
    }
    lines.extend(listing.notes());
    if folder == Folder::Fonts {
        lines.push(format!("內建字型在 fonts/{FIRMWARE_FONT_DIR}/，不列出、不能移除。"));
    }
    lines
}

/// 寫入完成後的提醒：Kobo 退出 USB 後才重新掃描
pub const fn written_notice(folder: Folder) -> &'static str {
    match folder {
        Folder::Fonts => concat!("請先退出 Kobo（", eject_how!(), "）再拔 USB；Kobo 會在退出後重新掃描字型。"),
        Folder::Screensaver => concat!("請先退出 Kobo（", eject_how!(), "）再拔 USB；Kobo 下次休眠時就會用新的圖片。"),
    }
}
