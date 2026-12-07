//! Plato（Kobo 上的第三方閱讀器）的書庫：書庫資料 `.metadata.json`（`database`）、閱讀紀錄（`states`）、
//! 找出選用的書庫（`settings`）、讀取與安全寫回（`store`）、刪除書（`deleting`）、書單（`listing`）、
//! 直接最佳化 Kobo 上的 PDF（`optimizing`）。
//!
//! Plato 的資料格式見它的原始碼（`crates/core/src/library.rs`、`metadata.rs`）；這裡只改認得的欄位，其他原樣保留。

pub mod database;
pub mod deleting;
pub mod listing;
pub mod optimizing;
pub mod settings;
pub mod states;
pub mod store;
