use std::fs;
use std::path::Path;

use super::*;
use crate::covers::backup::create_backup;
use crate::covers::writing::cover_status;
use crate::covers::{cache_path, image_id_of};
use crate::device::library::{Book, BookFormat};
use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, titled};

const CHOSEN: Option<(&str, Size)> = Some(("新封面.png", Size { width: 300, height: 450 }));

fn book(content_id: &str) -> Book {
    Book { downloaded: true, format: BookFormat::Epub, ..titled(content_id, "書") }
}

fn status_with(volume: &Path, book: &Book, kinds: &[CacheKind]) -> CoverStatus {
    for kind in kinds {
        let path = cache_path(volume, &image_id_of(book), *kind);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"not a jpeg").unwrap();
    }
    cover_status(volume, &volume.join("backups"), book)
}

#[test]
fn nothing_chosen_asks_for_an_image() {
    let root = tempfile::tempdir().unwrap();
    let facts =
        cover_facts(&status_with(root.path(), &book(NOVEL_EPUB), &[CacheKind::LibraryGrid]), None, false, false);
    assert!(facts.can_choose);
    assert!(!facts.can_apply);
    assert!(!facts.can_restore);
    assert_eq!(facts.hint, CHOOSE_HINT);
    assert_eq!(facts.current_caption, "目前的封面（快取只有 1／3 種）");
    assert_eq!(facts.chosen_caption, "");
}

#[test]
fn chosen_image_enables_apply() {
    let root = tempfile::tempdir().unwrap();
    let status = status_with(root.path(), &book(NOVEL_EPUB), &[CacheKind::Full, CacheKind::LibraryFull]);
    let facts = cover_facts(&status, CHOSEN, false, false);
    assert!(facts.can_apply);
    assert_eq!(facts.hint, APPLY_HINT);
    assert_eq!(facts.chosen_caption, "新封面：新封面.png（300×450）");
    assert_eq!(facts.current_caption, "目前的封面（快取只有 2／3 種）");
}

#[test]
fn missing_cache_and_backup_captions() {
    let root = tempfile::tempdir().unwrap();
    let novel = book(NOVEL_EPUB);
    let facts = cover_facts(&status_with(root.path(), &novel, &[]), None, false, false);
    assert_eq!(facts.current_caption, NO_CACHE);
    assert!(facts.backup_caption.contains("還沒換過封面"));
    create_backup(&root.path().join("backups"), root.path(), &image_id_of(&novel), NOVEL_EPUB).unwrap();
    let restorable = cover_facts(&status_with(root.path(), &novel, &[]), None, false, false);
    assert!(restorable.can_restore);
    assert!(restorable.backup_caption.contains("可以還原"));
}

#[test]
fn store_and_pending_books_cannot_change() {
    let root = tempfile::tempdir().unwrap();
    let pending = Book { downloaded: false, ..book(NOVEL_EPUB) };
    for (case, target) in [("書城", titled(STORE_ID, "書城")), ("下載", pending)] {
        let facts = cover_facts(&status_with(root.path(), &target, &[]), CHOSEN, true, false);
        assert!(!facts.can_choose && !facts.can_apply && !facts.can_restore, "{case}");
        assert!(facts.hint.contains(case), "{case}：{}", facts.hint);
        assert_eq!(facts.book_file.rewrite, BookRewrite::Refused, "{case}");
    }
}

#[test]
fn rewrite_book_only_for_epub_when_requested() {
    let root = tempfile::tempdir().unwrap();
    let epub = status_with(root.path(), &book(NOVEL_EPUB), &[]);
    let kept = cover_facts(&epub, CHOSEN, false, false).book_file;
    assert_eq!((kept.rewrite, kept.caption.as_str()), (BookRewrite::Off, BOOK_KEEP));
    let rewrite = cover_facts(&epub, CHOSEN, true, false).book_file;
    assert_eq!((rewrite.rewrite, rewrite.caption.as_str()), (BookRewrite::On, BOOK_REWRITE));
    assert!(!rewrite.drive && !rewrite.can_restore);
    assert!(
        cover_facts(&epub, None, false, true).book_file.can_restore,
        "有最初的原書檔備份就顯示還原（雜湊在按下後才算）"
    );

    let pdf = status_with(root.path(), &Book { format: BookFormat::Pdf, ..book(TOUR_PDF) }, &[]);
    let refused = cover_facts(&pdf, CHOSEN, true, false).book_file;
    assert_eq!(refused.rewrite, BookRewrite::Refused, "PDF 勾了也不改寫");
    assert!(refused.caption.contains("PDF"), "{}", refused.caption);
    assert!(refused.drive, "TOUR_PDF 在 Google Drive 資料夾");
}

#[test]
fn shown_cache_reads_once_per_book_until_forgotten() {
    let cache: ShownCache<usize> = ShownCache::default();
    let mut reads = 0;
    let mut read = |book: &Book| {
        cache.get(book, || {
            reads += 1;
            reads
        })
    };
    let novel = book(NOVEL_EPUB);
    assert_eq!(read(&novel), 1);
    assert_eq!(read(&novel), 1, "同一本不重讀");
    assert_eq!(read(&titled(STORE_ID, "書城")), 2, "換選取重讀");
    assert_eq!(read(&novel), 3);
    let redownloaded = Book { downloaded: false, ..novel.clone() };
    assert_eq!(read(&redownloaded), 4, "書的資料變了（重新讀取後）也重讀");
    cache.forget();
    assert_eq!(read(&redownloaded), 5, "forget 之後重讀");
}

#[test]
fn writes_blocked_when_hidden_or_remounted() {
    assert_eq!(write_blocked(false, false), None);
    assert_eq!(write_blocked(true, true).map(|(title, _)| title), Some("這本不在目前的清單裡"));
    let remounted = write_blocked(false, true);
    assert!(remounted.is_some_and(|(title, notice)| title == "請先重新讀取" && notice.contains("重新連線")));
}
