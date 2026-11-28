//! 退出 Kobo（`diskutil eject`）：先用 `diskutil info -plist` 確認 `--volume` 是外接或可卸除磁碟的掛載點，
//! 不是就拒絕；只做一般退出，有程式佔用時照 diskutil 的原因回報，不強制退出。
//!
//! `--volume` 底下沒有 `.kobo` 資料夾（不是 Kobo）就不退出。
//!
//! 退出前另外找上次寫入中斷留下的暫存檔（`*.kobo-writing`）：資料庫、設定檔、字型與螢幕保護、書封快取、改寫書檔時在書檔旁的。
//! 資料庫的暫存檔在時主檔可能不完整，退出後 Kobo 會用目前的主檔開機，所以多一道確認
//! （CLI 是 `--ignore-interrupted`，視窗是確認對話框）。
//!
//! 「怎麼退出」「怎麼重新讀取」的說法（[`eject_how!`]、[`reload_how!`]）CLI 與視窗共用，同時寫視窗的按鈕與命令列；
//! 視窗顯示前用 [`for_window`] 換成只寫按鈕。

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::covers::COVERS_DIR;
use crate::device::database::{STAGING_SUFFIX, staging_path};
use crate::device::layout::{CONF_RELATIVE, DB_RELATIVE};
use crate::maintenance::junk::walk_files;
use crate::managed::{Folder, files_in};
use crate::problem::{Outcome, Problem};

/// 怎麼退出 Kobo：視窗的按鈕與命令列都寫（字串常數用 `concat!` 組起來，視窗才換得掉）
macro_rules! eject_how {
    () => {
        "視窗左下角的「退出」，命令列：`mise run kobo -- eject`"
    };
}
pub(crate) use eject_how;

/// 怎麼重新讀取：同 [`eject_how!`]
macro_rules! reload_how {
    () => {
        "視窗左下角的「重新讀取」，命令列：`mise run kobo -- report`"
    };
}

/// 手動步驟的最後一步（資料庫、設定檔、書檔的還原失敗時）
pub const EJECT_STEP: &str = concat!("退出 Kobo（", eject_how!(), "）再拔 USB");

/// 視窗裡的說法：只寫按鈕
const WINDOW_WORDING: [(&str, &str); 2] = [(eject_how!(), "左下角的「退出」"), (reload_how!(), "左下角的「重新讀取」")];

/// 給視窗顯示的文字：把「按鈕＋命令列」的說法換成只寫按鈕（`gui::view::shared` 一律經過這裡）
pub fn for_window(text: &str) -> Cow<'_, str> {
    if WINDOW_WORDING.iter().all(|(both, _)| !text.contains(both)) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(WINDOW_WORDING.iter().fold(text.to_owned(), |replaced, (both, window)| replaced.replace(both, window)))
}

/// Kobo 的系統資料夾：`--volume` 底下要有它才退出
const KOBO_FOLDER: &str = ".kobo";
const DISKUTIL: &str = "diskutil";
/// Google Drive 下載的書（隱藏資料夾裡，另外找）
const DRIVE_FOLDER: &str = ".kobo/google_drive";
const HIDDEN_PREFIX: char = '.';
const MOUNT_POINT_KEY: &str = "MountPoint";
/// 外接裝置或可卸除媒體（USB 連接的 Kobo 是 true，內建磁碟是 false）
const EXTERNAL_KEY: &str = "RemovableMediaOrExternalDevice";
const EJECTABLE_KEY: &str = "Ejectable";
/// `diskutil info -plist` 失敗時（例：路徑不是磁碟）原因在這個欄位
const ERROR_MESSAGE_KEY: &str = "ErrorMessage";
/// 退出成功後的提醒（視窗的側欄也顯示這句）
pub const EJECTED_NOTICE: &str = "已退出，可以拔掉 USB。";
const BUSY_HINT: &str = "請關掉正在使用 Kobo 上檔案的程式（例如開著 Kobo 資料夾的 Finder 視窗、預覽、停在 Kobo 資料夾的終端機）後再試一次；\
                         不會強制退出。";
const INTERRUPTED_HINT: &str =
    concat!("退出後 Kobo 會用目前的主檔開機；建議先重新讀取（", reload_how!(), "），照提示的步驟處理後再退出。");

/// `diskutil info -plist` 裡退出要看的欄位
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiskInfo {
    pub mount_point: Option<String>,
    pub external: bool,
    pub ejectable: bool,
}

