//! 命令列解析與各子命令（只做參數解析與串接，邏輯在各模組）。
//!
//! 每個子命令都接受 --volume（預設 /Volumes/KOBOeReader）。有副作用的子命令沒帶 --apply 只印出將執行的動作
//! （dry-run）；寫入資料庫前一律先備份（位置見 `kobo paths`）。exit code：0 成功；1 無法完成；
//! 2 參數有誤；3 拒絕（上次中斷的暫存檔，唯讀的 report、books、shelves、reading-log 也會；寫入時另有有交易的 -wal、被鎖住、
//! 複製後被改過、空間不足；Kobo 沒有變更）；4 寫入失敗、已從備份還原；
//! 5 寫入失敗且還原失敗（訊息含備份位置與手動還原步驟）。

mod batch;
mod commands;
mod covers;
mod import;
mod managed;
mod metadata;
mod notes;
mod plato;
mod settings;
mod shelf;
mod snapshot;

use std::ffi::OsString;
use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{Args as ClapArgs, CommandFactory, Parser, Subcommand, ValueEnum};

use crate::device::layout::DEFAULT_VOLUME;
use crate::edits::metadata::ReadAction;
use crate::edits::shelving::MoveKind;
use crate::edits::shelving::manage::ShelfEdit;
use crate::gui::open_window;
use crate::import::converters::TextEncoding;
use crate::import::pending::listing::ClearScope;
use crate::managed::Folder;
use crate::problem::{Outcome, Problem};
use batch::{BatchArgs, BatchOptions};
use covers::{CoverAction, CoverCommand};
use import::{ImportArgs, ImportOptions};
use managed::{ManagedAction, ManagedCommand};
use metadata::{EditMetaOptions, MarkOptions, MetaArgs};
use notes::deleting::{DeleteArgs, DeleteNotesOptions, DeleteWordsOptions};
use notes::{ExportArgs, MarkupsArgs, MarkupsOptions, NotesOptions, WordsOptions};
use settings::{SettingsAction, SettingsCommand};
use shelf::ShelfCommand;

const GUI_COMMAND: &str = "gui";
const ABOUT: &str = "Kobo 電子書閱讀器管理工具（Kobo 以 USB 連線、掛載成磁碟時使用）";
const AFTER_HELP: &str = "每個子命令都接受 --volume（預設 /Volumes/KOBOeReader）。\n\
有副作用的子命令沒帶 --apply 只印出將執行的動作（dry-run）；寫入資料庫前一律先備份（位置見 kobo paths）。\n\
讀取 Kobo 時存一份裝置快照（資料庫與設定檔，一次連線一份、保留最近 10 次，KOBO_SNAPSHOTS_KEPT 可改），diff 跟上次接上時比較。\n\
exit code：0 成功；1 無法完成；2 參數有誤；3 拒絕（Kobo 沒有變更；上次寫入中斷時唯讀指令也是 3）；\n\
4 寫入失敗、已從備份還原；5 寫入失敗且還原失敗（照訊息手動還原）。";

#[derive(Debug, Parser)]
#[command(name = "kobo", about = ABOUT, after_help = AFTER_HELP)]
pub struct Cli {
    /// 沒有子命令（例如從 .app 開啟）時開視窗
    #[command(subcommand)]
    command: Option<RawCommand>,
}

#[derive(Debug, ClapArgs)]
struct VolumeOption {
    /// Kobo 掛載位置
    #[arg(long, default_value = DEFAULT_VOLUME)]
    volume: PathBuf,
}

