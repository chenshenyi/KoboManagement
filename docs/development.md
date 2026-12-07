# 開發

給要改程式的人（含 Claude）。規則的總覽在 [`.claude/CLAUDE.md`](../.claude/CLAUDE.md)，Rust／Slint 細則在 [`.claude/rules/`](../.claude/rules/)；
這份是環境、任務、測試、黑箱與程式結構。

## 環境

所有工具（Rust、kaf-cli、kepubify、OpenCC、檢查與打包工具）都由 [mise](https://mise.jdx.dev/) 依 `.config/mise/config.toml` 固定版本安裝，不需要另外裝：

```bash
mise trust          # 第一次 clone 後信任這個 repo 的 mise 設定
mise install        # 安裝 [tools]；postinstall 會把 git hooks 指到 .config/git/hooks、設定 Git LFS
```

**注意**：`mise install` 會執行 `git config core.hooksPath .config/git/hooks`（commit 前擋下沒走 Git LFS 的大檔與密鑰、push 時上傳 LFS 物件）。
不想要 repo 的 hooks 時，裝完後 `git config --unset core.hooksPath`。個人的 mise 覆寫寫在 gitignored 的 `*.local.toml`。

mise 裝的 kaf-cli、kepubify、OpenCC 給測試與從終端機跑的命令列版用。程式執行時依序在 `PATH`、Homebrew 的位置（`/opt/homebrew/bin`、`/usr/local/bin`）
與 mise 安裝目錄裡的 `latest`（`<mise 資料目錄>/installs/<工具>/latest/…`，資料目錄照 mise 的規則：`MISE_DATA_DIR`、`$XDG_DATA_HOME/mise`、`~/.local/share/mise`）找轉檔工具，
不把建置那台電腦的路徑編進執行檔（`import::tools::find_tools`）；所以從 Finder 開的 .app 也用得到 mise 裝的工具。
`latest` 指向這台電腦上最新裝的版本，不一定是 `[tools]` 固定的那個；`[tools]` 的 backend 或工具名稱改了，`Tool::mise_latest` 要一起改。

## mise 任務

一律 `mise run <task>`（`mise tasks` 列出全部）：

| 任務 | 做什麼 |
| --- | --- |
| `package` | 打包成「Kobo 管理.app」（含圖示）並安裝到 `~/Applications` |
| `release` | 打包發佈用的 `target/release/Kobo-Management-<版本>-macos-arm64.zip`（只在 Apple 晶片的 Mac 上跑）：.app 以 `ditto -c -k --norsrc --noextattr --keepParent` 壓縮，不含第三方轉檔工具；執行檔裡的 repo 路徑換成 `.`、家目錄換成 `~`，還留有 repo 路徑、家目錄或使用者名稱時不壓縮，壓縮後確認 zip 裡只有 `kobo`、`Info.plist`、`AppIcon.icns` |
| `kobo -- <子命令>` | 執行命令列版（參數接在 `--` 後面），有改動會先重新編譯 |
| `fmt` | 格式化 Rust |
| `check` | commit 前跑的全部檢查：格式、LFS 大檔、密鑰（betterleaks）、資料夾規模（sloc-guard）、clippy、測試、cargo-deny、cargo-machete |
| `blackbox` | 黑箱驗證：編譯 release 版，對合成的假 Kobo 跑每個子命令並檢查資料庫與檔案（不在 `check` 裡） |
| `lint`／`test`／`tree`／`deny`／`machete`／`secrets` | `check` 的各個步驟，可單獨跑 |

```bash
mise run blackbox                     # 印出摘要（略過也算失敗）
mise run blackbox -- --update-golden  # 唯讀子命令的輸出有意改變時，改寫 tests/blackbox/golden/（要檢查 diff）
```

## 改動流程

1. 從最新的 `master` 開分支，一個主題一支 PR；commit 訊息寫清楚「為什麼」，尤其是實測出來的 Kobo／FAT 行為。
2. 推之前本機跑 `mise run check`，必須全過；改到命令列的行為（輸出、寫入、錯誤訊息）另外跑 `mise run blackbox`。
3. 開 PR（範本在 `.github/PULL_REQUEST_TEMPLATE.md`）：寫出動機、改了什麼、怎麼驗證；改到畫面時附深淺色截圖。
   CI（`.github/workflows/ci.yml`，macOS）跑跟本機相同的 `check` 與 `blackbox`；裡面的 action 釘 commit SHA，Dependabot（`.github/dependabot.yml`）每週開 PR 更新。
4. 測試資料一律合成，**不要把真機的書名、書櫃名、序號、帳號、設定檔內容放進 repo**（含 issue、PR 描述與截圖）。

## 假 Kobo 與黑箱驗證

假 Kobo（韌體 4.38 結構，內容全部合成）在 `tests/kobo-fixture/`：`schema.sql` 是真機快照的 `.schema`、`data.sql` 是合成的
資料庫內容，`fixture.py` 再補上磁碟上的書檔與殘留。`python3 -I tests/kobo-fixture/fixture.py <目錄>` 建一台出來手動試
（`--volume <目錄>/KOBOeReader`，寫入時 `HOME` 指到 `<目錄>/home`）；Rust 測試要完整結構時，
對 `rusqlite::Connection` 依序 `execute_batch(include_str!(…/schema.sql))`、`execute_batch(include_str!(…/data.sql))`。

黑箱驗證的限制：

- 跑在 macOS 的暫存目錄（APFS），測不到 FAT 上的行為：SQLite 關閉後不會刪 `-wal`／`-shm`、刪主檔會帶走 `._*`。
  「空的 `-wal`／`-shm` 不擋寫入、寫完要清掉」是手動放空檔模擬的。
- fixture 跟真機資料庫的差異：`DbVersion` 沒有列、沒有 `Event` 的資料（只有書、書櫃、Drive 清單、閱讀紀錄用的幾筆 `Bookmark`
  與書籍資料用的作者、讀音、系列、合成的生字本）；
  頁大小設成跟真機一樣的 1024。改到這些表的功能要先補 `data.sql`。
- golden 比對前會把容量那一行、暫存路徑與備份時間換成固定字樣。
- 已知缺口（`cases.py` 的 `KnownGap`）：app 還沒做到的行為。實際失敗的斷言必須恰好是登記的那些，多了、少了或全部通過都算失敗；
  golden 的缺口另把 app 目前的輸出放在 `golden/known-gap/`，`--update-golden` 只改寫那一份，`golden/` 的正確輸出一律手寫。

## 故障注入

寫入流程的故障注入（只在 debug 建置或 `--features fault-injection` 有效，release 版不會讀）：
`KOBO_FAULT=fault:<注入點>[,…]`，注入點有 `after-copy`、`before-rename`（裝置沒動）、`rename-lost`（rename 回錯且主檔已不在）、
`after-rename`、`verify`（要還原）、`restore`（還原也失敗）。例：`KOBO_FAULT=fault:after-rename cargo run -- rename 書 新標題 --apply --volume <複本>`。

## 程式結構

```
src/main.rs            入口：沒帶參數開視窗，否則跑子命令
src/paths/             電腦上的檔案位置（XDG：設定、資料（備份）、狀態、快取）與從舊位置複製過來（migration）
src/problem.rs         錯誤模型（Usage／Fatal）
src/cli/               命令列：參數解析（mod.rs、rename-batch 的 batch.rs）與各子命令的輸出（commands.rs）
src/gui/               視窗：狀態與共用動作（shell）、從 Finder 拖檔（finder_drop，winit 的用法只在這裡）、寫到畫面（view/）、各頁事件（pages/）、總覽資料（survey）、清單資料（rows/，裝置設定頁的草稿 conf）、
                       書庫側欄的草稿與分頁（sidebar/：書籍資料 meta、書櫃 shelves）、側欄的書封區塊（cover/）、書籍表格（table/）、本機視窗設定 ui.json 的讀寫（settings/）、
                       批次改標題（batch_rename/：狀態邏輯 state、事件 actions、畫面 view）、檢查模式的元件資訊（inspect/：找元件、排版 report）、筆記頁的篩選、匯出與刪除的勾選（notes/：deleting）、手寫頁的預覽（notes/）
src/device/            Kobo 裝置：目錄結構與容量（layout）、讀書庫（library）、寫資料庫的唯一入口與備份（database/）、排版文字（report）、
                       總覽的裝置資訊（info：.kobo/version、同步時間解碼）、閱讀紀錄與 Markdown 匯出（reading/）、書籤標註與生字本的列出、篩選與匯出、手寫註解的合成與 PNG／PDF 匯出（notes/markups/）、Kobo eReader.conf 的白名單、讀取與逐行寫入（conf/：keys、writing）、
                       讀取時存的裝置快照與跟上次接上的差異（snapshot/：資料夾 store、差異 changes）
src/edits/             改書庫：歸櫃與移動書櫃（shelving）、改標題（renaming）、書籍資料與書櫃一次寫入（changes）、找書（lookup）、
                       批次改標題（batch/：樣板 template、對照表 table、存對照表 saving）、刪除筆記與生字（notes/：另存被刪內容 saved）、
                       書籍資料與已讀／未讀（metadata/：欄位讀取 record、格式檢查 checks、預覽與寫入 writing、唯讀資訊 info）
src/import/            匯入流程與外部工具、txt 編碼判斷（converters）、PDF 最佳化（pdf/：裁白邊 geometry、hayro 點陣化 render、寫出 PDF 與頁面對應 writing）
src/covers/            換書封：封面快取的路徑（ImageId 與雜湊）、縮放與編碼（rendering）、原封面備份（backup）、預覽／寫入／還原（writing）、
                       改寫 epub 書檔裡的封面（book/：zip 讀寫 archive、找封面 package、備份寫入還原 store）
src/managed/           受管理的資料夾（fonts/、.kobo/screensaver/）：列出、加入（adding）、移回 Mac（removing）、圖片改檔名（renaming）、字型與圖片資訊
src/fixtures.rs        測試共用資料
ui/                    Slint 畫面：theme、state、widgets、app 與 pages/（書庫側欄的分頁在 pages/sidebar/）、可放進不同頁面的元件 components/（批次改標題、舊→新預覽、檢查模式）、icons/
packaging/             app 圖示（icon.svg）與打包腳本（package.sh）
tests/kobo-fixture/    假 Kobo：schema.sql、data.sql、fixture.py（建檔案）
tests/blackbox/        黑箱驗證：run.py（入口）、cases.py、managed_cases.py、batch_cases.py、meta_cases.py、cover_cases.py、book_cover_cases.py、notes_cases.py、settings_cases.py（案例）、harness.py（執行與比對）、golden/
build.rs               編譯 ui/app.slint（cupertino 樣式、帶 Slint 除錯資訊）、編進 git commit
.config/               mise、rustfmt、clippy、sloc-guard、cargo-deny 設定與 git hooks
docs/                 使用與開發文件（視窗、命令列、寫入流程、開發）
.github/              CI、issue 與 PR 範本、安全回報說明（SECURITY.md）
```