/// 從 `diskutil info -plist` 的 XML 取出最上層的欄位；缺的欄位當成 false／沒有
pub fn parse_disk_info(plist: &str) -> DiskInfo {
    DiskInfo {
        mount_point: plist_string(plist, MOUNT_POINT_KEY),
        external: plist_value(plist, EXTERNAL_KEY) == Some("<true/>"),
        ejectable: plist_value(plist, EJECTABLE_KEY) == Some("<true/>"),
    }
}

fn plist_string(plist: &str, key: &str) -> Option<String> {
    plist_value(plist, key).and_then(|value| value.strip_prefix("<string>")?.strip_suffix("</string>").map(unescape))
}

/// `<key>名稱</key>` 後面的下一個元素（`<true/>`、`<string>…</string>`）
fn plist_value<'plist>(plist: &'plist str, key: &str) -> Option<&'plist str> {
    let marker = format!("<key>{key}</key>");
    let rest = plist.get(plist.find(&marker)? + marker.len()..)?.trim_start();
    let end =
        if rest.starts_with("<string>") { rest.find("</string>")? + "</string>".len() } else { rest.find('>')? + 1 };
    rest.get(..end)
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// 只有外接或可卸除、可退出、而且 `volume` 本身就是掛載點時才能退出；不能時回傳原因
pub fn check_ejectable(volume: &Path, info: &DiskInfo) -> Result<(), String> {
    let shown = volume.display();
    if info.mount_point.as_deref().map(Path::new) != Some(volume) {
        return Err(format!("{shown} 不是磁碟的掛載點，不退出。"));
    }
    if !info.external {
        return Err(format!("{shown} 在內建磁碟上（不是外接或可卸除的磁碟），不退出。"));
    }
    if !info.ejectable {
        return Err(format!("{shown} 是 macOS 標示為不能退出的磁碟，不退出。"));
    }
    Ok(())
}

fn is_staging(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(STAGING_SUFFIX))
}

/// 改寫書檔（`cover set --book-file`）的暫存檔在書檔旁：磁碟根目錄、非隱藏的資料夾（字型資料夾另外找）
/// 與 Google Drive 下載的書的資料夾，依路徑排序
fn book_leftovers(volume: &Path) -> Vec<PathBuf> {
    let fonts = Folder::Fonts.directory(volume);
    let top: Vec<PathBuf> = fs::read_dir(volume).map_or_default(|entries| {
        entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(HIDDEN_PREFIX)))
            .collect()
    });
    let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = top.into_iter().partition(|path| path.is_dir());
    let nested = folders.into_iter().filter(|folder| *folder != fonts).chain([volume.join(DRIVE_FOLDER)]);
    let mut found: Vec<PathBuf> = files
        .into_iter()
        .chain(nested.flat_map(|folder| walk_files(&folder)))
        .filter(|path| is_staging(path))
        .collect();
    found.sort();
    found
}

/// 換書封時的暫存檔在快取檔旁（`.kobo-images/<dir1>/<dir2>/`），依路徑排序
fn cover_leftovers(volume: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> =
        walk_files(&volume.join(COVERS_DIR)).into_iter().filter(|path| is_staging(path)).collect();
    found.sort();
    found
}

/// 上次寫入中斷留下的暫存檔：資料庫、設定檔、字型與螢幕保護程式資料夾、書封快取裡的，以及書檔旁的
pub fn interrupted_leftovers(volume: &Path) -> Vec<PathBuf> {
    let fixed = [DB_RELATIVE, CONF_RELATIVE].map(|relative| staging_path(&volume.join(relative)));
    let managed = [Folder::Fonts, Folder::Screensaver].into_iter().flat_map(|folder| {
        files_in(&folder.directory(volume)).into_iter().filter(|(name, _)| name.ends_with(STAGING_SUFFIX))
    });
    fixed
        .into_iter()
        .filter(|path| path.exists())
        .chain(managed.map(|(_, path)| path))
        .chain(cover_leftovers(volume))
        .chain(book_leftovers(volume))
        .collect()
}

/// 有中斷的暫存檔時的警告（相對於 `volume` 的路徑）
pub fn interrupted_lines(volume: &Path, leftovers: &[PathBuf]) -> Vec<String> {
    let mut lines = vec!["Kobo 上有上次寫入中斷留下的暫存檔：".to_owned()];
    lines.extend(leftovers.iter().map(|path| format!("  {}", path.strip_prefix(volume).unwrap_or(path).display())));
    lines.push(INTERRUPTED_HINT.to_owned());
    lines
}

