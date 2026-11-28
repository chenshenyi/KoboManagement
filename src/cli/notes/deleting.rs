//! `delete-notes`、`delete-words` 子命令：刪除側載書的書籤與標註、生字本的單字（預設 dry-run）。邏輯在 `edits::notes`。

use std::collections::BTreeSet;
use std::path::PathBuf;

use clap::Args as ClapArgs;
use rusqlite::Connection;

use super::{KindChoice, book_id};
use crate::cli::commands::{DRY_RUN_NOTICE, WRITTEN_NOTICE, print_line, print_lines};
use crate::cli::{ApplyOption, Args, VolumeOption};
use crate::device::database::backup_notice;
use crate::device::layout::database_path;
use crate::device::notes::{NoteFilter, Notebook, filter_notes, query_notebook, read_notebook};
use crate::device::reading::AnnotationKind;
use crate::edits::notes::{
    Deletion, Recheck, apply_deletion, deletion_lines, fingerprint, plan_note_deletion, plan_word_deletion,
    require_deletable, saved_notice,
};
use crate::problem::{Outcome, Problem};

const NO_SELECTOR: &str = "請用 --id、--book、--kind 或 --search 指定要刪的書籤與標註";
/// 範圍刪除要刪到哪幾則會隨 Kobo 上的內容變，所以 --apply 一定要對到 dry-run 看過的那一批
const RANGE_NEEDS_EXPECT: &str = "用 --book／--kind／--search 指定範圍時，--apply 要帶 --expect <確認碼>：\
                                  請先不加 --apply 執行一次，看過要刪的內容後照它印出的確認碼再執行";

#[derive(Debug, ClapArgs)]
pub struct ExpectOption {
    /// dry-run 印出的確認碼：交易內重算要刪的內容，跟那次預覽不同就整批不寫（搭配 --apply；用 --book／--kind／--search 時必帶）
    #[arg(long, requires = "apply")]
    expect: Option<String>,
}

#[derive(Debug, ClapArgs)]
pub struct DeleteNotesOptions {
    #[command(flatten)]
    volume: VolumeOption,
    #[command(flatten)]
    apply: ApplyOption,
    #[command(flatten)]
    expect: ExpectOption,
    /// 只刪這個 BookmarkID（可重複；dry-run 清單括號裡的值）
    #[arg(long = "id")]
    ids: Vec<String>,
    /// 只刪這本書的：檔名、路徑或目前標題
    #[arg(long)]
    book: Option<String>,
    /// 只刪這些類型（可重複）
    #[arg(long, value_enum)]
    kind: Vec<KindChoice>,
    /// 只刪含這段文字的（不分大小寫，比對原文、筆記、章節與書名）
    #[arg(long, default_value = "")]
    search: String,
}

#[derive(Debug, ClapArgs)]
pub struct DeleteWordsOptions {
    #[command(flatten)]
    volume: VolumeOption,
    #[command(flatten)]
    apply: ApplyOption,
    #[command(flatten)]
    expect: ExpectOption,
    /// 要刪的單字（完全相同；從整個生字本刪除）
    #[arg(required = true)]
    words: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Notes { ids: Vec<String>, book: Option<String>, kinds: BTreeSet<AnnotationKind>, search: String },
    Words(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteArgs {
    pub volume: PathBuf,
    pub selection: Selection,
    pub expect: Option<String>,
    pub apply: bool,
}

pub fn convert_notes(options: DeleteNotesOptions) -> Result<Args, String> {
    let kinds: BTreeSet<AnnotationKind> = options.kind.into_iter().map(KindChoice::kind).collect();
    let ranged = options.book.is_some() || !kinds.is_empty() || !options.search.trim().is_empty();
    if options.ids.is_empty() && !ranged {
        return Err(NO_SELECTOR.to_owned());
    }
    if ranged && options.apply.apply && options.expect.expect.is_none() {
        return Err(RANGE_NEEDS_EXPECT.to_owned());
    }
    Ok(Args::Delete(Box::new(DeleteArgs {
        volume: options.volume.volume,
        selection: Selection::Notes { ids: options.ids, book: options.book, kinds, search: options.search },
        expect: options.expect.expect,
        apply: options.apply.apply,
    })))
}

pub fn convert_words(options: DeleteWordsOptions) -> Args {
    Args::Delete(Box::new(DeleteArgs {
        volume: options.volume.volume,
        selection: Selection::Words(options.words),
        expect: options.expect.expect,
        apply: options.apply.apply,
    }))
}

fn unknown_error(what: &str, unknown: &[&String]) -> Problem {
    let names: Vec<&str> = unknown.iter().map(|name| name.as_str()).collect();
    Problem::Usage(format!("{what}：{}", names.join("、")))
}

/// 從清單算出要刪的；`book` 是 `--book` 對到的 `ContentID`。dry-run、--apply 與交易內重算都用這一個
fn plan(selection: &Selection, book: Option<&str>, notebook: &Notebook) -> Outcome<Deletion> {
    match selection {
        Selection::Notes { ids, kinds, search, .. } => {
            let unknown: Vec<&String> =
                ids.iter().filter(|id| !notebook.notes.items.iter().any(|item| item.bookmark_id == **id)).collect();
            if !unknown.is_empty() {
                return Err(unknown_error("找不到這些書籤（BookmarkID 不存在或已隱藏）", &unknown));
            }
            let filter = NoteFilter { book: book.map(str::to_owned), kinds: kinds.clone(), text: search.clone() };
            let selected = filter_notes(&notebook.notes.items, &filter)
                .into_iter()
                .filter(|item| ids.is_empty() || ids.contains(&item.bookmark_id));
            Ok(plan_note_deletion(selected))
        }
        Selection::Words(words) => {
            let unknown: Vec<&String> =
                words.iter().filter(|word| !notebook.words.items.iter().any(|item| item.word == **word)).collect();
            if !unknown.is_empty() {
                return Err(unknown_error("生字本裡沒有這些字", &unknown));
            }
            Ok(plan_word_deletion(notebook.words.items.iter().filter(|item| words.contains(&item.word))))
        }
    }
}

/// dry-run 印出要刪的、略過的與確認碼；--apply 寫入成功後才印「已…」
pub fn run(args: &DeleteArgs) -> Outcome {
    let database = database_path(&args.volume)?;
    let book = match &args.selection {
        Selection::Notes { book, .. } => book_id(&args.volume, book.as_deref())?,
        Selection::Words(_) => None,
    };
    let notebook = read_notebook(&args.volume)?;
    let deletion = plan(&args.selection, book.as_deref(), &notebook)?;
    require_deletable(&deletion)?;
    if !args.apply {
        let code = fingerprint(&deletion);
        print_lines(&deletion_lines(&deletion, false));
        print_line(saved_notice(None)?);
        print_line(format!("確認碼：{code}（--apply --expect {code}：要刪的內容跟這次預覽不同就整批不寫）"));
        print_line(DRY_RUN_NOTICE);
        return Ok(());
    }
    let replan = |connection: &Connection| {
        let current = query_notebook(connection).map_err(|error| error.to_string())?;
        plan(&args.selection, book.as_deref(), &current).map_err(|problem| problem.message().to_owned())
    };
    let recheck = args.expect.as_deref().map(|code| Recheck { code, replan: &replan });
    let deleted = apply_deletion(&database, &deletion, recheck.as_ref())?;
    print_lines(&deletion_lines(&deletion, true));
    print_line(saved_notice(Some(&deleted))?);
    print_line(format!("{}\n{WRITTEN_NOTICE}", backup_notice(&deleted.backup)));
    Ok(())
}
