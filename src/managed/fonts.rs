//! 字型檔的家族名稱、粗細與斜體（skrifa 讀 `name`、`OS/2`，沒有 `OS/2` 時用 `head`），以及家族缺哪些樣式的說明。

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use skrifa::raw::tables::head::MacStyle;
use skrifa::raw::tables::os2::SelectionFlags;
use skrifa::raw::{FontRef, TableProvider};
use skrifa::{MetadataProvider, string::StringId};

use super::{Details, Entry, Settings};

/// 粗細達到這個值算粗體（Kobo 的四種樣式：一般、粗體、斜體、粗斜體）
const BOLD_WEIGHT: u16 = 600;
const REGULAR_WEIGHT: u16 = 400;
const HEAD_BOLD_WEIGHT: u16 = 700;
const WEIGHT_NAMES: [(u16, &str); 9] = [
    (100, "Thin"),
    (200, "ExtraLight"),
    (300, "Light"),
    (400, "Regular"),
    (500, "Medium"),
    (600, "SemiBold"),
    (700, "Bold"),
    (800, "ExtraBold"),
    (900, "Black"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontInfo {
    /// 家族名稱：第一個是顯示用的（英文的 typographic family，沒有時用 family），其餘是別名與其他語言的名稱
    pub families: Vec<String>,
    /// `OS/2` 的 usWeightClass（100–900）
    pub weight: u16,
    pub italic: bool,
}

/// Kobo 把同一家族的字型分成這四種樣式
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StyleSlot {
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

impl StyleSlot {
    pub const ALL: [Self; 4] = [Self::Regular, Self::Bold, Self::Italic, Self::BoldItalic];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Regular => "Regular",
            Self::Bold => "Bold",
            Self::Italic => "Italic",
            Self::BoldItalic => "Bold Italic",
        }
    }
}

impl FontInfo {
    pub fn family(&self) -> &str {
        self.families.first().map_or("", String::as_str)
    }

    /// 最接近的粗細名稱
    fn weight_name(&self) -> &'static str {
        WEIGHT_NAMES.iter().min_by_key(|(weight, _)| weight.abs_diff(self.weight)).map_or("Regular", |(_, name)| *name)
    }

    /// 「Bold 700」「Regular Italic 400」
    pub fn style(&self) -> String {
        let italic = if self.italic { " Italic" } else { "" };
        format!("{}{italic} {}", self.weight_name(), self.weight)
    }

    pub const fn slot(&self) -> StyleSlot {
        match (self.weight >= BOLD_WEIGHT, self.italic) {
            (false, false) => StyleSlot::Regular,
            (true, false) => StyleSlot::Bold,
            (false, true) => StyleSlot::Italic,
            (true, true) => StyleSlot::BoldItalic,
        }
    }

    /// Kobo 設定裡的閱讀字型名稱對到這個字型的任一個家族名稱
    pub fn is_family(&self, name: &str) -> bool {
        self.families.iter().any(|family| family.eq_ignore_ascii_case(name.trim()))
    }
}

/// 解析字型資料；不是 TrueType／OpenType 字型或沒有家族名稱時回傳原因
pub fn parse_font(data: &[u8]) -> Result<FontInfo, String> {
    let font = FontRef::new(data).map_err(|error| format!("不是有效的字型檔（{error}）"))?;
    // 顯示用英文（沒有時第一個）的 typographic family，再收進所有語言的家族名稱：
    // 中文字型的 Kobo 設定可能記的是中文家族名
    let ids = [StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME];
    let preferred = ids.iter().filter_map(|id| font.localized_strings(*id).english_or_first());
    let localized = ids.iter().flat_map(|id| font.localized_strings(*id));
    let mut families: Vec<String> = Vec::new();
    for family in preferred.chain(localized).map(|name| name.to_string()) {
        if !family.trim().is_empty() && !families.contains(&family) {
            families.push(family);
        }
    }
    if families.is_empty() {
        return Err("不是有效的字型檔（沒有家族名稱）".to_owned());
    }
    let (weight, italic) = match (font.os2(), font.head()) {
        (Ok(os2), _) => (os2.us_weight_class(), os2.fs_selection().contains(SelectionFlags::ITALIC)),
        (Err(_), Ok(head)) => {
            let style = head.mac_style();
            let weight = if style.contains(MacStyle::BOLD) { HEAD_BOLD_WEIGHT } else { REGULAR_WEIGHT };
            (weight, style.contains(MacStyle::ITALIC))
        }
        (Err(error), Err(_)) => return Err(format!("不是有效的字型檔（{error}）")),
    };
    Ok(FontInfo { families, weight, italic })
}

pub fn read_font(path: &Path) -> Result<FontInfo, String> {
    parse_font(&fs::read(path).map_err(|error| format!("讀取失敗：{error}"))?)
}

/// 目前的閱讀字型就是這個家族時的提醒
pub fn reading_font_note(font: &FontInfo, settings: &Settings) -> Option<String> {
    settings
        .reading_font
        .as_deref()
        .filter(|name| font.is_family(name))
        .map(|name| format!("Kobo 目前的閱讀字型（{name}）"))
}

/// 移除前的警告：移除的是目前閱讀字型的家族
pub fn removal_warning(font: &FontInfo, settings: &Settings) -> Option<String> {
    reading_font_note(font, settings).map(|note| format!("注意：這是 {note}，移除後 Kobo 會改用預設字型。"))
}

/// 每個家族有哪些樣式；缺的只是說明（Kobo 會用其他樣式代替），不是警告
pub fn family_notes(entries: &[Entry]) -> Vec<String> {
    let mut families: BTreeMap<&str, Vec<StyleSlot>> = BTreeMap::new();
    for entry in entries {
        if let Details::Font(Some(font)) = &entry.details {
            families.entry(font.family()).or_default().push(font.slot());
        }
    }
    families
        .into_iter()
        .filter_map(|(family, slots)| {
            let missing: Vec<&str> =
                StyleSlot::ALL.into_iter().filter(|slot| !slots.contains(slot)).map(StyleSlot::label).collect();
            (!missing.is_empty())
                .then(|| format!("{family} 沒有 {}（Kobo 會用其他樣式代替，不影響使用）", missing.join("、")))
        })
        .collect()
}
