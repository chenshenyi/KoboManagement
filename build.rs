//! 編譯 ui/app.slint；cupertino 樣式最接近 macOS 原生外觀。另把 git commit 編進執行檔（檢查模式複製的資訊用）。

use std::process::Command;

use slint_build::{CompileError, CompilerConfiguration};

const UI_ENTRY: &str = "ui/app.slint";
const STYLE: &str = "cupertino";

/// 打包時（mise run package）由 mise 找到的轉檔工具目錄，編進執行檔；從 Finder 開 .app 時 PATH 裡沒有它們
const TOOL_PATH_VARIABLE: &str = "KOBO_TOOL_PATH";

/// 編進執行檔的 git commit（`option_env!`）；不在 git 裡建置時沒有這個值
const COMMIT_VARIABLE: &str = "KOBO_GIT_COMMIT";

/// 執行 git 並回傳去掉換行的輸出；git 不在或失敗時是 None
fn git(arguments: &[&str]) -> Option<String> {
    let output = Command::new("git").args(arguments).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}

/// 編進 commit；每次 commit、切換分支都會寫 logs/HEAD，用它觸發重新執行
fn embed_commit() {
    if let Some(log) = git(&["rev-parse", "--git-path", "logs/HEAD"]) {
        println!("cargo::rerun-if-changed={log}");
    }
    if let Some(commit) = git(&["rev-parse", "--short", "HEAD"]) {
        println!("cargo::rustc-env={COMMIT_VARIABLE}={commit}");
    }
}

fn main() -> Result<(), CompileError> {
    println!("cargo::rerun-if-env-changed={TOOL_PATH_VARIABLE}");
    embed_commit();
    // 除錯資訊（元件的型別名稱與 id）release 也帶：檢查模式（src/gui/inspect/）與版面測試
    // （`i_slint_backend_testing::ElementHandle`）都靠它找出點到的是哪個元件；
    // 2026-11-25 量 release 執行檔：帶與不帶差約 180KB（31.35MB 對 31.17MB）
    slint_build::compile_with_config(
        UI_ENTRY,
        CompilerConfiguration::new().with_style(STYLE.into()).with_debug_info(true),
    )
}
