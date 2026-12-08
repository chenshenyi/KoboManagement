//! Plato 書庫頁：列出 Plato 書庫裡的書，勾選後最佳化 PDF 或刪除；跟 CLI 的 `books`、`optimize`、`delete`
//! 用同一組函式（`plato::listing`、`plato::optimizing`、`plato::deleting`）。
//! 最佳化要讀整本 PDF、逐頁轉圖，規劃與執行都在背景執行緒跑；刪除只刪檔與改書庫資料，直接執行。

use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;

use crate::gui::shell::{Gui, Pending};
use crate::gui::ui::DialogKind;
use crate::plato::deleting::{DELETED_NOTICE, Deletion, apply_deletion, deletion_lines, plan_deletion};
use crate::plato::listing::{Entry, entries};
use crate::plato::optimizing::{
    OPTIMIZE_NOTICE, Optimization, apply_optimization, optimization_lines, plan_optimization_skipping_done, size_lines,
    skipped_lines,
};
use crate::plato::store::{Library, backup_directory, open};
use crate::problem::Outcome;

const PDF_KIND: &str = "pdf";
const OPTIMIZED_NOTICE: &str = "退出 USB 後在 Kobo 上重新開啟這些書即可。";

/// 這一頁讀到的書庫與勾選（跟原廠書庫一起重讀）
#[derive(Debug, Default)]
pub struct PlatoSession {
    pub library: Option<Library>,
    /// 讀不到書庫時的原因
    pub status: String,
    /// 依書名排序
    pub entries: Vec<Entry>,
    /// 勾選的書（識別碼）
    pub selected: BTreeSet<String>,
}

impl PlatoSession {
    pub fn load(&mut self, volume: &Path) {
        match open(volume) {
            Ok(library) => {
                self.entries = entries(&library);
                let ids: BTreeSet<&str> = self.entries.iter().map(|entry| entry.book.id.as_str()).collect();
                self.selected.retain(|id| ids.contains(id.as_str()));
                self.library = Some(library);
                self.status.clear();
            }
            Err(problem) => {
                self.library = None;
                self.entries.clear();
                self.selected.clear();
                problem.message().clone_into(&mut self.status);
            }
        }
    }

    /// 勾選的書，依畫面上的順序；`pdf_only` 只取 PDF
    pub fn selected_ids(&self, pdf_only: bool) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| self.selected.contains(&entry.book.id) && (!pdf_only || entry.book.kind == PDF_KIND))
            .map(|entry| entry.book.id.clone())
            .collect()
    }
}

/// 點一本書：勾選或取消
pub fn toggle(gui: &Gui, id: &str) {
    {
        let selected = &mut gui.state.borrow_mut().plato.selected;
        if !selected.remove(id) {
            selected.insert(id.to_owned());
        }
    }
    gui.refresh();
}

/// 勾選書庫裡所有的 PDF（已經勾的其他書保留）
pub fn select_pdfs(gui: &Gui) {
    {
        let mut state = gui.state.borrow_mut();
        let session = &mut state.plato;
        let pdfs: Vec<String> = session
            .entries
            .iter()
            .filter(|entry| entry.book.kind == PDF_KIND)
            .map(|entry| entry.book.id.clone())
            .collect();
        session.selected.extend(pdfs);
    }
    gui.refresh();
}

pub fn clear_selection(gui: &Gui) {
    gui.state.borrow_mut().plato.selected.clear();
    gui.refresh();
}

/// 讀到的書庫與勾選的書；讀不到書庫時提示並回傳 None
fn selection(gui: &Gui, pdf_only: bool) -> Option<(Library, Vec<String>)> {
    let state = gui.state.borrow();
    let session = &state.plato;
    let Some(library) = session.library.clone() else {
        let status = session.status.clone();
        drop(state);
        gui.show(DialogKind::Error, "讀不到 Plato 的書庫", vec![status]);
        return None;
    };
    let ids = session.selected_ids(pdf_only);
    if ids.is_empty() { None } else { Some((library, ids)) }
}

