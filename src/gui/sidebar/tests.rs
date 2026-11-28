//! 側欄的呈現、分頁圓點與書櫃分頁（書籍資料的草稿在 `meta/tests.rs`）

use super::shelves::{Membership, NewShelf, Pending, ShelfOperation, check_new_shelf, shelf_tags};
use std::collections::BTreeMap;

use super::meta::{BatchMode, Shared};
use super::*;
use crate::device::library::Library;
use crate::edits::metadata::record::Column;
use crate::edits::metadata::{Field, MetaPlan, ReadAction};
use crate::edits::shelving::ShelfAction;
use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_book, make_record, memberships, shelves, text, titled};

fn library() -> Library {
    Library {
        books: vec![make_book(TOUR_PDF), titled(STORE_ID, "茶道全書"), make_book(NOVEL_EPUB)],
        shelves: shelves(&[("美術社", false), ("老友會", false), ("空櫃", false), ("刪掉的", true)]),
        memberships: memberships(&[("美術社", TOUR_PDF), ("老友會", TOUR_PDF), ("刪掉的", NOVEL_EPUB)]),
        drive_items: Vec::new(),
    }
}

/// 書櫃測試用不到書籍資料
const NO_METADATA: &Metadata =
    &Metadata { records: BTreeMap::new(), series_ids: BTreeMap::new(), file_sizes: BTreeMap::new() };

fn shelf_target<'a>(library: &'a Library, selected: &'a [String]) -> Target<'a> {
    Target { library, metadata: NO_METADATA, selected }
}

fn ids(content_ids: &[&str]) -> Vec<String> {
    content_ids.iter().map(|id| (*id).to_owned()).collect()
}

type TagRow = (String, Membership, usize, Option<Pending>);

/// 每個書櫃 tag：名稱、關係、本數、草稿狀態
fn tags(target: &Target<'_>, draft: &Draft) -> Vec<TagRow> {
    shelf_tags(target, &draft.shelves)
        .into_iter()
        .map(|tag| (tag.name, tag.membership, tag.books, tag.pending))
        .collect()
}

fn tag(name: &str, membership: Membership, books: usize, pending: Option<Pending>) -> TagRow {
    (name.to_owned(), membership, books, pending)
}

fn add(shelf: &str, content_id: &str) -> ShelfAction {
    ShelfAction::Add { shelf: shelf.to_owned(), content_id: content_id.to_owned() }
}

fn remove(shelf: &str, content_id: &str) -> ShelfAction {
    ShelfAction::Remove { shelf: shelf.to_owned(), content_id: content_id.to_owned() }
}

#[test]
fn mode_and_tabs_follow_the_selection_and_remember_the_last_tab() {
    for (count, mode) in [(0, SidebarMode::Summary), (1, SidebarMode::Single), (2, SidebarMode::Multiple)] {
        assert_eq!(SidebarMode::of(count), mode, "{count}");
    }
    let keys = |mode: SidebarMode| mode.tabs().iter().map(|tab| tab.label()).collect::<Vec<_>>();
    assert_eq!(keys(SidebarMode::Single), ["資訊", "書櫃", "閱讀", "筆記", "檔案"]);
    assert_eq!(keys(SidebarMode::Multiple), ["批次編輯", "書櫃", "批次改標題"]);
    assert_eq!(SidebarMode::Summary.current_tab(SidebarTab::Info), None);
    assert_eq!(SidebarMode::Single.current_tab(SidebarTab::Shelves), Some(SidebarTab::Shelves));
    assert_eq!(SidebarMode::Single.current_tab(SidebarTab::File), Some(SidebarTab::File));
    // 書櫃兩邊都有；多選沒有「資訊」：顯示批次編輯；單本沒有「批次改標題」：顯示資訊
    assert_eq!(SidebarMode::Multiple.current_tab(SidebarTab::Shelves), Some(SidebarTab::Shelves));
    assert_eq!(SidebarMode::Multiple.current_tab(SidebarTab::Info), Some(SidebarTab::BatchEdit));
    assert_eq!(SidebarMode::Multiple.current_tab(SidebarTab::BatchRename), Some(SidebarTab::BatchRename));
    assert_eq!(SidebarMode::Single.current_tab(SidebarTab::BatchRename), Some(SidebarTab::Info));
    assert_eq!(SidebarMode::Single.current_tab(SidebarTab::BatchEdit), Some(SidebarTab::Info));
    // 批次改標題有自己的套用、筆記與檔案唯讀：不會有圓點
    for tab in [SidebarTab::BatchRename, SidebarTab::Notes, SidebarTab::File] {
        assert!(!Draft::default().tab_dirty(tab), "{tab:?}");
    }
    for tab in SidebarTab::ALL {
        assert_eq!(SidebarTab::from_key(tab.key()), Some(tab));
    }
    assert_eq!(SidebarTab::from_key("沒有這個"), None);
}

