//! Kobo 電子書閱讀器管理工具：沒帶參數（從 .app 開啟）時開視窗，否則執行命令列子命令。

mod cli;
mod covers;
mod device;
mod edits;
#[cfg(test)]
mod fixtures;
mod gui;
mod import;
mod maintenance;
mod managed;
mod paths;
mod plato;
mod problem;

use std::env;
use std::process::ExitCode;

use cli::{parse_args, run, usage_error};
use problem::Problem;

fn main() -> ExitCode {
    let (parsed, subcommand) = match parse_args(env::args_os()) {
        Ok(parsed) => parsed,
        Err(error) => error.exit(),
    };
    match parsed.and_then(|args| run(&args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Problem::Usage(message)) => usage_error(subcommand, &message).exit(),
        Err(problem) => {
            report_failure(problem.message());
            ExitCode::from(problem.exit_code())
        }
    }
}

#[expect(clippy::print_stderr, reason = "無法完成時的訊息印到 stderr")]
fn report_failure(message: &str) {
    eprintln!("{message}");
}
