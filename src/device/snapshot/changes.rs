//! 兩份書庫的差異：新增與移除的書、閱讀進度、書櫃與書櫃內容的變化，以及排成文字。

use std::collections::{BTreeSet, HashMap};

use crate::device::library::{Book, Library};
use crate::device::report::{book_name, live_shelves, read_status_label};
use crate::device::snapshot::Comparison;

/// 進度：（閱讀狀態, 百分比）
pub type Progress = (i64, i64);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgressChange {
    pub book: String,
    pub before: Progress,
    pub after: Progress,
}

/// 書以 [`book_name`] 顯示（側載書是檔名、書城書是標題），各清單依名稱排序
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryChanges {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub progress: Vec<ProgressChange>,
    pub shelves_created: Vec<String>,
    pub shelves_deleted: Vec<String>,
    /// （書櫃, 書）
    pub shelved: Vec<(String, String)>,
    pub unshelved: Vec<(String, String)>,
}

impl LibraryChanges {
    pub const fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.progress.is_empty()
            && self.shelves_created.is_empty()
            && self.shelves_deleted.is_empty()
            && self.shelved.is_empty()
            && self.unshelved.is_empty()
    }
}

fn books_by_id(library: &Library) -> HashMap<&str, &Book> {
    library.books.iter().map(|book| (book.content_id.as_str(), book)).collect()
}

fn sorted_names<'a>(books: impl Iterator<Item = &'a Book>) -> Vec<String> {
    let names: BTreeSet<String> = books.map(|book| book_name(book).to_owned()).collect();
    names.into_iter().collect()
}

/// 還在的書櫃裡、書庫裡也有的書：（書櫃, `ContentID`）
fn live_memberships(library: &Library) -> BTreeSet<(&str, &str)> {
    let shelves: BTreeSet<&str> = live_shelves(library).into_iter().collect();
    let books = books_by_id(library);
    library
        .memberships
        .iter()
        .filter(|(shelf, content_id)| shelves.contains(shelf.as_str()) && books.contains_key(content_id.as_str()))
        .map(|(shelf, content_id)| (shelf.as_str(), content_id.as_str()))
        .collect()
}

/// 書櫃內容的變化：新增或移除的書已經列在前面，被刪掉的書櫃也是，這兩種不再逐本列出
fn membership_changes(
    from: &Library,
    to: &Library,
    skipped_books: &BTreeSet<&str>,
    skipped_shelves: &[String],
) -> Vec<(String, String)> {
    let books = books_by_id(from);
    let target = live_memberships(to);
    let mut changes: Vec<(String, String)> = live_memberships(from)
        .difference(&target)
        .filter(|(shelf, content_id)| {
            !skipped_books.contains(content_id) && !skipped_shelves.iter().any(|skipped| skipped == shelf)
        })
        .filter_map(|(shelf, content_id)| Some(((*shelf).to_owned(), book_name(books.get(content_id)?).to_owned())))
        .collect();
    changes.sort();
    changes
}

pub fn compare_libraries(before: &Library, after: &Library) -> LibraryChanges {
    let old_books = books_by_id(before);
    let new_books = books_by_id(after);
    let added: Vec<&Book> =
        after.books.iter().filter(|book| !old_books.contains_key(book.content_id.as_str())).collect();
    let removed: Vec<&Book> =
        before.books.iter().filter(|book| !new_books.contains_key(book.content_id.as_str())).collect();
    let mut progress: Vec<ProgressChange> = after
        .books
        .iter()
        .filter_map(|book| {
            let old = old_books.get(book.content_id.as_str())?;
            let (was, now) = ((old.read_status, old.percent_read), (book.read_status, book.percent_read));
            (was != now).then(|| ProgressChange { book: book_name(book).to_owned(), before: was, after: now })
        })
        .collect();
    progress.sort_by(|left, right| left.book.cmp(&right.book));
    let old_shelves: BTreeSet<&str> = live_shelves(before).into_iter().collect();
    let new_shelves: BTreeSet<&str> = live_shelves(after).into_iter().collect();
    let shelves_created: Vec<String> = new_shelves.difference(&old_shelves).map(|name| (*name).to_owned()).collect();
    let shelves_deleted: Vec<String> = old_shelves.difference(&new_shelves).map(|name| (*name).to_owned()).collect();
    let changed_books: BTreeSet<&str> = added.iter().chain(&removed).map(|book| book.content_id.as_str()).collect();
    LibraryChanges {
        added: sorted_names(added.into_iter()),
        removed: sorted_names(removed.into_iter()),
        progress,
        shelved: membership_changes(after, before, &changed_books, &[]),
        unshelved: membership_changes(before, after, &changed_books, &shelves_deleted),
        shelves_created,
        shelves_deleted,
    }
}

