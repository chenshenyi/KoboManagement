//! 總覽的「裝置」卡片：機型、韌體、序號末 4 碼、容量、書數、書櫃數、資料庫大小與修改時間、語系、飛航模式、最後同步時間。全部唯讀。
//!
//! - `.kobo/version` 是一行逗號分隔：第 1 欄序號、第 3 欄韌體版本（2026-11-25 看過真機快照，韌體 4.38）。
//!   型號代碼取最後一欄最後一段（`…000000000383` → 383），讀不到時用序號開頭 4 碼：只有真機佐證過的（383／N778
//!   Kobo Sage）顯示名稱，其他只顯示代碼，序號開頭查得到常見說法時附註「可能是 …」。
//! - 設定檔的鍵經「裝置設定」的白名單讀（`conf::keys`）：語系 `CurrentLocale`、飛航模式 `AIRPLANE_MODE`、
//!   最後同步時間 `LastSyncTime`。`LastSyncTime` 是 Qt 存的 `@Variant(...)`：`QDataStream`（Qt 4 格式）的 `QDateTime`，
//!   解得開就顯示，解不開寫「讀不出」。

use std::fs;
use std::path::Path;

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

use crate::device::conf::read_conf;
use crate::device::layout::{DB_RELATIVE, relative_path};
use crate::device::library::Library;
use crate::device::report::{DiskUsage, format_size, is_sideloaded, live_shelves};

const VERSION_RELATIVE: &str = ".kobo/version";
const MODEL_CODE_CHARS: usize = 4;
const SERIAL_TAIL_CHARS: usize = 4;
const DRIVE_FOLDER: &str = ".kobo/google_drive/";
const LOCALE_KEY: &str = "CurrentLocale";
const AIRPLANE_KEY: &str = "AIRPLANE_MODE";
pub const LAST_SYNC_KEY: &str = "LastSyncTime";
const SHOWN_FORMAT: &str = "%Y-%m-%d %H:%M";
const UNKNOWN: &str = "讀不出";

/// 有佐證的機型：2026-11-25 真機快照的型號代碼 383（序號開頭 N778）是 Kobo Sage。只有這台直接顯示名稱
const VERIFIED_PRODUCT: (&str, &str) = ("383", "Kobo Sage");
const VERIFIED_SERIAL_PREFIX: &str = "N778";

/// 沒有佐證、只是常見說法的對照（序號開頭 4 碼 → 名稱）：只附註「可能是 …」
const UNVERIFIED_MODELS: [(&str, &str); 11] = [
    ("N249", "Kobo Clara HD"),
    ("N306", "Kobo Nia"),
    ("N365", "Kobo Clara BW"),
    ("N367", "Kobo Clara Colour"),
    ("N418", "Kobo Libra 2"),
    ("N428", "Kobo Libra Colour"),
    ("N506", "Kobo Clara 2E"),
    ("N604", "Kobo Elipsa"),
    ("N605", "Kobo Elipsa 2E"),
    ("N782", "Kobo Forma"),
    ("N873", "Kobo Libra H2O"),
];

/// `.kobo/version` 的內容
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub serial: String,
    pub firmware: String,
    /// 型號代碼：最後一欄（`00000000-0000-0000-0000-000000000383`）最後一段去掉開頭的 0（`383`）
    pub product: Option<String>,
}

pub fn parse_version(text: &str) -> Option<Version> {
    let fields: Vec<&str> = text.trim().split(',').map(str::trim).collect();
    let serial = fields.first().filter(|serial| !serial.is_empty())?;
    let product = fields
        .get(5)
        .and_then(|last| last.rsplit('-').next())
        .map(|digits| digits.trim_start_matches('0'))
        .filter(|digits| !digits.is_empty() && digits.chars().all(|character| character.is_ascii_alphanumeric()))
        .map(str::to_owned);
    Some(Version {
        serial: (*serial).to_owned(),
        firmware: fields.get(2).copied().unwrap_or_default().to_owned(),
        product,
    })
}

