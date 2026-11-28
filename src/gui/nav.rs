//! 導覽列的七頁：頁碼（`AppState.page`，導覽列由上而下的位置）與名稱的唯一一份定義。
//! 畫面那邊的頁碼在 `ui/state.slint` 的 `Pages` global（`NavItem`、「前往整理」都用它），測試比對兩邊一致。

/// 導覽列的一頁
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavPage {
    Overview,
    Import,
    Library,
    Notes,
    Tidy,
    Managed,
    Settings,
}

impl NavPage {
    /// 導覽列由上而下
    pub const ALL: [Self; 7] =
        [Self::Overview, Self::Import, Self::Library, Self::Notes, Self::Tidy, Self::Managed, Self::Settings];

    /// 頁碼（`AppState.page`）
    pub const fn index(self) -> i32 {
        match self {
            Self::Overview => 0,
            Self::Import => 1,
            Self::Library => 2,
            Self::Notes => 3,
            Self::Tidy => 4,
            Self::Managed => 5,
            Self::Settings => 6,
        }
    }

    /// 導覽列上的名稱（檢查模式複製的「頁面：」也用它）
    pub const fn name(self) -> &'static str {
        match self {
            Self::Overview => "總覽",
            Self::Import => "匯入書籍",
            Self::Library => "書庫",
            Self::Notes => "筆記",
            Self::Tidy => "整理",
            Self::Managed => "字型與螢幕保護",
            Self::Settings => "裝置設定",
        }
    }

    pub fn from_index(index: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|page| page.index() == index)
    }
}

#[cfg(test)]
mod tests {
    use super::NavPage;

    #[test]
    fn indexes_are_positions_in_the_nav_order() {
        for (position, page) in (0..).zip(NavPage::ALL) {
            assert_eq!(page.index(), position, "{page:?}");
            assert_eq!(NavPage::from_index(position), Some(page));
        }
        assert_eq!(NavPage::from_index(7), None);
        assert_eq!(NavPage::from_index(-1), None);
    }
}