#[test]
fn tab_dots_follow_each_part_of_the_draft() {
    let dirty = |draft: &Draft| SidebarTab::ALL.into_iter().filter(|tab| draft.tab_dirty(*tab)).collect::<Vec<_>>();
    let mut draft = Draft::default();
    assert!(!draft.is_dirty());
    draft.meta.edit_field(Field::Publisher, "", "尖端");
    draft.meta.toggle_read_action(ReadAction::MarkRead, true);
    assert_eq!(dirty(&draft), [SidebarTab::Info, SidebarTab::Reading]);
    let mut batch = Draft::default();
    batch.meta.set_batch_mode(Field::Publisher, BatchMode::Clear, Shared::Multiple);
    assert_eq!(dirty(&batch), [SidebarTab::BatchEdit]);
    assert!(batch.is_dirty());
}

#[test]
fn every_shelf_is_a_tag_and_clicks_toggle_the_draft_back_to_clean() {
    let library = library();
    let selected = ids(&[TOUR_PDF]);
    let target = shelf_target(&library, &selected);
    let mut draft = Draft::default();
    // 所有書櫃都列出（含書不在的空櫃）；已刪除的不列
    assert_eq!(
        tags(&target, &draft),
        [
            tag("空櫃", Membership::Absent, 0, None),
            tag("美術社", Membership::All, 1, None),
            tag("老友會", Membership::All, 1, None)
        ]
    );
    draft.shelves.apply(&target, ShelfOperation::Remove, "老友會");
    draft.shelves.apply(&target, ShelfOperation::Add, "空櫃");
    assert_eq!(
        tags(&target, &draft),
        [
            tag("空櫃", Membership::All, 1, Some(Pending::Adding)),
            tag("美術社", Membership::All, 1, None),
            tag("老友會", Membership::Absent, 0, Some(Pending::Removing))
        ]
    );
    assert!(draft.tab_dirty(SidebarTab::Shelves));
    assert!(!draft.tab_dirty(SidebarTab::Info));
    // 再點一次回到 Kobo 上的樣子＝不算修改
    draft.shelves.apply(&target, ShelfOperation::Add, " 老友會 ");
    draft.shelves.apply(&target, ShelfOperation::Remove, "空櫃");
    assert!(!draft.is_dirty());
    // 已經在書櫃裡再點一次、空白名稱：不動作
    for (operation, name) in
        [(ShelfOperation::Add, "美術社"), (ShelfOperation::Add, "  "), (ShelfOperation::Remove, " ")]
    {
        draft.shelves.apply(&target, operation, name);
        assert!(!draft.is_dirty(), "{operation:?} {name:?}");
    }
}

