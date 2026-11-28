//! 書籍資料的格式檢查與正規化：一行文字、多行簡介、語言代碼、ISBN、系列集數。
//! 失敗時回傳原因（會直接顯示給使用者）。

use std::num::ParseFloatError;

/// 單行欄位（標題、作者、出版社、系列）：去掉前後空白，不能含換行等控制字元
pub fn single_line(label: &str, raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.chars().any(char::is_control) {
        return Err(format!("{label}不能含換行或控制字元"));
    }
    Ok(text.to_owned())
}

/// 簡介：可以多行（CRLF、CR 統一成 LF），去掉前後空白；除了換行與 tab 不能含控制字元
pub fn multi_line(label: &str, raw: &str) -> Result<String, String> {
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.trim();
    if text.chars().any(|character| character.is_control() && !matches!(character, '\n' | '\t')) {
        return Err(format!("{label}不能含換行與 tab 以外的控制字元"));
    }
    Ok(text.to_owned())
}

const LANGUAGE_EXAMPLE: &str = "例：zh、zh-TW、zh-Hant、en、ja";

/// 語言代碼（BCP 47 的常見寫法）：主要語言 2～3 個英文字母，後面可接文字（4 個字母）、地區（2 個字母或 3 個數字）
/// 或其他 1～8 個英數字的子標籤；底線當成連字號。大小寫正規化成 `zh-Hant-TW` 的樣子
pub fn language(raw: &str) -> Result<String, String> {
    let text = raw.trim().replace('_', "-");
    let invalid = || format!("語言代碼「{}」的格式不對（{LANGUAGE_EXAMPLE}）", raw.trim());
    let mut parts = text.split('-');
    let primary = parts.next().unwrap_or_default();
    if !(2..=3).contains(&primary.len()) || !primary.chars().all(|character| character.is_ascii_alphabetic()) {
        return Err(invalid());
    }
    let mut normalized = vec![primary.to_ascii_lowercase()];
    for part in parts {
        if !(1..=8).contains(&part.len()) || !part.chars().all(|character| character.is_ascii_alphanumeric()) {
            return Err(invalid());
        }
        let is_alphabetic = part.chars().all(|character| character.is_ascii_alphabetic());
        normalized.push(match part.len() {
            4 if is_alphabetic => {
                let mut characters = part.chars();
                characters.next().map_or_else(String::new, |first| {
                    format!("{}{}", first.to_ascii_uppercase(), characters.as_str().to_ascii_lowercase())
                })
            }
            2 if is_alphabetic => part.to_ascii_uppercase(),
            _ => part.to_ascii_lowercase(),
        });
    }
    Ok(normalized.join("-"))
}

const ISBN_10_WEIGHT_TOP: u32 = 10;
const ISBN_10_MODULUS: u32 = 11;
const ISBN_13_MODULUS: u32 = 10;
const ISBN_X: u32 = 10;

fn isbn_10_check(digits: &[u32]) -> u32 {
    let sum: u32 = digits.iter().zip((2..=ISBN_10_WEIGHT_TOP).rev()).map(|(digit, weight)| digit * weight).sum();
    (ISBN_10_MODULUS - sum % ISBN_10_MODULUS) % ISBN_10_MODULUS
}

fn isbn_13_check(digits: &[u32]) -> u32 {
    let sum: u32 = digits.iter().zip([1, 3].into_iter().cycle()).map(|(digit, weight)| digit * weight).sum();
    (ISBN_13_MODULUS - sum % ISBN_13_MODULUS) % ISBN_13_MODULUS
}

fn check_character(value: u32) -> char {
    if value == ISBN_X { 'X' } else { char::from_digit(value, 10).unwrap_or('?') }
}