fn progress_text((status, percent): Progress) -> String {
    format!("{} {percent}%", read_status_label(status))
}

fn section(lines: &mut Vec<String>, title: &str, entries: Vec<String>) {
    if !entries.is_empty() {
        lines.push(format!("{title}（{}）", entries.len()));
        lines.extend(entries.into_iter().map(|entry| format!("  {entry}")));
    }
}

/// 變化的明細；沒有變化時是空的
pub fn change_lines(changes: &LibraryChanges) -> Vec<String> {
    let mut lines = Vec::new();
    section(&mut lines, "新增的書", changes.added.iter().map(|book| format!("+ {book}")).collect());
    section(&mut lines, "移除的書", changes.removed.iter().map(|book| format!("- {book}")).collect());
    let progress = changes
        .progress
        .iter()
        .map(|change| format!("{}：{} → {}", change.book, progress_text(change.before), progress_text(change.after)))
        .collect();
    section(&mut lines, "閱讀進度", progress);
    let shelves = changes
        .shelves_created
        .iter()
        .map(|shelf| format!("+ 新書櫃「{shelf}」"))
        .chain(changes.shelves_deleted.iter().map(|shelf| format!("- 刪除書櫃「{shelf}」")))
        .chain(changes.shelved.iter().map(|(shelf, book)| format!("+ 「{shelf}」加入 {book}")))
        .chain(changes.unshelved.iter().map(|(shelf, book)| format!("- 「{shelf}」移出 {book}")))
        .collect();
    section(&mut lines, "書櫃", shelves);
    lines
}

pub const NO_PREVIOUS_SNAPSHOT: &str =
    "還沒有上次接上時的快照可以比較：這次接上存了第一份，下次接上就能看到這段期間 Kobo 上的變化。";

