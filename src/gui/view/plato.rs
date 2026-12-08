//! Plato 書庫頁：把 `PlatoSession` 寫到 `PlatoLibrary` global。

use super::{count, model, shared};
use crate::device::report::format_size;
use crate::gui::pages::plato::PlatoSession;
use crate::gui::ui::{PlatoBookRow, PlatoLibrary};
use crate::plato::listing::Entry;
use crate::plato::states::Status;

const PDF_KIND: &str = "pdf";

fn status_text(entry: &Entry) -> String {
    match entry.status() {
        Status::Reading => format!("{} {}%", Status::Reading.label(), entry.percent()),
        status @ (Status::Unread | Status::Finished) => status.label().to_owned(),
    }
}

fn detail(entry: &Entry) -> String {
    let book = &entry.book;
    if book.author.is_empty() { book.path.clone() } else { format!("{} · {}", book.author, book.path) }
}

fn row(entry: &Entry, selected: bool) -> PlatoBookRow {
    let book = &entry.book;
    PlatoBookRow {
        id: shared(&book.id),
        title: shared(entry.display_title()),
        detail: shared(&detail(entry)),
        kind: shared(&book.kind.to_uppercase()),
        size: shared(&format_size(book.size)),
        status: shared(&status_text(entry)),
        pdf: book.kind == PDF_KIND,
        selected,
    }
}

pub fn refresh_plato(session: &PlatoSession, global: &PlatoLibrary<'_>) {
    global.set_available(session.library.is_some());
    global.set_status(shared(&session.status));
    let pdfs = session.entries.iter().filter(|entry| entry.book.kind == PDF_KIND).count();
    global.set_summary(shared(&format!("{} 本，PDF {pdfs} 本", session.entries.len())));
    global.set_rows(model(
        session.entries.iter().map(|entry| row(entry, session.selected.contains(&entry.book.id))).collect(),
    ));
    global.set_selected_count(count(session.selected_ids(false).len()));
    global.set_selected_pdf_count(count(session.selected_ids(true).len()));
}
