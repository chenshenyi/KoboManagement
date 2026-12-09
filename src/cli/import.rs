//! `import` 子命令：參數（含匯入時指定的書籍資料與 txt 的封面）與執行。邏輯在 `import`，這裡只解析參數與印出。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf, absolute};

use clap::Args as ClapArgs;
use jiff::Timestamp;

use super::commands::{print_line, print_lines, stop_if_dry_run};
use super::{ApplyOption, EncodingChoice, VolumeOption};
use crate::device::info::device_serial;
use crate::device::layout::database_path;
use crate::device::library::open_library;
use crate::import::converters::TextEncoding;
use crate::import::pending::listing::{ClearScope, Context, clear_lines, pending_lines, plan_clear, remove_books};
use crate::import::pending::{BookInfo, load, pending_path};
use crate::import::{
    CLI_SHELF_WORDING, IMPORT_NEXT_STEP, ImportExtras, execute_import, import_plan_lines, is_txt, prepare_import,
    validate_shelf,
};
use crate::problem::{Outcome, Problem};

#[derive(Debug, ClapArgs)]
pub struct ImportOptions {
    #[command(flatten)]
    volume: VolumeOption,
    #[command(flatten)]
    apply: ApplyOption,
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// 放進 Books/<書櫃>/，shelve 時會歸入同名書櫃
    #[arg(long)]
    shelf: Option<String>,
    /// txt 轉 epub 時寫入的作者；也會在 Kobo 匯入後歸櫃時寫進資料庫
    #[arg(long, default_value = "")]
    author: String,
    /// txt 的編碼（auto 自動判斷 UTF-8／GB18030／Big5）
    #[arg(long, value_enum, default_value_t = EncodingChoice::Auto)]
    encoding: EncodingChoice,
    /// 標題（只能匯入一本時用）：Kobo 匯入後歸櫃時寫進資料庫；txt 也用它當新 epub 的書名
    #[arg(long)]
    title: Option<String>,
    /// 出版社（以下書籍資料都在 Kobo 匯入後歸櫃時寫進資料庫，不改書檔）
    #[arg(long)]
    publisher: Option<String>,
    /// 語言（例：zh-TW）
    #[arg(long)]
    language: Option<String>,
    /// 系列名稱
    #[arg(long)]
    series: Option<String>,
    /// 系列的集數（要搭配 --series）
    #[arg(long)]
    series_number: Option<String>,
    /// 簡介
    #[arg(long)]
    description: Option<String>,
    /// 另外加入的書櫃（可重複；Kobo 匯入後歸櫃時加入）
    #[arg(long = "add-shelf")]
    add_shelves: Vec<String>,
    /// txt 轉 epub 時的封面圖（JPEG、PNG），放進新產生的 epub
    #[arg(long)]
    cover: Option<PathBuf>,
    /// PDF 先最佳化再放進 Kobo：裁白邊、轉成 Kobo Sage 螢幕大小的灰階圖（翻頁快，不能選字、搜尋；原檔不變）
    #[arg(long)]
    optimize_pdf: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportArgs {
    pub volume: PathBuf,
    pub files: Vec<PathBuf>,
    pub shelf: Option<String>,
    pub author: String,
    pub encoding: TextEncoding,
    pub extras: ImportExtras,
    pub apply: bool,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

impl ImportOptions {
    pub fn convert(self) -> Result<ImportArgs, String> {
        let folder_shelf = validate_shelf(self.shelf.as_deref(), CLI_SHELF_WORDING)?;
        if self.title.is_some() && self.files.len() > 1 {
            return Err("--title 只能在匯入一本時用".to_owned());
        }
        let info = BookInfo {
            title: non_empty(self.title),
            author: non_empty(Some(self.author.clone())),
            publisher: non_empty(self.publisher),
            language: non_empty(self.language),
            series: non_empty(self.series),
            series_number: non_empty(self.series_number),
            description: non_empty(self.description),
            shelves: self.add_shelves.iter().map(|name| name.trim().to_owned()).collect(),
        };
        let infos: HashMap<PathBuf, BookInfo> = if info.is_empty() {
            HashMap::new()
        } else {
            self.files.iter().map(|file| (file.clone(), info.clone())).collect()
        };
        let covers: HashMap<PathBuf, PathBuf> = match self.cover {
            None => HashMap::new(),
            Some(given) => {
                // 印在計畫裡、交給 kaf-cli（在暫存目錄執行）都要用絕對路徑
                let cover = absolute(&given).map_err(|error| format!("--cover {}：{error}", given.display()))?;
                let txt: Vec<&PathBuf> = self.files.iter().filter(|file| is_txt(file)).collect();
                if txt.is_empty() {
                    return Err("--cover 只能用在 txt（轉 epub 時放進新產生的 epub；其他書檔不改）".to_owned());
                }
                txt.into_iter().map(|file| (file.clone(), cover.clone())).collect()
            }
        };
        Ok(ImportArgs {
            volume: self.volume.volume,
            files: self.files,
            shelf: folder_shelf,
            author: self.author,
            encoding: self.encoding.encoding(),
            extras: ImportExtras { infos, covers, optimize_pdf: self.optimize_pdf },
            apply: self.apply.apply,
        })
    }
}

pub fn run(args: &ImportArgs) -> Outcome {
    let missing: Vec<String> =
        args.files.iter().filter(|path| !path.is_file()).map(|path| path.display().to_string()).collect();
    if !missing.is_empty() {
        return Err(Problem::Usage(format!("不是檔案：{}", missing.join(", "))));
    }
    let volume: &Path = &args.volume;
    database_path(volume)?;
    let plan = prepare_import(&args.files, volume, args.shelf.as_deref(), args.encoding, args.extras.clone())?;
    print_lines(&import_plan_lines(&plan, volume, args.apply));
    if stop_if_dry_run(args.apply) {
        return Ok(());
    }
    execute_import(&plan, &args.author, args.encoding)?;
    print_line(format!("\n{IMPORT_NEXT_STEP}"));
    Ok(())
}

/// `pending`：列出暫存的匯入資料；帶 scope 時清除（dry-run 只列出會清掉的）
pub fn pending(volume: &Path, scope: Option<ClearScope>, apply: bool) -> Outcome {
    let path = pending_path()?;
    let file = load(&path).map_err(Problem::Fatal)?;
    let device = device_serial(volume);
    // Kobo 沒接上（或讀不到資料庫）時不知道哪些已經匯入：不標太舊、--stale 只清別台的
    let on_kobo: Option<BTreeSet<String>> =
        open_library(volume).ok().map(|(_, library)| library.books.into_iter().map(|book| book.content_id).collect());
    let context = Context { device: device.as_deref(), on_kobo: on_kobo.as_ref(), now: Timestamp::now() };
    let Some(scope) = scope else {
        print_lines(&pending_lines(&file, &context));
        return Ok(());
    };
    let cleared = plan_clear(&file, scope, &context);
    if !apply || cleared.is_empty() {
        print_lines(&clear_lines(&cleared, false));
        if !cleared.is_empty() {
            stop_if_dry_run(apply);
        }
        return Ok(());
    }
    remove_books(&path, &cleared).map_err(Problem::Fatal)?;
    print_lines(&clear_lines(&cleared, true));
    Ok(())
}