/// 型號代碼取 `.kobo/version` 最後一欄（讀不到時用序號開頭 4 碼）。有佐證的寫名稱「Kobo Sage（型號代碼 383）」；
/// 其他只寫「型號代碼 …」，序號開頭查得到常見說法時附註「可能是 …」
pub fn model_label(version: &Version) -> String {
    let prefix: String = version.serial.chars().take(MODEL_CODE_CHARS).collect();
    let code = version.product.clone().unwrap_or_else(|| prefix.clone());
    let verified = version
        .product
        .as_ref()
        .map_or_else(|| prefix == VERIFIED_SERIAL_PREFIX, |product| product == VERIFIED_PRODUCT.0);
    if verified {
        return format!("{}（型號代碼 {code}）", VERIFIED_PRODUCT.1);
    }
    UNVERIFIED_MODELS
        .iter()
        .find(|(serial, _)| *serial == prefix)
        .map_or_else(|| format!("型號代碼 {code}"), |(_, guess)| format!("型號代碼 {code}（可能是 {guess}）"))
}

/// 只顯示末 4 碼
pub fn serial_tail(serial: &str) -> String {
    let characters: Vec<char> = serial.chars().collect();
    let tail: String = characters.iter().skip(characters.len().saturating_sub(SERIAL_TAIL_CHARS)).collect();
    format!("…{tail}")
}

/// Qt 設定檔的 `@Variant(...)`／`@ByteArray(...)` 跳脫還原成位元組（`\0`、`\xHH`、`\n` 等；其他字元是它自己的位元組）
fn qt_bytes(escaped: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut characters = escaped.chars().peekable();
    while let Some(character) = characters.next() {
        let byte = match character {
            '\\' => match characters.next() {
                Some('x') => {
                    let mut value: u32 = 0;
                    while let Some(digit) = characters.peek().and_then(|next| next.to_digit(16)) {
                        value = value.saturating_mul(16).saturating_add(digit);
                        characters.next();
                    }
                    u8::try_from(value).map_err(|error| format!("\\x 超過一個位元組：{error}"))?
                }
                Some('0') => 0,
                Some('a') => 0x07,
                Some('b') => 0x08,
                Some('t') => b'\t',
                Some('n') => b'\n',
                Some('v') => 0x0b,
                Some('f') => 0x0c,
                Some('r') => b'\r',
                Some(other) => u8::try_from(u32::from(other)).map_err(|error| error.to_string())?,
                None => return Err("跳脫字元不完整".to_owned()),
            },
            other => u8::try_from(u32::from(other)).map_err(|error| format!("不是單一位元組的字元：{error}"))?,
        };
        bytes.push(byte);
    }
    Ok(bytes)
}

/// `QDateTime` 的時間怎麼解讀
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTime {
    /// 存的是 UTC
    Utc(Timestamp),
    /// 存的是裝置當地時間（沒有時區）
    Local(DateTime),
}

const VARIANT_PREFIX: &str = "@Variant(";
const VARIANT_SUFFIX: &str = ")";
const QDATETIME_TYPE: u32 = 16;
/// Qt 4 格式的 `timeSpec`：2 是 UTC，-1、0、1 是當地時間
const SPEC_UTC: u8 = 2;
/// 1970-01-01 的儒略日
const UNIX_EPOCH_JULIAN_DAY: i64 = 2_440_588;
const MILLISECONDS_PER_SECOND: i64 = 1000;

fn take<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], String> {
    bytes.get(at..at + N).and_then(|slice| slice.try_into().ok()).ok_or_else(|| "資料長度不夠".to_owned())
}

