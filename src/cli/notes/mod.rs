//! `notes`、`words`、`markups` 子命令：列出並匯出書籤與標註、生字本、手寫註解（只讀不寫 Kobo）。邏輯在 `device::notes`。
//! 刪除（`delete-notes`、`delete-words`）在 `deleting`。

pub mod deleting;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use clap::{ArgGroup, Args as ClapArgs, ValueEnum};

use super::commands::{print_line, print_lines};
use super::{Args, VolumeOption};
use crate::device::library::open_library;
use crate::device::notes::export::{ExportFormat, anki_skipped, notes_text, save_export, words_text};
use crate::device::notes::markups::{MarkupPage, export_pdf, export_pngs, markup_lines, markup_pages};
use crate::device::notes::words::WordFilter;
use crate::device::notes::{NoteFilter, filter_notes, filter_words, read_notebook};
use crate::device::reading::AnnotationKind;
use crate::edits::lookup::find_book;
use crate::problem::{Outcome, Problem};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum KindChoice {
    /// 折角
    Dogear,
    /// 畫線
    Highlight,
    /// 筆記
    Note,
    /// 手寫
    Markup,
}

impl KindChoice {
    const fn kind(self) -> AnnotationKind {
        match self {
            Self::Dogear => AnnotationKind::DogEar,
            Self::Highlight => AnnotationKind::Highlight,
            Self::Note => AnnotationKind::Note,
            Self::Markup => AnnotationKind::Markup,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FormatChoice {
    Markdown,
    Csv,
    /// Anki 的匯入檔（tab 分隔，正面原文、背面筆記與出處）
    Anki,
}

impl FormatChoice {
    const fn format(self) -> ExportFormat {
        match self {
            Self::Markdown => ExportFormat::Markdown,
            Self::Csv => ExportFormat::Csv,
            Self::Anki => ExportFormat::Anki,
        }
    }
}

#[derive(Debug, ClapArgs)]
pub struct ExportOptions {
    #[command(flatten)]
    volume: VolumeOption,
    /// 只列這本書：檔名、路徑或目前標題
    #[arg(long)]
    book: Option<String>,
    /// 只列含這段文字的（不分大小寫）
    #[arg(long, default_value = "")]
    search: String,
    /// 輸出格式
    #[arg(long, value_enum, default_value_t = FormatChoice::Markdown)]
    format: FormatChoice,
    /// 寫到這個檔案（要在電腦上，不能在 Kobo 上）；沒帶印到 stdout
    #[arg(long)]
    output: Option<PathBuf>,
    /// 搭配 --output：檔案已存在時覆寫
    #[arg(long, requires = "output")]
    overwrite: bool,
}

#[derive(Debug, ClapArgs)]
pub struct NotesOptions {
    #[command(flatten)]
    export: ExportOptions,
    /// 只列這些類型（可重複）；沒帶是全部
    #[arg(long, value_enum)]
    kind: Vec<KindChoice>,
}

#[derive(Debug, ClapArgs)]
pub struct WordsOptions {
    #[command(flatten)]
    export: ExportOptions,
    /// 只列這個字典的（例：en；沒有記錄字典的寫「未記錄」）
    #[arg(long)]
    dictionary: Option<String>,
}

#[derive(Debug, ClapArgs)]
#[command(group(ArgGroup::new("target").args(["png", "pdf"])))]
pub struct MarkupsOptions {
    #[command(flatten)]
    volume: VolumeOption,
    /// 只列這本書：檔名、路徑或目前標題
    #[arg(long)]
    book: Option<String>,
    /// 每頁（筆跡疊在頁面上）存成一個 PNG 到這個資料夾（要在電腦上、已存在）
    #[arg(long)]
    png: Option<PathBuf>,
    /// 全部合成一份 PDF，一頁一張（要在電腦上）
    #[arg(long)]
    pdf: Option<PathBuf>,
    /// 搭配 --png／--pdf：檔案已存在時覆寫
    #[arg(long, requires = "target")]
    overwrite: bool,
}

/// `markups` 要做的事
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkupTarget {
    List,
    Png(PathBuf),
    Pdf(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkupsArgs {
    pub volume: PathBuf,
    pub book: Option<String>,
    pub target: MarkupTarget,
    pub overwrite: bool,
}

pub fn convert_markups(options: MarkupsOptions) -> Args {
    let target = match (options.png, options.pdf) {
        (Some(folder), _) => MarkupTarget::Png(folder),
        (None, Some(output)) => MarkupTarget::Pdf(output),
        (None, None) => MarkupTarget::List,
    };
    Args::Markups(Box::new(MarkupsArgs {
        volume: options.volume.volume,
        book: options.book,
        target,
        overwrite: options.overwrite,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listed {
    Notes { kinds: BTreeSet<AnnotationKind> },
    Words { dictionary: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportArgs {
    pub volume: PathBuf,
    pub listed: Listed,
    pub book: Option<String>,
    pub search: String,
    pub format: ExportFormat,
    pub output: Option<PathBuf>,
    pub overwrite: bool,
}

fn export_args(options: ExportOptions, listed: Listed) -> Args {
    Args::Notes(Box::new(ExportArgs {
        volume: options.volume.volume,
        listed,
        book: options.book,
        search: options.search,
        format: options.format.format(),
        output: options.output,
        overwrite: options.overwrite,
    }))
}

pub fn convert_notes(options: NotesOptions) -> Args {
    let kinds = options.kind.into_iter().map(KindChoice::kind).collect();
    export_args(options.export, Listed::Notes { kinds })
}

pub fn convert_words(options: WordsOptions) -> Args {
    export_args(options.export, Listed::Words { dictionary: options.dictionary })
}

/// `--book` 對到的書的 `ContentID`（書城書也可以）
fn book_id(volume: &Path, query: Option<&str>) -> Outcome<Option<String>> {
    let Some(query) = query else { return Ok(None) };
    let (_, library) = open_library(volume)?;
    let book = find_book(&library, query, true).map_err(Problem::Fatal)?;
    Ok(Some(book.content_id.clone()))
}

/// 讀不到表時的說明接在摘要後面（CSV、Anki 檔本身只有標題列，看不到原因）
fn missing_note(missing: Option<&str>) -> String {
    missing.map_or_else(String::new, |reason| format!("；{reason}"))
}

/// 只讀不寫 Kobo；沒帶 output 時 stdout 就是匯出的內容本身
pub fn run(args: &ExportArgs) -> Outcome {
    let book = book_id(&args.volume, args.book.as_deref())?;
    let notebook = read_notebook(&args.volume)?;
    let (text, summary) = match &args.listed {
        Listed::Notes { kinds } => {
            let filter = NoteFilter { book, kinds: kinds.clone(), text: args.search.clone() };
            let items = filter_notes(&notebook.notes.items, &filter);
            let skipped = if args.format == ExportFormat::Anki { anki_skipped(&items) } else { 0 };
            let skipped = if skipped > 0 { format!("；{skipped} 則沒有原文，略過") } else { String::new() };
            let text = notes_text(args.format, &items, notebook.notes.missing.as_deref());
            let missing = missing_note(notebook.notes.missing.as_deref());
            (text, format!("{} 則書籤與標註{skipped}{missing}", items.len()))
        }
        Listed::Words { dictionary } => {
            let filter = WordFilter { book, dictionary: dictionary.clone(), text: args.search.clone() };
            let items = filter_words(&notebook.words.items, &filter);
            let missing = missing_note(notebook.words.missing.as_deref());
            (
                words_text(args.format, &items, notebook.words.missing.as_deref()),
                format!("{} 個生字{missing}", items.len()),
            )
        }
    };
    let Some(output) = &args.output else {
        print_line(text.strip_suffix('\n').unwrap_or(&text));
        return Ok(());
    };
    save_export(&args.volume, output, args.format, &text, args.overwrite)?;
    print_line(format!("已匯出 {summary}（{}）到 {}", args.format.label(), output.display()));
    Ok(())
}

/// 找不到檔案、匯出時略過的頁數
fn skipped_note(pages: &[MarkupPage]) -> String {
    let skipped = pages.iter().filter(|page| !page.is_available()).count();
    if skipped > 0 { format!("；{skipped} 頁在 Kobo 上找不到檔案，略過") } else { String::new() }
}

/// 列出或匯出手寫註解；只讀 Kobo 上的檔案，匯出檔存在電腦上
pub fn markups(args: &MarkupsArgs) -> Outcome {
    let book = book_id(&args.volume, args.book.as_deref())?;
    let notebook = read_notebook(&args.volume)?;
    let filter = NoteFilter { book, kinds: BTreeSet::from([AnnotationKind::Markup]), text: String::new() };
    let pages = markup_pages(&args.volume, &filter_notes(&notebook.notes.items, &filter));
    match &args.target {
        MarkupTarget::List => print_lines(&markup_lines(&pages, notebook.notes.missing.as_deref())),
        MarkupTarget::Png(folder) => {
            let written = export_pngs(&args.volume, &pages, folder, args.overwrite)?;
            print_line(format!(
                "已匯出 {} 頁手寫（PNG）{} 到 {}",
                written.len(),
                skipped_note(&pages),
                folder.display()
            ));
        }
        MarkupTarget::Pdf(output) => {
            let count = export_pdf(&args.volume, &pages, output, args.overwrite)?;
            print_line(format!("已匯出 {count} 頁手寫（PDF）{} 到 {}", skipped_note(&pages), output.display()));
        }
    }
    Ok(())
}