#[test]
fn new_shelf_name_becomes_a_tag_and_removing_it_drops_the_tag() {
    let library = library();
    let selected = ids(&[TOUR_PDF, NOVEL_EPUB]);
    let target = shelf_target(&library, &selected);
    let mut draft = Draft::default();
    draft.shelves.apply(&target, ShelfOperation::Add, " 小說/短篇 ");
    assert!(tags(&target, &draft).contains(&tag("小說/短篇", Membership::All, 2, Some(Pending::Adding))));
    // 已刪除的書櫃：加入時復原，列成 tag
    draft.shelves.apply(&target, ShelfOperation::Add, "刪掉的");
    assert!(tags(&target, &draft).contains(&tag("刪掉的", Membership::All, 2, Some(Pending::Adding))));
    draft.shelves.apply(&target, ShelfOperation::Remove, "小說/短篇");
    draft.shelves.apply(&target, ShelfOperation::Remove, "刪掉的");
    assert!(!draft.is_dirty());
    let names: Vec<String> = tags(&target, &draft).into_iter().map(|row| row.0).collect();
    assert_eq!(names, ["空櫃", "美術社", "老友會"]);
}

#[test]
fn multiple_books_show_partial_tags_and_clear_removes_every_shelf() {
    let library = library();
    let selected = ids(&[NOVEL_EPUB, TOUR_PDF]);
    let target = shelf_target(&library, &selected);
    let mut draft = Draft::default();
    // 只有一本在美術社、老友會：部分在（1/2）；刪掉的書櫃不算
    assert_eq!(
        tags(&target, &draft),
        [
            tag("空櫃", Membership::Absent, 0, None),
            tag("美術社", Membership::Partial, 1, None),
            tag("老友會", Membership::Partial, 1, None)
        ]
    );
    // 點部分在的 tag＝全部加入；× ＝全部移出
    draft.shelves.apply(&target, ShelfOperation::Add, "美術社");
    draft.shelves.apply(&target, ShelfOperation::Remove, "老友會");
    assert_eq!(
        tags(&target, &draft),
        [
            tag("空櫃", Membership::Absent, 0, None),
            tag("美術社", Membership::All, 2, Some(Pending::Adding)),
            tag("老友會", Membership::Absent, 0, Some(Pending::Removing))
        ]
    );
    assert_eq!(
        target.changes(&draft).map(|changes| changes.shelf_actions),
        Ok(vec![add("美術社", NOVEL_EPUB), remove("老友會", TOUR_PDF)])
    );
    draft.shelves.apply(&target, ShelfOperation::Clear, "");
    assert!(tags(&target, &draft).iter().all(|row| row.1 == Membership::Absent));
    assert_eq!(
        target.changes(&draft),
        Ok(Changes {
            metadata: MetaPlan::default(),
            shelf_actions: vec![remove("美術社", TOUR_PDF), remove("老友會", TOUR_PDF)]
        })
    );
}

#[test]
fn repeating_the_drafted_action_cancels_it_and_partial_shelves_come_back() {
    let library = library();
    let selected = ids(&[NOVEL_EPUB, TOUR_PDF]);
    let target = shelf_target(&library, &selected);
    let partial = tag("美術社", Membership::Partial, 1, None);
    let tag_of = |draft: &Draft| tags(&target, draft).into_iter().find(|row| row.0 == "美術社").unwrap();
    for operation in [ShelfOperation::Add, ShelfOperation::Remove] {
        let mut draft = Draft::default();
        draft.shelves.apply(&target, operation, "美術社");
        assert_ne!(tag_of(&draft), partial, "{operation:?}");
        draft.shelves.apply(&target, operation, " 美術社 ");
        assert_eq!(tag_of(&draft), partial, "{operation:?}");
        assert!(!draft.is_dirty(), "{operation:?}");
    }
    // 不同動作不是取消：移出中再點 tag＝全部加入
    let mut draft = Draft::default();
    draft.shelves.apply(&target, ShelfOperation::Remove, "美術社");
    draft.shelves.apply(&target, ShelfOperation::Add, "美術社");
    assert_eq!(tag_of(&draft), tag("美術社", Membership::All, 2, Some(Pending::Adding)));
    // 新增書櫃輸入框對加入中的書櫃按 Enter 不會變成取消
    assert!(draft.shelves.enter_new(&target, "美術社"));
    assert_eq!(tag_of(&draft), tag("美術社", Membership::All, 2, Some(Pending::Adding)));
}

