# 資料夾與根目錄

- 新增或搬動檔案前，先數目標資料夾：檔案與子資料夾分開算。
  - 任一種超過 5 個：先找有沒有自然的分組可以再分一層，有就拆。
  - 任一種超過 12 個：一定要拆；只有平行的同類素材（例如 `ui/icons/`）可以登記例外，例外要寫理由。
- `mise run tree`（sloc-guard，設定在 `.config/sloc-guard.toml`）檢查這件事，也檢查 `.rs` 檔不超過 400 行（不含註解、空行）。
  - Claude 寫檔或跑指令後，`.claude/settings.json` 的 hook 會自動跑；超過上限會報錯，當下就要拆。
  - sloc-guard 不認得 `.slint`，`ui/` 的檔案照同樣的上限自己拆（一頁一個檔，放在 `ui/pages/`）。
- 模組一律用 `foo/mod.rs`，不要 `foo.rs` 加 `foo/`（`self_named_module_files` 會擋）。
- 根目錄只放工具規定要在根目錄的檔案（`Cargo.toml`、`Cargo.lock`、`build.rs`、`.cargo/`）與 `README.md`、`LICENSE`、`.gitignore`、`.gitattributes`；
  其他工具設定放 `.config/`（mise、rustfmt、clippy、sloc-guard、cargo-deny、git hooks），Claude 相關的放 `.claude/`，打包素材放 `packaging/`，
  文件放 `docs/`，GitHub 的 CI、issue／PR 範本與 `SECURITY.md` 放 `.github/`（GitHub 也認得這個位置）。
