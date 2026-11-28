//! 換書封：預設只覆寫 Kobo 的封面快取（`.kobo-images/`），不改書檔（epub、PDF 都一樣）；
//! 明確選擇時才另外改寫 epub／kepub 書檔裡的封面圖（`book`，這個工具唯一會改書檔的地方）。
//!
//! Kobo 為每本書存三種尺寸的封面快取：`.kobo-images/<dir1>/<dir2>/<ImageId> - <種類>.parsed`（JPEG）。
//! `ImageId` 是 `content.ImageId`（空的時候由 `ContentID` 把 `/`、空白、`:`、`.` 換成 `_`），
//! `dir1`、`dir2` 是 `ImageId` 的雜湊的低兩個位元組（[`cover_hash`]）。
//! 2026-11-25 用真機快照（韌體 4.38）驗證：28 本書的 84 個快取檔路徑全部對得上。
//!
//! Kobo 重新產生縮圖（書被重新匯入、快取被清）時會回到書檔裡的原封面；這個寫法未在真機上驗證過顯示結果。
//! 寫入前把原本的快取檔備份到 `backups/covers/`（`paths`）（0600），`restore` 換回去（`writing`）。

pub mod backup;
pub mod book;
pub mod rendering;
pub mod writing;

#[cfg(test)]
mod tests;

use std::fmt;
use std::path::{Path, PathBuf};

use crate::device::layout::relative_path;
use crate::device::library::{Book, BookFormat};

pub const COVERS_DIR: &str = ".kobo-images";
const CACHE_SEPARATOR: &str = " - ";
const CACHE_SUFFIX: &str = ".parsed";
/// `ImageId` 由 `ContentID` 換掉這些字元而來
const IMAGE_ID_REPLACED: [char; 4] = ['/', ' ', ':', '.'];
const IMAGE_ID_REPLACEMENT: char = '_';

/// 寬 × 高（像素）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&format!("{}×{}", self.width, self.height))
    }
}

/// 封面快取的三種尺寸
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CacheKind {
    /// 全螢幕（睡眠畫面顯示書封時）
    Full,
    /// 書庫清單
    LibraryFull,
    /// 書庫格狀
    LibraryGrid,
}

impl CacheKind {
    pub const ALL: [Self; 3] = [Self::Full, Self::LibraryFull, Self::LibraryGrid];

    /// 檔名裡的種類
    pub const fn name(self) -> &'static str {
        match self {
            Self::Full => "N3_FULL",
            Self::LibraryFull => "N3_LIBRARY_FULL",
            Self::LibraryGrid => "N3_LIBRARY_GRID",
        }
    }

    /// 等比例縮放放進這個框。取自真機快照（韌體 4.38）的實檔：每個快取檔都是長或寬剛好碰到這個框
    pub const fn bounds(self) -> Size {
        match self {
            Self::Full => Size { width: 1404, height: 1872 },
            Self::LibraryFull => Size { width: 355, height: 530 },
            Self::LibraryGrid => Size { width: 149, height: 223 },
        }
    }
}

/// 由 `ContentID` 算出 `ImageId`（`content.ImageId` 空的時候用）
pub fn derived_image_id(content_id: &str) -> String {
    content_id
        .chars()
        .map(|character| if IMAGE_ID_REPLACED.contains(&character) { IMAGE_ID_REPLACEMENT } else { character })
        .collect()
}

/// 這本書的 `ImageId`：資料庫有值就用資料庫的
pub fn image_id_of(book: &Book) -> String {
    if book.image_id.is_empty() { derived_image_id(&book.content_id) } else { book.image_id.clone() }
}

/// Qt 4 的 `qHash(QString)`：逐個 UTF-16 code unit 累加（不是 UTF-8 位元組；非 ASCII 的書名用 UTF-8 算會放錯資料夾，
/// 2026-11-25 以真機快照確認）
pub fn cover_hash(image_id: &str) -> u32 {
    image_id.encode_utf16().fold(0_u32, |hash, unit| {
        let shifted = (hash << 4).wrapping_add(u32::from(unit));
        (shifted ^ ((shifted & 0xf000_0000) >> 23)) & 0x0fff_ffff
    })
}

/// 快取檔相對於磁碟根目錄的路徑（以「/」分隔）
pub fn cache_relative(image_id: &str, kind: CacheKind) -> String {
    let [low, second, ..] = cover_hash(image_id).to_le_bytes();
    format!("{COVERS_DIR}/{low}/{second}/{image_id}{CACHE_SEPARATOR}{}{CACHE_SUFFIX}", kind.name())
}

pub fn cache_path(volume: &Path, image_id: &str, kind: CacheKind) -> PathBuf {
    volume.join(cache_relative(image_id, kind))
}

/// 等比例縮放到剛好放進 bounds（放大或縮小），四捨五入，每邊至少 1
pub fn fit_within(source: Size, bounds: Size) -> Size {
    let (source_width, source_height) = (u64::from(source.width.max(1)), u64::from(source.height.max(1)));
    let (bound_width, bound_height) = (u64::from(bounds.width), u64::from(bounds.height));
    let rounded = |numerator: u64, denominator: u64| {
        u32::try_from((numerator * 2 + denominator).div_euclid(denominator * 2)).unwrap_or(u32::MAX).max(1)
    };
    if source_width * bound_height >= source_height * bound_width {
        Size { width: bounds.width, height: rounded(source_height * bound_width, source_width) }
    } else {
        Size { width: rounded(source_width * bound_height, source_height), height: bounds.height }
    }
}

/// 不能換封面的原因；可以換時是 None
pub fn refusal(book: &Book) -> Option<&'static str> {
    if relative_path(&book.content_id).is_none() {
        Some("書城的書封面由 Kobo 管理，不能換")
    } else if !book.downloaded {
        Some("這本書還沒下載到 Kobo，沒有封面快取")
    } else if book.format == BookFormat::Other {
        Some("只能換電子書（epub、kepub、PDF）的封面")
    } else {
        None
    }
}
