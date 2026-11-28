use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use super::keys::{KNOWN_KEYS, KeyKind, known_key};
use super::writing::{CONF_NAMING, ConfWriter, conf_plan_lines, only_lines_changed, plan_conf};
use super::*;
use crate::device::database::fault::FaultPoint;
use crate::device::database::staging_path;
use crate::device::info::local_text;

/// 合成的設定檔：Qt 跳脫、`@Variant`、`@ByteArray`、帶空白與 `\r` 的行、重複的鍵、跟白名單同名但在別的區段的鍵
const SAMPLE: &str = "[General]\n\
lastSyncTime=@Variant(\\0\\0\\0\\x10\\0%\\x8b\\xd3)\n\
[ApplicationPreferences]\n\
AIRPLANE_MODE=false\n\
secret\\x5bName=@ByteArray(abc\\0def)\n\
[PowerOptions]\n\
AutoOffMinutes=60\n\
AutoSleepMinutes = 15 \r\n\
ShowBookCover=true\n\
FullscreenCoverStretch=yes\n\
[Reading]\n\
readingFontFamily=\\x601d\\x6e90\\x5b8b\\x9ad4\n\
readingFontSize=22\n\
readingLeftMargin=3\n\
readingLeftMargin=3\n\
readingLineHeight=1.4\n\
showProgressBar=true\n\
[Other]\n\
readingFontSize=99\n\
; readingRightMargin=7\n\
#hash=1\n";

fn sample() -> Conf {
    Conf::parse(PathBuf::from("Kobo eReader.conf"), SAMPLE.as_bytes().to_vec())
}

fn request(key: &str, value: &str) -> (String, String) {
    (key.to_owned(), value.to_owned())
}

fn setting<'conf>(settings: &'conf [Setting], key: &str) -> &'conf Setting {
    settings.iter().find(|setting| setting.known.key == key).unwrap_or_else(|| panic!("沒有 {key}"))
}

#[test]
fn whitelist_keys_are_unique_and_known() {
    let names: BTreeSet<&str> = KNOWN_KEYS.iter().map(|known| known.key).collect();
    assert_eq!(names.len(), KNOWN_KEYS.len());
    let warned: Vec<&str> = KNOWN_KEYS.iter().filter(|known| known.warning.is_some()).map(|known| known.key).collect();
    assert_eq!(warned, ["AIRPLANE_MODE"]);
    assert_eq!(known_key("AIRPLANE_MODE").map(|known| known.key), Some("AIRPLANE_MODE"));
    // 預設值查不到就留空（畫面寫「未知」），不猜
    assert!(KNOWN_KEYS.iter().all(|known| known.default.is_none() && known.tooltip().contains("預設值：未知")));
}

#[test]
fn shows_only_whitelisted_keys_and_counts_the_rest() {
    let conf = sample();
    let settings = conf.settings();
    let keys: Vec<&str> = settings.iter().map(|setting| setting.known.key).collect();
    assert_eq!(
        keys,
        [
            "readingFontFamily",
            "readingFontSize",
            "readingLineHeight",
            "readingLeftMargin",
            "showProgressBar",
            "AutoSleepMinutes",
            "AutoOffMinutes",
            "ShowBookCover",
            "FullscreenCoverStretch",
            "AIRPLANE_MODE",
        ]
    );
    // lastSyncTime、secret\x5bName、[Other] 的 readingFontSize、#hash（Qt 只認 ; 開頭是註解）；註解不算
    assert_eq!(conf.hidden_count(), 4);
    let lines = listing_lines(&conf).join("\n");
    assert!(!lines.contains("secret") && !lines.contains("lastSyncTime") && !lines.contains("99"), "{lines}");
    assert!(lines.contains("另有 4 個設定不在清單裡"), "{lines}");
}

#[test]
fn reads_values_and_reasons() {
    let settings = sample().settings();
    for (key, expected) in [
        ("readingFontSize", Ok(Value::Number(22))),
        ("AutoSleepMinutes", Ok(Value::Number(15))),
        ("AIRPLANE_MODE", Ok(Value::Toggle(false))),
        ("readingLeftMargin", Err("檔案裡出現 2 次，不能改".to_owned())),
        ("readingLineHeight", Err("這一版只顯示、不能改".to_owned())),
        ("FullscreenCoverStretch", Err("目前的值不能改：要是 true 或 false，不是「yes」".to_owned())),
    ] {
        assert_eq!(setting(&settings, key).current, expected, "{key}");
    }
    assert_eq!(setting(&settings, "readingFontFamily").shown, "思源宋體");
}

