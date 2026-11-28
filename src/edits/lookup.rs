//! 用檔名、路徑或標題在書庫裡找書（CLI 指定書時用）。

use crate::device::layout::{book_stem, posix_name, posix_stem, relative_path};
use crate::device::library::{Book, Library};

/// 可以用來指定這本書的字串：相對路徑、檔名、去掉副檔名的檔名、目前標題；書城書只有標題。
/// 去掉副檔名用 [`book_stem`]（`.kepub.epub` 整段去掉，跟視窗顯示的一樣），只去掉最後一段的 `星河旅人.kepub` 也認得
fn matches_key(book: &Book, target: &str, allow_store: bool) -> bool {
    relative_path(&book.content_id).map_or(allow_store && book.title == target, |relative| {
        [relative, posix_name(relative), book_stem(relative), posix_stem(relative), book.title.as_str()]
            .contains(&target)
    })
}

pub fn book_label(book: &Book) -> String {
    relative_path(&book.content_id).map_or_else(|| format!("{}（書城）", book.title), str::to_owned)
}

pub fn find_book<'a>(library: &'a Library, query: &str, allow_store: bool) -> Result<&'a Book, String> {
    let target = query.trim();
    let matches: Vec<&Book> = library.books.iter().filter(|book| matches_key(book, target, allow_store)).collect();
    match matches.as_slice() {
        [book] => Ok(book),
        [] => {
            let is_store_title =
                library.books.iter().any(|book| book.title == target && relative_path(&book.content_id).is_none());
            if !allow_store && is_store_title {
                Err(format!("「{target}」是 Kobo 書城的書，標題會被同步蓋回，不能改"))
            } else {
                Err(format!("找不到「{target}」；可用檔名、路徑或目前標題指定（`mise run kobo -- books` 查看）"))
            }
        }
        _ => {
            let listing: Vec<String> = matches.iter().map(|book| format!("  {}", book_label(book))).collect();
            Err(format!("「{target}」對到 {} 本書，請改用完整路徑：\n{}", matches.len(), listing.join("\n")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_library, titled};

    fn library() -> Library {
        Library {
            books: vec![titled(TOUR_PDF, "Arcadia"), titled(STORE_ID, "茶道全書"), titled(NOVEL_EPUB, "改過的標題")],
            ..make_library(&[], &[], &[])
        }
    }

    #[test]
    fn store_book_found_by_title_only_when_allowed() {
        let library = library();
        assert_eq!(find_book(&library, "茶道全書", true).map(|book| book.content_id.as_str()), Ok(STORE_ID));
        let refused = find_book(&library, "茶道全書", false);
        assert!(refused.is_err_and(|error| error.contains("書城")));
    }

    #[test]
    fn sideloaded_book_found_either_way() {
        let library = library();
        for allow_store in [true, false] {
            assert_eq!(find_book(&library, "Arcadia", allow_store).map(|book| book.content_id.as_str()), Ok(TOUR_PDF));
        }
    }

    #[test]
    fn kepub_found_by_name_without_kepub_suffix() {
        let library = library();
        for query in ["書海奇航", "書海奇航.kepub", "書海奇航.kepub.epub"] {
            assert_eq!(
                find_book(&library, query, false).map(|book| book.content_id.as_str()),
                Ok(NOVEL_EPUB),
                "{query}"
            );
        }
    }

    #[test]
    fn epub_and_kepub_with_same_stem_are_ambiguous() {
        // 標題不同，只有去掉副檔名的檔名相同
        let library = Library {
            books: vec![
                titled("file:///mnt/onboard/Books/A.epub", "第一本"),
                titled("file:///mnt/onboard/Books/A.kepub.epub", "第二本"),
            ],
            ..make_library(&[], &[], &[])
        };
        assert!(find_book(&library, "A", false).is_err_and(|error| error.contains("對到 2 本")));
        assert!(find_book(&library, "A.epub", false).is_ok());
    }
}
