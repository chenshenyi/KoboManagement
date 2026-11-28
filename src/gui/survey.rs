//! 總覽與整理頁的資料：重新讀取書庫時掃描一次裝置（殘留、未匯入的檔案、歸櫃與清理計畫），再整理成畫面要的數字。

use std::path::Path;

use crate::device::info::{DeviceInfo, read_device_info};
use crate::device::library::Library;
use crate::device::report::{
    HIDDEN_ONLY, format_size, is_sideloaded, live_shelves, pending_drive_paths, unshelved_books,
};
use crate::device::snapshot::changes::comparison_lines;
use crate::device::snapshot::compare_with_previous;
use crate::edits::shelving::{ShelfAction, plan_shelving};
use crate::import::scan_unindexed;
use crate::maintenance::junk::JunkKind;
use crate::maintenance::{CleanPlan, missing_index_markers, plan_clean};
use crate::managed::{Folder, Listing, scan};

/// 總覽「跟上次比較」的說明與明細（跟 CLI 的 `diff` 同一組函式）；這次沒存到快照時顯示警告、不比較
pub fn changes_since_last_connection(
    snapshot_warning: Option<String>,
    volume: &Path,
    library: &Library,
) -> (String, Vec<String>) {
    snapshot_warning.map_or_else(
        || {
            compare_with_previous(volume, library).map_or_else(
                |problem| (problem.message().to_owned(), Vec::new()),
                |found| comparison_lines(found.as_ref()),
            )
        },
        |warning| (warning, Vec::new()),
    )
}

/// 掃描裝置得到的結果；書庫讀不到時不存在
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Survey {
    pub unindexed: Vec<String>,
    pub shelve: Vec<ShelfAction>,
    pub clean: CleanPlan,
    /// 停止索引用、還沒建立的標記檔
    pub missing_markers: usize,
    /// 字型與螢幕保護程式圖片
    pub fonts: Listing,
    pub screensaver: Listing,
    /// 總覽「裝置」卡片的資料（版本檔、設定檔裡白名單的鍵、資料庫檔案）
    pub device: DeviceInfo,
    /// 總覽「跟上次比較」：一行說明與明細（`changes_since_last_connection`）
    pub changes: (String, Vec<String>),
}

impl Survey {
    /// `changes` 是跟上次接上時的比較（[`changes_since_last_connection`]）
    pub fn scan(volume: &Path, library: &Library, changes: (String, Vec<String>)) -> Self {
        Self {
            changes,
            unindexed: scan_unindexed(volume, library),
            shelve: plan_shelving(library),
            clean: plan_clean(volume, library),
            missing_markers: missing_index_markers(volume).len(),
            fonts: scan(volume, Folder::Fonts),
            screensaver: scan(volume, Folder::Screensaver),
            device: read_device_info(volume),
        }
    }

    /// 清理會做的事（刪除的項目、要建立的標記檔、要刪的快取紀錄）
    pub const fn clean_count(&self) -> usize {
        self.clean.junk.len()
            + self.missing_markers
            + self.clean.cache.drive_paths.len()
            + self.clean.cache.store_books.len()
    }
}

/// 一個數字與它的說明
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figure {
    pub value: String,
    pub label: String,
}

fn figure(value: usize, label: &str) -> Figure {
    Figure { value: value.to_string(), label: label.to_owned() }
}

/// 側載書、書城書（其中未下載；沒有書城書時不列）、書櫃、未分類
pub fn library_figures(library: &Library) -> Vec<Figure> {
    let sideloaded = library.books.iter().filter(|book| is_sideloaded(book)).count();
    let store: Vec<_> = library.books.iter().filter(|book| !is_sideloaded(book)).collect();
    let not_downloaded = store.iter().filter(|book| !book.downloaded).count();
    let mut figures = vec![figure(sideloaded, "側載書")];
    if !store.is_empty() {
        let label = match not_downloaded {
            0 => "書城書".to_owned(),
            count => format!("書城書（{count} 本未下載）"),
        };
        figures.push(Figure { value: store.len().to_string(), label });
    }
    figures.extend([figure(live_shelves(library).len(), "書櫃"), figure(unshelved_books(library).len(), "未分類")]);
    figures
}

