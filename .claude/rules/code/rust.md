---
paths:
  - "**/*.rs"
  - "ui/**/*.slint"
  - "Cargo.toml"
---

# Rust 守則

適用範圍：`src/`、`ui/`、`build.rs`。由原本的 Python 守則（`python-scripts.md`，2026-11-23 改寫成 Rust 時移除）改寫而來。

## 1. 執行與驗證

- **Rust 版本以 `.config/mise/config.toml` 為準**，一律經 mise：日常用 `mise run package` 打包成 `.app`；命令列版是 `mise run kobo -- <子命令>`。
- **改完必跑且必須全過**：`mise run check`（格式、LFS 大檔、密鑰掃描、資料夾規模、clippy、測試、cargo-deny、cargo-machete）。
- **lint 設定在 `Cargo.toml` 的 `[lints]` 與 `.config/clippy.toml`**（all／pedantic／nursery 與禁止 panic 的寫法，全部 deny），細節與例外寫法見 `lints.md`。
- `unsafe_code = "deny"`：自己的程式碼不寫 `unsafe`。
- **重構要證明輸出不變**：用 `git worktree` 或 `git show` 取出改前版本編譯，對同一批輸入跑新舊兩版，stdout、stderr、exit code 逐位元組比對（`cmp`）。有寫入的指令在裝置資料庫的複本上跑（`--volume` 指向複本、`HOME` 與四個 `XDG_*` 指到暫存目錄，備份才不會進真正的 `~/.local/share/kobo-management/backups`），比資料庫內容與檔案清單。比對資料放 `build/`（gitignored）。有意的行為差異寫在 commit 訊息。
- 依賴固定在 `Cargo.lock`（commit 進 repo），新增依賴要寫一行註解說明用途。外部指令（kaf-cli、kepubify、OpenCC）放 mise 的 `[tools]`、以子行程呼叫；`mise run deny` 會擋掉沒維護或授權不符的依賴（例：chrono 被標記沒人維護，改用 jiff）。

## 2. 錯誤模型

- **純函式不 panic**：預期中的失敗回傳 `Result<T, String>`（原因字串），失敗要保留原因，不要只轉印錯誤型別名稱。
- **有副作用的函式回傳 `Outcome<T>`**（`Result<T, Problem>`）：`Problem::Usage` 印該子命令用法（exit 2），其他印訊息到 stderr、以 `Problem::exit_code` 結束（`Fatal` 1、寫入的 `Refused` 3／`Restored` 4／`RestoreFailed` 5），只在 `main` 決定怎麼結束；helper 裡不呼叫 `process::exit`。
- I/O 錯誤在該函式轉成 `Problem::Fatal`，訊息寫清楚是哪個檔案、哪一步（例：`寫入資料庫失敗（備份在 …）：…`）。

## 3. 結構

- **functional core, imperative shell**：解析、規劃（`plan_*`）、排版（`*_lines`）是純函式，回傳資料或文字行，不在裡面 `println!`；只有 `cli.rs` 的子命令處理函式印出。
- 模組依職責拆分，新功能放進對應模組或開新模組，不要長回單一大檔。`cli/` 只做參數解析與輸出；`gui/` 只做輸入與確認。資料夾規模見 `repo/folders.md`。
- **GUI 不另寫一份邏輯**：呼叫跟 CLI 相同的函式（`prepare_import`／`execute_import`、`plan_rename`、`plan_move`／`move_lines`；書庫頁的「儲存」把書籍資料（`plan_metadata`，同 `edit-meta`／`mark-read`）與書櫃（`plan_move`）合成 `edits::changes::apply_changes` 一個交易）。CLI 與視窗共用的流程放在領域模組（例：`maintenance::plan_clean`／`apply_clean`），視窗的列表與總覽資料放 `gui/rows/`、`gui/survey.rs`，書庫側欄的狀態（草稿、分頁圓點、多個值、清空）放 `gui/sidebar/`（純函式、有測試）。
- 會跑外部工具的長工作（轉檔）用 `Gui::spawn` 在背景執行緒跑，完成後經 `background-finished` 回 UI 執行緒，不要卡住事件迴圈。
- 子行程一律 `Command::new(程式).args([...])`，不經 shell。

## 4. 型別與命名

