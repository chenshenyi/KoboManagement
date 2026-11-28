//! 這台電腦上的檔案位置，照 XDG Base Directory：環境變數（絕對路徑）優先，否則用預設（macOS 也一樣，不用 `~/Library`）。
//!
//! | 種類 | 環境變數 | 預設 | 放什麼 |
//! | --- | --- | --- | --- |
//! | 設定 | `XDG_CONFIG_HOME` | `~/.config` | `kobo-management/ui.json`（視窗設定） |
//! | 資料 | `XDG_DATA_HOME` | `~/.local/share` | `kobo-management/backups/{db,conf,covers,books}`（備份）、`kobo-management/snapshots/`（裝置快照） |
//! | 狀態 | `XDG_STATE_HOME` | `~/.local/state` | `kobo-management/`（從舊位置複製過的紀錄） |
//! | 快取 | `XDG_CACHE_HOME` | `~/.cache` | `kobo-management/`（目前沒有用到；讀資料庫的暫存複本照舊放系統暫存目錄） |
//!
//! 移出 Kobo 的字型與圖片照舊放 `~/kobo-removed/`（給人翻找的資料夾，不是程式資料）。
//! 舊位置（`~/kobo-backup-db/`、`~/Library/Application Support/KoboManagement/ui.json`）第一次執行時複製過來（`migration`）。

pub mod migration;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use crate::device::snapshot::SNAPSHOTS_DIR;
use crate::problem::{Outcome, Problem};

/// 每個 XDG 資料夾底下這個工具的資料夾
pub const APP_DIR: &str = "kobo-management";
const BACKUPS_DIR: &str = "backups";
/// 資料庫備份（`KoboReader-<時間>.sqlite`）
pub const DB_BACKUP_DIR: &str = "db";
const SETTINGS_FILE: &str = "ui.json";
const HOME_PREFIX: &str = "~";
/// 舊的備份資料夾（相對於家目錄）
pub const LEGACY_BACKUPS: &str = "kobo-backup-db";
/// 舊的視窗設定檔（相對於家目錄）
pub const LEGACY_SETTINGS: &str = "Library/Application Support/KoboManagement/ui.json";
/// 移出 Kobo 的字型與圖片（相對於家目錄）
pub const REMOVED_DIR: &str = "kobo-removed";

/// XDG 的四種資料夾
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Config,
    Data,
    State,
    Cache,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Config, Self::Data, Self::State, Self::Cache];

    pub const fn variable(self) -> &'static str {
        match self {
            Self::Config => "XDG_CONFIG_HOME",
            Self::Data => "XDG_DATA_HOME",
            Self::State => "XDG_STATE_HOME",
            Self::Cache => "XDG_CACHE_HOME",
        }
    }

    /// 沒設環境變數時，相對於家目錄的預設位置
    pub const fn default_relative(self) -> &'static str {
        match self {
            Self::Config => ".config",
            Self::Data => ".local/share",
            Self::State => ".local/state",
            Self::Cache => ".cache",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Config => "設定",
            Self::Data => "資料",
            Self::State => "狀態",
            Self::Cache => "快取",
        }
    }
}

/// 這種資料夾的位置（還沒接上 `kobo-management`）：環境變數是非空的絕對路徑就用它（XDG 規定相對路徑要忽略），否則用預設
pub fn base(kind: Kind, home: &Path, lookup: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    lookup(kind.variable())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(kind.default_relative()))
}

pub fn home() -> Outcome<PathBuf> {
    env::home_dir().ok_or_else(|| Problem::Fatal("找不到家目錄，無法決定備份與設定的位置".to_owned()))
}

/// 這個工具在這種資料夾裡的位置（`<base>/kobo-management`）
pub fn app_dir(kind: Kind) -> Outcome<PathBuf> {
    Ok(base(kind, &home()?, |name| env::var_os(name)).join(APP_DIR))
}

/// 備份的根目錄：`<資料>/kobo-management/backups`（底下是 `db`、`conf`、`covers`、`books`）
pub fn backups_dir() -> Outcome<PathBuf> {
    Ok(app_dir(Kind::Data)?.join(BACKUPS_DIR))
}

/// 視窗設定檔：`<設定>/kobo-management/ui.json`
pub fn settings_file() -> Outcome<PathBuf> {
    Ok(app_dir(Kind::Config)?.join(SETTINGS_FILE))
}

/// 備份與設定的資料夾只給自己讀寫
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;

/// 建立資料夾（含上層），新建的都是 0700；已存在的不改
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(PRIVATE_DIRECTORY_MODE).create(path)
}

/// 顯示用：家目錄寫成 `~`
pub fn display_in(path: &Path, home: &Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |rest| {
            if rest.as_os_str().is_empty() {
                HOME_PREFIX.to_owned()
            } else {
                format!("{HOME_PREFIX}/{}", rest.display())
            }
        },
    )
}

/// 顯示用（找不到家目錄時照寫完整路徑）
pub fn display(path: &Path) -> String {
    env::home_dir().map_or_else(|| path.display().to_string(), |home| display_in(path, &home))
}

