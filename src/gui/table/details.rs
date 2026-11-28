//! 表格的書籍資料欄（作者、系列、大小、時間…）用的值：書籍資料沿用跟書庫一起讀的 `Metadata`，
//! 大小看 Kobo 上的實際檔案，時間換成這台 Mac 的時區。

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use crate::device::layout::relative_path;
use crate::device::library::Library;

/// 加入日期只顯示日期
pub const DATE_FORMAT: &str = "%Y-%m-%d";
/// 最後閱讀顯示到分鐘
pub const MINUTE_FORMAT: &str = "%Y-%m-%d %H:%M";

/// 每本有檔案的書在 Kobo 上的實際大小（讀不到的不列）；書庫重新讀取時算一次
pub fn file_sizes(volume: &Path, library: &Library) -> BTreeMap<String, u64> {
    library
        .books
        .iter()
        .filter_map(|book| {
            let relative = relative_path(&book.content_id)?;
            let size = fs::metadata(volume.join(relative)).ok().filter(fs::Metadata::is_file)?.len();
            Some((book.content_id.clone(), size))
        })
        .collect()
}

/// Kobo 記的時間：帶時區（`…Z`）的照原樣，沒有時區的當成 UTC；讀不懂是 None
pub fn parse_kobo_time(raw: &str) -> Option<Timestamp> {
    let raw = raw.trim();
    raw.parse::<Timestamp>()
        .ok()
        .or_else(|| raw.parse::<DateTime>().ok().and_then(|civil| TimeZone::UTC.to_timestamp(civil).ok()))
}

/// 換成 `zone` 的時間文字；讀不懂的照原樣，空的是空字串
pub fn local_time(raw: &str, parsed: Option<Timestamp>, zone: &TimeZone, format: &str) -> String {
    parsed
        .map_or_else(|| raw.trim().to_owned(), |time| time.to_zoned_datetime(zone.clone()).strftime(format).to_string())
}

/// 集數的數值（`1.5`、`03`）；不是數字的是 None
pub fn series_number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|number| number.is_finite())
}

/// 集數照數值比，不是數字的排在數字後面、彼此照文字
pub fn compare_series_numbers(left: &str, right: &str) -> Ordering {
    match (series_number(left), series_number(right)) {
        (Some(left), Some(right)) => left.total_cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => left.cmp(right),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{NOVEL_EPUB, STORE_ID, make_library};

    #[test]
    fn times_are_parsed_with_or_without_zone_and_shown_in_the_given_zone() {
        let taipei = TimeZone::get("Asia/Taipei").unwrap();
        for raw in ["2026-03-02T21:15:00Z", "2026-03-02T21:15:00.000", "2026-03-02T21:15:00"] {
            let parsed = parse_kobo_time(raw);
            assert_eq!(local_time(raw, parsed, &taipei, MINUTE_FORMAT), "2026-03-03 05:15", "{raw}");
            assert_eq!(local_time(raw, parsed, &TimeZone::UTC, DATE_FORMAT), "2026-03-02", "{raw}");
        }
        assert_eq!(parse_kobo_time(""), None);
        assert_eq!(local_time("看不懂", parse_kobo_time("看不懂"), &taipei, DATE_FORMAT), "看不懂");
    }

    #[test]
    fn series_numbers_compare_by_value() {
        assert_eq!(compare_series_numbers("2", "10"), Ordering::Less);
        assert_eq!(compare_series_numbers("1.5", "01"), Ordering::Greater);
        assert_eq!(compare_series_numbers("外傳", "3"), Ordering::Greater);
    }

    #[test]
    fn sizes_come_from_the_files_on_the_kobo() {
        let volume = tempfile::tempdir().unwrap();
        let book = volume.path().join("Books/小說/書海奇航.kepub.epub");
        fs::create_dir_all(book.parent().unwrap()).unwrap();
        fs::write(&book, [0_u8; 1234]).unwrap();
        let library = make_library(&[NOVEL_EPUB, STORE_ID, "file:///mnt/onboard/Books/不見了.epub"], &[], &[]);
        assert_eq!(file_sizes(volume.path(), &library), BTreeMap::from([(NOVEL_EPUB.to_owned(), 1234)]));
    }
}