#[test]
fn new_shelf_names_are_checked_on_enter() {
    let library = Library { shelves: shelves(&[("Kobo 精選", false), ("美術社", false)]), ..library() };
    let selected = ids(&[TOUR_PDF]);
    let target = shelf_target(&library, &selected);
    let mut draft = Draft::default();
    assert!(draft.shelves.enter_new(&target, "新櫃"));
    let add = |name: &str| NewShelf::Add(name.to_owned());
    let similar =
        |name: &str, existing: &str| NewShelf::Similar { name: name.to_owned(), existing: existing.to_owned() };
    let invalid = |reason: &str| NewShelf::Invalid(reason.to_owned());
    for (typed, warned, expected) in [
        ("  ", "", invalid("請輸入書櫃名稱")),
        ("上\n下", "", invalid("書櫃名稱不能含換行、定位字元等控制字元")),
        ("甲\t乙", "", invalid("書櫃名稱不能含換行、定位字元等控制字元")),
        (" 小說 ", "", add("小說")),
        // 完全相同＝加入那個書櫃
        ("美術社", "", add("美術社")),
        ("kobo精選", "", similar("kobo精選", "Kobo 精選")),
        ("KOBO　精選", "", similar("KOBO　精選", "Kobo 精選")),
        ("美 術 社", "", similar("美 術 社", "美術社")),
        // 草稿新建的書櫃也比
        ("新 櫃", "", similar("新 櫃", "新櫃")),
        // 提示過的同一個名稱再按一次就照樣建立；換了名稱要重新提示
        ("kobo精選", " kobo精選 ", add("kobo精選")),
        ("KOBO精選", "kobo精選", similar("KOBO精選", "Kobo 精選")),
    ] {
        assert_eq!(check_new_shelf(&target, &draft.shelves, typed, warned), expected, "{typed:?} {warned:?}");
    }
    assert_eq!(add("小說").hint(), "");
    assert_eq!(invalid("請輸入書櫃名稱").hint(), "請輸入書櫃名稱");
    assert_eq!(
        similar("kobo精選", "Kobo 精選").hint(),
        "已有「Kobo 精選」，只差大小寫或空白：要放進它就點那個書櫃；仍要另建「kobo精選」再按一次 Enter"
    );
}

#[test]
fn similar_name_warning_lives_in_the_draft_and_a_new_selection_warns_again() {
    let library = Library { shelves: shelves(&[("Kobo 精選", false)]), ..library() };
    let tour = ids(&[TOUR_PDF]);
    let target = shelf_target(&library, &tour);
    let mut draft = Draft::default();
    let warning = "已有「Kobo 精選」，只差大小寫或空白：要放進它就點那個書櫃；仍要另建「kobo精選」再按一次 Enter";
    assert!(!draft.shelves.enter_new(&target, "kobo精選"));
    assert_eq!(draft.shelves.notice(), warning);
    // 提示不是要寫入的改動
    assert!(!draft.is_dirty());
    // 改字就清掉：同一個名稱要重新提示
    draft.shelves.clear_notice();
    assert_eq!(draft.shelves.notice(), "");
    assert!(!draft.shelves.enter_new(&target, "kobo精選"));
    assert!(draft.shelves.enter_new(&target, " kobo精選 "), "提示過再按一次就建立");
    assert_eq!(draft.shelves.notice(), "");
    assert!(tags(&target, &draft).contains(&tag("kobo精選", Membership::All, 1, Some(Pending::Adding))));
    // 換選取時草稿作廢（`Draft::default()`）：換書後同一個名稱不會直接另建
    let mut warned = Draft::default();
    assert!(!warned.shelves.enter_new(&target, "kobo精選"));
    let novel = ids(&[NOVEL_EPUB]);
    let mut next = Draft::default();
    assert!(!next.shelves.enter_new(&shelf_target(&library, &novel), "kobo精選"));
    assert_eq!(next.shelves.notice(), warning);
    // 不能用的名稱：原因留著，不算「提示過」
    assert!(!warned.shelves.enter_new(&target, "  "));
    assert_eq!(warned.shelves.notice(), "請輸入書櫃名稱");
    assert!(!warned.shelves.enter_new(&target, "kobo精選"));
}

