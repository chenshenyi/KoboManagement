//! 自然排序：書名裡的數字照數值比，英文不分大小寫，中文之間照 zh-TW 的筆畫（純函式）。
//!
//! 數字片段排在文字片段前面；文字逐字比（不分大小寫）：非中文的字（英文、符號、全形數字…）照字元順序、排在中文前面
//! （跟 Kobo 本機、Finder 一致），兩邊都是中文時才用 ICU4X 的排序規則（CLDR 的 zh-TW：照筆畫數、同筆畫再照 CLDR 的次序，
//! 規則上相同的字照字元順序）。逐字的次序是全序，排序不會出現循環。
//! 資料編進執行檔，不依賴系統的 ICU。命令列的 `books` 與視窗的書庫表格都經這裡，順序一致。

use std::cmp::Ordering;
use std::sync::LazyLock;

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::{Collator, CollatorBorrowed};
use icu_locale_core::locale;

/// zh-TW 的排序規則；比到第二層（不分大小寫，分重音），只差大小寫的由 [`natural_order`] 最後以原字串定序
static COLLATOR: LazyLock<Option<CollatorBorrowed<'static>>> = LazyLock::new(|| {
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Secondary);
    Collator::try_new(locale!("zh-TW").into(), options).ok()
});

/// 中日韓統一表意文字（含擴充 A～H、相容表意文字）
fn is_han(character: char) -> bool {
    matches!(u32::from(character), 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x2_0000..=0x3_23AF)
}

/// 一個字的次序：非中文在前、彼此照字元順序；中文在後、彼此照 zh-TW 的筆畫，規則上相同時照字元順序。
/// 規則載入失敗（不會發生，資料編在執行檔裡）時中文之間也照字元順序
fn compare_characters(left: char, right: char) -> Ordering {
    match (is_han(left), is_han(right)) {
        (false, false) => left.cmp(&right),
        (false, true) => Ordering::Less,
        (true, false) => Ordering::Greater,
        (true, true) => COLLATOR
            .as_ref()
            .map_or(Ordering::Equal, |collator| {
                collator.compare(left.encode_utf8(&mut [0; 4]), right.encode_utf8(&mut [0; 4]))
            })
            .then_with(|| left.cmp(&right)),
    }
}

/// 文字片段：不分大小寫，逐字照 [`compare_characters`] 比，前面都相同時短的在前
fn compare_text(left: &str, right: &str) -> Ordering {
    let (left, right) = (left.to_lowercase(), right.to_lowercase());
    left.chars()
        .zip(right.chars())
        .map(|(one, other)| compare_characters(one, other))
        .find(|ordering| ordering.is_ne())
        .unwrap_or_else(|| left.chars().count().cmp(&right.chars().count()))
}

/// 把名稱切成連續數字與非數字的片段
fn natural_chunks(text: &str) -> Vec<(bool, String)> {
    let mut chunks: Vec<(bool, String)> = Vec::new();
    for character in text.chars() {
        let is_digit = character.is_ascii_digit();
        match chunks.last_mut() {
            Some((last_is_digit, chunk)) if *last_is_digit == is_digit => chunk.push(character),
            _ => chunks.push((is_digit, character.to_string())),
        }
    }
    chunks
}

/// 數字片段依數值比較（不受前導零與位數影響），數值相同時前導零少的在前
fn compare_numbers(left: &str, right: &str) -> Ordering {
    let left_value = left.trim_start_matches('0');
    let right_value = right.trim_start_matches('0');
    left_value
        .len()
        .cmp(&right_value.len())
        .then_with(|| left_value.cmp(right_value))
        .then_with(|| left.len().cmp(&right.len()))
}

