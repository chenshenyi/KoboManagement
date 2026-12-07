# CLAUDE.md

這個 repo 是管理 Kobo 電子書閱讀器的工具，Rust 寫的：平常用的是打包好的視窗 app「Kobo 管理.app」（Slint，畫面在 `ui/`），
同一支執行檔帶子命令時是命令列版（`src/cli/`）；模組分工見 `docs/development.md` 的「程式結構」。2026-11-23 從 Python 版改寫，CLI 輸出逐位元組比對過。
Kobo 以 USB 連線、掛載在 `/Volumes/KOBOeReader` 時使用，會直接改裝置上的檔案與 `KoboReader.sqlite`，改動要保守。

## 文件分工

- `README.md` 只寫給使用者：功能、安裝、快速開始、用法摘要、已知限制、備份位置。開發內容不放 README。
- `docs/development.md`：環境、mise 任務、改動流程、假 Kobo 與黑箱驗證、故障注入、程式結構。
- `docs/internals.md`：寫入資料庫的流程、管理書櫃、匯入 txt 與暫存的書籍資料、檔案位置（XDG）、裝置快照。
- `docs/cli.md`：每個子命令的完整規則、輸出格式與結束碼；`docs/gui.md`：視窗每一頁的完整行為。
- 改了行為就改對應的文件；使用者看得到的限制（同步會蓋回、格式依研究…）同時更新 README 的「已知限制與風險」。

## 工作方式

**從最新的 `master` 開分支、一個主題一支 PR，不直接 push `master`。** commit 分主題：一次改動一個 commit，
訊息寫清楚「為什麼」，尤其是實測出來的 Kobo／FAT 行為。PR 用 `.github/PULL_REQUEST_TEMPLATE.md`。

推之前跑 `mise run check`，必須全過；CI（`.github/workflows/ci.yml`）在 macOS 上跑同樣的 `check` 與 `blackbox`。
改到 CLI 的行為（輸出、寫入、錯誤訊息）時另外跑 `mise run blackbox`（`tests/blackbox/`，對合成的假 Kobo 跑 release 版；
輸出有意改變時加 `-- --update-golden` 並檢查 golden 的 diff）。
`mise install` 會把 git hooks 指到 `.config/git/hooks`：commit 前擋下沒走 Git LFS 的大檔與密鑰，push 時上傳 LFS 物件。
**測試資料一律合成**：真機的書名、書櫃名、人名、序號、帳號、同步時間、設定檔內容不進 repo（含 PR 描述、issue 與截圖）。

## 硬規則

1. **一律 `mise run <task>`**（`mise tasks` 列出全部，設定在 `.config/mise/config.toml`）。日常使用只要 `mise run package`。
2. **根目錄保持乾淨**：工具設定放 `.config/`、Claude 相關放 `.claude/`、打包素材放 `packaging/`、文件放 `docs/`、GitHub 的設定與範本放 `.github/`；細節見 `.claude/rules/repo/folders.md`。
3. **資料夾項目數**：檔案與子資料夾分開算，超過 5 個考慮再分一層、超過 12 個一定要拆；`.rs` 檔不超過 400 行（`mise run tree`）。
4. **Lint 只能更嚴**：`Cargo.toml` 的 `[lints]` 與 `.config/clippy.toml` 不放寬；例外用最小範圍的 `#[expect(..., reason = "...")]`，不寫 `#[allow]`。
5. **本機資訊不進 git**：本機路徑、帳號、只在某台機器成立的做法不寫進任何進 git 的檔案（`.claude/rules/repo/local-knowledge.md`）。
6. **二進位素材走 Git LFS**（`.gitattributes`）；SVG 是文字，照一般檔案。
7. **外部工具放 mise 的 `[tools]` 固定版本**（kaf-cli、kepubify 走 github backend、OpenCC 走 pipx backend；給開發與測試用），以子行程呼叫（`import/converters.rs`）；
   不把執行檔放進 repo 或 .app，執行時在 `PATH`、Homebrew 與 mise 的 `latest` 位置找（`import::tools::find_tools`），找不到只停用需要它的轉檔，`require_tool` 的提示寫安裝方式（`Tool::install_hint`）。
   OpenCC 不換成純 Rust 的 ferrous-opencc：斷詞跟官方不同（見 `converters.rs` 開頭）。
   PDF 最佳化用純 Rust 的 hayro（cargo 依賴，`import/pdf/`），不是外部工具；輸出檔每頁的頁面對應格式見 `docs/cli.md`「PDF 最佳化」，改格式要升 `/Version`。
