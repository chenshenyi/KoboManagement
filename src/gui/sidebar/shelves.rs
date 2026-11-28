//! 側欄「書櫃」分頁的 tag：每個書櫃跟已選的書的關係（全部、部分、都不在）、點 tag 加入／按 × 移出／清空的草稿，
//! 以及新增書櫃名稱的檢查。

use std::collections::{BTreeMap, BTreeSet};

use super::Target;
use crate::device::report::{book_shelves, live_shelves};
use crate::edits::shelving::manage::{shelf_name_problem, similar_name};
use crate::edits::shelving::{MoveKind, ShelfAction, plan_move};

/// 一個書櫃跟已選的書的關係
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Membership {
    All,
    /// 只有部分已選的書在裡面（多個值）
    Partial,
    Absent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShelfOperation {
    /// 點 tag 本體：已選的書全部加入；tag 已經是「加入中」時取消這個書櫃的草稿
    Add,
    /// 點 tag 上的 ×：已選的書全部移出；tag 已經是「移出中」時取消這個書櫃的草稿
    Remove,
    /// 移出所有書櫃（多選的「清空」）
    Clear,
}

impl ShelfOperation {
    /// 畫面上的編號（`AppState.sidebar-shelf(int, string)`）
    pub const fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Remove,
            2 => Self::Clear,
            _ => Self::Add,
        }
    }
}

/// tag 上還沒儲存的改動
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    Adding,
    Removing,
}

impl Pending {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Adding => "加入中",
            Self::Removing => "移出中",
        }
    }
}

/// 書櫃分頁的一個 tag：草稿套用後已選的書跟這個書櫃的關係
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfTag {
    pub name: String,
    pub membership: Membership,
    /// 在這個書櫃裡的本數（部分在時顯示「n/總數」）
    pub books: usize,
    pub pending: Option<Pending>,
}

/// 書櫃分頁的草稿：`changes` 只放跟 Kobo 上不同的書櫃，值只會是 `All`（全部加入）或 `Absent`（全部移出）；
/// `notice` 是新增書櫃輸入框上次按 Enter 沒收下的原因。換選取時整份草稿作廢，提示跟著清掉，
/// 換書之後同一個名稱要重新提示，不會直接另建
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShelfDraft {
    changes: BTreeMap<String, Membership>,
    notice: Option<NewShelf>,
}

impl ShelfDraft {
    /// 有沒有要寫入的改動（提示不算）
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// 輸入框底下的提示；沒有時是空字串
    pub fn notice(&self) -> String {
        self.notice.as_ref().map_or_else(String::new, NewShelf::hint)
    }

    /// 輸入框的字改了：提示與「提示過的名稱」都作廢
    pub fn clear_notice(&mut self) {
        self.notice = None;
    }

    /// 點 tag（加入）、tag 上的 ×（移出）與「清空」；名稱前後空白不算。
    /// 對草稿中的書櫃做同一個動作＝取消，回到 Kobo 上的樣子（原本部分在的書櫃也能回去）
    pub fn apply(&mut self, target: &Target<'_>, operation: ShelfOperation, typed: &str) {
        let name = typed.trim();
        let wanted = match operation {
            ShelfOperation::Add => Membership::All,
            ShelfOperation::Remove => Membership::Absent,
            ShelfOperation::Clear => {
                for tag in shelf_tags(target, self).into_iter().filter(|tag| tag.books > 0) {
                    self.set(target, &tag.name, Membership::Absent);
                }
                return;
            }
        };
        if name.is_empty() {
            return;
        }
        if self.changes.get(name) == Some(&wanted) {
            self.changes.remove(name);
        } else {
            self.set(target, name, wanted);
        }
    }

    /// 新增書櫃輸入框按 Enter：名稱可以用（見 [`check_new_shelf`]）就把已選的書全部加入（不會變成取消）並回傳 true；
    /// 否則記下原因、回傳 false。提示過「只差大小寫或空白」的名稱再按一次就收下
    pub fn enter_new(&mut self, target: &Target<'_>, typed: &str) -> bool {
        let warned = match &self.notice {
            Some(NewShelf::Similar { name, .. }) => name.clone(),
            Some(NewShelf::Add(_) | NewShelf::Invalid(_)) | None => String::new(),
        };
        match check_new_shelf(target, self, typed, &warned) {
            NewShelf::Add(name) => {
                self.notice = None;
                self.set(target, &name, Membership::All);
                true
            }
            refused @ (NewShelf::Similar { .. } | NewShelf::Invalid(_)) => {
                self.notice = Some(refused);
                false
            }
        }
    }

