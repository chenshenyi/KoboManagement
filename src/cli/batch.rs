//! rename-batch 的參數：選書（依序列出的書或順序檔）與改法（樣板、取代、去前綴、對照表）擇一。

use std::path::PathBuf;

use clap::{ArgGroup, Args as ClapArgs};

use super::{ApplyOption, VolumeOption};
use crate::edits::batch::Edit;
use crate::edits::batch::template::Template;

const DEFAULT_START: u64 = 1;

#[derive(Debug, ClapArgs)]
#[command(group(ArgGroup::new("operation").required(true).args(["template", "replace", "strip_prefix", "from_csv"])))]
pub struct BatchOptions {
    #[command(flatten)]
    volume: VolumeOption,
    #[command(flatten)]
    apply: ApplyOption,
    /// 要改的書（檔名、路徑或目前標題），依編號的順序列出
    #[arg(required_unless_present_any = ["order_file", "from_csv"], conflicts_with_all = ["order_file", "from_csv"])]
    books: Vec<String>,
    /// 命名樣板：{#} 編號、{#:n} n 位編號、{title} 目前標題、{file} 檔名；字面大括號寫 {{ }}。例：「春演-{#} {title}」
    #[arg(long)]
    template: Option<String>,
    /// 第一本的編號（搭配 --template，預設 1）
    #[arg(long)]
    start: Option<u64>,
    /// 取代這段文字（字面比對、分大小寫、全部出現處）
    #[arg(long, requires = "with")]
    replace: Option<String>,
    /// 取代成這段文字（可以是空字串）
    #[arg(long, requires = "replace")]
    with: Option<String>,
    /// 搭配 --replace：只取代標題開頭的那一處
    #[arg(long, requires = "replace")]
    leading_only: bool,
    /// 去掉這個字面前綴
    #[arg(long)]
    strip_prefix: Option<String>,
    /// 套用對照表（CSV：ContentID,舊標題,新標題）；書由表決定，不能另外列書
    #[arg(long, conflicts_with = "order_file")]
    from_csv: Option<PathBuf>,
    /// 搭配 --from-csv：把新標題改回舊標題（復原）
    #[arg(long)]
    reverse: bool,
    /// 依 CSV 第一欄（ContentID）的順序選書，例如之前存下的對照表
    #[arg(long)]
    order_file: Option<PathBuf>,
    /// 結果跟書庫裡其他書同名（不分大小寫）時仍然寫入
    #[arg(long)]
    allow_duplicates: bool,
    #[command(flatten)]
    table: SaveTableOption,
}

#[derive(Debug, ClapArgs)]
struct SaveTableOption {
    /// 把預覽存成對照表（電腦上的檔案），之後可用 --from-csv --reverse 復原
    #[arg(long)]
    save_csv: Option<PathBuf>,
    /// 搭配 --save-csv：檔案已存在時覆寫（沒帶就拒絕，避免蓋掉上一步的對照表）
    #[arg(long, requires = "save_csv")]
    overwrite_csv: bool,
}

/// 書從哪裡來
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchSource {
    Books(Vec<String>),
    OrderFile(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchOperation {
    Edit { source: BatchSource, edit: Edit },
    Table { path: PathBuf, reverse: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchArgs {
    pub volume: PathBuf,
    pub operation: BatchOperation,
    pub allow_duplicates: bool,
    pub save_csv: Option<PathBuf>,
    pub overwrite_csv: bool,
    pub apply: bool,
}

impl BatchOptions {
    /// clap 的 requires 指向 `ArgGroup` 裡的參數時不會檢查，這兩個自己擋
    pub fn convert(self) -> Result<BatchArgs, String> {
        if self.start.is_some() && self.template.is_none() {
            return Err("--start 只能搭配 --template".to_owned());
        }
        if self.reverse && self.from_csv.is_none() {
            return Err("--reverse 只能搭配 --from-csv".to_owned());
        }
        let source = || match &self.order_file {
            Some(path) => BatchSource::OrderFile(path.clone()),
            None => BatchSource::Books(self.books.clone()),
        };
        let edit = match (&self.template, &self.replace, &self.strip_prefix) {
            (Some(template), _, _) => Some(Edit::Template {
                template: Template::parse(template)?,
                start: self.start.unwrap_or(DEFAULT_START),
            }),
            (_, Some(find), _) => {
                Some(Edit::replace(find, self.with.as_deref().unwrap_or_default(), self.leading_only)?)
            }
            (_, _, Some(prefix)) => Some(Edit::strip_prefix(prefix)?),
            _ => None,
        };
        let operation = match (edit, &self.from_csv) {
            (Some(edit), _) => BatchOperation::Edit { source: source(), edit },
            (None, Some(path)) => BatchOperation::Table { path: path.clone(), reverse: self.reverse },
            (None, None) => {
                return Err("要指定 --template、--replace、--strip-prefix 或 --from-csv 其中之一".to_owned());
            }
        };
        Ok(BatchArgs {
            volume: self.volume.volume,
            operation,
            allow_duplicates: self.allow_duplicates,
            save_csv: self.table.save_csv,
            overwrite_csv: self.table.overwrite_csv,
            apply: self.apply.apply,
        })
    }
}
