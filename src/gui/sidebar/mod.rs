//! 書庫頁右側欄的狀態（純函式）：選幾本決定呈現方式與分頁、還沒儲存的修改（草稿）、分頁圓點、
//! 多選時的「多個值」與清空，以及按下儲存時要寫入的改動（書籍資料在 `meta`、書櫃在 `shelves`）。
//!
//! 草稿只記「跟 Kobo 上不同」的部分：改回原值就不算修改，所以「有沒有未儲存的修改」不會誤報。

pub mod meta;
pub mod shelves;
#[cfg(test)]
mod tests;

use crate::device::library::Library;
use crate::edits::changes::Changes;
use crate::edits::metadata::writing::problems_message;
use meta::{MetaDraft, Metadata, meta_plan};
use shelves::{ShelfDraft, shelf_changes};

/// 側欄依選了幾本決定怎麼呈現
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    /// 沒選書：書庫摘要（不分頁）
    Summary,
    Single,
    Multiple,
}

impl SidebarMode {
    pub const fn of(selected: usize) -> Self {
        match selected {
            0 => Self::Summary,
            1 => Self::Single,
            _ => Self::Multiple,
        }
    }

    pub const fn tabs(self) -> &'static [SidebarTab] {
        match self {
            Self::Summary => &[],
            Self::Single => {
                &[SidebarTab::Info, SidebarTab::Shelves, SidebarTab::Reading, SidebarTab::Notes, SidebarTab::File]
            }
            Self::Multiple => &[SidebarTab::BatchEdit, SidebarTab::Shelves, SidebarTab::BatchRename],
        }
    }

    /// 停在上次的分頁；這個模式沒有那個分頁時用第一個（不改掉記住的分頁，選回單本時回到原處）
    pub fn current_tab(self, remembered: SidebarTab) -> Option<SidebarTab> {
        let tabs = self.tabs();
        if tabs.contains(&remembered) { Some(remembered) } else { tabs.first().copied() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Info,
    Shelves,
    Reading,
    /// 這本書的筆記（之後接書籤與筆記整理）
    Notes,
    File,
    BatchEdit,
    /// 多選才有；有自己的「套用」，不算進側欄的未儲存修改
    BatchRename,
}

impl SidebarTab {
    pub const ALL: [Self; 7] =
        [Self::Info, Self::Shelves, Self::Reading, Self::Notes, Self::File, Self::BatchEdit, Self::BatchRename];

    /// 畫面與設定檔（ui.json）用的名稱
    pub const fn key(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Shelves => "shelves",
            Self::Reading => "reading",
            Self::Notes => "notes",
            Self::File => "file",
            Self::BatchEdit => "batch-edit",
            Self::BatchRename => "batch-rename",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Info => "資訊",
            Self::Shelves => "書櫃",
            Self::Reading => "閱讀",
            Self::Notes => "筆記",
            Self::File => "檔案",
            Self::BatchEdit => "批次編輯",
            Self::BatchRename => "批次改標題",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.key() == key)
    }
}

/// 還沒儲存的修改；換選取、換篩選讓書消失、重新讀取、換頁之前要先儲存或放棄
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    /// 書籍資料與已讀／未讀（「資訊」「閱讀」「批次編輯」分頁）
    pub meta: MetaDraft,
    pub shelves: ShelfDraft,
}

impl Draft {
    pub fn is_dirty(&self) -> bool {
        SidebarTab::ALL.into_iter().any(|tab| self.tab_dirty(tab))
    }

    /// 分頁標題的圓點
    pub fn tab_dirty(&self, tab: SidebarTab) -> bool {
        match tab {
            SidebarTab::Info => self.meta.fields_dirty(),
            SidebarTab::Shelves => !self.shelves.is_empty(),
            SidebarTab::Reading => self.meta.read_action.is_some(),
            SidebarTab::BatchEdit => self.meta.batch_dirty(),
            SidebarTab::Notes | SidebarTab::File | SidebarTab::BatchRename => false,
        }
    }
}

/// 側欄正在編輯的書：已選的書（含不在目前清單裡的）
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    pub library: &'a Library,
    pub metadata: &'a Metadata,
    pub selected: &'a [String],
}

impl Target<'_> {
    /// 「儲存」要寫入的改動：書籍資料用跟 CLI 相同的 `plan_metadata`，書櫃用 `plan_move`；
    /// 有任何問題就整份不寫，回傳跟 CLI 相同的問題清單
    pub fn changes(&self, draft: &Draft) -> Result<Changes, String> {
        let metadata =
            meta_plan(self, &draft.meta).map_err(|problems| problems_message(&problems))?.unwrap_or_default();
        Ok(Changes { metadata, shelf_actions: shelf_changes(self, &draft.shelves)? })
    }
}