#[test]
fn operation_index_matches_the_screen() {
    for (index, operation) in
        [(0, ShelfOperation::Add), (1, ShelfOperation::Remove), (2, ShelfOperation::Clear), (9, ShelfOperation::Add)]
    {
        assert_eq!(ShelfOperation::from_index(index), operation, "{index}");
    }
    assert_eq!([Pending::Adding.label(), Pending::Removing.label()], ["加入中", "移出中"]);
}

#[test]
fn changes_put_metadata_and_shelf_additions_before_removals_in_one_plan() {
    let library = library();
    let metadata =
        Metadata::new(vec![make_record(TOUR_PDF, &[(Column::Title, text("春演-山谷之歌"))])], BTreeMap::new());
    let selected = ids(&[TOUR_PDF]);
    let target = Target { library: &library, metadata: &metadata, selected: &selected };
    let mut draft = Draft::default();
    assert_eq!(target.changes(&draft), Ok(Changes::default()));
    draft.meta.edit_field(Field::Title, "春演-山谷之歌", " 山谷 ");
    draft.shelves.apply(&target, ShelfOperation::Add, "空櫃");
    draft.shelves.apply(&target, ShelfOperation::Remove, "美術社");
    draft.shelves.apply(&target, ShelfOperation::Remove, "老友會");
    let changes = target.changes(&draft).unwrap();
    let book = changes.metadata.changed_books().next().unwrap();
    assert_eq!(book.new_value(Column::Title), Some(&text("山谷")));
    assert_eq!(changes.shelf_actions, [add("空櫃", TOUR_PDF), remove("美術社", TOUR_PDF), remove("老友會", TOUR_PDF)]);
    // 新書櫃與已刪除的書櫃：加入時建立或復原
    let mut revived = Draft::default();
    revived.shelves.apply(&target, ShelfOperation::Add, "刪掉的");
    assert_eq!(
        target.changes(&revived).map(|revived_changes| revived_changes.shelf_actions),
        Ok(vec![ShelfAction::Create { name: "刪掉的".to_owned(), revive: true }, add("刪掉的", TOUR_PDF)])
    );
}

#[test]
fn store_book_and_blank_title_are_refused_with_the_cli_reasons() {
    let library = library();
    let metadata = Metadata::new(
        vec![
            make_record(STORE_ID, &[(Column::Title, text("茶道全書"))]),
            make_record(TOUR_PDF, &[(Column::Title, text("春演-山谷之歌"))]),
        ],
        BTreeMap::new(),
    );
    let store = ids(&[STORE_ID]);
    let mut draft = Draft::default();
    draft.meta.edit_field(Field::Title, "茶道全書", "新標題");
    let refused = Target { library: &library, metadata: &metadata, selected: &store }.changes(&draft);
    assert!(refused.as_ref().is_err_and(|error| error.contains("書城") && error.contains("沒有執行")), "{refused:?}");
    let book = ids(&[TOUR_PDF]);
    draft.meta.edit_field(Field::Title, "春演-山谷之歌", "   ");
    let blank = Target { library: &library, metadata: &metadata, selected: &book }.changes(&draft);
    assert!(blank.as_ref().is_err_and(|error| error.contains("標題不能清空")), "{blank:?}");
    // 書籍資料跟書單對不上（讀取之間 Kobo 被改過）：要重新讀取
    let missing = Target { library: &library, metadata: NO_METADATA, selected: &book }.changes(&draft);
    assert!(missing.as_ref().is_err_and(|error| error.contains("重新讀取")), "{missing:?}");
}
