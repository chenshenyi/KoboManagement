//! 螢幕保護程式圖片：尺寸（只讀檔頭）、比螢幕大很多時的提示、休眠畫面設定的提示。
//! 圖片原樣複製，不轉檔、不縮小。

use std::path::Path;

use super::Settings;

/// Kobo 最大的螢幕（Elipsa、Sage 等級）；長邊、短邊任一超過兩倍才算「大很多」
const LARGEST_SCREEN_LONG_SIDE: usize = 1920;
const LARGEST_SCREEN_SHORT_SIDE: usize = 1440;
const OVERSIZE_FACTOR: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    pub width: usize,
    pub height: usize,
}

impl ImageInfo {
    pub fn dimensions(self) -> String {
        format!("{}×{}", self.width, self.height)
    }

    pub fn is_oversized(self) -> bool {
        let long = self.width.max(self.height);
        let short = self.width.min(self.height);
        long > LARGEST_SCREEN_LONG_SIDE * OVERSIZE_FACTOR || short > LARGEST_SCREEN_SHORT_SIDE * OVERSIZE_FACTOR
    }
}

/// 讀不出尺寸（不是 PNG／JPEG 或檔案損壞）時回傳原因
pub fn read_image(path: &Path) -> Result<ImageInfo, String> {
    imagesize::size(path)
        .map(|size| ImageInfo { width: size.width, height: size.height })
        .map_err(|error| format!("不是可讀取的圖片（{error}）"))
}

/// 比 Kobo 的螢幕大很多時的提示（照樣複製，不縮小）
pub fn oversize_note(image: &ImageInfo) -> Option<String> {
    image.is_oversized().then(|| {
        format!(
            "比 Kobo 的螢幕（最大約 {LARGEST_SCREEN_SHORT_SIDE}×{LARGEST_SCREEN_LONG_SIDE}）大很多，\
             建議先縮小，Kobo 顯示會比較快、也比較省空間"
        )
    })
}

/// 休眠時顯示書封關掉了：只提示，不改設定
pub fn cover_notes(settings: &Settings) -> Vec<String> {
    if settings.show_book_cover == Some(false) {
        vec![
            "Kobo 設定裡關閉了休眠時顯示書封（ShowBookCover=false），這些圖片可能不會顯示；\
             要用的話請在 Kobo 的「設定 → 省電與隱私」調整（這裡不會改 Kobo 的設定）。"
                .to_owned(),
        ]
    } else {
        Vec::new()
    }
}
