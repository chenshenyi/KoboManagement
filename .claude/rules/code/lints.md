---
paths:
  - "**/*.rs"
  - "**/Cargo.toml"
---

# Lint 例外與錯誤處理

- 正式程式碼不能 panic：不用 `unwrap`、`expect`、`panic!`、`todo!`、`unimplemented!`、`unreachable!`、索引 `[]` 與字串切片；
  用 `?`、`Option`／`Result` 的組合子與 `get()`，每種失敗都是錯誤型別的一個情況（見 `rust.md` 的錯誤模型）。
- 測試可以用 `unwrap`／`expect`／`panic!`／索引（`.config/clippy.toml` 只對測試放寬）。
- **不寫 `#[allow(...)]`**；真的需要例外時，在最小範圍（單一 item，不放 crate 層級）用 `#[expect(lint, reason = "...")]`。
  lint 不再觸發時 `expect` 本身會報錯，那時就把它拿掉。
  - 只有巨集產生、沒有 item 可掛的程式碼（`slint::include_modules!`，在 `src/gui/ui.rs`）用模組層級的 `#![expect]`，理由寫出巨集名稱。
- 輸出只在少數地方：`cli/commands.rs` 的 `print_lines`（stdout）與 `main.rs` 的 `report_failure`（stderr），各自用 `#[expect]` 放行。
- **不放寬 `Cargo.toml` 的 `[lints]` 與 `.config/clippy.toml`**；要放寬先說明理由並跟使用者確認。
  目前刻意沒開的只有：`unreachable_pub`（單一 binary crate，跟 `clippy::redundant_pub_crate` 互相矛盾），以及 `Cargo.toml` 裡註明的幾條只適用對外函式庫的 pedantic 規則。
- 格式化用 `mise run fmt`（直接跑 `cargo fmt` 不會讀 `.config/rustfmt.toml`）。