- 字串常數、SQL、欄寬等不留 magic value：用 `const`，成組的值用 `enum`（附 `label()`／`name()`）。
- 集合依需要選 `BTreeMap`／`BTreeSet`（輸出順序要穩定時）或 `HashMap`。排序結果要跟 Kobo 的 SQLite（binary collation＝UTF-8 位元組順序）一致時用 `String` 的 `Ord`。給人看的書名、檔名順序用 `device::natural::natural_order`（zh-TW 排序規則＋數字照數值）。
- 路徑用 `Path`／`PathBuf`；接副檔名不要用 `with_extension`（名稱含「.」會被截斷），用 `layout::sidecar`。Kobo 資料庫裡的相對路徑一律以「/」分隔，用 `layout::posix_*`。
- **名稱寫全名**，不用 `a`、`v`、`tmp` 這類縮寫。註解、文件、輸出訊息用繁體中文，只描述目前行為與原因。

## 5. 視窗（Slint）

- 畫面在 `ui/*.slint`：`theme.slint`（顏色，依 `Palette.color-scheme` 切深淺色）、`state.slint`（`AppState` global：Rust 與畫面之間的資料與 callback；書庫側欄的書籍資料欄位另成 `SidebarMeta`）、`widgets.slint`（共用元件）、`components/`（自成一塊、跟頁面無關、可放進不同頁面或側欄的元件，不直接讀 `AppState`。通用元件一律用屬性與 callback 進出，不自帶 global，例：書籍表格 `book_table.slint`、舊→新預覽 `change_preview.slint`；只有整個視窗只有一份的單例元件可以自帶 global，例：批次改標題 `batch_rename.slint` 的 `BatchRename`）、`pages/`（一頁一個檔：總覽、匯入、書庫（側欄另成 `library-sidebar.slint`，各分頁在 `pages/sidebar/`）、整理、字型與螢幕保護、筆記（整個視窗只有一份，資料放自己的 `Notes` global，書庫側欄的「筆記」分頁也讀它），共用的在 `common.slint`）、`app.slint`（主視窗）。
- 顏色、圓角、字級一律用 `Theme`，不在元件裡寫死色碼。圖示是 `ui/icons/*.svg`（24×24、stroke），用 `Icon` 的 `tint` 上色。
- 改完 UI 要實際開視窗截圖看過，深淺色都要能讀。測試寫入時用 `--volume` 指向資料庫複本、`HOME` 指到暫存目錄，不要在實機上按確認。

## 6. 裝置安全（本 repo 專屬）

- **有副作用的子命令預設 dry-run**，帶 `--apply` 才執行；dry-run 與 `--apply` 印出的動作清單必須一致。視窗則一律先顯示計畫、按確認才執行。
- **寫 `KoboReader.sqlite` 一律經 `device::database::write_database`**：它負責備份（`backups/db/`，位置見 `paths`）、在本機副本上交易、比對雜湊、整檔換回並刪掉 `-wal`／`-shm`（FAT 上 SQLite 拿不到刪除它們需要的鎖）。
  新的寫入只要傳一個在交易內執行的閉包（可以回傳自己的錯誤型別，例：`edits::EditError` 的「預覽之後被改過」，不要塞進 rusqlite 的錯誤）；失敗訊息與結束碼由 `WriteError` → `Problem` 決定。
- **CLI 寫入成功後才印「已…」的動作清單**；失敗時 stdout 不宣稱做完了。
- **唯讀查詢讀暫存複本**，不直接開裝置上的資料庫（開了就會在裝置上留下 `-wal`／`-shm`）。
- **自動歸櫃只新增不移除**；移出書櫃只在使用者明確指定時做，並以標記刪除（`_IsDeleted='true'`）處理。書要先被 Kobo 匯入（`content` 有紀錄）才能歸櫃。
- 刪除只處理明確列舉的殘留類型（`JunkKind`），垃圾桶只清內容、保留目錄本身；不碰韌體擁有的目錄（`iink`、`dict`、`fonts/kobo`、`certificates`…）。
- 刪除時容忍「檔案已不存在」：FAT 上刪除主檔會連帶移除對應的 `._` 檔。讀不到的目錄（macOS 權限）略過，不要整個失敗。

## 7. 測試

- 單元測試寫在各模組的 `#[cfg(test)] mod tests`，測純函式；共用資料在 `src/fixtures.rs`。不依賴時間、不碰實機。
- 還原修正要會變紅；失敗案例斷言原因字串；多組輸入用陣列迴圈並在 assert 訊息帶出輸入。
- 需要檔案系統的測試用 `tempfile::tempdir()`。

## 8. 行數是成本

新增 helper、模組或抽象前，先確認它能移除等量以上的程式碼，或換到型別安全這類明確的好處。
