//! 螢幕保護程式圖片改檔名：只改 `.kobo/screensaver/` 第一層的檔名，副檔名保留（CLI 的 `screensaver rename` 與視窗共用）。
//!
//! - 不合法：空的、`/ \ : * ? " < > |`、控制字元、結尾是句點或空白、開頭是句點（會變成隱藏檔，`._` 也是）、
//!   超過 255 個 UTF-16 單位（FAT 長檔名的上限）。
//! - 同名（不分大小寫，FAT 不分）就拒絕；只改大小寫（`a.png` → `A.png`）要成立：先改成暫存名稱
//!   （`<舊名>.kobo-renaming`）再改成新名稱，大小寫不分的檔案系統上直接改名可能什麼都沒變。暫存名稱刻意不用
//!   `.kobo-writing`：那種會被當成中斷的暫存檔刪掉，這裡的是圖片本身；中斷時清單會提示改回原名。
//! - 改之前重新確認：Kobo 沒有重新連線（裝置編號跟預覽時相同）、檔案還在而且大小沒變、新名稱還是沒人用。
//! - 旁邊的 `._<舊名>`（macOS 的附屬檔）一起改成 `._<新名>`；FAT 上 macOS 可能已經跟著改掉，那就不用再改。

use std::fs;
use std::path::{Path, PathBuf};

use super::{Folder, appledouble_of, files_in, scan};
use crate::device::layout::{database_path, posix_stem, posix_suffix, sidecar};
use crate::maintenance::volume_device;
use crate::problem::{Outcome, Problem};

const ILLEGAL_CHARACTERS: [char; 9] = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
const MAX_NAME_UNITS: usize = 255;
const UNCHANGED: &str = "Kobo 上的檔案沒有變更。";
/// 只改大小寫時的暫存名稱（`<舊名>.kobo-renaming`）
pub const RENAMING_SUFFIX: &str = ".kobo-renaming";

/// 改名計畫：`to` 是含副檔名的新檔名
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePlan {
    pub folder: Folder,
    pub from: String,
    pub to: String,
    pub source: PathBuf,
    pub target: PathBuf,
    /// 只改大小寫
    pub case_only: bool,
    /// 預覽時的檔案大小與 Kobo 磁碟的裝置編號，改之前要相同
    size: u64,
    volume_device: Option<u64>,
}

/// 新名稱（不含副檔名）不合法的原因
pub fn name_problem(stem: &str) -> Option<String> {
    if stem.trim().is_empty() {
        return Some("新名稱是空的".to_owned());
    }
    if let Some(illegal) = stem.chars().find(|character| ILLEGAL_CHARACTERS.contains(character)) {
        return Some(format!("新名稱不能有「{illegal}」（不能用 / \\ : * ? \" < > |）"));
    }
    if stem.chars().any(char::is_control) {
        return Some("新名稱不能有控制字元（換行、Tab 等）".to_owned());
    }
    if stem.starts_with('.') {
        return Some("新名稱不能以句點開頭（會變成隱藏檔）".to_owned());
    }
    if stem.ends_with('.') || stem.ends_with(' ') {
        return Some("新名稱不能以句點或空白結尾".to_owned());
    }
    None
}

/// 使用者輸入的新名稱：帶了原本的副檔名（不分大小寫）就去掉，再接上原本的副檔名
fn full_name(input: &str, suffix: &str) -> String {
    let lower = input.to_lowercase();
    let stem = if !suffix.is_empty() && lower.ends_with(&suffix.to_lowercase()) {
        input.get(..input.len() - suffix.len()).unwrap_or(input)
    } else {
        input
    };
    format!("{stem}{suffix}")
}