#[test]
fn parses_values_by_kind() {
    for (kind, text, expected) in [
        (KeyKind::Toggle, "true", Ok(Value::Toggle(true))),
        (KeyKind::Toggle, "True", Err("要是 true 或 false，不是「True」")),
        (KeyKind::Number, "0", Ok(Value::Number(0))),
        (KeyKind::Number, "9999", Ok(Value::Number(9999))),
        (KeyKind::Number, "10000", Err("要是 0～9999 的整數，不是「10000」")),
        (KeyKind::Number, "+5", Err("要是 0～9999 的整數，不是「+5」")),
        (KeyKind::Number, "-1", Err("要是 0～9999 的整數，不是「-1」")),
        (KeyKind::Number, "", Err("要是 0～9999 的整數，不是「」")),
        (KeyKind::Text, "x", Err("這一版只顯示、不能改")),
    ] {
        assert_eq!(Value::parse(kind, text), expected.map_err(str::to_owned), "{kind:?} {text}");
    }
}

#[test]
fn value_ranges_skip_padding_bom_and_carriage_returns() {
    for (text, expected) in [
        ("[Reading]\nreadingFontSize=22\n", "22"),
        ("\u{feff}[Reading]\nreadingFontSize=22", "22"),
        ("[Reading]\r\nreadingFontSize = 22 \r\n", "22"),
        ("[Reading]\nreadingFontSize=\n", ""),
    ] {
        let conf = Conf::parse(PathBuf::new(), text.as_bytes().to_vec());
        let entry = conf.entries.iter().find(|entry| entry.key == "readingFontSize").expect(text);
        assert_eq!(entry.section, "Reading", "{text:?}");
        assert_eq!(&text.as_bytes()[entry.value.clone()], expected.as_bytes(), "{text:?}");
    }
}

#[test]
fn rewrites_only_the_changed_lines_byte_for_byte() {
    let conf = sample();
    let plan = plan_conf(
        &conf,
        &[request("AutoSleepMinutes", "5"), request("AIRPLANE_MODE", "true"), request("readingFontSize", "22")],
    )
    .unwrap();
    let expected = SAMPLE
        .replace("AutoSleepMinutes = 15 \r\n", "AutoSleepMinutes = 5 \r\n")
        .replace("AIRPLANE_MODE=false", "AIRPLANE_MODE=true");
    assert_eq!(String::from_utf8(plan.updated.clone()).unwrap(), expected);
    // 值相同的要求略過
    let keys: Vec<&str> = plan.changes.iter().map(|change| change.known.key).collect();
    assert_eq!(keys, ["AIRPLANE_MODE", "AutoSleepMinutes"]);
    assert_eq!(plan.warnings().len(), 1);
    let lines = conf_plan_lines(&plan, false);
    assert_eq!(lines[0], "  將改 [ApplicationPreferences] AIRPLANE_MODE（飛航模式）：false → true");
    assert!(lines.iter().any(|line| line.starts_with("  ⚠ ")), "{lines:?}");
}

#[test]
fn keeps_files_without_trailing_newline_or_with_bom() {
    for text in ["\u{feff}[Reading]\nreadingFontSize=22", "[Reading]\r\nreadingFontSize=22\r\n"] {
        let conf = Conf::parse(PathBuf::new(), text.as_bytes().to_vec());
        let plan = plan_conf(&conf, &[request("readingFontSize", "30")]).unwrap();
        assert_eq!(String::from_utf8(plan.updated).unwrap(), text.replace("=22", "=30"), "{text:?}");
    }
}

#[test]
fn refuses_requests_it_cannot_do_and_lists_all() {
    let problems = plan_conf(
        &sample(),
        &[
            request("readingRightMargin", "5"),
            request("secretName", "x"),
            request("readingLineHeight", "1.5"),
            request("readingLeftMargin", "4"),
            request("AutoOffMinutes", "abc"),
            request("AutoOffMinutes", "5"),
        ],
    )
    .unwrap_err();
    assert_eq!(
        problems,
        [
            "readingRightMargin：Kobo 的設定檔裡沒有這個鍵，不會新增",
            "secretName 不在可改的設定裡",
            "readingLineHeight：這一版只顯示、不能改",
            "readingLeftMargin：檔案裡出現 2 次，不能改",
            "AutoOffMinutes：要是 0～9999 的整數，不是「abc」",
            "AutoOffMinutes 重複指定",
        ]
    );
}

#[test]
fn line_check_catches_other_changes() {
    let changed = BTreeSet::from([1]);
    assert!(only_lines_changed(b"a\nb\nc", b"a\nB\nc", &changed));
    assert!(!only_lines_changed(b"a\nb\nc", b"a\nB\nC", &changed));
    assert!(!only_lines_changed(b"a\nb\nc", b"a\nb\nc\n", &changed));
}

struct Device {
    root: tempfile::TempDir,
}

impl Device {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("Kobo eReader.conf"), SAMPLE).unwrap();
        Self { root }
    }

    fn conf(&self) -> Conf {
        let path = self.root.path().join("Kobo eReader.conf");
        Conf::parse(path.clone(), fs::read(path).unwrap())
    }

    fn writer(&self, faults: Vec<FaultPoint>) -> ConfWriter {
        ConfWriter {
            backup_directory: self.root.path().join("backup"),
            now: "2026-11-25T05:00:00Z".parse().unwrap(),
            faults,
        }
    }

    fn backups(&self) -> Vec<PathBuf> {
        fs::read_dir(self.root.path().join("backup"))
            .map_or_else(|_| Vec::new(), |entries| entries.flatten().map(|entry| entry.path()).collect())
    }

    fn content(&self) -> String {
        fs::read_to_string(self.root.path().join("Kobo eReader.conf")).unwrap()
    }
}

