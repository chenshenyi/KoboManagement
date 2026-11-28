//! 書庫側欄「檔案」分頁的「書封」區塊：顯示目前的封面、選圖片、預覽、套用、還原原封面。
//!
//! 計算與寫入都是 `covers` 的函式（跟 CLI 的 `cover set`／`cover restore` 相同）；`actions` 是事件，
//! `view` 把狀態寫到畫面（`SidebarCover` global，`ui/pages/sidebar/cover.slint`）。這裡的純函式決定按鈕與說明文字。
//! 換封面不寫資料庫，跟側欄的「儲存」無關，有自己的「套用」。
//! 預設只換封面快取；勾選「同時改寫書檔裡的封面」才改 epub／kepub 書檔（`covers::book`，同 `cover set --book-file`），
//! 勾選只對當時選的那本書有效，換選取就取消。

pub mod actions;
pub mod view;

use std::cell::RefCell;
use std::path::PathBuf;

use crate::covers::book::{book_refusal, is_drive_book};
use crate::covers::writing::CoverStatus;
use crate::covers::{CacheKind, Size};
use crate::device::library::Book;

/// 選好、還沒套用的圖片
#[derive(Debug, Clone)]
pub struct Chosen {
    /// 選的是哪一本書的封面（換選取後就不算數）
    pub content_id: String,
    pub path: PathBuf,
    pub size: Size,
    /// 縮成書庫清單尺寸的預覽
    pub preview: slint::Image,
}

/// 畫面上這本書的狀態：同一本書（`Book` 相同）不重讀 Kobo，換選取或 [`ShownCache::forget`]（換封面、還原、重新讀取）後才重讀
#[derive(Debug)]
pub struct ShownCache<T> {
    cached: RefCell<Option<(Book, T)>>,
}

impl<T> Default for ShownCache<T> {
    fn default() -> Self {
        Self { cached: RefCell::new(None) }
    }
}

impl<T: Clone> ShownCache<T> {
    pub fn get(&self, book: &Book, load: impl FnOnce() -> T) -> T {
        if let Some((cached_book, value)) = &*self.cached.borrow()
            && cached_book == book
        {
            return value.clone();
        }
        let value = load();
        *self.cached.borrow_mut() = Some((book.clone(), value.clone()));
        value
    }

    pub fn forget(&self) {
        *self.cached.borrow_mut() = None;
    }
}

#[derive(Debug, Default)]
pub struct CoverSession {
    pub chosen: Option<Chosen>,
    /// 勾選了「同時改寫書檔裡的封面」的那本書（`ContentID`）
    pub rewrite_book: Option<String>,
    /// 選的書目前的快取、備份、封面圖與有沒有最初的原書檔備份
    pub shown: ShownCache<(CoverStatus, Option<slint::Image>, bool)>,
}

/// 換封面、還原前要先擋下的情況：只選一本而它被篩掉（側欄唯讀）、Kobo 在讀取後重新連線過（位置不可信）。
/// 回傳對話框的標題與說明
pub const fn write_blocked(hidden: bool, remounted: bool) -> Option<(&'static str, &'static str)> {
    if hidden {
        Some(("這本不在目前的清單裡", HIDDEN_NOTICE))
    } else if remounted {
        Some(("請先重新讀取", REMOUNTED_NOTICE))
    } else {
        None
    }
}

const HIDDEN_NOTICE: &str = "看不見的書不能在這裡修改。清除篩選、讓它回到清單後再換封面。";
const REMOUNTED_NOTICE: &str =
    "Kobo 在讀取之後重新連線過，封面快取的位置可能已經不準。請先按左下角的「重新讀取」再換封面。";

/// 畫面上的說明與按鈕狀態
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverFacts {
    pub current_caption: String,
    pub chosen_caption: String,
    pub can_choose: bool,
    pub can_apply: bool,
    pub can_restore: bool,
    /// 不能換的原因，或下一步該做什麼
    pub hint: String,
    pub backup_caption: String,
    pub book_file: BookFileFacts,
}