/// 解 `@Variant(...)` 裡的 `QDateTime`（`QSettings` 用 Qt 4.0 的串流格式，沒有「是否為空」那個位元組）：
/// quint32 型別（16）、quint32 儒略日、quint32 當天的毫秒、qint8 時間基準
pub fn decode_sync_time(raw: &str) -> Result<SyncTime, String> {
    let escaped = raw
        .strip_prefix(VARIANT_PREFIX)
        .and_then(|rest| rest.strip_suffix(VARIANT_SUFFIX))
        .ok_or("不是 @Variant(...)")?;
    let bytes = qt_bytes(escaped)?;
    if u32::from_be_bytes(take(&bytes, 0)?) != QDATETIME_TYPE {
        return Err("不是日期時間".to_owned());
    }
    let julian_day = i64::from(u32::from_be_bytes(take(&bytes, 4)?));
    let milliseconds = i64::from(u32::from_be_bytes(take(&bytes, 8)?));
    if julian_day == 0 {
        return Err("沒有紀錄".to_owned());
    }
    let [spec] = take::<1>(&bytes, 12)?;
    let days = julian_day - UNIX_EPOCH_JULIAN_DAY;
    if spec == SPEC_UTC {
        let seconds = days * 86_400 + milliseconds.div_euclid(MILLISECONDS_PER_SECOND);
        return Timestamp::from_second(seconds).map(SyncTime::Utc).map_err(|error| format!("日期超出範圍：{error}"));
    }
    let date = Date::new(1970, 1, 1)
        .and_then(|epoch| Span::new().try_days(days).and_then(|span| epoch.checked_add(span)))
        .map_err(|error| format!("日期超出範圍：{error}"))?;
    let time = Span::new()
        .try_milliseconds(milliseconds)
        .and_then(|span| Time::MIN.checked_add(span))
        .map_err(|error| format!("時間超出範圍：{error}"))?;
    Ok(SyncTime::Local(date.to_datetime(time)))
}

/// 「2026-11-25 15:50（UTC+08:00）」：換成 `zone` 的時間並標出時差（總覽卡片、裝置設定頁與書庫表格一樣用本地時間）
pub fn zoned_text(timestamp: Timestamp, zone: &TimeZone) -> String {
    let zoned = timestamp.to_zoned_datetime(zone.clone());
    format!("{}（UTC{}）", zoned.strftime(SHOWN_FORMAT), zoned.strftime("%:z"))
}

/// 這台 Mac 時區的 [`zoned_text`]
pub fn local_text(timestamp: Timestamp) -> String {
    zoned_text(timestamp, &TimeZone::system())
}

/// 顯示用：存成 UTC 的換成這台 Mac 的時間並標出時差，存成裝置當地時間的照寫並註明
pub fn sync_time_text(time: SyncTime) -> String {
    match time {
        SyncTime::Utc(timestamp) => local_text(timestamp),
        SyncTime::Local(datetime) => format!("{}（裝置當地時間）", datetime.strftime(SHOWN_FORMAT)),
    }
}

/// 讀得到的裝置資訊（讀不到的欄位是 None）
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceInfo {
    pub version: Option<Version>,
    pub locale: Option<String>,
    pub airplane: Option<String>,
    /// 原始的 `LastSyncTime`（`@Variant(...)`）
    pub last_sync: Option<String>,
    pub database_bytes: Option<u64>,
    pub database_modified: Option<Timestamp>,
}

/// 這台 Kobo 的序號（`.kobo/version` 第 1 欄）；匯入時暫存的書籍資料用它認裝置
pub fn device_serial(volume: &Path) -> Option<String> {
    fs::read_to_string(volume.join(VERSION_RELATIVE))
        .ok()
        .and_then(|text| parse_version(&text))
        .map(|version| version.serial)
}

/// 讀 `.kobo/version`、設定檔（白名單裡的鍵）與資料庫檔案的大小、修改時間；都是只讀
pub fn read_device_info(volume: &Path) -> DeviceInfo {
    let version = fs::read_to_string(volume.join(VERSION_RELATIVE)).ok().and_then(|text| parse_version(&text));
    let conf = read_conf(volume).ok();
    let raw = |key: &str| conf.as_ref().and_then(|conf| conf.known_value(key));
    let database = fs::metadata(volume.join(DB_RELATIVE)).ok();
    DeviceInfo {
        version,
        locale: raw(LOCALE_KEY),
        airplane: raw(AIRPLANE_KEY),
        last_sync: raw(LAST_SYNC_KEY),
        database_bytes: database.as_ref().map(fs::Metadata::len),
        database_modified: database
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| Timestamp::try_from(modified).ok()),
    }
}

fn or_unknown(value: Option<String>) -> String {
    value.filter(|text| !text.is_empty()).unwrap_or_else(|| UNKNOWN.to_owned())
}

