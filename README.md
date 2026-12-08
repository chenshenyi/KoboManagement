# Kobo 管理

[![平台：macOS](https://img.shields.io/badge/平台-macOS-lightgrey)](#支援範圍)
[![Rust](https://img.shields.io/badge/Rust-1.100-orange)](https://www.rust-lang.org/)
[![介面：Slint](https://img.shields.io/badge/介面-Slint-2379F4)](https://slint.dev/)
[![授權：MIT](https://img.shields.io/badge/授權-MIT-blue)](LICENSE)

在 Mac 上用 USB 管理 Kobo 電子書閱讀器的桌面 app：匯入書（txt 自動轉繁體 epub）、改標題與書櫃、匯出筆記、換書封、清掉 macOS 留下的殘留檔，
取代在 Kobo 本機上一本一本的手動操作。

## 截圖

> 截圖準備中。

<!-- 之後放：總覽、書庫（含側欄）、筆記、匯入，深淺色各一。只用合成的假 Kobo（tests/kobo-fixture）截圖，不要用真機的書名與書櫃。 -->

## 功能

- **總覽**：機型、韌體、容量、書與書櫃數量、最後同步時間，以及「跟上次接上比較」：新增或移除的書、閱讀進度、書櫃的變化。
- **匯入書籍**：epub、kepub、pdf 直接放進 Kobo；txt 自動判斷編碼（UTF-8／GB18030／Big5）、用 OpenCC 轉成繁體（台灣用字）、
  用 kaf-cli 切章節做成 epub。匯入時可以先指定書名、作者、系列、書櫃，Kobo 匯入後一次寫進去。
  勾選「PDF 最佳化」時，PDF 先裁掉白邊、每頁轉成 Kobo Sage 螢幕大小的灰階圖再放進去，翻頁快很多（原檔不變）。
- **書庫**：可排序、篩選、自訂欄位的書籍表格；改標題、作者、出版社、系列、ISBN、簡介；加入或移出書櫃，新增、改名、刪除書櫃；
  標為已讀／未讀；批次改標題（編號樣板、取代、去前綴，可存對照表復原）；匯出 CSV。
- **Plato 書庫**：列出 Plato 書庫裡的書；勾選已在 Kobo 上的 PDF 直接最佳化（同匯入時的「PDF 最佳化」，原書檔備份在 Mac），或刪除書。
- **書封**：換 Kobo 書庫顯示的封面（可還原）；側載 epub 也可以選擇連書檔裡的封面一起換。
- **筆記**：書籤、畫線、筆記、生字本、手寫註解；依書櫃與類型篩選，匯出 Markdown、CSV、Anki；手寫頁存成 PNG 或合成 PDF；刪除側載書的筆記與生字。
- **整理**：依 `Books/<書櫃>/` 資料夾自動歸櫃；清除 Finder 垃圾桶、`._*`、`.DS_Store`、Spotlight 索引，以及「未下載」的書城書與 Google Drive 紀錄。
- **字型與螢幕保護**：加入、移除自訂字型與螢幕保護程式圖片（移除的檔案移回 Mac，不直接刪）。
- **裝置設定**：檢視並修改 `Kobo eReader.conf` 白名單裡的開關與數值（例：自動休眠、休眠時顯示書封、飛航模式）。
- **退出 Kobo**：一鍵退出，被其他程式佔用時說明是哪個程式。
- 每個功能都有對應的**命令列**子命令，方便寫腳本。

## 支援範圍

- **macOS**，只在 macOS 上建置與測試過。
- **只在一台 Kobo Sage（韌體 4.38）上使用與開發，並非每個功能都在實機上驗證過**（見「已知限制與風險」）。
  其他使用同一套資料庫（`KoboReader.sqlite`）的機型或韌體可能可用，但沒有測試；不認得的型號，總覽照實寫「型號代碼 …」。
- Kobo 以 USB 接上、掛載在 `/Volumes/KOBOeReader` 時使用。
- 介面與訊息**只有繁體中文**。

## ⚠️ 使用前請先了解

**這個工具會直接改寫 Kobo 上的檔案與資料庫（`.kobo/KoboReader.sqlite`）。** Kobo 沒有公開這個資料庫的格式，
欄位的意義是研究與實測出來的，韌體更新後可能改變。為了降低風險：

- 所有會寫入的操作都先顯示「舊值 → 新值」的計畫，按確認才執行；命令列沒加 `--apply` 只印出計畫。
- 寫入資料庫前**自動備份**；改動先在電腦上的副本完成、檢查完整性後才換回 Kobo，失敗時自動還原。
- 改設定檔、換書封、改寫書檔也各自先備份。

備份位置（照 XDG；`kobo paths` 或總覽頁的「在 Finder 顯示備份資料夾」可以直接看到）：

| 放什麼 | 位置 |
| --- | --- |
| 資料庫備份（保留最近 20 份） | `~/.local/share/kobo-management/backups/db/` |
| 設定檔、書封快取、書檔的備份 | `~/.local/share/kobo-management/backups/{conf,covers,books}/` |
| 每次接上時的裝置快照（資料庫與設定檔，保留最近 10 次連線） | `~/.local/share/kobo-management/snapshots/<序號>/` |
| 匯入時指定、等 Kobo 匯入後才寫的書籍資料 | `~/.local/state/kobo-management/pending-imports.json` |
| 從 Kobo 移除的字型、圖片與刪掉的筆記 | `~/kobo-removed/<日期>/` |
| 視窗設定 | `~/.config/kobo-management/ui.json` |

有設定 `XDG_DATA_HOME`、`XDG_STATE_HOME`、`XDG_CONFIG_HOME` 時以它們為準。**備份與快照含有你的書單與筆記，設定檔還可能有 Kobo 帳號與 Wi-Fi 資訊**，
權限設成只有本人能讀；不要分享，也不要放到會同步給別人的地方。出問題時怎麼從備份還原，見下面「常見問題」與 [docs/internals.md](docs/internals.md)。

建議第一次使用前，先把整個 `/Volumes/KOBOeReader/.kobo/` 資料夾另外複製一份。

## 安裝

### 從 Releases 下載（Apple 晶片的 Mac）

1. 到 [Releases](https://github.com/chenshenyi/KoboManagement/releases) 下載 `Kobo-Management-<版本>-macos-arm64.zip`，解壓後把「Kobo 管理.app」拖進「應用程式」。
2. **app 沒有簽章與公證**，第一次打開會被 macOS 擋下（macOS 15 起右鍵 →「打開」已經不能略過）：先打開一次讓它被擋，
   再到「系統設定 → 隱私權與安全性」，在下方「安全性」找到「Kobo 管理」被阻擋的說明，按「仍要打開」並確認。
   或在終端機執行 `xattr -dr com.apple.quarantine "/Applications/Kobo 管理.app"` 後照常打開。

app 本身不含轉檔工具（各自有自己的授權），**只有匯入 txt 與轉成 kepub 需要另外裝**，其他功能不用：

| 用途 | 工具 | 安裝 |
| --- | --- | --- |
| txt 轉繁體 epub（必要） | [OpenCC](https://github.com/BYVoid/OpenCC) | `brew install opencc` |
| txt 轉繁體 epub（必要） | [kaf-cli](https://github.com/ystyle/kaf-cli) | 沒有 Homebrew 套件：從 [Releases](https://github.com/ystyle/kaf-cli/releases) 下載檔名像 `kaf-cli_v1.3.16_darwin_arm64.zip` 的檔案（本專案用 1.3.16 建置與測試；其他版本對照檔名裡的版本與 `darwin_arm64`），解壓後把 `kaf-cli` 放進 `/opt/homebrew/bin`（沒有這個資料夾時放進 `/usr/local/bin`），再對它執行 `xattr -d com.apple.quarantine` |
| epub 轉 kepub（選用，排版與翻頁較好） | [kepubify](https://github.com/pgaskin/kepubify) | `brew install kepubify` |

app 執行時依序在 `PATH`、Homebrew 的位置（`/opt/homebrew/bin`、`/usr/local/bin`）與 mise 安裝的最新版找這些工具；從 Finder 開的 app 也找得到。
沒裝時匯入 txt 會說明缺哪個、怎麼裝；沒有 kepubify 時 epub 直接複製。

### 從原始碼建置

需要：macOS、[git](https://git-scm.com/)、[Git LFS](https://git-lfs.com/)（repo 的 git hooks 需要）、[mise](https://mise.jdx.dev/)（Rust 與打包工具都由 mise 安裝）。

```bash
git clone https://github.com/chenshenyi/KoboManagement.git
cd KoboManagement
mise trust            # 信任這個 repo 的 mise 設定
mise run package      # 安裝工具、打包成「Kobo 管理.app」並放進 ~/Applications（第一次要幾分鐘）
```

之後從 Launchpad 或 Spotlight 開「Kobo 管理」。更新程式（`git pull`）後再跑一次 `mise run package`。
mise 也會裝 OpenCC、kaf-cli 與 kepubify；從 Finder 開的 app 也找得到（用 mise 安裝目錄裡的 `latest`，mise 升級工具後不必重新打包），不必再照上面的表格另外裝。

> **注意**：mise 安裝工具時會把這個 clone 的 git hooks 指到 `.config/git/hooks`（`git config core.hooksPath`；commit 前檢查大檔與密鑰、push 時上傳 Git LFS 物件）。
> 只用不 commit 的話沒有影響；不想要可以在安裝後執行 `git config --unset core.hooksPath`。

## 快速開始

1. 用 USB 把 Kobo 接上 Mac，在 Kobo 上選「連接」，等 Finder 出現 `KOBOeReader`。
2. 開「Kobo 管理」，在「總覽」確認讀到裝置。
3. 到「匯入書籍」加入檔案（或從 Finder 拖進視窗），指定書櫃，按「預覽」再按「匯入」。
4. 按左下角「退出」，拔掉 USB，讓 Kobo 匯入新書。
5. 重新接上，到「整理」頁歸櫃，書就會出現在指定的書櫃裡。

改標題、書櫃、書籍資料都在「書庫」頁：選書 → 在右邊側欄修改 → 按「儲存」確認。**寫入完成後先按「退出」再拔 USB。**

## 視窗

左側是連線狀態、容量與各頁頁籤；Kobo 沒接上時視窗照樣會開，接上後按左下角「重新讀取」。

| 頁面 | 做什麼 |
| --- | --- |
| 總覽 | 裝置資訊、書庫數字、跟上次接上比較、還沒被 Kobo 匯入的檔案、可清除的殘留 |
| 匯入書籍 | 加入書檔、逐本指定書櫃與書籍資料、預覽後匯入 |
| 書庫 | 書籍表格；側欄依選取顯示資訊、書櫃、閱讀、筆記、檔案（含書封）分頁；多選時可批次編輯與批次改標題 |
| 筆記 | 書籤與標註、生字本、手寫三個清單；篩選、匯出、刪除 |
| 整理 | 依資料夾歸櫃、清除殘留與未下載的紀錄、暫存的匯入資料 |
| 字型與螢幕保護 | 加入、移除、預覽、改檔名 |
| 裝置設定 | 檢視與修改設定檔裡的開關與數值 |

小技巧：

- 從 Finder 把檔案拖進視窗：在匯入頁加入書，在字型與螢幕保護頁加入字型或圖片。
- 書庫表格點欄位標題排序，標題旁的漏斗依該欄篩選，「欄位」選要顯示的欄與順序；這些設定會記住。
- 有未儲存的修改時，換書、換頁、重新讀取、退出前都會先問要不要儲存。
- ⌘⇧I 進入檢查模式：點任一元件，把它的資訊（頁面、元件、目前的值）複製到剪貼簿，回報問題時可以附上；貼出前請確認裡面沒有不想公開的書名。

每一頁的完整行為見 [docs/gui.md](docs/gui.md)。

## 命令列

同一支程式帶子命令時就是命令列版，適合寫腳本；從原始碼執行時寫成 `mise run kobo -- <子命令>`。**會寫入的子命令預設只印出計畫，加 `--apply` 才執行。**

```bash
mise run kobo -- report                        # 裝置總覽
mise run kobo -- books --csv > books.csv       # 書庫清單
mise run kobo -- import 星河旅人.txt --shelf 小說  # 預覽匯入（加 --apply 才寫）
mise run kobo -- shelve --apply                # 依資料夾歸櫃
mise run kobo -- rename 星河旅人 "星河旅人（上）" --apply
mise run kobo -- notes --format anki --output notes.txt
mise run kobo -- eject                         # 退出 Kobo
mise run kobo -- --help                        # 全部子命令
```

所有子命令、參數、輸出格式與結束碼見 [docs/cli.md](docs/cli.md)。

## 已知限制與風險

- **系列、已讀／未讀**：照 calibre Kobo Utilities 的寫法改資料庫；Kobo 連網同步時可能被伺服器上的狀態改回。書城書一律不能改（同步會蓋回）。
- **改標題不改檔名**：改的是 Kobo 書庫顯示的標題；改檔名會讓 Kobo 當成另一本書，閱讀進度與書籤會掉。
- **換封面與改寫 epub**：預設只換 Kobo 的封面快取，Kobo 重新產生縮圖時（書被重新匯入、快取被清）會回到原封面。
  勾選「同時改寫書檔裡的封面」是唯一會改書檔的功能：只限沒有 DRM 的側載 epub／kepub，改前先備份，可還原成最初的書檔；
  新封面長寬比不同時，書裡的封面頁可能變形或留白。
- **設定檔寫入**：只改 `Kobo eReader.conf` 裡已經有的開關與整數，不新增鍵；寫入後要退出 USB，Kobo 才會讀到。
  關閉飛航模式後 Kobo 會連網同步，可能把其他改動蓋回。
- **手寫與生字的格式**：驗證用的實機只有折角、沒有手寫與生字；畫線、筆記、生字本、手寫的欄位與檔案格式依研究與合成資料，可能跟你的 Kobo 不同。
- **書櫃改名、刪除後的同步**：跟 Kobo 一樣標記刪除；連網同步時，雲端的書櫃可能把名稱改回或把書櫃加回來。
- **匯入時指定的書櫃與書籍資料只存在這台電腦**：歸櫃前存在 `pending-imports.json`（見上面的備份位置表），
  換電腦或清掉這個檔案，就要重新指定。
- **改名或刪除的書櫃會被歸櫃建回來**：`Books/<書櫃>/` 資料夾還在時，歸櫃（「整理」頁）會用資料夾名稱把書櫃建回來；書檔不會被搬動，要自己把資料夾改名或搬走。
- **Google Drive 的書被蓋回**：Drive 重新同步或重新下載時，改寫過的書檔可能被雲端的原檔蓋回，或被 Kobo 當成新書。
- **PDF 最佳化後不能選字、搜尋**：每頁變成一張灰階圖，目錄（書籤）也不會帶過去；圖片照 Kobo Sage 的螢幕（1440×1920）算，
  其他機型會再被縮放。少數字型或特效複雜的 PDF 可能畫得跟原檔不一樣，匯入前先看一下結果；有加密的 PDF 不能最佳化。
- **txt 一律轉成繁體**：匯入 txt 時一律用 OpenCC 轉成繁體（台灣用字），目前不能關掉；不想轉的請先自己做成 epub。
- **只有中文介面**。
- **安裝會改 git hooks**：見上面「安裝」的注意事項。
- **下載版沒有簽章與公證**：第一次打開要到「系統設定 → 隱私權與安全性」按「仍要打開」，或用 `xattr` 移除隔離標記（見「安裝」）；只提供 Apple 晶片（arm64）版。
- **FAT 檔案系統**：寫入中途斷電或拔線可能留下暫存檔，下次執行時會停下並說明處理步驟。

## 常見問題

**Kobo 接上了，但 app 說沒有連線？**
確認 Kobo 上選了「連接」、Finder 裡看得到 `KOBOeReader`，再按左下角「重新讀取」。

**說「上次的寫入被中斷」，什麼都不能做？**
Kobo 上留著上次沒寫完的暫存檔。照畫面（或 `kobo report`）列出的步驟處理：程式會先檢查主檔，告訴你是刪掉暫存檔就好，還是要從哪一份備份還原。

**不能寫入，說 Kobo 還有沒寫回的交易（`-wal`）？**
Kobo 還在用資料庫。先在 Kobo 上正常退出 USB 或開關機一次，再接上。

**退出時說「被佔用」？**
有程式開著 Kobo 裡的檔案（Finder 視窗、預覽、停在 Kobo 資料夾的終端機）。關掉後再按一次「退出」。

**改壞了怎麼辦？**
寫入前都有資料庫備份。把 `~/.local/share/kobo-management/backups/db/` 裡寫入前那份複製回 `/Volumes/KOBOeReader/.kobo/KoboReader.sqlite`，
刪掉同資料夾的 `KoboReader.sqlite-wal`、`KoboReader.sqlite-shm`（若存在），再退出 USB。還原之前不要再做任何寫入。

**刪掉的字型、圖片、筆記在哪？**
在 Mac 的 `~/kobo-removed/<日期>/`。字型與圖片可以再加回 Kobo；筆記只另存一份 JSON 供參考，要還原請用資料庫備份。

## 回報問題與參與開發

- 回報問題或提議功能：開 [issue](https://github.com/chenshenyi/KoboManagement/issues/new/choose)。
  **請不要附上真實的 `KoboReader.sqlite`、`Kobo eReader.conf`、裝置快照或含書名的截圖**，裡面可能有帳號、序號與你的書單。
- 安全性問題（可能損壞 Kobo 資料、洩漏個人資料）請照 [SECURITY.md](.github/SECURITY.md) 私下回報。
- 想改程式：見 [docs/development.md](docs/development.md) 與 [`.claude/CLAUDE.md`](.claude/CLAUDE.md)（開發規則、架構、測試與驗證紀錄）。

## 授權

[MIT](LICENSE)。

**Slint 的標示**：視窗介面用 [Slint](https://slint.dev/) 建置。依 Slint 的 Royalty-free License 使用時，
必須在 app 裡顯示 Slint 的標示（`AboutSlint` 元件）或在公開的網頁標示 Slint，所以**總覽頁底部的 `AboutSlint` 不可移除**
（本專案的 MIT 授權只涵蓋這個 repo 的程式碼，不改變 Slint 本身的授權條件）。條款見 [slint.dev/terms-and-conditions](https://slint.dev/terms-and-conditions)。

## 致謝

- [OpenCC](https://github.com/BYVoid/OpenCC)：簡繁轉換（`s2twp`，台灣用字與慣用詞）。
- [kaf-cli](https://github.com/ystyle/kaf-cli)：txt 轉 epub、自動切章節。
- [kepubify](https://github.com/pgaskin/kepubify)：epub 轉 kepub（選用）。
- [Slint](https://slint.dev/)：視窗介面。
- [ICU4X](https://github.com/unicode-org/icu4x)：依 zh-TW 慣例（筆畫）排序書名。
- [SQLite](https://sqlite.org/) 與 [rusqlite](https://github.com/rusqlite/rusqlite)：讀寫 Kobo 資料庫。
- [calibre](https://calibre-ebook.com/) 的 Kobo Utilities 外掛與 [MobileRead wiki](https://wiki.mobileread.com/wiki/Kobo_Configuration_Options)：
  Kobo 資料庫與設定檔欄位的研究。

本專案與 Rakuten Kobo 無關；Kobo 是 Rakuten Kobo Inc. 的商標。