/// 「最佳化 PDF…」：在背景讀書檔、規劃（已經最佳化過的略過），再確認
pub fn optimize(gui: &Rc<Gui>) {
    let Some((library, ids)) = selection(gui, true) else { return };
    gui.spawn(
        "正在讀取 PDF…",
        move || plan_optimization_skipping_done(&library, &ids).map(|(plan, done)| (library, plan, done)),
        |gui, planned| match planned {
            Err(problem) => gui.show_error(problem.message()),
            Ok((_, plan, done)) if plan.is_empty() => {
                gui.show(DialogKind::Info, "不需要最佳化", skipped_lines(&done));
            }
            Ok((planned_library, plan, done)) => {
                let mut lines = optimization_lines(&plan, false);
                lines.extend(skipped_lines(&done));
                lines.extend([String::new(), OPTIMIZE_NOTICE.to_owned()]);
                gui.confirm(
                    "確定最佳化？",
                    lines,
                    "最佳化",
                    false,
                    Pending::PlatoOptimize { library: planned_library, plan },
                );
            }
        },
    );
}

/// 確認後在背景最佳化並換掉書檔，完成後重讀
pub fn apply_optimize(gui: &Rc<Gui>, library: Library, plan: Vec<Optimization>) {
    gui.spawn(
        "正在最佳化 PDF…",
        move || {
            let result = backup_directory().and_then(|backups| apply_optimization(&library, &plan, &backups));
            (plan, result)
        },
        |gui, (plan, result)| {
            gui.reload();
            match result {
                Err(problem) => gui.show_error(problem.message()),
                Ok(results) => {
                    let mut lines = optimization_lines(&plan, true);
                    lines.extend(size_lines(&results).into_iter().map(|line| line.trim().to_owned()));
                    lines.extend([String::new(), OPTIMIZE_NOTICE.to_owned(), OPTIMIZED_NOTICE.to_owned()]);
                    gui.show(DialogKind::Info, "最佳化完成", lines);
                }
            }
        },
    );
}

/// 「刪除…」：列出會刪掉的檔案，確認後直接刪除（不留副本）
pub fn delete(gui: &Gui) {
    let Some((library, ids)) = selection(gui, false) else { return };
    match plan_deletion(&library, &ids) {
        Err(reason) => gui.show_error(&reason),
        Ok(plan) => {
            let lines = trimmed(deletion_lines(&plan, &library.home, false));
            gui.confirm("確定刪除？", lines, "刪除", true, Pending::PlatoDelete { library, plan });
        }
    }
}

pub fn apply_delete(gui: &Gui, library: &Library, plan: &[Deletion]) {
    let result: Outcome = backup_directory().and_then(|backups| apply_deletion(library, plan, &backups));
    gui.reload();
    if let Err(problem) = result {
        return gui.show_error(problem.message());
    }
    let mut lines = trimmed(deletion_lines(plan, &library.home, true));
    lines.extend([String::new(), DELETED_NOTICE.to_owned()]);
    gui.show(DialogKind::Info, "已刪除", lines);
}

fn trimmed(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().map(|line| line.trim().to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plato::database::Book;

    fn entry(id: &str, kind: &str) -> Entry {
        Entry { book: Book { id: id.to_owned(), kind: kind.to_owned(), ..Book::default() }, state: None }
    }

    #[test]
    fn selection_follows_the_list_order_and_can_keep_only_pdfs() {
        let session = PlatoSession {
            entries: vec![entry("A", "epub"), entry("B", "pdf"), entry("C", "pdf")],
            selected: BTreeSet::from(["C".to_owned(), "A".to_owned(), "B".to_owned()]),
            ..PlatoSession::default()
        };
        assert_eq!(session.selected_ids(false), ["A", "B", "C"]);
        assert_eq!(session.selected_ids(true), ["B", "C"]);
    }

    #[test]
    fn a_missing_library_clears_the_page_and_keeps_the_reason() {
        let volume = tempfile::tempdir().unwrap();
        let mut session = PlatoSession { selected: BTreeSet::from(["A".to_owned()]), ..PlatoSession::default() };
        session.load(volume.path());
        assert!(session.library.is_none());
        assert!(session.selected.is_empty());
        assert!(session.status.contains("Plato"), "{}", session.status);
    }
}