/// 備份資料夾底下某個子資料夾的顯示名稱，結尾帶「/」（例：`~/.local/share/kobo-management/backups/covers/`）；
/// 找不到家目錄時寫成相對的說法
pub fn backups_label(child: &str) -> String {
    backups_dir().map_or_else(
        |_| format!("{APP_DIR}/{BACKUPS_DIR}/{child}/"),
        |directory| {
            let joined = if child.is_empty() { directory } else { directory.join(child) };
            format!("{}/", display(&joined))
        },
    )
}

/// `kobo paths`：四種位置（標出來源是環境變數還是預設）、備份的子資料夾、移出 Kobo 的檔案、舊位置還在不在
pub fn paths_lines(home: &Path, lookup: impl Fn(&str) -> Option<OsString>) -> Vec<String> {
    let shown = |path: &Path| display_in(path, home);
    let mut lines = vec!["== 檔案位置（XDG：環境變數是絕對路徑就用它，否則用預設）".to_owned()];
    for kind in Kind::ALL {
        let source = if lookup(kind.variable()).map(PathBuf::from).is_some_and(|path| path.is_absolute()) {
            kind.variable().to_owned()
        } else {
            format!("預設，{} 沒設定", kind.variable())
        };
        let directory = base(kind, home, &lookup).join(APP_DIR);
        lines.push(format!("{}  {}/（{source}）", kind.label(), shown(&directory)));
        match kind {
            Kind::Config => lines.push(format!("  視窗設定：{}", shown(&directory.join(SETTINGS_FILE)))),
            Kind::Data => {
                let backups = directory.join(BACKUPS_DIR);
                for (child, what) in [
                    (DB_BACKUP_DIR, "資料庫"),
                    ("conf", "Kobo eReader.conf"),
                    ("covers", "原封面快取"),
                    ("books", "原書檔"),
                ] {
                    lines.push(format!("  備份（{what}）：{}/", shown(&backups.join(child))));
                }
                lines.push(format!(
                    "  裝置快照（資料庫與設定檔，每台 Kobo 一個資料夾、一次連線一份）：{}/",
                    shown(&directory.join(SNAPSHOTS_DIR))
                ));
            }
            Kind::State => lines.push("  從舊位置複製過的紀錄（migrated-from-legacy.txt）".to_owned()),
            Kind::Cache => lines.push("  目前沒有用到（讀資料庫的暫存複本放系統暫存目錄）".to_owned()),
        }
    }
    lines.push(format!("移出 Kobo 的字型與圖片：{}/", shown(&home.join(REMOVED_DIR))));
    let exists = |path: &Path| {
        if path.exists() { "還在，第一次執行時已複製到新位置、舊的保留" } else { "不存在" }
    };
    for legacy in [home.join(LEGACY_BACKUPS), home.join(LEGACY_SETTINGS)] {
        lines.push(format!("舊位置 {}：{}", shown(&legacy), exists(&legacy)));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_wins_only_when_absolute() {
        let home = Path::new("/Users/someone");
        let set = |value: &'static str| move |_: &str| Some(OsString::from(value));
        assert_eq!(base(Kind::Data, home, |_| None), Path::new("/Users/someone/.local/share"));
        assert_eq!(base(Kind::Config, home, |_| None), Path::new("/Users/someone/.config"));
        assert_eq!(base(Kind::State, home, |_| None), Path::new("/Users/someone/.local/state"));
        assert_eq!(base(Kind::Cache, home, |_| None), Path::new("/Users/someone/.cache"));
        assert_eq!(base(Kind::Data, home, set("/data")), Path::new("/data"));
        assert_eq!(
            base(Kind::Data, home, set("relative/dir")),
            Path::new("/Users/someone/.local/share"),
            "相對路徑忽略"
        );
        assert_eq!(base(Kind::Data, home, set("")), Path::new("/Users/someone/.local/share"), "空的忽略");
    }

    #[test]
    fn paths_lines_name_the_source() {
        let home = Path::new("/Users/someone");
        let lines = paths_lines(home, |name| (name == "XDG_DATA_HOME").then(|| OsString::from("/data")));
        assert!(lines.contains(&"資料  /data/kobo-management/（XDG_DATA_HOME）".to_owned()), "{lines:?}");
        assert!(lines.contains(&"  備份（資料庫）：/data/kobo-management/backups/db/".to_owned()), "{lines:?}");
        assert!(
            lines.contains(&"設定  ~/.config/kobo-management/（預設，XDG_CONFIG_HOME 沒設定）".to_owned()),
            "{lines:?}"
        );
        assert!(lines.iter().any(|line| line.starts_with("舊位置 ~/kobo-backup-db：")), "{lines:?}");
    }

    #[test]
    fn home_is_shown_as_tilde() {
        let home = Path::new("/Users/someone");
        assert_eq!(display_in(Path::new("/Users/someone/.config/kobo-management"), home), "~/.config/kobo-management");
        assert_eq!(display_in(home, home), "~");
        assert_eq!(display_in(Path::new("/data/kobo-management"), home), "/data/kobo-management");
    }
}