/// 卡片上的列（標籤、值），依顯示順序
pub fn device_rows(info: &DeviceInfo, library: &Library, usage: Option<&DiskUsage>) -> Vec<(&'static str, String)> {
    let version = info.version.as_ref();
    let drive = library
        .books
        .iter()
        .filter(|book| relative_path(&book.content_id).is_some_and(|relative| relative.starts_with(DRIVE_FOLDER)))
        .count();
    let sideloaded = library.books.iter().filter(|book| is_sideloaded(book)).count();
    let store = library.books.len() - sideloaded;
    let airplane = match info.airplane.as_deref() {
        Some("true") => "開".to_owned(),
        Some("false") => "關".to_owned(),
        other => or_unknown(other.map(str::to_owned)),
    };
    let last_sync = info.last_sync.as_deref().map_or_else(
        || UNKNOWN.to_owned(),
        |raw| decode_sync_time(raw).map_or_else(|reason| format!("{UNKNOWN}（{reason}）"), sync_time_text),
    );
    let database = match (info.database_bytes, info.database_modified) {
        (Some(bytes), Some(modified)) => {
            format!("{}，最後修改 {}", format_size(bytes), local_text(modified))
        }
        (Some(bytes), None) => format_size(bytes),
        (None, _) => UNKNOWN.to_owned(),
    };
    vec![
        ("機型", version.map_or_else(|| UNKNOWN.to_owned(), model_label)),
        ("韌體版本", or_unknown(version.map(|version| version.firmware.clone()))),
        ("序號", version.map_or_else(|| UNKNOWN.to_owned(), |version| serial_tail(&version.serial))),
        (
            "容量",
            usage.map_or_else(
                || UNKNOWN.to_owned(),
                |usage| {
                    format!(
                        "共 {}，已用 {}，剩餘 {}",
                        format_size(usage.total),
                        format_size(usage.used),
                        format_size(usage.free)
                    )
                },
            ),
        ),
        ("書", format!("側載 {}、Google Drive {drive}、書城 {store}", sideloaded - drive)),
        ("書櫃", live_shelves(library).len().to_string()),
        ("資料庫", database),
        ("語系", or_unknown(info.locale.clone())),
        ("飛航模式", airplane),
        ("最後同步", last_sync),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOVEL_EPUB, STORE_ID, TOUR_PDF, make_library};

    const REAL_SHAPE: &str = r"@Variant(\0\0\0\x10\0%\x8d\x80\x1I\x97\0\x2)";

    #[test]
    fn version_fields() {
        let version =
            parse_version("N9990AB000042,4.9.56,4.38.23852,4.9.56,4.9.56,00000000-0000-0000-0000-000000000383\n")
                .unwrap();
        assert_eq!(
            version,
            Version {
                serial: "N9990AB000042".to_owned(),
                firmware: "4.38.23852".to_owned(),
                product: Some("383".to_owned())
            }
        );
        assert_eq!(parse_version("N9990AB000042,0,4.38").and_then(|parsed| parsed.product), None, "沒有最後一欄");
        assert_eq!(parse_version(""), None);
        assert_eq!(serial_tail(&version.serial), "…0042");
        assert_eq!(serial_tail("12"), "…12");
    }

    #[test]
    fn model_lookup_falls_back_to_code() {
        let label = |text: &str| model_label(&parse_version(text).unwrap());
        let tail = "00000000-0000-0000-0000-000000000";
        assert_eq!(
            label(&format!("N778XX0000001,0,4.38,0,0,{tail}383")),
            "Kobo Sage（型號代碼 383）",
            "有真機佐證的才寫名稱"
        );
        assert_eq!(label(&format!("N999XX0000001,0,4.38,0,0,{tail}383")), "Kobo Sage（型號代碼 383）", "型號代碼優先");
        assert_eq!(label(&format!("N418XX0000001,0,4.38,0,0,{tail}387")), "型號代碼 387（可能是 Kobo Libra 2）");
        assert_eq!(label(&format!("N999XX0000001,0,4.38,0,0,{tail}390")), "型號代碼 390");
        assert_eq!(label("N778XX0000001,0,4.38"), "Kobo Sage（型號代碼 N778）", "沒有最後一欄時用序號開頭");
        assert_eq!(label("N999XX0000001,0,4.38"), "型號代碼 N999");
    }

    #[test]
    fn sync_time_decodes_qt_variant() {
        // 真機快照的格式（2026-11-25 看過，韌體 4.38）：儒略日 2461367（Qt 的 1970-01-01 是 2440588）、當天 14935242 毫秒、UTC
        let time = decode_sync_time(REAL_SHAPE).unwrap();
        assert_eq!(time, SyncTime::Utc("2026-01-15T06:00:00Z".parse().unwrap()));
        assert_eq!(sync_time_text(time), local_text("2026-01-15T06:00:00Z".parse().unwrap()));
        let taipei = TimeZone::get("Asia/Taipei").unwrap();
        assert_eq!(zoned_text("2026-01-15T06:00:00Z".parse().unwrap(), &taipei), "2026-01-15 14:00（UTC+08:00）");
        assert_eq!(
            zoned_text("2026-01-15T06:00:00Z".parse().unwrap(), &TimeZone::UTC),
            "2026-01-15 06:00（UTC+00:00）"
        );
        let local = decode_sync_time(r"@Variant(\0\0\0\x10\0%\x8b\xd3\0\0\0\0\0)").unwrap();
        assert_eq!(sync_time_text(local), "2024-11-12 00:00（裝置當地時間）");
    }

    #[test]
    fn rows_cover_every_field() {
        let library = make_library(&[NOVEL_EPUB, TOUR_PDF, STORE_ID], &[("小說", false), ("刪掉的", true)], &[]);
        let info = DeviceInfo {
            version: parse_version("N778XX0004321,0,4.38.23852"),
            locale: Some("zh-TW".to_owned()),
            airplane: Some("true".to_owned()),
            last_sync: Some(REAL_SHAPE.to_owned()),
            database_bytes: Some(2048),
            database_modified: Some("2026-11-25T07:50:00Z".parse().unwrap()),
        };
        let usage = DiskUsage { total: 32 << 30, used: 8 << 30, free: 24 << 30 };
        let rows = device_rows(&info, &library, Some(&usage));
        let text: Vec<String> = rows.iter().map(|(label, value)| format!("{label}：{value}")).collect();
        assert_eq!(
            text,
            [
                "機型：Kobo Sage（型號代碼 N778）",
                "韌體版本：4.38.23852",
                "序號：…4321",
                "容量：共 32GB，已用 8GB，剩餘 24GB",
                "書：側載 1、Google Drive 1、書城 1",
                "書櫃：1",
                &format!("資料庫：2KB，最後修改 {}", local_text("2026-11-25T07:50:00Z".parse().unwrap())),
                "語系：zh-TW",
                "飛航模式：開",
                &format!("最後同步：{}", local_text("2026-01-15T06:00:00Z".parse().unwrap())),
            ]
        );
        let empty = device_rows(&DeviceInfo::default(), &library, None);
        assert!(
            empty.iter().filter(|(label, _)| *label != "書" && *label != "書櫃").all(|(_, value)| value == UNKNOWN)
        );
    }

    #[test]
    fn unreadable_sync_time_gives_reason() {
        for (raw, needle) in [
            ("2026-11-23", "不是 @Variant"),
            (r"@Variant(\0\0\0\x2\0\0\0\0\x1)", "不是日期時間"),
            (r"@Variant(\0\0\0\x10\0\0\0\0\0\0\0\0\0)", "沒有紀錄"),
            (r"@Variant(\0\0\0\x10\0%)", "長度不夠"),
            // 儒略日極大、當地時間：日期超出範圍要回原因，不能 panic
            (r"@Variant(\0\0\0\x10\xff\xff\xff\xff\0\0\0\0\0)", "超出範圍"),
            (r"@Variant(\0\0\0\x10\xff\xff\xff\xff\0\0\0\0\x2)", "超出範圍"),
        ] {
            let reason = decode_sync_time(raw).unwrap_err();
            assert!(reason.contains(needle), "{raw}：{reason}");
        }
    }
}