/// ISBN-10 或 ISBN-13：去掉連字號與空白後檢查長度與檢查碼，存成不含連字號的寫法（ISBN-10 的 x 改大寫）
pub fn isbn(raw: &str) -> Result<String, String> {
    let compact =
        raw.chars().filter(|character| !matches!(character, '-' | ' ')).collect::<String>().to_ascii_uppercase();
    let shown = raw.trim();
    let (body, last) = match compact.char_indices().last() {
        Some((index, last)) => (compact.get(..index).unwrap_or_default(), last),
        None => return Err("ISBN 是空的".to_owned()),
    };
    let digits: Option<Vec<u32>> = body.chars().map(|character| character.to_digit(10)).collect();
    let length_error = || format!("ISBN「{shown}」要是 10 碼或 13 碼的數字（ISBN-10 最後一碼可以是 X）");
    let Some(digits) = digits else { return Err(length_error()) };
    let (expected, last_value) = match compact.chars().count() {
        10 => (isbn_10_check(&digits), if last == 'X' { Some(ISBN_X) } else { last.to_digit(10) }),
        13 => (isbn_13_check(&digits), last.to_digit(10)),
        _ => return Err(length_error()),
    };
    match last_value {
        Some(found) if found == expected => Ok(compact),
        Some(_) => Err(format!("ISBN「{shown}」的檢查碼不對（最後一碼應該是 {}）", check_character(expected))),
        None => Err(length_error()),
    }
}

/// 系列的集數：非負的數字（可以有小數，例：1.5），存成最短的寫法（`01` → `1`、`2.50` → `2.5`）；
/// 回傳（`SeriesNumber` 的文字, `SeriesNumberFloat`）
pub fn series_number(raw: &str) -> Result<(String, f64), String> {
    let text = raw.trim();
    let invalid = || format!("集數「{text}」要是 0 以上的數字（例：1、2、1.5）");
    if text.is_empty() || !text.chars().all(|character| character.is_ascii_digit() || character == '.') {
        return Err(invalid());
    }
    let number: f64 = text.parse().map_err(|_error: ParseFloatError| invalid())?;
    if !number.is_finite() {
        return Err(invalid());
    }
    Ok((number.to_string(), number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_line_trims_and_rejects_control() {
        assert_eq!(single_line("作者", "  王大明 "), Ok("王大明".to_owned()));
        assert!(single_line("作者", "王\n大明").is_err_and(|error| error.contains("作者不能含換行")));
    }

    #[test]
    fn multi_line_keeps_newlines() {
        assert_eq!(multi_line("簡介", " 第一行\r\n第二行\r第三行\t \n"), Ok("第一行\n第二行\n第三行".to_owned()));
        assert!(multi_line("簡介", "a\u{7}b").is_err_and(|error| error.contains("控制字元")));
    }

    #[test]
    fn language_normalizes_case() {
        for (raw, expected) in [
            ("zh", "zh"),
            ("ZH-tw", "zh-TW"),
            ("zh_hant_tw", "zh-Hant-TW"),
            (" en ", "en"),
            ("yue", "yue"),
            ("es-419", "es-419"),
        ] {
            assert_eq!(language(raw), Ok(expected.to_owned()), "{raw}");
        }
    }

    #[test]
    fn language_rejects_bad_shapes() {
        for raw in ["", "中文", "z", "chinese", "zh-", "zh--TW", "zh-TWTWTWTWT", "zh TW"] {
            assert!(language(raw).is_err_and(|error| error.contains("語言代碼")), "{raw}");
        }
    }

    #[test]
    fn isbn_accepts_valid_checksums() {
        for (raw, expected) in [
            ("978-986-479-628-1", "9789864796281"),
            ("9789571358512", "9789571358512"),
            ("0-306-40615-2", "0306406152"),
            ("0 8044 2957 x", "080442957X"),
        ] {
            assert_eq!(isbn(raw), Ok(expected.to_owned()), "{raw}");
        }
    }

    #[test]
    fn isbn_rejects_wrong_check_digit_and_length() {
        assert!(isbn("978-986-479-628-5").is_err_and(|error| error.contains("應該是 1")));
        assert!(isbn("0-306-40615-3").is_err_and(|error| error.contains("應該是 2")));
        assert!(isbn("080442957-1").is_err_and(|error| error.contains("應該是 X")));
        for raw in ["12345", "urn:uuid:43db2df8", "97898647962X4", "978986479628X", ""] {
            assert!(isbn(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn series_number_shortest_form() {
        for (raw, text, number) in [("1", "1", 1.0), ("01", "1", 1.0), ("2.50", "2.5", 2.5), ("0", "0", 0.0)] {
            assert_eq!(series_number(raw), Ok((text.to_owned(), number)), "{raw}");
        }
        for raw in ["", "-1", "一", "1e3", "1.2.3", "inf"] {
            assert!(series_number(raw).is_err_and(|error| error.contains("集數")), "{raw}");
        }
    }
}
