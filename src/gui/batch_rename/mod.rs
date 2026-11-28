//! 批次改標題（視窗）：選好的書依順序套用樣板、取代文字或去前綴，看預覽、確認後整批寫入。
//!
//! 計算與寫入都是 `edits::batch` 的函式（跟 CLI 的 rename-batch 相同）；`state` 是視窗的狀態邏輯（純函式），
//! `actions` 是事件、`view` 把狀態寫到畫面（`BatchRename` global，`ui/components/batch_rename.slint`）。
//! 放在書庫頁多選側欄的「批次改標題」分頁；書是側欄的選取，順序跟著表格目前的排序，手動微調過才用微調後的順序。
//! 有自己的「套用」，不併進側欄的一次儲存。

pub mod actions;
pub mod state;
pub mod view;

use crate::edits::batch::BatchPlan;

/// 批次改標題的視窗狀態；輸入本身在畫面上（`BatchRename` global）
#[derive(Debug, Default)]
pub struct BatchSession {
    /// 手動微調過的順序（ContentID，第一本編號最小）；沒調過是 None，一律用表格目前的排序（見 `state::batch_order`）
    pub adjusted: Option<Vec<String>>,
    /// 剛套用完的計畫（給「存對照表…」）；改了任何輸入就清掉
    pub applied: Option<BatchPlan>,
}
