//! 畫面測試共用的滑鼠操作：拖曳排序（批次改標題的順序、書庫表格的欄位選單）的測試照真人的拖法送事件。

use std::time::Duration;

use i_slint_backend_testing::ElementHandle;
use slint::LogicalPosition;
use slint::platform::{PointerEventButton, WindowEvent};

/// 讓版面定下來再量座標：測試後端要到模擬時間前進時才跑變更處理、建立待建的 if／for 元素。
/// 批次改標題的測試在 CI 上量到：推進前標題在 x=874、推進後在 x=838（側欄變寬、清單往左移 36px），
/// 先量的座標到拖曳時（每一步都推進時間）就偏掉了
pub fn settle() {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(2));
}

/// 元素中心的 y；拿固定大小、垂直置中的按鈕當一列的中心，不靠會隨字型改變的文字高度
pub fn center_y(element: &ElementHandle) -> f32 {
    element.absolute_position().y + element.size().height / 2.0
}

/// 按住、等超過捲動判斷的時間、垂直拖到 `to_y`、放開。
/// 外層的 `ScrollView` 能捲動時，按下後 500ms 內的移動會被它當成捲動、`DragArea` 收不到；
/// 測試後端的 `mock_drag` 按下就移動，結果會跟著內容的長短而變
pub fn hold_and_drag(window: &slint::Window, from: LogicalPosition, to_y: f32) {
    const HOLD: Duration = Duration::from_millis(600);
    const STEP: Duration = Duration::from_millis(16);
    const STEPS: u16 = 20;
    let button = PointerEventButton::Left;
    let at = |y: f32| LogicalPosition::new(from.x, y);
    window.dispatch_event(WindowEvent::PointerMoved { position: from });
    window.dispatch_event(WindowEvent::PointerPressed { position: from, button });
    i_slint_backend_testing::mock_elapsed_time(HOLD);
    for step in 1..=STEPS {
        let progress = f32::from(step) / f32::from(STEPS);
        i_slint_backend_testing::mock_elapsed_time(STEP);
        window.dispatch_event(WindowEvent::PointerMoved { position: at((to_y - from.y).mul_add(progress, from.y)) });
    }
    window.dispatch_event(WindowEvent::PointerReleased { position: at(to_y), button });
}
