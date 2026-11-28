//! 批次改標題的視窗狀態（純函式）：輸入轉成改法、書的順序與微調、預覽、能否套用、預覽是否過期。

use std::collections::BTreeSet;

use crate::device::library::Library;
use crate::edits::batch::template::Template;
use crate::edits::batch::{BatchPlan, Edit, plan_edit, select_by_ids};
use crate::gui::sidebar::meta::Metadata;
use crate::gui::table::arrange::sort_books;
use crate::gui::table::columns::SortKey;
use crate::gui::table::table_books;

/// 起始編號空白時（跟 CLI 的 --start 預設相同）
const DEFAULT_START: u64 = 1;

/// 改法（畫面上的分頁編號：0 樣板、1 取代文字、2 去前綴）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchMode {
    Template,
    Replace,
    StripPrefix,
}

impl BatchMode {
    pub const fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Replace,
            2 => Self::StripPrefix,
            _ => Self::Template,
        }
    }
}

/// 畫面上的輸入（原樣，還沒檢查）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchInputs {
    pub mode: BatchMode,
    pub template: String,
    /// 起始編號；空白＝1
    pub start: String,
    pub find: String,
    pub replacement: String,
    pub leading_only: bool,
    pub prefix: String,
}

impl BatchInputs {
    /// 轉成共用的改法；檢查跟 CLI 相同（樣板語法、搜尋字串不能空、前綴不能空）
    pub fn edit(&self) -> Result<Edit, String> {
        match self.mode {
            BatchMode::Template => {
                let start = self.start.trim();
                let start = if start.is_empty() {
                    DEFAULT_START
                } else {
                    start.parse().map_err(|_invalid| format!("起始編號「{start}」要是 0 以上的整數"))?
                };
                Ok(Edit::Template { template: Template::parse(&self.template)?, start })
            }
            BatchMode::Replace => Edit::replace(&self.find, &self.replacement, self.leading_only),
            BatchMode::StripPrefix => Edit::strip_prefix(&self.prefix),
        }
    }
}

/// 依 `order`（ContentID）的順序算出計畫；輸入有誤時只有一個問題、沒有列
pub fn plan_preview(library: &Library, order: &[String], inputs: &BatchInputs) -> BatchPlan {
    match inputs.edit() {
        Err(problem) => BatchPlan { problems: vec![problem], ..BatchPlan::default() },
        Ok(edit) => {
            let (books, problems) = select_by_ids(library, order);
            plan_edit(library, &books, problems, &edit)
        }
    }
}

/// 確認對話框顯示的計畫跟現在重算的不同（書庫重新讀取、輸入或順序變了），就不能照它寫入
pub fn preview_is_stale(confirmed: &BatchPlan, current: &BatchPlan) -> bool {
    confirmed != current
}

/// 初始順序：勾選的書（含被篩選藏起來的）依表格目前的排序；沒有排序時是表格的預設順序（檔名）
pub fn table_order(
    library: &Library,
    metadata: &Metadata,
    selected: &BTreeSet<String>,
    sort: Option<SortKey>,
) -> Vec<String> {
    let mut books: Vec<_> =
        table_books(library, metadata).into_iter().filter(|book| selected.contains(&book.content_id)).collect();
    sort_books(&mut books, sort);
    books.into_iter().map(|book| book.content_id).collect()
}

/// 選取變了時的順序：還在選取裡的保留目前（可能微調過）的順序，新選的依 `selected`（表格目前的排序）接在後面
pub fn sync_order(current: &[String], selected: &[String]) -> Vec<String> {
    let kept = current.iter().filter(|id| selected.contains(id));
    let added = selected.iter().filter(|id| !current.contains(id));
    kept.chain(added).cloned().collect()
}