/// 比較結果：一行說明與變化的明細（CLI 的 `diff` 與視窗的總覽共用）
pub fn comparison_lines(comparison: Option<&Comparison>) -> (String, Vec<String>) {
    match comparison {
        None => (NO_PREVIOUS_SNAPSHOT.to_owned(), Vec::new()),
        Some(Comparison { previous, changes }) if changes.is_empty() => {
            (format!("跟上次接上（{previous}）比較：沒有變化。"), Vec::new())
        }
        Some(Comparison { previous, changes }) => (format!("跟上次接上（{previous}）比較："), change_lines(changes)),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::device::library::{BookFormat, READ_STATUS_FINISHED, READ_STATUS_READING, READ_STATUS_UNREAD};

    fn book(relative: &str, status: i64, percent: i64) -> Book {
        Book {
            content_id: format!("file:///mnt/onboard/{relative}"),
            title: relative.to_owned(),
            percent_read: percent,
            read_status: status,
            downloaded: true,
            format: BookFormat::Epub,
            image_id: String::new(),
        }
    }

    fn library(books: Vec<Book>, shelves: &[(&str, bool)], memberships: &[(&str, &str)]) -> Library {
        Library {
            books,
            shelves: shelves.iter().map(|(name, deleted)| ((*name).to_owned(), *deleted)).collect::<BTreeMap<_, _>>(),
            memberships: memberships
                .iter()
                .map(|(shelf, relative)| ((*shelf).to_owned(), format!("file:///mnt/onboard/{relative}")))
                .collect(),
            drive_items: Vec::new(),
        }
    }

    /// 兩份假快照：新增、移除、進度、書櫃新增與刪除、加入與移出各一
    fn snapshots() -> (Library, Library) {
        let before = library(
            vec![
                book("Books/甲.epub", READ_STATUS_UNREAD, 0),
                book("Books/乙.epub", READ_STATUS_READING, 10),
                book("Books/丙.epub", READ_STATUS_READING, 50),
                book("Books/丁.epub", READ_STATUS_UNREAD, 0),
            ],
            &[("小說", false), ("舊櫃", false), ("已刪", true)],
            &[("小說", "Books/乙.epub"), ("小說", "Books/丁.epub"), ("舊櫃", "Books/丙.epub")],
        );
        let after = library(
            vec![
                book("Books/甲.epub", READ_STATUS_UNREAD, 0),
                book("Books/乙.epub", READ_STATUS_FINISHED, 100),
                book("Books/丙.epub", READ_STATUS_READING, 50),
                book("Books/戊.epub", READ_STATUS_UNREAD, 0),
            ],
            &[("小說", false), ("舊櫃", true), ("旅行", false)],
            &[
                ("小說", "Books/甲.epub"),
                ("小說", "Books/乙.epub"),
                ("旅行", "Books/丙.epub"),
                ("旅行", "Books/戊.epub"),
            ],
        );
        (before, after)
    }

    #[test]
    fn compares_two_snapshots() {
        let (before, after) = snapshots();
        let changes = compare_libraries(&before, &after);
        assert_eq!(
            changes,
            LibraryChanges {
                added: vec!["戊.epub".to_owned()],
                removed: vec!["丁.epub".to_owned()],
                progress: vec![ProgressChange {
                    book: "乙.epub".to_owned(),
                    before: (READ_STATUS_READING, 10),
                    after: (READ_STATUS_FINISHED, 100),
                }],
                shelves_created: vec!["旅行".to_owned()],
                shelves_deleted: vec!["舊櫃".to_owned()],
                // 新書「戊」放進旅行不重複列；「丁」被移除、「丙」所在的舊櫃被刪，都不再列移出
                shelved: vec![("小說".to_owned(), "甲.epub".to_owned()), ("旅行".to_owned(), "丙.epub".to_owned())],
                unshelved: Vec::new(),
            }
        );
        assert_eq!(
            change_lines(&changes),
            [
                "新增的書（1）",
                "  + 戊.epub",
                "移除的書（1）",
                "  - 丁.epub",
                "閱讀進度（1）",
                "  乙.epub：閱讀中 10% → 已讀完 100%",
                "書櫃（4）",
                "  + 新書櫃「旅行」",
                "  - 刪除書櫃「舊櫃」",
                "  + 「小說」加入 甲.epub",
                "  + 「旅行」加入 丙.epub",
            ]
        );
    }

    #[test]
    fn reversed_comparison_lists_removals_from_shelves() {
        let (before, after) = snapshots();
        let changes = compare_libraries(&after, &before);
        assert_eq!(changes.unshelved, [("小說".to_owned(), "甲.epub".to_owned())]);
        assert_eq!(changes.shelved, [("舊櫃".to_owned(), "丙.epub".to_owned())]);
    }

    #[test]
    fn identical_snapshots_have_no_changes() {
        let (before, _) = snapshots();
        let changes = compare_libraries(&before, &before);
        assert!(changes.is_empty());
        assert_eq!(change_lines(&changes), Vec::<String>::new());
        let comparison = Comparison { previous: "2026-11-24 10:00:00".to_owned(), changes };
        assert_eq!(
            comparison_lines(Some(&comparison)),
            ("跟上次接上（2026-11-24 10:00:00）比較：沒有變化。".to_owned(), Vec::new())
        );
        assert_eq!(comparison_lines(None), (NO_PREVIOUS_SNAPSHOT.to_owned(), Vec::new()));
        let (old, new) = snapshots();
        let different = Comparison { previous: "x".to_owned(), changes: compare_libraries(&old, &new) };
        let (summary, details) = comparison_lines(Some(&different));
        assert_eq!((summary.as_str(), details.len()), ("跟上次接上（x）比較：", 11));
    }
}
