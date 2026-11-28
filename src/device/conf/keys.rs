//! 「裝置設定」頁顯示的鍵（白名單）與說明。
//!
//! 只列這裡的鍵；檔案裡其他的鍵只算個數，鍵名也不顯示（可能含帳號之類的個人資訊）。說明的來源是
//! `MobileRead` wiki 的 `Kobo_Configuration_Options` 與 calibre Kobo Utilities；多數鍵查不到預設值，`default` 留空、畫面寫「未知」。
//! 可寫的只有布林與整數，而且只改檔案裡已經有的鍵；字串、小數只顯示。

/// 設定檔的區段（`[Reading]` 等）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Reading,
    PowerOptions,
    FeatureSettings,
    ApplicationPreferences,
}

impl Section {
    pub const ALL: [Self; 4] = [Self::Reading, Self::PowerOptions, Self::FeatureSettings, Self::ApplicationPreferences];

    /// 檔案裡的區段名稱
    pub const fn name(self) -> &'static str {
        match self {
            Self::Reading => "Reading",
            Self::PowerOptions => "PowerOptions",
            Self::FeatureSettings => "FeatureSettings",
            Self::ApplicationPreferences => "ApplicationPreferences",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Reading => "閱讀",
            Self::PowerOptions => "電源與休眠",
            Self::FeatureSettings => "功能",
            Self::ApplicationPreferences => "連線",
        }
    }
}

/// 值的型別；只有 `Toggle`、`Number` 可以寫
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    /// `true`／`false`
    Toggle,
    /// 0 以上的整數
    Number,
    /// 字串或小數：只顯示
    Text,
}

impl KeyKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Toggle => "開關（true／false）",
            Self::Number => "整數",
            Self::Text => "只顯示",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownKey {
    pub section: Section,
    pub key: &'static str,
    pub label: &'static str,
    pub kind: KeyKind,
    /// 意義與改了之後的影響
    pub description: &'static str,
    /// 查得到的預設值；`None` 時畫面寫「未知」
    pub default: Option<&'static str>,
    /// 警示級：改之前要再確認一次，這裡寫原因
    pub warning: Option<&'static str>,
}

const AIRPLANE_WARNING: &str = "關閉飛航模式後，退出 USB 時 Kobo 會連上網路同步，可能把這個工具做的改動\
（書籍資料、書櫃、設定）蓋回伺服器上的狀態。";

const fn key(
    section: Section,
    key: &'static str,
    label: &'static str,
    kind: KeyKind,
    description: &'static str,
) -> KnownKey {
    KnownKey { section, key, label, kind, description, default: None, warning: None }
}

/// 白名單，依畫面上的順序
pub const KNOWN_KEYS: [KnownKey; 16] = [
    key(
        Section::Reading,
        "readingFontFamily",
        "閱讀字型",
        KeyKind::Text,
        "閱讀時用的字型家族。這一版只顯示，請在 Kobo 的閱讀設定裡選。",
    ),
    key(Section::Reading, "readingFontSize", "字級", KeyKind::Number, "閱讀設定裡的字級。"),
    key(Section::Reading, "readingLineHeight", "行距", KeyKind::Text, "閱讀設定裡的行距（倍數，小數）。這一版只顯示。"),
    key(Section::Reading, "readingLeftMargin", "左邊界", KeyKind::Number, "閱讀設定裡的左邊界。"),
    key(Section::Reading, "readingRightMargin", "右邊界", KeyKind::Number, "閱讀設定裡的右邊界。"),
    key(
        Section::Reading,
        "readingAlignment",
        "對齊",
        KeyKind::Text,
        "文字對齊方式（例如 justify 是左右對齊）。這一版只顯示。",
    ),
    key(
        Section::Reading,
        "numPartialUpdatePageTurns",
        "全畫面刷新間隔",
        KeyKind::Number,
        "翻幾頁做一次全畫面刷新（電子紙閃一下、清掉殘影）。數字越小越常閃、殘影越少。",
    ),
    key(Section::Reading, "showProgressBar", "顯示閱讀進度列", KeyKind::Toggle, "閱讀時在頁面底部顯示進度。"),
    key(Section::PowerOptions, "AutoSleepMinutes", "自動休眠（分鐘）", KeyKind::Number, "閒置幾分鐘後進入休眠。"),
    key(Section::PowerOptions, "AutoOffMinutes", "自動關機（分鐘）", KeyKind::Number, "閒置幾分鐘後關機。"),
    key(
        Section::PowerOptions,
        "ShowBookCover",
        "休眠時顯示書封",
        KeyKind::Toggle,
        "休眠畫面顯示正在讀的書的書封。關閉時螢幕保護程式圖片可能不會顯示（見「字型與螢幕保護」頁）。",
    ),
    key(
        Section::PowerOptions,
        "FullscreenCoverStretch",
        "書封拉滿全螢幕",
        KeyKind::Toggle,
        "休眠畫面的書封拉滿整個螢幕，不留邊（比例不同時會變形）。",
    ),
    key(
        Section::FeatureSettings,
        "ExportHighlights",
        "匯出劃線",
        KeyKind::Toggle,
        "在 Kobo 的書籍選單提供「匯出劃線」。",
    ),
    KnownKey {
        warning: Some(AIRPLANE_WARNING),
        ..key(
            Section::ApplicationPreferences,
            "AIRPLANE_MODE",
            "飛航模式",
            KeyKind::Toggle,
            "開著時 Kobo 不連 Wi-Fi，也就不會同步。",
        )
    },
    key(
        Section::ApplicationPreferences,
        "CurrentLocale",
        "語系",
        KeyKind::Text,
        "Kobo 介面的語系（例如 zh-TW）。只顯示，請在 Kobo 的語言設定裡改。總覽的「裝置」卡片也讀它。",
    ),
    key(
        Section::ApplicationPreferences,
        "LastSyncTime",
        "最後同步時間",
        KeyKind::Text,
        "Kobo 最後一次跟伺服器同步的時間（Qt 的二進位格式，這裡解開顯示）。只顯示。總覽的「裝置」卡片也讀它。",
    ),
];

/// 白名單裡這個鍵名的設定（鍵名在白名單裡不重複）
pub fn known_key(name: &str) -> Option<&'static KnownKey> {
    KNOWN_KEYS.iter().find(|known| known.key == name)
}

impl KnownKey {
    pub const fn writable_kind(&self) -> bool {
        !matches!(self.kind, KeyKind::Text)
    }

    /// 滑鼠停在設定上時的說明：意義、預設值、型別、什麼時候生效、警示
    pub fn tooltip(&self) -> String {
        let default = self.default.unwrap_or("未知");
        let mut text = format!(
            "{}\n鍵：[{}] {}\n預設值：{default}\n型別：{}\n寫入後要按視窗左下角的「退出」退出 Kobo，Kobo 才會讀到新的值。",
            self.description,
            self.section.name(),
            self.key,
            self.kind.label(),
        );
        if self.kind == KeyKind::Number {
            text.push_str("\n可輸入 0～9999 的整數；請照 Kobo 設定畫面上看得到的值改。");
        }
        if let Some(warning) = self.warning {
            text.push_str("\n⚠ ");
            text.push_str(warning);
        }
        text
    }
}