/// 殘留類型的白話說明（命令列用 `JunkKind::label` 的技術名稱）
pub const fn junk_label(kind: JunkKind) -> &'static str {
    match kind {
        JunkKind::Trash => "Finder 垃圾桶裡的檔案",
        JunkKind::AppleDouble => "Mac 附加的隱藏檔",
        JunkKind::DsStore => "Finder 的資料夾設定檔",
        JunkKind::EmptyWal => "資料庫留下的空暫存檔",
        JunkKind::Spotlight => "Spotlight 搜尋索引",
    }
}

/// 依殘留類型彙總：（類型、項數、大小）；沒有的類型不列。跟 CLI 同一份計數（[`JunkCount`]：垃圾桶算裡面的項目），
/// 垃圾桶只有系統隱藏檔時類型說明加註，項數是 0
pub fn junk_summary(plan: &CleanPlan) -> Vec<(String, usize, String)> {
    plan.counts()
        .into_iter()
        .map(|count| {
            let label = if count.hidden_only() {
                format!("{}（{HIDDEN_ONLY}）", junk_label(count.kind))
            } else {
                junk_label(count.kind).to_owned()
            };
            (label, count.count, format_size(count.size))
        })
        .collect()
}

pub fn drive_pending(library: &Library) -> Vec<String> {
    pending_drive_paths(library).into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::device::library::{Book, READ_STATUS_FINISHED, READ_STATUS_READING};
    use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_book, make_library, titled};
    use crate::maintenance::cache::CachePlan;
    use crate::maintenance::junk::JunkItem;

    #[test]
    fn figures_count_library() {
        let library = Library {
            books: vec![
                Book { read_status: READ_STATUS_READING, ..make_book(TOUR_PDF) },
                make_book(NOVEL_EPUB),
                Book { downloaded: false, read_status: READ_STATUS_FINISHED, ..titled(STORE_ID, "茶道全書") },
            ],
            ..make_library(&[], &[("美術社", false)], &[])
        };
        let values =
            |figures: Vec<Figure>| figures.into_iter().map(|item| (item.value, item.label)).collect::<Vec<_>>();
        assert_eq!(
            values(library_figures(&library)),
            [
                ("2".into(), "側載書".into()),
                ("1".into(), "書城書（1 本未下載）".into()),
                ("1".into(), "書櫃".into()),
                ("3".into(), "未分類".into()),
            ]
        );
        // 沒有書城書時不列（側載使用者看到「書城書 0」沒有意義）
        let sideloaded_only = Library { books: vec![make_book(TOUR_PDF)], ..make_library(&[], &[], &[]) };
        let labels: Vec<String> = library_figures(&sideloaded_only).into_iter().map(|item| item.label).collect();
        assert_eq!(labels, ["側載書", "書櫃", "未分類"]);
    }

    #[test]
    fn junk_summary_groups_by_kind() {
        let plan = CleanPlan {
            junk: vec![
                JunkItem { kind: JunkKind::AppleDouble, path: PathBuf::from("/v/._a"), size: 1024 },
                JunkItem { kind: JunkKind::AppleDouble, path: PathBuf::from("/v/._b"), size: 1024 },
                JunkItem { kind: JunkKind::DsStore, path: PathBuf::from("/v/.DS_Store"), size: 6 },
            ],
            trash: Vec::new(),
            cache: CachePlan { drive_paths: Vec::new(), store_books: Vec::new() },
            covers: Vec::new(),
            volume_device: None,
        };
        assert_eq!(
            junk_summary(&plan),
            [
                ("Mac 附加的隱藏檔".to_owned(), 2, "2KB".to_owned()),
                ("Finder 的資料夾設定檔".to_owned(), 1, "6B".to_owned())
            ]
        );
        let nowhere = Path::new("/沒有這台");
        let survey = Survey {
            unindexed: Vec::new(),
            shelve: Vec::new(),
            clean: plan,
            missing_markers: 2,
            fonts: scan(nowhere, Folder::Fonts),
            screensaver: scan(nowhere, Folder::Screensaver),
            device: DeviceInfo::default(),
            changes: (String::new(), Vec::new()),
        };
        assert_eq!(survey.clean_count(), 5);
    }
}