8. **所有功能都要做進視窗**：GUI 只做輸入與確認，邏輯呼叫跟 CLI 相同的函式，不要在 `src/gui/` 另寫一份；
   CLI 保留給腳本與比對輸出用。

Rust 的細則在 `.claude/rules/code/`（碰到 `.rs`、`.slint` 自動載入）。

## 裝置的硬規則

細節在 `.claude/rules/code/rust.md` 第 6 節。

1. **寫資料庫一律經 `device::database::write_database`**（檢查殘留與鎖、本機副本上交易、備份、比對雜湊、暫存檔 rename 取代、失敗還原；
   流程見 `docs/internals.md`「寫入資料庫」、結束碼 3／4／5 見 `docs/cli.md`），不另開連線直接寫裝置；唯讀查詢讀暫存複本，不直接開裝置上的資料庫。
2. **自動歸櫃（`shelve`／「整理」頁）只新增不移除，只依 `Books/<書櫃>/` 資料夾**；移出書櫃只在使用者明確指定時做（`move`／「書櫃」頁；整個書櫃改名或刪除是 `shelf`／「管理書櫃」，`edits/shelving/manage.rs`），
   跟 Kobo 一樣標記 `_IsDeleted='true'`、`_IsSynced='false'`，不實際刪列。
   書要先被 Kobo 匯入才能歸櫃（流程：匯入 → 退出 USB → 重新連線 → 歸櫃）。
   匯入時指定的書籍資料不改書檔，先存在 XDG state 的 `pending-imports.json`，歸櫃時跟資料夾歸櫃同一個交易寫進資料庫（`import::pending`）。
3. **受管理的資料夾（`fonts/`、`.kobo/screensaver/`）只經 `managed::adding`／`managed::removing` 寫**：原樣複製、不覆蓋同名檔、
   空間不足時複製前拒絕；移除是移回 Mac 的 `~/kobo-removed/<日期>/`，不丟 `.Trashes`。`fonts/kobo/` 是韌體字型，不列出、不移除、不寫；
   不寫 `.kobo/fonts.sqlite`（Kobo 自己重新掃描），這裡不改 `Kobo eReader.conf`（只讀 `readingFontFamily`、`ShowBookCover` 來提示）。
4. **不碰韌體擁有的目錄**：`.kobo/iink`、`.kobo/dict`、`fonts/kobo`、`.kobo/certificates`、`device.salt.conf`，
   以及 `My Notebooks`、`已匯出*` 這類韌體會重建的空資料夾。
5. Kobo 透過 Google Drive 下載的書在 `.kobo/google_drive/`；`GDriveItem` 只是 Drive 清單的快取，刪本機檔不會刪 Drive 上的檔。
6. **txt 匯入不論原始編碼（GB18030／Big5／UTF-8 帶 BOM…）讀進來後一律存成不帶 BOM 的 UTF-8**（`converters::to_utf8`），
   之後的 OpenCC、kaf-cli 都只吃 UTF-8；新增任何寫 txt 的步驟都要走這條。
7. **書檔只有兩個例外入口會改：一個是 `covers::book`（`cover set --book-file`／書封區塊勾選「改寫書檔」）**，只換 epub／kepub 裡已宣告的封面圖（沒宣告時新增一張、OPF 只插入兩行），
   有 `encryption.xml`／`rights.xml` 一律拒絕；備份到 `backups/books/`、暫存檔換回、寫後比對、失敗換回（`covers::book::store`）。
   另一個是 `plato::optimizing`（`optimize`：已在 Kobo 上的 PDF 直接最佳化），換檔一樣經 `BookWriter`（備份副檔名跟書檔相同），
   換完同一次把 Plato 的書庫資料搬到新識別碼（`Database::rekey`），否則 Plato 會重新讀書籍資料、蓋掉改過的標題。
   其他功能一律不改書檔，新增會改書檔的功能要走同一套保護。
