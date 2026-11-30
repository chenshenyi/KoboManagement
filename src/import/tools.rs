//! 找外部轉檔工具（OpenCC、kaf-cli、kepubify）：執行時才找，不把建置那台電腦的路徑編進執行檔。
//!
//! 依序找 PATH、Homebrew 的位置、mise 安裝目錄裡的 `latest` 連結。從 Finder 開的 .app 的 PATH 只有系統目錄，
//! 後兩者要自己補上；mise 的位置依 mise 的規則在執行時算出來，`latest` 不含版本號，mise 換版本後照樣找得到。

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::problem::{Outcome, Problem};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    OpenCc,
    KafCli,
    Kepubify,
}

impl Tool {
    pub const ALL: [Self; 3] = [Self::OpenCc, Self::KafCli, Self::Kepubify];

    pub const fn command(self) -> &'static str {
        match self {
            Self::OpenCc => "opencc",
            Self::KafCli => "kaf-cli",
            Self::Kepubify => "kepubify",
        }
    }

    /// 沒裝時怎麼安裝；kaf-cli 沒有 Homebrew 套件，從 GitHub 下載執行檔
    pub const fn install_hint(self) -> &'static str {
        match self {
            Self::OpenCc => "brew install opencc",
            Self::KafCli => {
                "從 https://github.com/ystyle/kaf-cli/releases 下載 darwin_arm64 版，解壓後把 kaf-cli 放進 /opt/homebrew/bin\
                 （沒有這個資料夾時放進 /usr/local/bin；只用命令列版時放在 PATH 上任一資料夾也可以）"
            }
            Self::Kepubify => "brew install kepubify",
        }
    }

    /// mise 資料目錄底下、執行檔所在的目錄；名稱跟著 `.config/mise/config.toml` 的 `[tools]`（backend 與工具名稱）
    const fn mise_latest(self) -> &'static str {
        match self {
            Self::OpenCc => "installs/pipx-opencc/latest/bin",
            Self::KafCli => "installs/github-ystyle-kaf-cli/latest",
            Self::Kepubify => "installs/github-pgaskin-kepubify/latest",
        }
    }
}

/// 找得到的轉檔工具；None 表示沒有安裝
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    pub opencc: Option<PathBuf>,
    pub kaf_cli: Option<PathBuf>,
    pub kepubify: Option<PathBuf>,
}

/// Homebrew 的安裝位置（Apple 晶片、Intel）：從 Finder 開的 .app 的 PATH 只有系統目錄，要自己補上
const COMMON_TOOL_DIRECTORIES: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// mise 的資料目錄，跟 mise 的規則相同：`MISE_DATA_DIR`，否則 `$XDG_DATA_HOME/mise`，再否則 `~/.local/share/mise`；空字串當作沒設定
fn mise_data_dir(
    mise_data_dir: Option<OsString>,
    xdg_data_home: Option<OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let set = |value: Option<OsString>| value.filter(|text| !text.is_empty()).map(PathBuf::from);
    set(mise_data_dir)
        .or_else(|| set(xdg_data_home).map(|data| data.join("mise")))
        .or_else(|| home.map(|home| home.join(".local/share/mise")))
}

/// 找工具的目錄：PATH 的每一段，再接 Homebrew 的位置，最後是 mise 的 `latest`
fn search_path(path: Option<&OsStr>, mise_data: Option<&Path>) -> OsString {
    let directories = path.map(env::split_paths).into_iter().flatten();
    let common = COMMON_TOOL_DIRECTORIES.iter().map(PathBuf::from);
    let mise = mise_data.into_iter().flat_map(|data| Tool::ALL.map(|tool| data.join(tool.mise_latest())));
    env::join_paths(directories.chain(common).chain(mise)).unwrap_or_default()
}

fn find_tool_in(tool: Tool, search: &OsStr) -> Option<PathBuf> {
    which::which_in(tool.command(), Some(search), Path::new("/")).ok()
}

/// 執行時在 PATH、Homebrew 與 mise 的位置找；找不到的工具是 None（只停用需要它的轉檔）
pub fn find_tools() -> Tools {
    let mise_data = mise_data_dir(env::var_os("MISE_DATA_DIR"), env::var_os("XDG_DATA_HOME"), env::home_dir());
    let search = search_path(env::var_os("PATH").as_deref(), mise_data.as_deref());
    Tools {
        opencc: find_tool_in(Tool::OpenCc, &search),
        kaf_cli: find_tool_in(Tool::KafCli, &search),
        kepubify: find_tool_in(Tool::Kepubify, &search),
    }
}