fn same_ignoring_case(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// 資料夾裡跟 name 只差大小寫的其他檔案（不含 except）
fn clash(directory: &Path, name: &str, except: &str) -> Option<String> {
    files_in(directory)
        .into_iter()
        .map(|(existing, _)| existing)
        .find(|existing| existing != except && same_ignoring_case(existing, name))
}

/// 算出改名計畫。找不到檔案、名稱不合法、沒有變是一般錯誤；跟別的檔案同名（不分大小寫）拒絕（exit 3）
pub fn plan_rename(volume: &Path, folder: Folder, from: &str, input: &str) -> Outcome<RenamePlan> {
    database_path(volume)?;
    if folder != Folder::Screensaver {
        return Err(Problem::Usage("只有螢幕保護程式圖片可以改檔名".to_owned()));
    }
    let listing = scan(volume, folder);
    let entry = listing
        .entries
        .iter()
        .find(|entry| entry.name == from)
        .or_else(|| listing.entries.iter().find(|entry| same_ignoring_case(&entry.name, from)))
        .ok_or_else(|| {
            Problem::Fatal(format!("{}/ 裡沒有 {from}（`kobo screensaver list` 列出有哪些檔案）", folder.relative()))
        })?;
    let suffix = posix_suffix(&entry.name);
    let to = full_name(input.trim_end_matches(['\n', '\r']), suffix);
    let stem = posix_stem(&to);
    if let Some(problem) = name_problem(stem) {
        return Err(Problem::Fatal(format!("{problem}：{to}")));
    }
    if to.encode_utf16().count() > MAX_NAME_UNITS {
        return Err(Problem::Fatal(format!("新名稱太長（FAT 的檔名最多 {MAX_NAME_UNITS} 個字元）")));
    }
    if to == entry.name {
        return Err(Problem::Fatal(format!("新名稱跟原本的一樣：{to}")));
    }
    let directory = folder.directory(volume);
    if let Some(existing) = clash(&directory, &to, &entry.name) {
        return Err(Problem::Refused(format!(
            "{}/ 已經有 {existing}（Kobo 的檔案系統不分大小寫，算同名），不改名。",
            folder.relative()
        )));
    }
    Ok(RenamePlan {
        folder,
        case_only: same_ignoring_case(&entry.name, &to),
        from: entry.name.clone(),
        source: entry.path.clone(),
        target: directory.join(&to),
        to,
        size: entry.size,
        volume_device: volume_device(volume),
    })
}

pub fn rename_lines(plan: &RenamePlan, apply: bool) -> Vec<String> {
    let mut lines = vec![format!(
        "{} {}/{} → {}",
        if apply { "已改名" } else { "將改名" },
        plan.folder.relative(),
        plan.from,
        plan.to
    )];
    if plan.case_only {
        lines.push("  只改大小寫：先改成暫存名稱再改成新名稱（Kobo 的檔案系統不分大小寫）".to_owned());
    }
    lines
}

fn refused(reason: &str) -> Problem {
    Problem::Refused(format!("拒絕改名：{reason}。{UNCHANGED}"))
}

/// 改名前重新確認：沒有重新連線、檔案還在且大小沒變、新名稱沒人用
fn recheck(volume: &Path, plan: &RenamePlan) -> Outcome {
    if plan.volume_device.is_none() || volume_device(volume) != plan.volume_device {
        return Err(refused("Kobo 在預覽之後重新連線過，請重新讀取後再試"));
    }
    let size = fs::metadata(&plan.source).map(|metadata| metadata.len());
    let directory = plan.folder.directory(volume);
    let present = files_in(&directory).iter().any(|(name, _)| *name == plan.from);
    if !present || size.ok() != Some(plan.size) {
        return Err(refused(&format!("預覽之後 {} 不見了或被改過，請重新讀取後再試", plan.from)));
    }
    if let Some(existing) = clash(&directory, &plan.to, &plan.from) {
        return Err(refused(&format!("預覽之後出現了同名的 {existing}")));
    }
    Ok(())
}

/// 檔案系統上有這個名稱（含壞掉的符號連結）
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn rename(from: &Path, to: &Path) -> Result<(), String> {
    fs::rename(from, to).map_err(|error| format!("{} → {}：{error}", from.display(), to.display()))
}

/// 依計畫改名；回傳過程中的說明（例：`._` 檔一起改了）
pub fn apply_rename(volume: &Path, plan: &RenamePlan) -> Outcome<Vec<String>> {
    recheck(volume, plan)?;
    // rename 會直接取代既有的目標；清單字串比對會漏掉 Unicode 組合形式不同、檔案系統卻當成同名的情況，
    // 所以再問一次檔案系統（只改大小寫時新名稱本來就指到同一個檔案，跳過）
    if !plan.case_only && exists(&plan.target) {
        return Err(refused(&format!("{} 已經有同名的檔案", plan.to)));
    }
    let appledouble = appledouble_of(&plan.source);
    let had_appledouble = appledouble.is_file();
    if plan.case_only {
        let temporary = sidecar(&plan.source, RENAMING_SUFFIX);
        if exists(&temporary) {
            return Err(refused(&format!(
                "暫存名稱 {} 已經有檔案（上次改名中斷？請先把它改回原名）",
                temporary.file_name().unwrap_or_default().to_string_lossy()
            )));
        }
        rename(&plan.source, &temporary)
            .map_err(|reason| Problem::Fatal(format!("改名失敗：{reason}。{UNCHANGED}")))?;
        if let Err(reason) = rename(&temporary, &plan.target) {
            return Err(match rename(&temporary, &plan.source) {
                Ok(()) => Problem::Restored(format!("改名失敗：{reason}。已改回原本的名稱。")),
                Err(again) => Problem::RestoreFailed(format!(
                    "改名失敗：{reason}。改回原本的名稱也失敗：{again}\n檔案現在叫 {}，請手動改回 {}。",
                    temporary.display(),
                    plan.from
                )),
            });
        }
    } else {
        rename(&plan.source, &plan.target)
            .map_err(|reason| Problem::Fatal(format!("改名失敗：{reason}。{UNCHANGED}")))?;
    }
    let mut messages = Vec::new();
    let new_appledouble = appledouble_of(&plan.target);
    // FAT 上 macOS 會讓 `._` 檔跟著主檔；還在舊名稱時自己改
    if had_appledouble && appledouble.is_file() && !new_appledouble.exists() {
        match rename(&appledouble, &new_appledouble) {
            Ok(()) => messages.push(format!("附屬檔 ._{} 一起改名", plan.from)),
            Err(reason) => {
                messages.push(format!("圖片已改名，但附屬檔 ._{} 改名失敗（可以刪掉）：{reason}", plan.from));
            }
        }
    }
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kobo_with(names: &[&str]) -> tempfile::TempDir {
        let volume = tempfile::tempdir().unwrap();
        let directory = Folder::Screensaver.directory(volume.path());
        fs::create_dir_all(&directory).unwrap();
        fs::write(volume.path().join(".kobo/KoboReader.sqlite"), b"").unwrap();
        for name in names {
            fs::write(directory.join(name), name.as_bytes()).unwrap();
        }
        volume
    }

    fn names(volume: &Path) -> Vec<String> {
        let mut found: Vec<String> =
            files_in(&Folder::Screensaver.directory(volume)).into_iter().map(|(name, _)| name).collect();
        found.sort();
        found
    }

    #[test]
    fn illegal_names_are_explained() {
        for (stem, needle) in [
            ("", "空的"),
            ("  ", "空的"),
            ("a/b", "「/」"),
            ("a:b", "「:」"),
            ("a|b", "「|」"),
            ("a\"b", "「\"」"),
            ("a\tb", "控制字元"),
            (".hidden", "句點開頭"),
            ("._a", "句點開頭"),
            ("end.", "結尾"),
            ("end ", "結尾"),
        ] {
            let problem = name_problem(stem).unwrap_or_default();
            assert!(problem.contains(needle), "{stem:?}：{problem}");
        }
        assert_eq!(name_problem("夜空 2"), None);
    }

    #[test]
    fn extension_is_kept() {
        assert_eq!(full_name("新名字", ".png"), "新名字.png");
        assert_eq!(full_name("新名字.PNG", ".png"), "新名字.png", "帶了同樣的副檔名就去掉");
        assert_eq!(full_name("a.jpg", ".png"), "a.jpg.png", "不同的副檔名當成名稱的一部分");
    }

    #[test]
    fn rename_moves_file_and_appledouble() {
        let volume = kobo_with(&["夜空.png", "._夜空.png"]);
        let plan = plan_rename(volume.path(), Folder::Screensaver, "夜空.png", "星空").unwrap();
        assert_eq!(plan.to, "星空.png");
        assert!(!plan.case_only);
        assert_eq!(rename_lines(&plan, false), ["將改名 .kobo/screensaver/夜空.png → 星空.png"]);
        let messages = apply_rename(volume.path(), &plan).unwrap();
        assert_eq!(names(volume.path()), ["._星空.png", "星空.png"]);
        assert_eq!(messages, ["附屬檔 ._夜空.png 一起改名"]);
        assert_eq!(
            fs::read(Folder::Screensaver.directory(volume.path()).join("星空.png")).unwrap(),
            b"\xe5\xa4\x9c\xe7\xa9\xba.png"
        );
    }

    #[test]
    fn case_only_rename_works() {
        let volume = kobo_with(&["night.png"]);
        let plan = plan_rename(volume.path(), Folder::Screensaver, "night.png", "Night").unwrap();
        assert!(plan.case_only);
        apply_rename(volume.path(), &plan).unwrap();
        assert_eq!(names(volume.path()), ["Night.png"]);
    }

    #[test]
    fn existing_target_is_never_replaced() {
        let volume = kobo_with(&["a.png", "b.png"]);
        let directory = Folder::Screensaver.directory(volume.path());
        let mut plan = plan_rename(volume.path(), Folder::Screensaver, "a.png", "c").unwrap();
        // 清單比對沒抓到的同名（例：Unicode 組合形式不同）：直接把目標換成既有的檔案
        plan.target = directory.join("b.png");
        let problem = apply_rename(volume.path(), &plan).unwrap_err();
        assert!(matches!(problem, Problem::Refused(_)) && problem.message().contains("同名"), "{problem:?}");
        assert_eq!(fs::read(directory.join("a.png")).unwrap(), b"a.png");
        assert_eq!(fs::read(directory.join("b.png")).unwrap(), b"b.png");
        assert_eq!(names(volume.path()), ["a.png", "b.png"]);
    }

    #[test]
    fn occupied_temporary_name_is_refused() {
        let volume = kobo_with(&["night.png", "night.png.kobo-renaming"]);
        let plan = plan_rename(volume.path(), Folder::Screensaver, "night.png", "NIGHT").unwrap();
        let problem = apply_rename(volume.path(), &plan).unwrap_err();
        assert!(matches!(problem, Problem::Refused(_)) && problem.message().contains("暫存名稱"), "{problem:?}");
        assert_eq!(names(volume.path()), ["night.png", "night.png.kobo-renaming"]);
    }

    #[test]
    fn interrupted_case_rename_is_listed_not_deleted() {
        let volume = kobo_with(&["night.png.kobo-renaming", "._night.png.kobo-renaming"]);
        let listing = scan(volume.path(), Folder::Screensaver);
        assert!(
            listing.notes().iter().any(|note| note.contains("night.png.kobo-renaming 就是 night.png")),
            "{:?}",
            listing.notes()
        );
        assert!(listing.leftovers.is_empty(), "不當成會被刪掉的暫存檔");
        assert_eq!(listing.interrupted_renames, ["night.png.kobo-renaming"], "._ 附屬檔不另外提示");
    }

    #[test]
    fn clashes_and_no_change_are_refused() {
        let volume = kobo_with(&["a.png", "B.PNG"]);
        let clash = plan_rename(volume.path(), Folder::Screensaver, "a.png", "b").unwrap_err();
        assert!(matches!(clash, Problem::Refused(_)) && clash.message().contains("B.PNG"), "{clash:?}");
        let same = plan_rename(volume.path(), Folder::Screensaver, "a.png", "a.png").unwrap_err();
        assert!(same.message().contains("一樣"), "{same:?}");
        let fonts = plan_rename(volume.path(), Folder::Fonts, "a.png", "c").unwrap_err();
        assert!(matches!(fonts, Problem::Usage(_)), "{fonts:?}");
        let illegal = plan_rename(volume.path(), Folder::Screensaver, "a.png", "c?").unwrap_err();
        assert!(illegal.message().contains("「?」"), "{illegal:?}");
        let long = plan_rename(volume.path(), Folder::Screensaver, "a.png", &"長".repeat(260)).unwrap_err();
        assert!(long.message().contains("太長"), "{long:?}");
    }

    #[test]
    fn changes_after_preview_are_refused() {
        let volume = kobo_with(&["a.png"]);
        let directory = Folder::Screensaver.directory(volume.path());
        let plan = plan_rename(volume.path(), Folder::Screensaver, "a.png", "c").unwrap();
        fs::write(directory.join("a.png"), b"changed content").unwrap();
        let changed = apply_rename(volume.path(), &plan).unwrap_err();
        assert!(matches!(changed, Problem::Refused(_)) && changed.message().contains("被改過"), "{changed:?}");

        let clashing = plan_rename(volume.path(), Folder::Screensaver, "a.png", "c").unwrap();
        fs::write(directory.join("C.png"), b"x").unwrap();
        let clash = apply_rename(volume.path(), &clashing).unwrap_err();
        assert!(matches!(clash, Problem::Refused(_)) && clash.message().contains("C.png"), "{clash:?}");
        assert_eq!(names(volume.path()), ["C.png", "a.png"], "都沒動");

        let mut remounted = plan_rename(volume.path(), Folder::Screensaver, "a.png", "d").unwrap();
        remounted.volume_device = remounted.volume_device.map(|device| device.wrapping_add(1));
        let refused = apply_rename(volume.path(), &remounted).unwrap_err();
        assert!(refused.message().contains("重新連線"), "{refused:?}");
    }
}
