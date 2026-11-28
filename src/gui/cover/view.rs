//! 把書封區塊的狀態寫到畫面（`SidebarCover`）：側欄只選了一本書時才有內容。

use image::RgbImage;
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

use super::{BookRewrite, CoverSession, PREVIEW_ORDER, cover_facts};
use crate::covers::book::has_original_backup;
use crate::covers::rendering::load_source;
use crate::covers::writing::{CoverStatus, books_backup_base, cover_status, covers_backup_root};
use crate::device::library::{Book, BookFormat};
use crate::gui::shell::State;
use crate::gui::ui::SidebarCover;
use crate::gui::view::shared;

pub fn to_slint(pixels: &RgbImage) -> Image {
    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(pixels.as_raw(), pixels.width(), pixels.height()))
}

/// 側欄只選了一本、書庫讀得到時的那本書
pub fn selected_book(state: &State) -> Option<&Book> {
    let (_, library) = state.library.as_ref()?;
    let mut selected = state.selected.iter();
    let (Some(id), None) = (selected.next(), selected.next()) else { return None };
    library.books.iter().find(|book| book.content_id == *id)
}

/// 從 Kobo 讀這本書目前的快取與備份（找不到家目錄時當作沒有備份；套用時會再報錯）。
/// 換封面、還原前用這個（不用畫面上快取的狀態）
pub fn selected_status(state: &State) -> Option<CoverStatus> {
    selected_book(state).map(|book| read_status(state, book))
}

fn read_status(state: &State, book: &Book) -> CoverStatus {
    cover_status(&state.volume, &covers_backup_root().unwrap_or_default(), book)
}

/// 目前的封面圖：自己解碼成像素。不用 `Image::load_from_path`：Slint 依路徑快取圖片，換封面後還會顯示舊的
fn current_image(status: &CoverStatus) -> Option<Image> {
    let file =
        PREVIEW_ORDER.iter().find_map(|kind| status.files.iter().find(|file| file.kind == *kind && file.exists))?;
    load_source(&file.path).ok().map(|source| to_slint(source.pixels()))
}

pub fn refresh(state: &State, session: &CoverSession, globals: &SidebarCover<'_>) {
    let Some(book) = selected_book(state) else { return globals.set_visible(false) };
    let (status, current, has_original) = session.shown.get(book, || {
        let status = read_status(state, book);
        let current = current_image(&status);
        let has_original = covers_backup_root().is_ok_and(|root| has_original_backup(&books_backup_base(&root), book));
        (status, current, has_original)
    });
    globals.set_visible(true);
    let chosen = session.chosen.as_ref().filter(|chosen| chosen.content_id == status.book.content_id);
    let name = chosen.map(|chosen| chosen.path.file_name().unwrap_or_default().to_string_lossy().into_owned());
    let rewrite = session.rewrite_book.as_deref() == Some(status.book.content_id.as_str());
    let chosen_facts = chosen.zip(name.as_deref()).map(|(chosen, name)| (name, chosen.size));
    let facts = cover_facts(&status, chosen_facts, rewrite, has_original);
    globals.set_has_current(current.is_some());
    globals.set_current(current.unwrap_or_default());
    globals.set_has_chosen(chosen.is_some());
    globals.set_chosen(chosen.map_or_default(|chosen| chosen.preview.clone()));
    globals.set_current_caption(shared(&facts.current_caption));
    globals.set_chosen_caption(shared(&facts.chosen_caption));
    globals.set_can_choose(facts.can_choose);
    globals.set_can_apply(facts.can_apply);
    globals.set_can_restore(facts.can_restore);
    globals.set_hint(shared(&facts.hint));
    globals.set_backup_caption(shared(&facts.backup_caption));
    globals.set_pdf(status.book.format == BookFormat::Pdf);
    let book_file = &facts.book_file;
    globals.set_can_rewrite_book(book_file.rewrite != BookRewrite::Refused);
    globals.set_rewrite_book(book_file.rewrite == BookRewrite::On);
    globals.set_book_caption(shared(&book_file.caption));
    globals.set_can_restore_book(book_file.can_restore);
    globals.set_drive(book_file.drive);
}
