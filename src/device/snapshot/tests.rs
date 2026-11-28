//! 快照：一次連線一份、工具自己的寫入不換基準、以連線為單位輪替、暫存資料夾、權限與標籤。

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::Timestamp;
use tempfile::TempDir;

use super::store::{
    IDENTITY_FILE, OWN_WRITES_FILE, Saved, current_connection, list_snapshots, note_own_write, save, snapshot_files,
};
use super::*;
use crate::device::layout::WAL_SUFFIX;

const CONFIG: &str = ".kobo/Kobo/Kobo eReader.conf";
const OTHER_FILES: [&str; 4] =
    ["Books/書.epub", ".kobo/device.salt.conf", ".kobo/iink/conf.json", ".kobo/Kobo/._x.conf"];

fn time(minute: u32) -> Timestamp {
    format!("2026-11-28T02:{minute:02}:00Z").parse().unwrap()
}

/// 假 Kobo：資料庫、-wal、設定檔，加上不該進快照的書檔與韌體檔
fn volume() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    for (relative, content) in [
        (DB_RELATIVE.to_owned(), "db"),
        (format!("{DB_RELATIVE}{WAL_SUFFIX}"), "wal"),
        (CONFIG.to_owned(), "[Reading]"),
        (".kobo/affiliate.conf".to_owned(), "affiliate"),
    ]
    .into_iter()
    .chain(OTHER_FILES.iter().map(|relative| ((*relative).to_owned(), "other")))
    {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    root
}

fn database(volume: &TempDir) -> PathBuf {
    volume.path().join(DB_RELATIVE)
}

/// 每個檔案的內容與修改時間
fn state(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                files.insert(path.clone(), (fs::read(&path).unwrap(), modified));
            }
        }
    }
    files
}

/// 工具自己的寫入：寫入前認得這次連線、改資料庫（寫入會刪掉 -wal）、寫入後記下來
fn own_write(volume: &TempDir, directory: &Path, content: &str) {
    let connection = current_connection(directory, &database(volume));
    assert!(connection.is_some(), "寫入前應認得這次連線");
    fs::write(database(volume), content).unwrap();
    fs::remove_file(sidecar_wal(volume)).unwrap_or_default();
    note_own_write(&connection.unwrap(), &database(volume)).unwrap();
}

fn sidecar_wal(volume: &TempDir) -> PathBuf {
    volume.path().join(format!("{DB_RELATIVE}{WAL_SUFFIX}"))
}

fn names(directory: &Path) -> Vec<String> {
    list_snapshots(directory).iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

#[test]
fn copies_database_and_config_only_and_leaves_volume_untouched() {
    let volume = volume();
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("missing/snapshots");
    let before = state(volume.path());
    assert_eq!(save(volume.path(), &directory, time(0), 10).unwrap(), Saved::NewConnection);
    assert_eq!(state(volume.path()), before, "Kobo 上每個檔案的內容與修改時間都不變");
    let snapshot = list_snapshots(&directory).pop().unwrap();
    assert_eq!(
        snapshot_files(&snapshot),
        [
            ".kobo/Kobo/Kobo eReader.conf",
            ".kobo/KoboReader.sqlite",
            ".kobo/KoboReader.sqlite-wal",
            ".kobo/affiliate.conf"
        ]
    );
    assert_eq!(fs::read(snapshot.join(CONFIG)).unwrap(), b"[Reading]");
    assert!(snapshot.join(IDENTITY_FILE).is_file());
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&directory), 0o700, "設定檔可能含帳號資訊：只有本人");
    assert_eq!(mode(&snapshot.join(CONFIG)), 0o600);
    assert_eq!(save(volume.path(), &directory, time(1), 10).unwrap(), Saved::Unchanged);
    assert_eq!(list_snapshots(&directory).len(), 1);
}

#[test]
fn own_writes_in_the_same_connection_keep_the_baseline() {
    let volume = volume();
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("snapshots");
    save(volume.path(), &directory, time(0), 10).unwrap();
    // Kobo 拔掉用過再接上：資料庫在工具以外被改過 → 新的一次連線
    fs::write(database(&volume), "kobo used").unwrap();
    assert_eq!(save(volume.path(), &directory, time(10), 10).unwrap(), Saved::NewConnection);
    let connections = names(&directory);
    assert_eq!(connections.len(), 2);
    // 同一次連線內工具寫入兩次、每次寫完重讀：原地更新，資料夾名稱與基準（前一份）都不變
    for (index, content) in ["tool write 1", "tool write 2"].into_iter().enumerate() {
        own_write(&volume, &directory, content);
        assert_eq!(
            save(volume.path(), &directory, time(11 + u32::try_from(index).unwrap()), 10).unwrap(),
            Saved::Updated
        );
        assert_eq!(names(&directory), connections, "第 {index} 次寫入後");
    }
    let current = list_snapshots(&directory).pop().unwrap();
    assert_eq!(fs::read(current.join(DB_RELATIVE)).unwrap(), b"tool write 2", "這次連線的那份是最後的狀態");
    assert_eq!(fs::read_to_string(current.join(OWN_WRITES_FILE)).unwrap().lines().count(), 2);
    let previous = list_snapshots(&directory).first().cloned().unwrap();
    assert_eq!(fs::read(previous.join(DB_RELATIVE)).unwrap(), b"db", "上次連線的那份不變");
    // 只有設定檔不同（例：工具改了 Kobo eReader.conf）也是同一次連線
    fs::write(volume.path().join(CONFIG), "[Reading]\nchanged").unwrap();
    assert_eq!(save(volume.path(), &directory, time(20), 10).unwrap(), Saved::Updated);
    assert_eq!(names(&directory), connections);
    // 下次接上前 Kobo 又用過
    fs::write(database(&volume), "kobo used again").unwrap();
    assert_eq!(save(volume.path(), &directory, time(30), 10).unwrap(), Saved::NewConnection);
    assert_eq!(list_snapshots(&directory).len(), 3);
}

