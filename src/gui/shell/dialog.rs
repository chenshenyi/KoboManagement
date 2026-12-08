//! 對話框的內容（可收合的清單、「舊值 → 新值」預覽）與按下確認後才執行的動作。

use std::path::PathBuf;

use crate::covers::book::BookRestorePlan;
use crate::covers::writing::{CoverPlan, RestorePlan};
use crate::device::conf::writing::ConfPlan;
use crate::device::library::Library;
use crate::edits::batch::BatchPlan;
use crate::edits::changes::Changes;
use crate::edits::notes::Deletion;
use crate::gui::pages::library::leave::Leave;
use crate::gui::rows::changes::ChangePreview;
use crate::gui::ui::DialogKind;
use crate::import::ImportPlan;
use crate::import::converters::TextEncoding;
use crate::import::pending::retarget::ShelfAdmin;
use crate::import::pending::shelve::ShelvePlan;
use crate::maintenance::CleanPlan;
use crate::managed::adding::AddPlan;
use crate::managed::removing::RemovePlan;
use crate::managed::renaming::RenamePlan;
use crate::plato::deleting::Deletion as PlatoDeletion;
use crate::plato::optimizing::Optimization;
use crate::plato::store::Library as PlatoLibrary;

#[derive(Debug, Default)]
pub struct Dialog {
    pub visible: bool,
    pub kind: Option<DialogKind>,
    pub title: String,
    pub lines: Vec<String>,
    pub confirm_text: String,
    /// 確認與取消之間的第三個按鈕（「放棄修改」）；空字串表示沒有
    pub discard_text: String,
    /// 取消鈕的文字；空字串是「取消」
    pub cancel_text: String,
    pub destructive: bool,
    /// 內容下方可收合的清單（例如垃圾桶裡的項目）
    pub details: Option<Details>,
    /// 內容上方的「舊值 → 新值」預覽（書庫側欄的儲存）
    pub preview: Option<ChangePreview>,
}

/// 對話框裡可收合的清單；項目多時預設收合
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub title: String,
    pub items: Vec<String>,
    pub expanded: bool,
    /// 插在內容的第幾行之前（0＝最上面）
    pub position: usize,
}

/// 超過這麼多項時預設收合
pub const DETAILS_COLLAPSE_OVER: usize = 10;

impl Details {
    pub const fn new(title: String, items: Vec<String>, position: usize) -> Self {
        let expanded = items.len() <= DETAILS_COLLAPSE_OVER;
        Self { title, items, expanded, position }
    }
}

/// 等使用者在對話框按下確認才執行的動作
#[derive(Debug)]
pub enum Pending {
    Import {
        plan: ImportPlan,
        encoding: TextEncoding,
    },
    /// 書庫頁側欄的「儲存」：所有分頁的改動，一個交易
    Save {
        database: PathBuf,
        library: Library,
        changes: Changes,
    },
    /// 有未儲存的修改時要離開（換選取、換篩選、重新讀取、換頁、退出）：儲存、放棄或取消
    Leave(Leave),
    /// 裝置設定頁有沒寫入的修改時要重新讀取或退出：放棄設定的修改後繼續（再走書庫的離開提示），或取消
    LeaveConf(Leave),
    /// 視窗設定檔讀不懂或存不進去：恢復預設
    ResetSettings,
    /// 多選側欄「批次改標題」分頁的「套用」（獨立於側欄的一次儲存）
    BatchRename {
        database: PathBuf,
        plan: BatchPlan,
        allow_duplicates: bool,
    },
    /// 批次改標題套用成功後的「存對照表…」
    SaveBatchTable,
    /// 單選側欄「書封」的「套用」：覆寫封面快取（不寫資料庫）
    CoverSet {
        plan: Box<CoverPlan>,
    },
    /// 單選側欄「書封」的「還原原封面」
    CoverRestore {
        plan: RestorePlan,
    },
    /// 單選側欄「書封」的「還原成最初的書檔」
    BookRestore {
        plan: BookRestorePlan,
    },
    Shelve {
        database: PathBuf,
        plan: Box<ShelvePlan>,
    },
    Clean {
        database: PathBuf,
        plan: CleanPlan,
    },
    /// 整理頁「暫存的匯入資料」的清除（只動這台電腦上的暫存檔）
    ForgetImports {
        content_ids: Vec<String>,
    },
    ManagedAdd {
        plan: AddPlan,
    },
    ManagedRemove {
        plan: RemovePlan,
    },
    /// 螢幕保護程式圖片的「改名」
    ScreensaverRename {
        plan: RenamePlan,
    },
    /// 有上次寫入中斷的暫存檔時「照樣退出」
    Eject,
    /// 裝置設定頁：有警示級的設定，確認後再問一次
    ConfWarning {
        plan: ConfPlan,
    },
    ConfWrite {
        plan: ConfPlan,
    },
    /// 書庫側欄「管理書櫃」的新增、改名、刪除（獨立於側欄的一次儲存）
    ShelfAdmin {
        database: PathBuf,
        admin: Box<ShelfAdmin>,
    },
    /// 筆記頁與書庫側欄「筆記」分頁的刪除（書籤與標註、生字）
    DeleteNotes {
        database: PathBuf,
        deletion: Box<Deletion>,
    },
    /// Plato 書庫頁的「最佳化 PDF」（確認後在背景執行）
    PlatoOptimize {
        library: PlatoLibrary,
        plan: Vec<Optimization>,
    },
    /// Plato 書庫頁的「刪除」
    PlatoDelete {
        library: PlatoLibrary,
        plan: Vec<PlatoDeletion>,
    },
}
