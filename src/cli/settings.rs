//! `settings` 子命令：列出與改 `Kobo eReader.conf` 白名單裡的設定。邏輯在 `device::conf`，這裡只解析參數與印出。

use std::path::{Path, PathBuf};

use clap::Subcommand;

use super::commands::{DRY_RUN_NOTICE, print_line, print_lines};
use super::{ApplyOption, Args, VolumeOption};
use crate::device::conf::writing::{apply_conf, conf_backup_notice, conf_plan_lines, plan_conf};
use crate::device::conf::{listing_lines, read_conf};
use crate::device::database::EJECT_NOTICE;
use crate::problem::{Outcome, Problem};

const WARNING_HINT: &str = "有警示級的設定：--apply 時要加上 --confirm-warning 才會寫入。";

#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    /// 列出白名單裡的設定（其他鍵只顯示個數）
    List {
        #[command(flatten)]
        volume: VolumeOption,
    },
    /// 改布林或整數設定，只改檔案裡已有的鍵（預設 dry-run）；例：settings set AutoSleepMinutes=10 showProgressBar=false
    Set {
        #[command(flatten)]
        volume: VolumeOption,
        #[command(flatten)]
        apply: ApplyOption,
        /// 鍵=值（布林是 true／false，整數是 0～9999）
        #[arg(required = true)]
        assignments: Vec<String>,
        /// 確認要改警示級的設定（`AIRPLANE_MODE`）
        #[arg(long)]
        confirm_warning: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsAction {
    List,
    Set { requests: Vec<(String, String)>, confirm_warning: bool },
}

pub fn convert(command: SettingsCommand) -> Result<Args, String> {
    Ok(match command {
        SettingsCommand::List { volume } => {
            Args::Settings { volume: volume.volume, action: SettingsAction::List, apply: false }
        }
        SettingsCommand::Set { volume, apply, assignments, confirm_warning } => {
            let requests = assignments
                .iter()
                .map(|assignment| {
                    assignment
                        .split_once('=')
                        .map(|(key, value)| (key.trim().to_owned(), value.to_owned()))
                        .ok_or_else(|| format!("要寫成 鍵=值：{assignment}"))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Args::Settings {
                volume: volume.volume,
                action: SettingsAction::Set { requests, confirm_warning },
                apply: apply.apply,
            }
        }
    })
}

pub fn run(volume: &Path, action: &SettingsAction, apply: bool) -> Outcome {
    let conf = read_conf(volume)?;
    let (requests, confirm_warning) = match action {
        SettingsAction::List => {
            print_lines(&listing_lines(&conf));
            return Ok(());
        }
        SettingsAction::Set { requests, confirm_warning } => (requests, *confirm_warning),
    };
    let plan = plan_conf(&conf, requests).map_err(|problems| {
        let listing: Vec<String> = problems.iter().map(|problem| format!("  - {problem}")).collect();
        Problem::Usage(format!(
            "設定沒有寫入（全有或全無）。請先處理這 {} 個問題：\n{}",
            problems.len(),
            listing.join("\n")
        ))
    })?;
    let warned = !plan.warnings().is_empty();
    if plan.changes.is_empty() || !apply {
        print_lines(&conf_plan_lines(&plan, false));
        if !plan.changes.is_empty() {
            if warned && !confirm_warning {
                print_line(WARNING_HINT);
            }
            print_line(DRY_RUN_NOTICE);
        }
        return Ok(());
    }
    if warned && !confirm_warning {
        let keys: Vec<&str> = plan.warnings().iter().map(|known| known.key).collect();
        let reasons: Vec<&str> = plan.warnings().iter().filter_map(|known| known.warning).collect();
        return Err(Problem::Refused(format!(
            "{} 是警示級的設定，沒有寫入：{}\n確定要改，請加上 --confirm-warning。Kobo 上的設定檔沒有變更。",
            keys.join("、"),
            reasons.join("")
        )));
    }
    let backup: PathBuf = apply_conf(&plan)?;
    print_lines(&conf_plan_lines(&plan, true));
    print_line(conf_backup_notice(&backup));
    print_line(format!("\n{EJECT_NOTICE}"));
    Ok(())
}
