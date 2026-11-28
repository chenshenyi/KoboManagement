//! `ui/*.slint` 編譯出來的型別（`AppWindow`、`AppState` 與資料列 struct）。

#![expect(
    missing_debug_implementations,
    unused_qualifications,
    let_underscore_drop,
    single_use_lifetimes,
    trivial_casts,
    trivial_numeric_casts,
    clippy::absolute_paths,
    clippy::as_conversions,
    clippy::clone_on_ref_ptr,
    clippy::indexing_slicing,
    clippy::let_underscore_must_use,
    clippy::let_underscore_untyped,
    clippy::multiple_inherent_impl,
    clippy::same_name_method,
    clippy::shadow_unrelated,
    clippy::todo,
    clippy::unwrap_used,
    clippy::panic,
    reason = "slint::include_modules! 產生的程式碼"
)]

slint::include_modules!();