/// 子行程的輸出（stdout、stderr 合在一起、去掉前後空白）；沒有輸出時寫結束碼
fn output_text(output: &Output) -> String {
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let trimmed = text.trim();
    if trimmed.is_empty() {
        format!("{DISKUTIL} 結束碼 {}", output.status.code().unwrap_or(-1))
    } else {
        trimmed.to_owned()
    }
}

fn diskutil(arguments: &[&str], volume: &Path) -> Outcome<Output> {
    Command::new(DISKUTIL)
        .args(arguments)
        .arg(volume)
        .output()
        .map_err(|error| Problem::Fatal(format!("無法執行 {DISKUTIL}：{error}")))
}

/// 確認可以退出後執行 `diskutil eject`，回傳 diskutil 的訊息。
/// 找不到 `volume`、diskutil 執行失敗或退出失敗是 `Fatal`；不是外接／可卸除磁碟的掛載點是 `Refused`
pub fn eject(volume: &Path) -> Outcome<String> {
    let shown = volume.display();
    if !volume.is_dir() {
        return Err(Problem::Fatal(format!("找不到 {shown}：Kobo 沒有連線（或已經退出）。")));
    }
    if !volume.join(KOBO_FOLDER).is_dir() {
        return Err(Problem::Refused(format!("{shown} 底下沒有 {KOBO_FOLDER} 資料夾，不是 Kobo，不退出。")));
    }
    let volume = fs::canonicalize(volume).map_err(|error| Problem::Fatal(format!("讀不到 {shown}：{error}")))?;
    let info = diskutil(&["info", "-plist"], &volume)?;
    let plist = String::from_utf8_lossy(&info.stdout);
    if !info.status.success() {
        let reason = plist_string(&plist, ERROR_MESSAGE_KEY).unwrap_or_else(|| output_text(&info));
        return Err(Problem::Refused(format!(
            "{shown} 不是外接或可卸除磁碟的掛載點（{DISKUTIL}：{reason}），不退出。"
        )));
    }
    check_ejectable(&volume, &parse_disk_info(&plist)).map_err(Problem::Refused)?;
    let ejected = diskutil(&["eject"], &volume)?;
    if !ejected.status.success() {
        return Err(Problem::Fatal(format!("退出 {shown} 失敗：{}\n{BUSY_HINT}", output_text(&ejected))));
    }
    Ok(output_text(&ejected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::database::EJECT_NOTICE;

    fn plist(entries: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n{entries}\n</dict>\n</plist>\n"
        )
    }

    const KOBO: &str = "\t<key>Ejectable</key>\n\t<true/>\n\t<key>EjectableOnly</key>\n\t<false/>\n\
                        \t<key>MountPoint</key>\n\t<string>/Volumes/KOBOeReader</string>\n\
                        \t<key>RemovableMediaOrExternalDevice</key>\n\t<true/>\n";

    #[test]
    fn reads_the_three_fields_and_ignores_similar_keys() {
        let info = parse_disk_info(&plist(KOBO));
        assert_eq!(
            info,
            DiskInfo { mount_point: Some("/Volumes/KOBOeReader".to_owned()), external: true, ejectable: true }
        );
        // 內建磁碟：EjectableOnly 為 true 也不算 Ejectable
        let internal = "<key>EjectableOnly</key><true/><key>Ejectable</key><false/>\
                        <key>MountPoint</key><string>/</string><key>RemovableMediaOrExternalDevice</key><false/>";
        assert_eq!(
            parse_disk_info(&plist(internal)),
            DiskInfo { mount_point: Some("/".to_owned()), external: false, ejectable: false }
        );
        assert_eq!(parse_disk_info(""), DiskInfo::default(), "沒有欄位");
        let escaped = "<key>MountPoint</key><string>/Volumes/A &amp; B</string>";
        assert_eq!(parse_disk_info(&plist(escaped)).mount_point.as_deref(), Some("/Volumes/A & B"));
        let failed = "<key>Error</key><true/><key>ErrorMessage</key><string>Could not find disk: /tmp</string>";
        assert_eq!(plist_string(&plist(failed), ERROR_MESSAGE_KEY).as_deref(), Some("Could not find disk: /tmp"));
    }

    #[test]
    fn only_an_external_ejectable_mount_point_is_ejected() {
        let volume = Path::new("/Volumes/KOBOeReader");
        let kobo = parse_disk_info(&plist(KOBO));
        assert_eq!(check_ejectable(volume, &kobo), Ok(()));
        let cases = [
            ("掛載點是上一層", DiskInfo { mount_point: Some("/".to_owned()), ..kobo.clone() }, "不是磁碟的掛載點"),
            ("沒有掛載點", DiskInfo { mount_point: None, ..kobo.clone() }, "不是磁碟的掛載點"),
            ("內建磁碟", DiskInfo { external: false, ..kobo.clone() }, "內建磁碟"),
            ("不能退出", DiskInfo { ejectable: false, ..kobo }, "不能退出"),
        ];
        for (name, info, reason) in cases {
            let result = check_ejectable(volume, &info);
            assert!(result.as_ref().is_err_and(|message| message.contains(reason)), "{name}：{result:?}");
        }
    }

    #[test]
    fn window_wording_names_only_the_button() {
        for text in [EJECT_STEP, INTERRUPTED_HINT, EJECT_NOTICE] {
            let shown = for_window(text);
            assert!(!shown.contains("mise run"), "{shown}");
            assert!(shown.contains("左下角的「"), "{shown}");
            assert!(text.contains("mise run kobo --"), "命令列照舊寫：{text}");
        }
        assert!(matches!(for_window("沒有提到退出"), Cow::Borrowed(_)));
    }

    #[test]
    fn refuses_a_folder_without_kobo_folder() {
        let folder = tempfile::tempdir().unwrap();
        let refused = eject(folder.path()).unwrap_err();
        assert!(matches!(refused, Problem::Refused(_)) && refused.message().contains(".kobo"), "{refused:?}");
    }

    #[test]
    fn finds_leftovers_of_the_database_managed_folders_and_books() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        assert!(interrupted_leftovers(root).is_empty(), "什麼都沒有");
        fs::create_dir_all(root.join(".kobo/screensaver")).unwrap();
        fs::create_dir_all(root.join("fonts")).unwrap();
        fs::write(root.join(".kobo/KoboReader.sqlite.kobo-writing"), b"").unwrap();
        fs::write(root.join("fonts/A.ttf.kobo-writing"), b"").unwrap();
        fs::write(root.join("fonts/A.ttf"), b"").unwrap();
        for folder in ["Books/小說", ".kobo/google_drive", ".kobo/iink"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        for book in
            ["Books/小說/書.epub.kobo-writing", ".kobo/google_drive/雲端.epub.kobo-writing", "根.epub.kobo-writing"]
        {
            fs::write(root.join(book), b"").unwrap();
        }
        fs::write(root.join("Books/小說/書.epub"), b"").unwrap();
        fs::write(root.join(".kobo/iink/不是書.kobo-writing"), b"").unwrap();
        fs::create_dir_all(root.join(".kobo/Kobo")).unwrap();
        fs::write(root.join(".kobo/Kobo/Kobo eReader.conf.kobo-writing"), b"").unwrap();
        fs::create_dir_all(root.join(".kobo-images/12/34")).unwrap();
        fs::write(root.join(".kobo-images/12/34/書 - N3_FULL.parsed.kobo-writing"), b"").unwrap();
        fs::write(root.join(".kobo-images/12/34/書 - N3_FULL.parsed"), b"").unwrap();
        let leftovers = interrupted_leftovers(root);
        let relative: Vec<_> = leftovers.iter().map(|path| path.strip_prefix(root).unwrap().to_owned()).collect();
        assert_eq!(
            relative,
            [
                ".kobo/KoboReader.sqlite.kobo-writing",
                ".kobo/Kobo/Kobo eReader.conf.kobo-writing",
                "fonts/A.ttf.kobo-writing",
                ".kobo-images/12/34/書 - N3_FULL.parsed.kobo-writing",
                ".kobo/google_drive/雲端.epub.kobo-writing",
                "Books/小說/書.epub.kobo-writing",
                "根.epub.kobo-writing",
            ]
            .map(PathBuf::from),
            "設定檔、書封快取、改寫書檔的暫存檔也要找到；韌體的隱藏資料夾不找"
        );
        let lines = interrupted_lines(root, &leftovers);
        assert_eq!(lines.get(1).map(String::as_str), Some("  .kobo/KoboReader.sqlite.kobo-writing"));
        assert!(lines.last().is_some_and(|line| line.contains("重新讀取")));
    }
}