/// 實際的順序：沒微調過就是表格目前的排序（`table`）；微調過的保留微調的順序，選取變了用 [`sync_order`] 補上新選的、拿掉不選的
pub fn batch_order(adjusted: Option<&[String]>, table: &[String]) -> Vec<String> {
    adjusted.map_or_else(|| table.to_vec(), |adjusted| sync_order(adjusted, table))
}

/// 把第 `index` 本往前（`offset` 負）或往後移；超出範圍時不動，回傳有沒有移動
pub fn move_item(order: &mut [String], index: usize, offset: isize) -> bool {
    let Some(target) = index.checked_add_signed(offset) else { return false };
    if target >= order.len() || index >= order.len() || target == index {
        return false;
    }
    if target < index {
        order.get_mut(target..=index).into_iter().for_each(|range| range.rotate_right(1));
    } else {
        order.get_mut(index..=target).into_iter().for_each(|range| range.rotate_left(1));
    }
    true
}

/// 拖曳放開的位置換成 [`move_item`] 的位移：`slot` 是插入點（0＝第一本之前、`len`＝最後一本之後）。
/// 放回原處（自己的前後）或超出範圍時是 None
pub fn drop_offset(len: usize, from: usize, slot: usize) -> Option<isize> {
    if from >= len || slot > len {
        return None;
    }
    // 往後拖時，自己離開後後面的都往前一格
    let target = if slot > from { slot - 1 } else { slot };
    let offset = isize::try_from(target).ok()? - isize::try_from(from).ok()?;
    (offset != 0).then_some(offset)
}

/// 拖曳排序：把第 `from` 本放到插入點 `slot`（沿用 [`move_item`]）
pub fn move_item_to(order: &mut [String], from: usize, slot: usize) -> bool {
    drop_offset(order.len(), from, slot).is_some_and(|offset| move_item(order, from, offset))
}

/// 「套用」按鈕：文字、能不能按、不能按的原因
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyState {
    pub label: String,
    pub enabled: bool,
    pub reason: String,
}