/// 自然排序：名稱中的數字照數值比（「第2冊」在「第10冊」之前），其餘不分大小寫、中文之間照筆畫（見 [`compare_text`]）；
/// 規則上相等（只差大小寫等）時再以原字串定序，結果才穩定
pub fn natural_order(left: &str, right: &str) -> Ordering {
    let left_chunks = natural_chunks(left);
    let right_chunks = natural_chunks(right);
    for (left_chunk, right_chunk) in left_chunks.iter().zip(&right_chunks) {
        let ordering = match (left_chunk, right_chunk) {
            ((true, left_number), (true, right_number)) => compare_numbers(left_number, right_number),
            // 數字片段排在文字片段前面（不交給排序規則：全形、圈號數字跟半形數字同權重，會形成循環）
            ((true, _), (false, _)) => Ordering::Less,
            ((false, _), (true, _)) => Ordering::Greater,
            ((false, left_text), (false, right_text)) => compare_text(left_text, right_text),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left_chunks.len().cmp(&right_chunks.len()).then_with(|| left.cmp(right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_compares_numbers_by_value() {
        for (left, right) in [
            ("第2冊", "第10冊"),
            ("第2冊", "第02冊"),
            ("第02冊", "第3冊"),
            ("第9冊", "第9冊上"),
            ("abc", "abd"),
            ("1", "a"),
            ("卷1", "卷1-2"),
            ("Vol 9 Part 10", "Vol 10 Part 2"),
            ("", "a"),
            ("apple", "Zebra"),
            ("Apple", "apple"),
            ("apple 2", "Apple 10"),
        ] {
            assert_eq!(natural_order(left, right), Ordering::Less, "{left} < {right}");
            assert_eq!(natural_order(right, left), Ordering::Greater, "{right} > {left}");
        }
        assert_eq!(natural_order("第10冊", "第10冊"), Ordering::Equal);
    }

    #[test]
    fn chinese_sorts_by_stroke_count() {
        // UTF-8 位元組順序是 一 < 三 < 二（U+4E00、U+4E09、U+4E8C）；筆畫數是 一（1）< 二（2）< 三（3）
        let mut names = vec!["三國演義", "二十四史", "一千零一夜", "天龍八部", "人間詞話", "山海經"];
        names.sort_by(|left, right| natural_order(left, right));
        // 人（2 畫）跟二（2 畫）同筆畫數，照 CLDR 的次序；山 3 畫、天 4 畫
        assert_eq!(names, ["一千零一夜", "二十四史", "人間詞話", "三國演義", "山海經", "天龍八部"]);
        // 英文、數字在中文前面（跟 Kobo 本機、Finder 一致）；英文不分大小寫；中文裡的數字照數值
        let mut mixed = vec!["第10冊", "zebra", "Apple", "第2冊", "三", "10號", "2號", "一"];
        mixed.sort_by(|left, right| natural_order(left, right));
        assert_eq!(mixed, ["2號", "10號", "Apple", "zebra", "一", "三", "第2冊", "第10冊"]);
        // 相同開頭之後才分出中文與英文：英文在前；兩邊都是中文才照筆畫；全形英文也在中文前面
        let mut prefixed = vec!["小說三", "小說B", "小說二", "小說a", "小說Ａ"];
        prefixed.sort_by(|left, right| natural_order(left, right));
        assert_eq!(prefixed, ["小說a", "小說B", "小說Ａ", "小說二", "小說三"]);
    }

    /// 所有排列
    fn permutations(items: &[&'static str]) -> Vec<Vec<&'static str>> {
        if items.len() <= 1 {
            return vec![items.to_vec()];
        }
        (0..items.len())
            .flat_map(|index| {
                let mut rest = items.to_vec();
                let first = rest.remove(index);
                permutations(&rest).into_iter().map(move |mut tail| {
                    tail.insert(0, first);
                    tail
                })
            })
            .collect()
    }

    #[test]
    fn order_is_total_for_every_permutation() {
        // 全形、圈號數字不算數字片段：排在半形數字後面、照字元順序，不會跟半形數字形成循環
        for (items, expected) in [
            (vec!["10", "２", "9", "②"], vec!["9", "10", "②", "２"]),
            (
                vec!["第2冊", "a3", "三", "A10", "１", "一二", "2", "B"],
                vec!["2", "a3", "A10", "B", "１", "一二", "三", "第2冊"],
            ),
        ] {
            for order in permutations(&items) {
                let mut sorted = order.clone();
                sorted.sort_by(|left, right| natural_order(left, right));
                assert_eq!(sorted, expected, "從 {order:?} 開始");
            }
        }
    }
}