#[test]
fn write_without_a_current_snapshot_does_not_touch_the_previous_connection() {
    let volume = volume();
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("snapshots");
    save(volume.path(), &directory, time(0), 10).unwrap();
    // 這次接上沒存到快照（例如當時磁碟滿），Kobo 上的資料庫已經跟最新一份不同：寫入不能記到上次連線那份
    fs::write(database(&volume), "kobo used").unwrap();
    assert_eq!(current_connection(&directory, &database(&volume)), None);
}

#[test]
fn rotation_counts_connections_not_writes() {
    let volume = volume();
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("snapshots");
    let mut seen = Vec::new();
    for (minute, content) in [(0, "first"), (10, "second"), (20, "third")] {
        fs::write(database(&volume), content).unwrap();
        save(volume.path(), &directory, time(minute), 2).unwrap();
        for name in names(&directory) {
            if !seen.contains(&name) {
                seen.push(name);
            }
        }
    }
    let kept = names(&directory);
    assert_eq!(kept, seen[1..], "第三次連線時刪掉最舊的");
    // 這次連線內寫入很多次：上次連線那份不會被輪掉
    for index in 0..5 {
        own_write(&volume, &directory, &format!("write {index}"));
        save(volume.path(), &directory, time(21 + index), 2).unwrap();
    }
    assert_eq!(names(&directory), kept);
}

#[test]
fn connections_in_the_same_second_stay_in_order_after_pruning() {
    let volume = volume();
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("snapshots");
    let mut created = Vec::new();
    for content in ["a", "b", "c", "d"] {
        fs::write(database(&volume), content).unwrap();
        save(volume.path(), &directory, time(0), 2).unwrap();
        for name in names(&directory) {
            if !created.contains(&name) {
                created.push(name);
            }
        }
    }
    assert_eq!(created.len(), 4, "每次都是新的名稱：{created:?}");
    assert_eq!(names(&directory), created[2..], "留下的是最後兩次連線");
    let newest = list_snapshots(&directory).pop().unwrap();
    assert_eq!(fs::read(newest.join(DB_RELATIVE)).unwrap(), b"d");
}

#[test]
fn leftover_staging_folders_are_removed() {
    let volume = volume();
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("snapshots");
    fs::create_dir_all(directory.join(".partial-abc/.kobo")).unwrap();
    fs::create_dir_all(directory.join("我自己的資料夾")).unwrap();
    save(volume.path(), &directory, time(0), 10).unwrap();
    assert!(!directory.join(".partial-abc").exists());
    assert!(directory.join("我自己的資料夾").exists(), "名稱不符的資料夾不動");
    assert_eq!(list_snapshots(&directory).len(), 1);
}

#[test]
fn empty_wal_counts_as_no_wal() {
    let volume = volume();
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("snapshots");
    fs::write(sidecar_wal(&volume), "").unwrap();
    save(volume.path(), &directory, time(0), 10).unwrap();
    // 清理刪掉空的 -wal（不經 write_database）：同一次連線，原地更新
    fs::remove_file(sidecar_wal(&volume)).unwrap();
    assert_eq!(save(volume.path(), &directory, time(1), 10).unwrap(), Saved::Updated);
    assert_eq!(list_snapshots(&directory).len(), 1);
    // 有交易的 -wal（不短於檔頭）照樣算進身分
    fs::write(sidecar_wal(&volume), [0_u8; 64]).unwrap();
    assert_eq!(save(volume.path(), &directory, time(2), 10).unwrap(), Saved::NewConnection);
}

/// 最新一份的 identity 與 own-writes 的權限
fn record_modes(directory: &Path) -> (u32, u32) {
    let snapshot = list_snapshots(directory).pop().unwrap();
    let mode = |name: &str| fs::metadata(snapshot.join(name)).unwrap().permissions().mode() & 0o777;
    (mode(IDENTITY_FILE), mode(OWN_WRITES_FILE))
}

#[test]
fn tool_records_are_private() {
    let volume = volume();
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join("snapshots");
    save(volume.path(), &directory, time(0), 10).unwrap();
    own_write(&volume, &directory, "tool write");
    assert_eq!(record_modes(&directory), (0o600, 0o600));
    save(volume.path(), &directory, time(1), 10).unwrap();
    assert_eq!(record_modes(&directory), (0o600, 0o600), "原地更新後也是");
}

#[test]
fn each_device_has_its_own_folder() {
    for (serial, expected) in [
        (Some("N9990AB000042"), "N9990AB000042"),
        (Some("../x/y"), "xy"),
        (Some("  "), "unknown-device"),
        (None, "unknown-device"),
    ] {
        assert_eq!(device_folder(serial), expected, "{serial:?}");
    }
}

#[test]
fn kept_count_and_labels() {
    assert_eq!(parse_kept(None), Ok(DEFAULT_SNAPSHOTS_KEPT));
    assert_eq!(parse_kept(Some(" 3 ")), Ok(3));
    for bad in ["0", "-1", "abc", ""] {
        assert!(parse_kept(Some(bad)).is_err_and(|reason| reason.contains(SNAPSHOTS_KEPT_VARIABLE)), "{bad}");
    }
    assert_eq!(snapshot_label(Path::new("/x/20261124-101500")), "2026-11-24 10:15");
    assert_eq!(snapshot_label(Path::new("/x/20261124-101500-2")), "2026-11-24 10:15 #2");
}
