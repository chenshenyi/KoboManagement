//! 裁白邊：每頁先找出有內容的範圍，奇數頁、偶數頁各取多數頁的版心，再跟該頁自己的內容合併。
//!
//! 座標一律是原始頁面的「顯示座標」：單位是點，左上角為原點、向下為正，已套用 `/Rotate` 與 `CropBox`
//! （跟 MuPDF、Plato 看到的頁面座標相同，寫進輸出檔的頁面對應也用這套）。

use hayro::kurbo::Rect;

/// 內容四周留的空白：頁寬、頁高較短者的比例
const MARGIN_RATIO: f64 = 0.015;
/// 版心的左、上邊取這個百分位，右、下邊取 1 減它：少數內容特別少（章節開頭）或特別多（滿版插圖）的頁不影響其他頁
const EDGE_PERCENTILE: f64 = 0.1;

/// 一頁的大小（點）與有內容的範圍（整頁空白時是 None）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageScan {
    pub width: f64,
    pub height: f64,
    pub content: Option<Rect>,
}

impl PageScan {
    const fn page(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, self.height)
    }
}

/// 四捨五入成 0..=max 的整數（像素數、索引）
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "先四捨五入並限制在 0..=max，轉成整數不會截斷"
)]
pub fn round_to(value: f64, max: u16) -> u16 {
    value.round().clamp(0.0, f64::from(max)) as u16
}

fn percentile(mut values: Vec<f64>, ratio: f64) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let last = u16::try_from(values.len().checked_sub(1)?).unwrap_or(u16::MAX);
    values.get(usize::from(round_to(f64::from(last) * ratio, last))).copied()
}

/// 一組頁面（全部奇數頁或全部偶數頁）的版心；沒有任何一頁有內容時是 None
fn group_box<'a>(scans: impl Iterator<Item = &'a PageScan>) -> Option<Rect> {
    let contents: Vec<Rect> = scans.filter_map(|scan| scan.content).collect();
    let edge = |pick: fn(&Rect) -> f64, ratio: f64| percentile(contents.iter().map(pick).collect(), ratio);
    let low = EDGE_PERCENTILE;
    let high = 1.0 - EDGE_PERCENTILE;
    let rect = Rect::new(
        edge(|rect| rect.x0, low)?,
        edge(|rect| rect.y0, low)?,
        edge(|rect| rect.x1, high)?,
        edge(|rect| rect.y1, high)?,
    );
    (rect.x0 < rect.x1 && rect.y0 < rect.y1).then_some(rect)
}

/// 每頁要保留的範圍：所屬那組的版心聯集該頁自己的內容，四周留一點空白，不超出頁面
pub fn crop_boxes(scans: &[PageScan]) -> Vec<Rect> {
    let groups = [0, 1].map(|parity| group_box(scans.iter().skip(parity).step_by(2)));
    scans
        .iter()
        .zip(groups.iter().cycle())
        .map(|(scan, group)| {
            let page = scan.page();
            let content = match (*group, scan.content) {
                (Some(group), Some(content)) => group.union(content),
                (Some(only), None) | (None, Some(only)) => only,
                (None, None) => return page,
            };
            let margin = scan.width.min(scan.height) * MARGIN_RATIO;
            let cropped = content.inflate(margin, margin).intersect(page);
            if cropped.area() > 0.0 { cropped } else { page }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f64 = 600.0;
    const HEIGHT: f64 = 800.0;
    const MARGIN: f64 = WIDTH * MARGIN_RATIO;

    fn scan(content: Option<Rect>) -> PageScan {
        PageScan { width: WIDTH, height: HEIGHT, content }
    }

    fn body(index: usize) -> Rect {
        // 奇數頁、偶數頁的版心左右錯開（裝訂邊）
        if index.is_multiple_of(2) {
            Rect::new(100.0, 80.0, 480.0, 720.0)
        } else {
            Rect::new(120.0, 80.0, 500.0, 720.0)
        }
    }

    #[test]
    fn short_pages_keep_the_common_text_block() {
        let mut scans: Vec<PageScan> = (0..20).map(|index| scan(Some(body(index)))).collect();
        // 章節最後一頁只有幾行：照樣用版心，縮放跟其他頁一樣
        scans[10] = scan(Some(Rect::new(100.0, 80.0, 300.0, 200.0)));
        let boxes = crop_boxes(&scans);
        let expected = body(10).inflate(MARGIN, MARGIN);
        assert_eq!(boxes[10], expected);
        assert_eq!(boxes[11], body(11).inflate(MARGIN, MARGIN), "偶數頁、奇數頁各自的版心");
    }

    #[test]
    fn full_page_artwork_keeps_its_own_extent() {
        let mut scans: Vec<PageScan> = (0..20).map(|index| scan(Some(body(index)))).collect();
        scans[0] = scan(Some(Rect::new(0.0, 0.0, WIDTH, HEIGHT)));
        let boxes = crop_boxes(&scans);
        assert_eq!(boxes[0], Rect::new(0.0, 0.0, WIDTH, HEIGHT), "封面不被裁掉");
        assert_eq!(boxes[2], body(2).inflate(MARGIN, MARGIN), "一頁滿版不影響其他頁的版心");
    }

    #[test]
    fn blank_pages_use_the_text_block_or_the_whole_page() {
        let boxes = crop_boxes(&[scan(None), scan(Some(body(1))), scan(Some(body(2)))]);
        assert_eq!(boxes[0], body(2).inflate(MARGIN, MARGIN), "空白頁跟同一組的其他頁一樣");
        assert_eq!(crop_boxes(&[scan(None)]), [Rect::new(0.0, 0.0, WIDTH, HEIGHT)], "整份都空白時不裁");
    }

    #[test]
    fn rounding_is_clamped() {
        assert_eq!((round_to(-3.0, 10), round_to(2.5, 10), round_to(99.0, 10)), (0, 3, 10));
        assert_eq!(percentile(vec![5.0, 1.0, 3.0], 0.5), Some(3.0));
        assert_eq!(percentile(Vec::new(), 0.5), None);
    }
}