    fn set(&mut self, target: &Target<'_>, name: &str, membership: Membership) {
        if original(target, name) == membership {
            self.changes.remove(name);
        } else {
            self.changes.insert(name.to_owned(), membership);
        }
    }
}

fn books_on_shelf(target: &Target<'_>, name: &str) -> usize {
    target.selected.iter().filter(|content_id| book_shelves(target.library, content_id).contains(&name)).count()
}

fn original(target: &Target<'_>, name: &str) -> Membership {
    match books_on_shelf(target, name) {
        0 => Membership::Absent,
        books if books == target.selected.len() => Membership::All,
        _ => Membership::Partial,
    }
}

/// 所有書櫃（依名稱排序），含草稿新建的；已刪除的書櫃只在草稿要加入（復原）時列出
pub fn shelf_tags(target: &Target<'_>, draft: &ShelfDraft) -> Vec<ShelfTag> {
    let mut names: BTreeSet<String> = live_shelves(target.library).into_iter().map(str::to_owned).collect();
    names.extend(draft.changes.keys().cloned());
    names
        .into_iter()
        .map(|name| {
            let drafted = draft.changes.get(&name).copied();
            let membership = drafted.unwrap_or_else(|| original(target, &name));
            let books = match membership {
                Membership::All => target.selected.len(),
                Membership::Absent => 0,
                Membership::Partial => books_on_shelf(target, &name),
            };
            let pending =
                drafted.map(|wanted| if wanted == Membership::All { Pending::Adding } else { Pending::Removing });
            ShelfTag { name, membership, books, pending }
        })
        .collect()
}

/// 新增書櫃輸入框按 Enter 的結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewShelf {
    /// 可以加入（去掉前後空白的名稱）
    Add(String),
    /// 已有只差大小寫或空白的書櫃：先提示，同一個名稱再按一次 Enter 才建立
    Similar { name: String, existing: String },
    /// 不能用的名稱與原因
    Invalid(String),
}

impl NewShelf {
    /// 輸入框底下的提示；可以加入時不用提示
    pub fn hint(&self) -> String {
        match self {
            Self::Add(_) => String::new(),
            Self::Similar { name, existing } => {
                format!("已有「{existing}」，只差大小寫或空白：要放進它就點那個書櫃；仍要另建「{name}」再按一次 Enter")
            }
            Self::Invalid(reason) => reason.clone(),
        }
    }
}

/// 檢查新增書櫃的名稱：不能空白、不能含換行等控制字元；跟既有書櫃（含草稿新建的）只差大小寫或空白時先提示，
/// `warned` 是上次已經提示過的名稱，同一個名稱再按一次就照樣建立。名稱完全相同就是加入那個書櫃
pub fn check_new_shelf(target: &Target<'_>, draft: &ShelfDraft, typed: &str, warned: &str) -> NewShelf {
    let names: Vec<String> = shelf_tags(target, draft).into_iter().map(|tag| tag.name).collect();
    check_shelf_name(&names, typed, warned)
}

/// 同 [`check_new_shelf`]，既有的書櫃名稱由呼叫端給（匯入頁：Kobo 上的書櫃加上已經填的）
pub fn check_shelf_name(names: &[String], typed: &str, warned: &str) -> NewShelf {
    if let Some(problem) = shelf_name_problem(typed) {
        return NewShelf::Invalid(problem);
    }
    let name = typed.trim();
    if name != warned.trim()
        && let Some(existing) = similar_name(names, name)
    {
        return NewShelf::Similar { name: name.to_owned(), existing: existing.clone() };
    }
    NewShelf::Add(name.to_owned())
}

/// 「儲存」要寫入的書櫃動作（跟 CLI 相同的 `plan_move`）：先加入、後移出
pub fn shelf_changes(target: &Target<'_>, draft: &ShelfDraft) -> Result<Vec<ShelfAction>, String> {
    let mut additions = Vec::new();
    let mut removals = Vec::new();
    for (shelf, membership) in &draft.changes {
        if *membership == Membership::All {
            additions.extend(plan_move(target.library, target.selected, shelf, MoveKind::Add)?);
        } else {
            removals.extend(plan_move(target.library, target.selected, shelf, MoveKind::Remove)?);
        }
    }
    additions.extend(removals);
    Ok(additions)
}