8. **改 `Kobo eReader.conf` 一律經 `device::conf::writing::apply_conf`**（白名單裡、檔案已有的布林／整數鍵；逐行換值、其餘位元組不變、
   備份到 `backups/conf/`、暫存檔換回、寫回前比對預覽時的內容、失敗還原），不新增鍵、不重新產生整個檔案；
   白名單外的鍵名不顯示也不印出（可能含個人資訊）。
9. **刪除筆記與生字只經 `edits::notes::apply_deletion`**（`delete-notes`／`delete-words`）：只刪側載書的折角／畫線／筆記，
   書城書與手寫（`Type='markup'`）不刪、多選時略過並說明，`Hidden` 的列不碰；`Bookmark`、`WordList` 是真的刪列。
   交易內再確認 `BookmarkID`＋`Text`＋`Annotation`（生字比 `Text` 仍在），一筆不符整批不寫；範圍刪除（`--book` 等）的 `--apply` 必帶確認碼，交易內重算比對。
   被刪的整列交易內先寫暫存檔，寫入成功才定案到 `~/kobo-removed/<日期>/notes/`（只供參考，沒有加回去的指令）。

10. **裝置快照（`device::snapshot`）對 Kobo 只讀**：讀取前存資料庫與 `.kobo` 設定檔到 `<資料>/kobo-management/snapshots/<序號>/`，每台分開、一次連線一份；
   `write_database` 寫入成功後把寫完的雜湊記到這次連線的快照，重讀時不換「跟上次接上比較」的基準（比檔頭短的 `-wal` 視同沒有）；輪替以同一台的連線為單位；存不了只警告。

## 電腦上的檔案位置（XDG）

備份、視窗設定等照 XDG 放（`paths`，`kobo paths` 列出）：備份在 `${XDG_DATA_HOME:-~/.local/share}/kobo-management/backups/{db,conf,covers,books}`、裝置快照在同一層的 `snapshots/`，
視窗設定在 `${XDG_CONFIG_HOME:-~/.config}/kobo-management/ui.json`。舊位置（`~/kobo-backup-db/`、`~/Library/Application Support/KoboManagement/ui.json`）
第一次執行時複製並比對、舊的保留（`paths::migration`）。黑箱把四個 `XDG_*` 與 `HOME` 都指到暫存目錄。

## 本地快取清理（clean）

`maintenance/cache.rs` 刪的是 Kobo 資料庫裡「顯示未下載」的紀錄，不是雲端上的東西：
`GDriveItem` 中沒下載的列；書城沒下載的書的 `content`（含 `BookID` 指向它的列）、`volume_tabs`、`ShelfContent` 與
`.kobo-images` 裡以 ImageId 開頭的封面。2026-11-09 查過整個資料庫，沒下載的書城書只出現在 `content` 與 `volume_tabs`。
新增要刪的表時，先用同樣方法確認哪些表有參照。

## 實測過的行為

- `KoboReader.sqlite` 是 WAL 模式。在 macOS 上開啟裝置（FAT）上的資料庫，關閉後 `-wal`／`-shm` 不會被刪掉；
  唯讀模式（`mode=ro`）直接開不起來。
- FAT 上 macOS 的 `._*` 跟主檔綁在一起：刪掉主檔，對應的 `._` 檔會一起消失。
- 在 Finder 刪除裝置上的檔案只會搬到 `.Trashes/<uid>`，不清垃圾桶就一直佔空間。
- `GDriveItem.Path`（以 `/` 開頭）接在 `file:///mnt/onboard/.kobo/google_drive` 後面就是下載後的 ContentID；
  2026-11-09 實測 23 本已下載的全部對得上。