/// 全有或全無：有問題、沒有變更、同名而沒允許時都不能套用
pub fn apply_state(plan: &BatchPlan, allow_duplicates: bool) -> ApplyState {
    let changes = plan.changes().count();
    let label = if changes == 0 { "套用".to_owned() } else { format!("套用（變更 {changes} 本）") };
    let reason = if !plan.problems.is_empty() {
        format!("預覽裡有 {} 個問題，處理後才能套用（整批全有或全無）", plan.problems.len())
    } else if plan.rows.is_empty() {
        "還沒有選書".to_owned()
    } else if changes == 0 {
        "沒有需要變更的標題".to_owned()
    } else if !plan.duplicates.is_empty() && !allow_duplicates {
        "改完會跟其他書同名；確定要同名（Kobo 允許）請勾選「允許同名」".to_owned()
    } else {
        String::new()
    };
    ApplyState { label, enabled: reason.is_empty(), reason }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_library, titled};

    #[test]
    fn dragging_to_an_insertion_point_reuses_move_item() {
        let order = || ["a", "b", "c", "d"].map(str::to_owned).to_vec();
        for (from, slot, expected) in [
            (0, 2, Some(["b", "a", "c", "d"])),
            (0, 4, Some(["b", "c", "d", "a"])),
            (3, 0, Some(["d", "a", "b", "c"])),
            (2, 1, Some(["a", "c", "b", "d"])),
            (1, 1, None),
            (1, 2, None),
            (4, 0, None),
            (0, 5, None),
        ] {
            let mut moved = order();
            let changed = move_item_to(&mut moved, from, slot);
            assert_eq!(changed, expected.is_some(), "{from} → {slot}");
            let wanted = expected.map_or_else(order, |names| names.map(str::to_owned).to_vec());
            assert_eq!(moved, wanted, "{from} → {slot}");
        }
    }

    /// 畫面上的預設樣板（`batch_rename.slint`）
    const DEFAULT_TEMPLATE: &str = "{#} {title}";

    fn ids(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn inputs(mode: BatchMode) -> BatchInputs {
        BatchInputs {
            mode,
            template: DEFAULT_TEMPLATE.to_owned(),
            start: String::new(),
            find: String::new(),
            replacement: String::new(),
            leading_only: false,
            prefix: String::new(),
        }
    }

    fn library() -> Library {
        Library {
            books: vec![titled(TOUR_PDF, "山谷之歌"), titled(NOVEL_EPUB, "書海奇航"), titled(STORE_ID, "書城的書")],
            ..make_library(&[], &[], &[])
        }
    }

    #[test]
    fn inputs_use_shared_validation() {
        let template = inputs(BatchMode::Template);
        assert!(matches!(template.edit(), Ok(Edit::Template { start: 1, .. })));
        let cases = [
            (BatchInputs { start: " 7 ".to_owned(), ..template.clone() }, None),
            (BatchInputs { start: "-1".to_owned(), ..template.clone() }, Some("起始編號「-1」要是 0 以上的整數")),
            (BatchInputs { template: "{Title}".to_owned(), ..template }, Some("{Title}")),
            (inputs(BatchMode::Replace), Some("要取代的文字不能是空的")),
            (inputs(BatchMode::StripPrefix), Some("要去掉的前綴不能是空的")),
        ];
        for (input, expected) in cases {
            match (input.edit(), expected) {
                (Ok(_), None) => {}
                (Err(error), Some(part)) => assert!(error.contains(part), "{input:?}：{error}"),
                (result, _) => panic!("{input:?}：{result:?}"),
            }
        }
    }

    #[test]
    fn preview_follows_order_and_reports_problems() {
        let plan = plan_preview(&library(), &ids(&[NOVEL_EPUB, TOUR_PDF]), &inputs(BatchMode::Template));
        let titles: Vec<&str> = plan.rows.iter().map(|row| row.new_title.as_str()).collect();
        assert_eq!(titles, ["01 書海奇航", "02 山谷之歌"]);
        let store = plan_preview(&library(), &ids(&[STORE_ID]), &inputs(BatchMode::Template));
        assert_eq!(store.problems.len(), 1, "{store:?}");
        let invalid = plan_preview(&library(), &ids(&[TOUR_PDF]), &inputs(BatchMode::Replace));
        assert_eq!((invalid.rows.len(), invalid.problems.len()), (0, 1));
    }

    #[test]
    fn stale_when_plan_changes() {
        let library = library();
        let order = ids(&[NOVEL_EPUB, TOUR_PDF]);
        let confirmed = plan_preview(&library, &order, &inputs(BatchMode::Template));
        assert!(!preview_is_stale(&confirmed, &plan_preview(&library, &order, &inputs(BatchMode::Template))));
        let reordered = ids(&[TOUR_PDF, NOVEL_EPUB]);
        assert!(preview_is_stale(&confirmed, &plan_preview(&library, &reordered, &inputs(BatchMode::Template))));
        let mut renamed = library;
        renamed.books[0].title = "別的".to_owned();
        assert!(preview_is_stale(&confirmed, &plan_preview(&renamed, &order, &inputs(BatchMode::Template))));
    }

    #[test]
    fn initial_order_follows_table_sort() {
        use crate::gui::table::columns::TableColumn;
        let library = library();
        let selected: BTreeSet<String> = ids(&[TOUR_PDF, NOVEL_EPUB]).into_iter().collect();
        // 預設依檔名（筆畫）：春演-山谷之歌（春 9 畫）在 書海奇航（書 10 畫）之前
        assert_eq!(table_order(&library, &Metadata::default(), &selected, None), ids(&[TOUR_PDF, NOVEL_EPUB]));
        let by_title = SortKey { column: TableColumn::Title, descending: true };
        let descending = table_order(&library, &Metadata::default(), &selected, Some(by_title));
        let ascending =
            table_order(&library, &Metadata::default(), &selected, Some(SortKey { descending: false, ..by_title }));
        assert_eq!(descending.iter().rev().cloned().collect::<Vec<_>>(), ascending);
        assert_eq!(descending.len(), 2, "沒選的書不列入");
    }

    #[test]
    fn sync_keeps_manual_order_and_appends_new() {
        let current = ids(&["c", "a", "b"]);
        assert_eq!(sync_order(&current, &ids(&["a", "b", "c"])), ids(&["c", "a", "b"]));
        assert_eq!(sync_order(&current, &ids(&["a", "d", "c"])), ids(&["c", "a", "d"]));
        assert_eq!(sync_order(&[], &ids(&["b", "a"])), ids(&["b", "a"]));
        assert_eq!(sync_order(&current, &[]), Vec::<String>::new());
    }

    #[test]
    fn order_follows_the_table_until_adjusted() {
        let table = ids(&["a", "b", "c"]);
        assert_eq!(batch_order(None, &table), table, "沒調過：表格目前的排序");
        let resorted = ids(&["c", "b", "a"]);
        assert_eq!(batch_order(None, &resorted), resorted, "表格換排序就跟著換");
        let adjusted = ids(&["b", "a", "c"]);
        assert_eq!(batch_order(Some(&adjusted), &resorted), adjusted, "調過：表格換排序也不動");
        assert_eq!(batch_order(Some(&adjusted), &ids(&["d", "a", "b"])), ids(&["b", "a", "d"]), "選取變了");
    }

    #[test]
    fn move_item_stays_in_bounds() {
        let cases: [(usize, isize, &[&str], bool); 6] = [
            (1, -1, &["b", "a", "c"], true),
            (1, 1, &["a", "c", "b"], true),
            (0, -1, &["a", "b", "c"], false),
            (2, 1, &["a", "b", "c"], false),
            (0, 2, &["b", "c", "a"], true),
            (5, -1, &["a", "b", "c"], false),
        ];
        for (index, offset, expected, moved) in cases {
            let mut order = ids(&["a", "b", "c"]);
            assert_eq!(move_item(&mut order, index, offset), moved, "{index} {offset}");
            assert_eq!(order, ids(expected), "{index} {offset}");
        }
    }

    #[test]
    fn apply_needs_clean_plan_with_changes() {
        let library = library();
        let order = ids(&[NOVEL_EPUB]);
        let ready = plan_preview(&library, &order, &inputs(BatchMode::Template));
        assert_eq!(
            apply_state(&ready, false),
            ApplyState { label: "套用（變更 1 本）".to_owned(), enabled: true, reason: String::new() }
        );
        let empty = apply_state(&plan_preview(&library, &[], &inputs(BatchMode::Template)), false);
        assert_eq!((empty.enabled, empty.reason.as_str()), (false, "還沒有選書"));
        let only_title = BatchInputs { template: "{title}".to_owned(), ..inputs(BatchMode::Template) };
        let unchanged = apply_state(&plan_preview(&library, &order, &only_title), false);
        assert_eq!((unchanged.enabled, unchanged.label.as_str()), (false, "套用"));
        assert_eq!(unchanged.reason, "沒有需要變更的標題");
        let problem = apply_state(&plan_preview(&library, &ids(&[STORE_ID]), &inputs(BatchMode::Template)), true);
        assert!(!problem.enabled && problem.reason.contains("1 個問題"), "{problem:?}");
        let same = BatchInputs {
            mode: BatchMode::Replace,
            find: "書海奇航".to_owned(),
            replacement: "山谷之歌".to_owned(),
            ..inputs(BatchMode::Replace)
        };
        let duplicate = plan_preview(&library, &order, &same);
        assert!(!apply_state(&duplicate, false).enabled);
        assert!(apply_state(&duplicate, false).reason.contains("允許同名"));
        assert!(apply_state(&duplicate, true).enabled);
    }
}