pub fn require_tool(path: Option<&Path>, tool: Tool) -> Outcome<&Path> {
    path.ok_or_else(|| {
        Problem::Fatal(format!(
            "找不到 {}，txt 轉 epub 需要它（其他格式用不到，先拿掉 txt 就能匯入）。安裝方式：{}。裝好後再試一次（找的位置：PATH、{}、mise 安裝的最新版）。",
            tool.command(),
            tool.install_hint(),
            COMMON_TOOL_DIRECTORIES.join("、"),
        ))
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn missing_tool_explains_how_to_install() {
        for (tool, hint) in
            [(Tool::OpenCc, "brew install opencc"), (Tool::KafCli, "github.com/ystyle/kaf-cli/releases")]
        {
            let message = require_tool(None, tool).err().map_or_else(String::new, |problem| problem.to_string());
            assert!(message.contains(tool.command()) && message.contains(hint), "{tool:?}：{message}");
            assert!(message.contains("/opt/homebrew/bin"), "{tool:?}：{message}");
        }
    }

    /// 從 Finder 開的 .app 的 PATH 沒有 Homebrew 與 mise：PATH 之後一定接上 Homebrew，最後是 mise 的 latest
    #[test]
    fn search_path_appends_homebrew_then_mise_after_path() {
        let joined = |directories: &[&str]| env::join_paths(directories).unwrap();
        let mise = Path::new("/m");
        assert_eq!(
            search_path(Some(&joined(&["/usr/bin", "/bin"])), Some(mise)),
            joined(&[
                "/usr/bin",
                "/bin",
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/m/installs/pipx-opencc/latest/bin",
                "/m/installs/github-ystyle-kaf-cli/latest",
                "/m/installs/github-pgaskin-kepubify/latest",
            ])
        );
        assert_eq!(search_path(None, None), joined(&["/opt/homebrew/bin", "/usr/local/bin"]));
    }

    #[test]
    fn mise_data_dir_follows_mise_rules() {
        let home = || Some(PathBuf::from("/h"));
        let some = |text: &str| Some(OsString::from(text));
        assert_eq!(mise_data_dir(some("/d"), some("/x"), home()), Some(PathBuf::from("/d")), "MISE_DATA_DIR 優先");
        assert_eq!(mise_data_dir(None, some("/x"), home()), Some(PathBuf::from("/x/mise")), "其次 XDG_DATA_HOME");
        assert_eq!(
            mise_data_dir(some(""), some(""), home()),
            Some(PathBuf::from("/h/.local/share/mise")),
            "空字串不算"
        );
        assert_eq!(mise_data_dir(None, None, None), None, "沒有家目錄時不找 mise");
    }

    /// `latest` 是 mise 建的連結：版本換了，連結指向新版本，同一個路徑照樣找得到
    #[test]
    fn tools_are_found_through_the_mise_latest_link() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let mise = tempfile::tempdir().unwrap();
        let tool_dir = mise.path().join("installs/github-pgaskin-kepubify");
        fs::create_dir_all(tool_dir.join("5.0.0")).unwrap();
        let program = tool_dir.join("5.0.0/kepubify");
        fs::write(&program, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        symlink("./5.0.0", tool_dir.join("latest")).unwrap();
        let search = search_path(None, Some(mise.path()));
        assert_eq!(find_tool_in(Tool::Kepubify, &search), Some(tool_dir.join("latest/kepubify")));
        assert_eq!(find_tool_in(Tool::OpenCc, &search), None, "沒裝的工具");
    }

    #[test]
    fn tools_are_found_only_where_an_executable_exists() {
        use std::os::unix::fs::PermissionsExt as _;

        let installed = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let program = installed.path().join("kepubify");
        fs::write(&program, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let search = env::join_paths([empty.path(), installed.path()]).unwrap();
        assert_eq!(find_tool_in(Tool::Kepubify, &search), Some(program.clone()), "找得到");
        assert_eq!(find_tool_in(Tool::OpenCc, &search), None, "沒裝的工具");
        assert_eq!(find_tool_in(Tool::Kepubify, empty.path().as_os_str()), None, "目錄裡沒有");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(find_tool_in(Tool::Kepubify, &search), None, "沒有執行權限的不算");
    }
}