#[derive(Debug, ClapArgs)]
struct ApplyOption {
    /// 真的執行；沒帶只印出將執行的動作
    #[arg(long)]
    apply: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Tab {
    Overview,
    Import,
    Library,
    /// 舊的「改標題」頁：開到書庫頁的「資訊」分頁
    Rename,
    /// 舊的「書櫃」頁：開到書庫頁的「書櫃」分頁
    Shelves,
    Tidy,
    Fonts,
    /// 「裝置設定」頁（Kobo eReader.conf）
    Settings,
    /// 「筆記」頁（書籤、標註與生字本）
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum EncodingChoice {
    Auto,
    #[value(name = "utf-8-sig")]
    Utf8,
    Gb18030,
    Big5,
}

impl EncodingChoice {
    const fn encoding(self) -> TextEncoding {
        match self {
            Self::Auto => TextEncoding::Auto,
            Self::Utf8 => TextEncoding::Utf8,
            Self::Gb18030 => TextEncoding::Gb18030,
            Self::Big5 => TextEncoding::Big5,
        }
    }
}

#[derive(Debug, Subcommand)]
enum RawCommand {
    /// 書籍、書櫃、可清除殘留的總覽
    Report {
        #[command(flatten)]
        volume: VolumeOption,
    },
    /// 清除 macOS 殘留、顯示未下載的本地快取，並停止 Spotlight 索引（預設 dry-run）
    Clean {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
    },
    /// 把書放進 Books/<書櫃>/，txt 自動轉繁體 epub（預設 dry-run）；可指定書籍資料，Kobo 匯入後歸櫃時寫進資料庫
    Import(Box<ImportOptions>),
    /// 列出匯入時暫存、等著歸櫃時寫進資料庫的書籍資料；--clear 清除（預設 dry-run）
    Pending {
        #[command(flatten)]
        volume: VolumeOption,
        /// 清除暫存的資料（不改 Kobo 上的書與資料庫）
        #[arg(long)]
        clear: bool,
        /// 只清太舊（記下超過 30 天）或別台 Kobo 的
        #[arg(long, requires = "clear")]
        stale: bool,
        #[command(flatten)]
        apply: ApplyOption,
    },
    /// 依資料夾與規則檔把書放進書櫃（預設 dry-run）
    Shelve {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
    },
    /// 列出書櫃與內容
    /// 跟上次接上 Kobo 時比較：新增與移除的書、閱讀進度、書櫃的變化（每次讀取都存裝置快照，見 kobo paths）
    Diff {
        #[command(flatten)]
        volume: VolumeOption,
    },
    Shelves {
        #[command(flatten)]
        volume: VolumeOption,
    },
    /// 新增、改名、刪除書櫃（預設 dry-run）；改名、刪除時暫存的匯入資料一起改
    Shelf {
        #[command(subcommand)]
        command: ShelfCommand,
    },
    /// 依分類列出 Plato 書庫裡的每一本書與閱讀狀態
    Books {
        #[command(flatten)]
        volume: VolumeOption,
        /// 只列出沒有分類的書
        #[arg(long)]
        unshelved: bool,
        /// 改成輸出 CSV（進度是 0–100 的數字）
        #[arg(long, conflicts_with = "unshelved")]
        csv: bool,
    },
    /// 刪除書：書檔、Plato 的書庫資料、閱讀紀錄、縮圖與手寫筆跡圖層（直接刪除，不留副本；預設 dry-run）
    Delete {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 要刪的書：識別碼、路徑、檔名或標題
        #[arg(required = true)]
        books: Vec<String>,
    },
    /// 改書在 Kobo 書庫顯示的標題，不改檔名（預設 dry-run）
    Rename {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 要改的書：檔名、路徑或目前標題
        book: String,
        /// 新標題
        title: String,
    },
    /// 一次改多本書的標題：依樣板編號、取代文字、去前綴或套用對照表，不改檔名（預設 dry-run，全有或全無）
    RenameBatch(Box<BatchOptions>),
    /// 把書移到、加入或移出書櫃，只改書櫃不搬檔案（預設 dry-run）
    Move {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 要移的書：檔名、路徑或目前標題
        #[arg(required = true)]
        books: Vec<String>,
        /// 移到這個書櫃（沒有就建立），並移出原本的書櫃
        #[arg(long, required_unless_present = "remove_from", conflicts_with = "remove_from")]
        to: Option<String>,
        /// 移出這個書櫃
        #[arg(long)]
        remove_from: Option<String>,
        /// 搭配 --to：保留原本的書櫃，只加入
        #[arg(long)]
        keep: bool,
    },
    /// 列出一本書的書籍資料、閱讀統計與檔案資訊（只讀）
    BookInfo {
        #[command(flatten)]
        volume: VolumeOption,
        /// 書：檔名、路徑或目前標題
        book: String,
    },
    /// 改書籍資料：標題、作者、出版社、簡介、語言、ISBN、系列（預設 dry-run，全有或全無；書城書不能改）
    EditMeta(Box<EditMetaOptions>),
    /// 把書標為已讀（照 Kobo Utilities 改的欄位；預設 dry-run）
    MarkRead(MarkOptions),
    /// 把書標為未讀並重設進度與閱讀位置（照 Kobo Utilities 改的欄位；預設 dry-run）
    MarkUnread(MarkOptions),
    /// 匯出閱讀紀錄（閱讀時間、最後閱讀、進度、書籤與折角）成 Markdown；只讀不寫 Kobo
    ReadingLog {
        #[command(flatten)]
        volume: VolumeOption,
        /// 寫到這個檔案（要在電腦上，不能在 Kobo 上）；沒帶印到 stdout
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// 列出或匯出書籤與標註（折角、畫線、筆記、手寫）成 Markdown、CSV 或 Anki 匯入檔；只讀不寫 Kobo
    Notes(Box<NotesOptions>),
    /// 列出或匯出生字本（WordList）成 Markdown、CSV 或 Anki 匯入檔；只讀不寫 Kobo
    Words(Box<WordsOptions>),
    /// 刪除側載書的折角、畫線、筆記（真的刪列；書城書與手寫不刪；刪除前另存到 ~/kobo-removed/；預設 dry-run）
    DeleteNotes(Box<DeleteNotesOptions>),
    /// 從整個生字本刪除單字（真的刪列；刪除前另存到 ~/kobo-removed/；預設 dry-run）
    DeleteWords(Box<DeleteWordsOptions>),
    /// 列出手寫註解（.kobo/markups），或把筆跡疊在頁面上匯出成 PNG、合成 PDF；只讀不寫 Kobo
    Markups(Box<MarkupsOptions>),
    /// 自訂字型（fonts/）：列出、加入、移回 Mac；fonts/kobo/ 的內建字型不列出也不能動
    Fonts {
        #[command(subcommand)]
        command: ManagedCommand,
    },
    /// 螢幕保護程式圖片（.kobo/screensaver/）：列出、加入、移回 Mac
    Screensaver {
        #[command(subcommand)]
        command: ManagedCommand,
    },
    /// 書封：只覆寫 Kobo 的封面快取（.kobo-images），不改書檔；Kobo 重新產生縮圖時會回到原封面
    Cover {
        #[command(subcommand)]
        command: CoverCommand,
    },
    /// Kobo 的設定（Kobo eReader.conf）：列出白名單裡的設定、改檔案裡已有的布林與整數設定
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
    /// 退出 Kobo（diskutil eject，不強制）：只對外接或可卸除磁碟的掛載點執行；不改資料，不需要 --apply
    Eject {
        #[command(flatten)]
        volume: VolumeOption,
        /// 有上次寫入中斷留下的暫存檔（*.kobo-writing）時照樣退出
        #[arg(long)]
        ignore_interrupted: bool,
    },
    /// 列出這台電腦上的檔案位置（備份、視窗設定…，照 XDG）與舊位置還在不在
    Paths {
        #[command(flatten)]
        volume: VolumeOption,
    },
    /// 開視窗操作匯入、書庫（改標題、書櫃）、整理
    Gui {
        #[command(flatten)]
        volume: VolumeOption,
        /// 一開始顯示的分頁
        #[arg(long, value_enum, default_value_t = Tab::Overview)]
        tab: Tab,
    },
}

impl RawCommand {
    const fn name(&self) -> &'static str {
        match self {
            Self::Report { .. } => "report",
            Self::Clean { .. } => "clean",
            Self::Import(_) => "import",
            Self::Pending { .. } => "pending",
            Self::Shelve { .. } => "shelve",
            Self::Shelves { .. } => "shelves",
            Self::Diff { .. } => "diff",
            Self::Shelf { .. } => "shelf",
            Self::Books { .. } => "books",
            Self::Delete { .. } => "delete",
            Self::Rename { .. } => "rename",
            Self::RenameBatch(_) => "rename-batch",
            Self::Move { .. } => "move",
            Self::BookInfo { .. } => "book-info",
            Self::EditMeta(_) => "edit-meta",
            Self::MarkRead(_) => "mark-read",
            Self::MarkUnread(_) => "mark-unread",
            Self::ReadingLog { .. } => "reading-log",
            Self::Notes(_) => "notes",
            Self::Words(_) => "words",
            Self::DeleteNotes(_) => "delete-notes",
            Self::DeleteWords(_) => "delete-words",
            Self::Markups(_) => "markups",
            Self::Fonts { .. } => "fonts",
            Self::Screensaver { .. } => "screensaver",
            Self::Cover { .. } => "cover",
            Self::Settings { .. } => "settings",
            Self::Eject { .. } => "eject",
            Self::Paths { .. } => "paths",
            Self::Gui { .. } => GUI_COMMAND,
        }
    }
}

/// 驗證過、轉成領域型別的參數
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Args {
    Report { volume: PathBuf },
    Clean { volume: PathBuf, apply: bool },
    Import(Box<ImportArgs>),
    Pending { volume: PathBuf, scope: Option<ClearScope>, apply: bool },
    Shelve { volume: PathBuf, apply: bool },
    Shelves { volume: PathBuf },
    Diff { volume: PathBuf },
    Shelf { volume: PathBuf, edit: ShelfEdit, apply: bool },
    Books { volume: PathBuf, unshelved_only: bool, csv: bool },
    DeleteBooks { volume: PathBuf, books: Vec<String>, apply: bool },
    Rename { volume: PathBuf, book: String, title: String, apply: bool },
    RenameBatch(Box<BatchArgs>),
    Move { volume: PathBuf, books: Vec<String>, shelf: String, kind: MoveKind, apply: bool },
    BookInfo { volume: PathBuf, book: String },
    Metadata(Box<MetaArgs>),
    ReadingLog { volume: PathBuf, output: Option<PathBuf> },
    Notes(Box<ExportArgs>),
    Delete(Box<DeleteArgs>),
    Markups(Box<MarkupsArgs>),
    Managed { volume: PathBuf, folder: Folder, action: ManagedAction, apply: bool },
    Cover { volume: PathBuf, book: String, action: CoverAction, apply: bool },
    Settings { volume: PathBuf, action: SettingsAction, apply: bool },
    Eject { volume: PathBuf, ignore_interrupted: bool },
    Paths { volume: PathBuf },
    Gui { volume: PathBuf, tab: Tab },
}

fn convert(command: RawCommand) -> Result<Args, String> {
    Ok(match command {
        RawCommand::Report { volume } => Args::Report { volume: volume.volume },
        RawCommand::Clean { volume, apply } => Args::Clean { volume: volume.volume, apply: apply.apply },
        RawCommand::Import(options) => Args::Import(Box::new(options.convert()?)),
        RawCommand::Pending { volume, clear, stale, apply } => Args::Pending {
            volume: volume.volume,
            scope: clear.then_some(if stale { ClearScope::Stale } else { ClearScope::All }),
            apply: apply.apply,
        },
        RawCommand::Shelve { volume, apply } => Args::Shelve { volume: volume.volume, apply: apply.apply },
        RawCommand::Shelves { volume } => Args::Shelves { volume: volume.volume },
        RawCommand::Diff { volume } => Args::Diff { volume: volume.volume },
        RawCommand::Shelf { command } => shelf::convert(command),
        RawCommand::Books { volume, unshelved, csv } => {
            Args::Books { volume: volume.volume, unshelved_only: unshelved, csv }
        }
        RawCommand::Delete { volume, apply, books } => {
            Args::DeleteBooks { volume: volume.volume, books, apply: apply.apply }
        }
        RawCommand::Rename { volume, apply, book, title } => {
            Args::Rename { volume: volume.volume, book, title, apply: apply.apply }
        }
        RawCommand::RenameBatch(options) => Args::RenameBatch(Box::new(options.convert()?)),
        RawCommand::Move { volume, apply, books, to, remove_from, keep } => {
            let (shelf, kind) = match (remove_from, keep) {
                (Some(_), true) => return Err("--keep 只能搭配 --to".to_owned()),
                (Some(shelf), false) => (shelf, MoveKind::Remove),
                (None, true) => (to.unwrap_or_default(), MoveKind::Add),
                (None, false) => (to.unwrap_or_default(), MoveKind::Move),
            };
            Args::Move { volume: volume.volume, books, shelf, kind, apply: apply.apply }
        }
        RawCommand::BookInfo { volume, book } => Args::BookInfo { volume: volume.volume, book },
        RawCommand::EditMeta(options) => Args::Metadata(Box::new(options.convert()?)),
        RawCommand::MarkRead(options) => Args::Metadata(Box::new(options.convert(ReadAction::MarkRead))),
        RawCommand::MarkUnread(options) => Args::Metadata(Box::new(options.convert(ReadAction::MarkUnread))),
        RawCommand::ReadingLog { volume, output } => Args::ReadingLog { volume: volume.volume, output },
        RawCommand::Notes(options) => notes::convert_notes(*options),
        RawCommand::Words(options) => notes::convert_words(*options),
        RawCommand::DeleteNotes(options) => notes::deleting::convert_notes(*options)?,
        RawCommand::DeleteWords(options) => notes::deleting::convert_words(*options),
        RawCommand::Markups(options) => notes::convert_markups(*options),
        RawCommand::Fonts { command } => managed::convert(Folder::Fonts, command),
        RawCommand::Screensaver { command } => managed::convert(Folder::Screensaver, command),
        RawCommand::Cover { command } => covers::convert(command),
        RawCommand::Settings { command } => settings::convert(command)?,
        RawCommand::Eject { volume, ignore_interrupted } => Args::Eject { volume: volume.volume, ignore_interrupted },
        RawCommand::Paths { volume } => Args::Paths { volume: volume.volume },
        RawCommand::Gui { volume, tab } => Args::Gui { volume: volume.volume, tab },
    })
}

/// 解析命令列；回傳參數（或參數錯誤）與子命令名稱（用法說明用）
pub fn parse_args<I, T>(argv: I) -> Result<(Result<Args, Problem>, &'static str), clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let Some(command) = Cli::try_parse_from(argv)?.command else {
        return Ok((Ok(Args::Gui { volume: PathBuf::from(DEFAULT_VOLUME), tab: Tab::Overview }), GUI_COMMAND));
    };
    let name = command.name();
    Ok((convert(command).map_err(Problem::Usage), name))
}

/// 子命令的用法錯誤（exit 2）
pub fn usage_error(subcommand: &str, message: &str) -> clap::Error {
    let mut command = Cli::command();
    command.build();
    let target = command.find_subcommand_mut(subcommand).cloned().unwrap_or(command);
    let mut target = target.bin_name(format!("kobo {subcommand}"));
    target.error(ErrorKind::ValueValidation, message)
}

pub fn run(args: &Args) -> Outcome {
    // 視窗自己處理（用對話框告訴使用者）
    if !matches!(args, Args::Gui { .. }) {
        commands::migrate_legacy();
    }
    let snapshot_saved = snapshot::snapshot_before(args);
    match args {
        Args::Report { volume } => commands::report(volume),
        Args::Clean { volume, apply } => commands::clean(volume, *apply),
        Args::Import(import) => import::run(import),
        Args::Pending { volume, scope, apply } => import::pending(volume, *scope, *apply),
        Args::Shelve { volume, apply } => commands::shelve(volume, *apply),
        Args::Shelves { volume } => commands::shelves(volume),
        Args::Diff { volume } => snapshot::diff(volume, snapshot_saved),
        Args::Shelf { volume, edit, apply } => shelf::run(volume, edit, *apply),
        Args::Books { volume, unshelved_only, csv } => plato::books(volume, *unshelved_only, *csv),
        Args::DeleteBooks { volume, books, apply } => plato::delete(volume, books, *apply),
        Args::Rename { volume, book, title, apply } => commands::rename(volume, book, title, *apply),
        Args::RenameBatch(batch) => commands::rename_batch(batch),
        Args::Move { volume, books, shelf, kind, apply } => commands::move_books(volume, books, shelf, *kind, *apply),
        Args::BookInfo { volume, book } => metadata::book_info(volume, book),
        Args::Metadata(metadata) => metadata::run(metadata),
        Args::ReadingLog { volume, output } => commands::reading_log(volume, output.as_deref()),
        Args::Notes(export) => notes::run(export),
        Args::Delete(deletion) => notes::deleting::run(deletion),
        Args::Markups(markups) => notes::markups(markups),
        Args::Managed { volume, folder, action, apply } => managed::run(volume, *folder, action, *apply),
        Args::Cover { volume, book, action, apply } => covers::run(volume, book, action, *apply),
        Args::Settings { volume, action, apply } => settings::run(volume, action, *apply),
        Args::Eject { volume, ignore_interrupted } => commands::eject(volume, *ignore_interrupted),
        Args::Paths { volume } => commands::paths(volume),
        Args::Gui { volume, tab } => open_window(volume, *tab),
    }
}

#[cfg(test)]
mod tests;