- 簡體 GBK 的 txt 用 Big5 解碼常常不會報錯（反之亦然），編碼判斷不能只看「解得開」，要看常用字（`converters::decode_text`）。
- `encoding_rs` 的 Big5 是 WHATWG 版（含 HKSCS），比傳統 Big5 收得多；`converters::is_traditional_big5` 擋掉多出來的部分，
  可解碼的格子跟 Python 的 big5 逐格相同（符號對照用 CP950 版，例：A1E3 是全形「～」）。
- macOS 的權限保護（TCC）可能不讓 terminal 讀 `/Volumes/KOBOeReader/.Trashes`；掃描時略過讀不到的目錄，不整個失敗。
- kaf-cli 的 `-author` 預設是 `YSTYLE`、`-tips` 預設會加教學頁、`-cover` 預設讀工作目錄的 `cover.png`；
  呼叫時一律明確帶 `-author`、`-tips=false`，並在暫存目錄執行。
- 2026-11-24 在 FAT32 磁碟映像（`hdiutil create -fs MS-DOS`，macOS 以 msdos 掛載）實測：暫存檔 rename 取代 `KoboReader.sqlite`、
  fsync、失敗還原都正常；寫入後不留 `-wal`／`-shm`。
- macOS 內建的 sqlite3（含 Python 的 `sqlite3`）預設保留 WAL 檔，關閉後 `-wal`／`-shm` 還在；rusqlite（bundled）會刪掉。
- 2026-11-25 查真機快照（韌體 4.38）的 `content`：沒有系列的書 `Series`／`SeriesID`／`SeriesNumber` 是 NULL、`SeriesNumberFloat` 是 0.0；
  側載 epub 的 `ISBN` 欄放的是 epub 的識別碼（`urn:uuid:…`），不是 ISBN；章節列（`ContentType` 9）的 `Attribution` 全是 NULL；
  `FirstTimeReading` 存文字 `'true'`／`'false'`。`edit-meta`／`mark-read` 照這些慣例寫（`edits/metadata/`）。
- 2026-11-25 用真機快照（韌體 4.38，兩份）驗證封面快取路徑：`.kobo-images/<h & 0xff>/<(h >> 8) & 0xff>/<ImageId> - <種類>.parsed`，
  `h` 是 Qt 的 `qHash` 對 `ImageId` 的 **UTF-16 code unit** 累加（照 calibre 用 UTF-8 位元組算，中文書名只對得上 6 本）；
  28 本的 84 個快取檔全部對上，`content.ImageId` 都等於 `ContentID` 把 `/`、空白、`:`、`.` 換成 `_`。
  三種快取都是 300 DPI 的 JPEG，等比例放進 1404×1872、355×530、149×223（`covers/`）。
- 2026-11-25 在 FAT32 磁碟映像（`hdiutil attach`）實測 `diskutil`：`info -plist <掛載點>` 的 `RemovableMediaOrExternalDevice`、`Ejectable`
  都是 true（內建磁碟的 `/` 都是 false）；路徑不是掛載點（子資料夾、一般資料夾）時結束碼 1、原因在 plist 的 `ErrorMessage`
  （`Could not find disk: …`）。有程式開著檔案時 `diskutil eject` 結束碼 1，訊息含 `dissented by PID … (程式)`；
  只是 shell 的工作目錄停在磁碟裡不會擋住退出（`device/eject.rs`）。
- 從 Finder 開 `.app` 時 PATH 只有系統目錄，找不到 mise 或 Homebrew 裝的 opencc、kaf-cli、kepubify；`import::tools::find_tools` 在 PATH 之後
  補上 Homebrew 的 `/opt/homebrew/bin`、`/usr/local/bin`，最後是 mise 安裝目錄裡的 `latest` 連結（`<mise 資料目錄>/installs/<工具>/latest/…`，
  mise 安裝時自動建立、指向最新裝的版本；2026-11-29 實測 pipx、github backend 都有）。不把建置機器的工具目錄編進執行檔；
  代價是 app 用這台電腦上最新裝的版本，不一定是 `[tools]` 固定的那個。