#[test]
fn writes_with_private_backup() {
    let device = Device::new();
    let plan = plan_conf(&device.conf(), &[request("ShowBookCover", "false")]).unwrap();
    let backup = device.writer(Vec::new()).write(&plan).unwrap();
    assert_eq!(device.content(), SAMPLE.replace("ShowBookCover=true", "ShowBookCover=false"));
    assert_eq!(fs::read_to_string(&backup).unwrap(), SAMPLE);
    assert_eq!(fs::metadata(&backup).unwrap().permissions().mode() & 0o777, 0o600);
    let name = backup.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with(CONF_NAMING.prefix) && name.ends_with(CONF_NAMING.suffix), "{name}");
    assert!(!staging_path(&plan.path).exists());
}

#[test]
fn refuses_a_plan_that_touches_other_lines() {
    let device = Device::new();
    let mut plan = plan_conf(&device.conf(), &[request("ShowBookCover", "false")]).unwrap();
    plan.updated = SAMPLE
        .replace("ShowBookCover=true", "ShowBookCover=false")
        .replace("AutoOffMinutes=60", "AutoOffMinutes=1")
        .into_bytes();
    let problem = device.writer(Vec::new()).write(&plan).unwrap_err();
    assert!(problem.message().contains("改動超出要改的行"), "{problem}");
    assert_eq!(device.content(), SAMPLE);
    assert_eq!(device.backups(), Vec::<PathBuf>::new());
}

#[test]
fn refuses_when_changed_since_preview_or_interrupted() {
    let device = Device::new();
    let plan = plan_conf(&device.conf(), &[request("ShowBookCover", "false")]).unwrap();
    fs::write(&plan.path, SAMPLE.replace("AutoOffMinutes=60", "AutoOffMinutes=61")).unwrap();
    let problem = device.writer(Vec::new()).write(&plan).unwrap_err();
    assert_eq!(problem.exit_code(), 3, "{problem}");
    assert!(problem.message().contains("預覽之後"), "{problem}");
    fs::write(&plan.path, SAMPLE).unwrap();
    fs::write(staging_path(&plan.path), b"half").unwrap();
    let interrupted = device.writer(Vec::new()).write(&plan).unwrap_err();
    assert_eq!(interrupted.exit_code(), 3, "{interrupted}");
    assert!(interrupted.message().contains("上次寫入 Kobo 的設定檔時被中斷"), "{interrupted}");
    assert_eq!(device.content(), SAMPLE);
    assert_eq!(device.backups(), Vec::<PathBuf>::new());
}

#[test]
fn failures_leave_the_file_or_restore_it() {
    // （注入點, 結束碼）：rename 前失敗沒動到檔案、不留備份；rename 後失敗從備份還原；還原也失敗給手動步驟
    for (faults, code) in [
        (vec![FaultPoint::BeforeRename], 1),
        (vec![FaultPoint::AfterRename], 4),
        (vec![FaultPoint::Verify], 4),
        (vec![FaultPoint::Verify, FaultPoint::Restore], 5),
    ] {
        let device = Device::new();
        let plan = plan_conf(&device.conf(), &[request("ShowBookCover", "false")]).unwrap();
        let problem = device.writer(faults.clone()).write(&plan).unwrap_err();
        assert_eq!(problem.exit_code(), code, "{faults:?}：{problem}");
        if code == 5 {
            assert!(problem.message().contains("請手動還原"), "{problem}");
            assert_eq!(device.backups().len(), 1, "{faults:?}");
        } else {
            assert_eq!(device.content(), SAMPLE, "{faults:?}");
            assert_eq!(device.backups().len(), usize::from(code == 4), "{faults:?}");
        }
        assert!(!staging_path(&plan.path).exists(), "{faults:?}");
    }
}

#[test]
fn known_value_reads_only_whitelisted_keys() {
    let conf = Conf::parse(
        PathBuf::from("Kobo eReader.conf"),
        b"[ApplicationPreferences]\nCurrentLocale=zh-TW\nLastSyncTime=@Variant(\\0\\0\\0\\x10\\0%\\x8d\\x80\\x1I\\x97\\0\\x2)\nsecretName=x\n"
            .to_vec(),
    );
    assert_eq!(conf.known_value("CurrentLocale").as_deref(), Some("zh-TW"));
    assert!(conf.known_value("LastSyncTime").is_some_and(|raw| raw.starts_with("@Variant(")));
    assert_eq!(conf.known_value("secretName"), None, "白名單外的鍵讀不到");
    let shown = conf.settings().into_iter().find(|setting| setting.known.key == "LastSyncTime").unwrap().shown;
    assert_eq!(shown, local_text("2026-01-15T06:00:00Z".parse().unwrap()), "設定頁解開同步時間（本地時間，標出時差）");
}