/// 「同時改寫書檔裡的封面」的狀態
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookRewrite {
    /// 這本不能改寫（書城、PDF、還沒下載）
    Refused,
    Off,
    On,
}

/// 改寫書檔那一塊的狀態
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookFileFacts {
    pub rewrite: BookRewrite,
    /// 不能改寫的原因，或勾選後會做什麼
    pub caption: String,
    pub can_restore: bool,
    /// Google Drive 下載的書（改寫後可能被雲端的原檔蓋回）
    pub drive: bool,
}

const NO_CACHE: &str = "Kobo 還沒有產生這本書的封面快取";
const CHOOSE_HINT: &str = "選一張 JPEG 或 PNG 圖片，看過預覽再按「套用」。";
const APPLY_HINT: &str = "按「套用」看過要寫入的檔案後確認；三種尺寸的快取都會換掉。";

/// 目前的封面用哪種尺寸顯示：書庫清單優先，沒有就用其他尺寸
pub const PREVIEW_ORDER: [CacheKind; 3] = [CacheKind::LibraryFull, CacheKind::Full, CacheKind::LibraryGrid];

const BOOK_KEEP: &str = "預設只換封面快取，不改書檔。";
const BOOK_REWRITE: &str = "套用時也改寫書檔裡的封面；最初的書檔備份在備份資料夾的 books/（總覽的「在 Finder 顯示備份資料夾」），可以用「還原成最初的書檔」換回。\
     新封面長寬比不同時，書裡的封面頁可能變形或留白。";

/// `has_original`：有最初的原書檔備份（不算書檔雜湊；按「還原」時才在背景確認 Kobo 上的書是不是我們寫的那份）
pub fn cover_facts(
    status: &CoverStatus,
    chosen: Option<(&str, Size)>,
    rewrite_requested: bool,
    has_original: bool,
) -> CoverFacts {
    let shown =
        PREVIEW_ORDER.iter().find_map(|kind| status.files.iter().find(|file| file.kind == *kind && file.exists));
    let current_caption = shown.map_or_else(
        || NO_CACHE.to_owned(),
        |file| {
            let existing = status.files.iter().filter(|cache| cache.exists).count();
            let size = file.size.map_or_default(|size| format!(" {size}"));
            let partial = if existing < status.files.len() {
                format!("（快取只有 {existing}／{} 種）", status.files.len())
            } else {
                String::new()
            };
            format!("目前的封面{size}{partial}")
        },
    );
    let can_choose = status.refusal.is_none();
    let (rewrite, book_caption) = match (book_refusal(&status.book), rewrite_requested) {
        (Some(reason), _) => (BookRewrite::Refused, format!("不能改寫書檔：{reason}。")),
        (None, true) => (BookRewrite::On, BOOK_REWRITE.to_owned()),
        (None, false) => (BookRewrite::Off, BOOK_KEEP.to_owned()),
    };
    let can_apply = can_choose && chosen.is_some();
    let hint = status
        .refusal
        .map_or_else(|| if can_apply { APPLY_HINT } else { CHOOSE_HINT }.to_owned(), |reason| format!("{reason}。"));
    CoverFacts {
        current_caption,
        chosen_caption: chosen.map_or_default(|(name, size)| format!("新封面：{name}（{size}）")),
        can_choose,
        can_apply,
        can_restore: status.backup.is_some() && status.refusal.is_none(),
        hint,
        backup_caption: status.backup.as_ref().map_or_else(
            || "還沒換過封面（換封面前會先備份原封面）".to_owned(),
            |backup| format!("原封面已備份（{}），可以還原", backup.created),
        ),
        book_file: BookFileFacts {
            rewrite,
            caption: book_caption,
            can_restore: has_original,
            drive: is_drive_book(&status.book),
        },
    }
}

#[cfg(test)]
mod tests;
