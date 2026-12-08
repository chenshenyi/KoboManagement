# 命令列

同一支程式帶子命令時是命令列版（留給腳本與比對輸出用），沒帶 `--apply` 只印出將執行的動作：

```bash
mise run kobo -- report | books [--unshelved | --csv] | shelves | diff   # diff 見 internals.md 的「裝置快照與 diff」； --csv：書庫表格的預設欄位與預設順序，見「書庫匯出 CSV」
mise run kobo -- shelve [--apply]
mise run kobo -- pending [--clear [--stale] [--apply]]   # 匯入時暫存的書籍資料
mise run kobo -- clean [--apply]
mise run kobo -- import FILE... [--shelf 名稱] [--author 作者] [--encoding auto|utf-8-sig|gb18030|big5]
                  [--title 標題] [--publisher …] [--language …] [--series 名稱 [--series-number 集數]] [--description …]
                  [--add-shelf 書櫃]... [--cover 圖片] [--optimize-pdf] [--apply]   # 書籍資料歸櫃時才寫進資料庫；--cover 只用在 txt；--optimize-pdf 見「PDF 最佳化」
mise run kobo -- delete 書... [--apply]          # Plato 書庫：刪除書，見「刪除書（delete）」
mise run kobo -- optimize 書... [--apply]        # Plato 書庫：直接最佳化 Kobo 上的 PDF，見「PDF 最佳化」
mise run kobo -- rename 書 新標題 [--apply]
mise run kobo -- rename-batch 書... --template 樣板 [--start N] [--allow-duplicates] [--save-csv 檔案.csv [--overwrite-csv]] [--apply]
mise run kobo -- rename-batch 書... --replace 文字 --with 文字 [--leading-only] | --strip-prefix 前綴 [--apply]
mise run kobo -- rename-batch --order-file 檔案.csv --template 樣板 [--apply]
mise run kobo -- rename-batch --from-csv 檔案.csv [--reverse] [--apply]
mise run kobo -- move 書... --to 書櫃 [--keep] [--apply]
mise run kobo -- move 書... --remove-from 書櫃 [--apply]
mise run kobo -- shelf create 書櫃 [--apply] | rename 書櫃 新名稱 [--apply] | delete 書櫃 [--apply]
mise run kobo -- book-info 書
mise run kobo -- edit-meta 書... [--title 標題] [--author 作者] [--publisher 出版社] [--description 簡介] [--language 代碼] [--isbn ISBN]
                 [--series 系列 [--series-number 集數]] [--clear author|publisher|description|language|isbn|series]... [--expect 欄位=值]... [--apply]
mise run kobo -- mark-read 書... [--apply] | mark-unread 書... [--apply]
mise run kobo -- reading-log [--output 檔案.md]
mise run kobo -- notes [--book 書] [--kind dogear|highlight|note|markup]... [--search 文字] [--format markdown|csv|anki] [--output 檔案 [--overwrite]]
mise run kobo -- words [--book 書] [--dictionary 字典] [--search 文字] [--format markdown|csv|anki] [--output 檔案 [--overwrite]]
mise run kobo -- delete-notes [--id BookmarkID]... [--book 書] [--kind dogear|highlight|note]... [--search 文字] [--apply [--expect 確認碼]]
mise run kobo -- delete-words 單字... [--apply [--expect 確認碼]]
mise run kobo -- markups [--book 書] [--png 資料夾 | --pdf 檔案.pdf [--overwrite]]
mise run kobo -- fonts list | add 檔案... [--keep-both] [--apply] | remove 檔名... [--apply]
mise run kobo -- screensaver list | add 檔案... [--keep-both] [--apply] | remove 檔名... [--apply] | rename 檔名 新檔名 [--apply]
mise run kobo -- cover show 書 | set 書 圖片 [--book-file] [--apply] | restore 書 [--book-file] [--apply]
mise run kobo -- settings list | set 鍵=值... [--confirm-warning] [--apply]
mise run kobo -- eject [--ignore-interrupted]
mise run kobo -- paths                     # 這台電腦上的備份與設定位置（XDG）
mise run kobo -- gui [--tab overview|import|library|tidy|fonts|settings|notes|plato]   # rename、shelves 是舊名，開到書庫的「資訊」「書櫃」分頁
```

「書」可以是相對路徑、檔名、去掉副檔名的檔名（`.kepub.epub` 整段去掉，`星河旅人.kepub.epub` 打 `星河旅人` 即可）或目前標題。
對到多本時不會猜，會列出候選要求改用完整路徑：例如同時有 `A.epub` 與 `A.kepub.epub` 時，打 `A` 會對到 2 本。

## PDF 最佳化（import --optimize-pdf、optimize）

匯入時加 `--optimize-pdf`（視窗：匯入頁的「PDF 最佳化」）時，PDF 不直接複製，而是在 Mac 上先處理再放進 `Books/`（檔名不變），其他格式不受影響：

1. 用 [hayro](https://github.com/LaurenzV/hayro)（純 Rust，不用另外安裝）把每頁畫成長邊 400 像素的小圖，找出有內容的範圍（略過零星雜點）。
2. 奇數頁、偶數頁各取多數頁的版心（四邊各取第 10／90 百分位），再跟該頁自己的內容合併，四周留 1.5% 空白：
   內容少的頁（章節最後一頁）跟其他頁同樣縮放，滿版的封面、插圖不會被裁掉。
3. 每頁的保留範圍等比例縮放到 Kobo Sage 的螢幕（1440×1920）內，畫成 16 階灰（4 位元，Kobo 的電子紙也是 16 階）、zlib 壓縮。
4. 寫成每頁一張圖的 PDF：頁數、頁序不變，原檔的標題、作者照原本的位元組寫回；先寫成同資料夾、以「.」開頭的暫存檔再改名，Kobo 不會匯入寫到一半的檔。

所有頁面用全部 CPU 核心平行處理。不能選字、搜尋，目錄（書籤）不帶過去；有加密或讀不懂的 PDF 停在那一本並說明（不勾就照原樣複製）。
PDF 沒內嵌中日文字型時改用 macOS 內建的黑體（`STHeiti Medium.ttc`，沒有時 `Hiragino Sans GB.ttc`）。

每頁記下對應原檔的範圍（頁面對應），讓之後在最佳化過的檔上寫的手寫筆記對得回原檔：

| 位置 | 鍵 | 內容 |
| --- | --- | --- |
| 目錄（Catalog） | `/KoboManagement` | `/Version 1`、`/SourceSHA256`（原檔 SHA-256，十六進位小寫）、`/SourcePages`（原檔頁數） |
| 每頁 | `/KoboManagementSource` | `/Page`（原檔頁碼，從 0 起算）、`/Box [x0 y0 x1 y1]`（原頁的顯示座標） |

顯示座標的單位是點，左上為原點、向下為正，已套用原頁的 `/Rotate` 與 `CropBox`（跟 MuPDF 的頁面座標相同）。
輸出頁的 `MediaBox` 是 `[0 0 寬 高]`、寬高等於 `Box` 的寬高，所以輸出頁上的 (u, v) 就是原頁的 (x0 + u, y0 + v)，不用縮放。

### 已在 Kobo 上的書（optimize）

`optimize 書...` 直接最佳化 Plato 書庫裡已有的 PDF（「書」是 Plato 的識別碼、路徑、檔名或標題），處理方式同上，只是原地換掉書檔：

- 不是 PDF（結束碼 2）、已經最佳化過（目錄有 `/KoboManagement`，結束碼 2）的不做；Plato 書庫裡沒有 `.fat32-epoch` 時拒絕（先在 Kobo 上開一次 Plato）。
- 換書檔跟 `cover set --book-file` 同一套保護：原書檔備份到 `backups/books/<plato:路徑 的雜湊>/original.pdf`（之後的中間版本 `book-<時間>.pdf`），
  預覽後被改過就拒絕、暫存檔換回、寫後比對、失敗換回（結束碼 3／4／5）。
- 書檔換過後 Plato 的識別碼（修改時間＋大小）會變：同一次把 `.metadata.json` 裡的資料搬到新識別碼（位置、標題、分類等不變，只更新 `file.size`），
  閱讀紀錄改名成新識別碼、舊縮圖刪掉讓 Plato 重畫（跟 Plato 自己發現識別碼變了時一樣）。不搬的話 Plato 會當成同路徑的新檔，重新從書檔讀書籍資料、蓋掉改過的標題。
- 手寫筆跡圖層（`.ink/<檔名>.json`）不用改：圖層記的是原檔座標，最佳化後的 PDF 每頁記著對應原檔的範圍。
- 寫入成功才印「已最佳化」與每本的頁數、前後大小。很小的向量 PDF 轉成圖之後可能變大。

## 刪除書（delete）

`delete 書...` 從 Plato 書庫刪掉書：書檔、`.metadata.json` 裡的資料、閱讀紀錄（`.reading-states/<識別碼>.json`）、縮圖（`.thumbnail-previews/<識別碼>.png`）、
手寫筆跡圖層（`.ink/<檔名>.json` 與 `.json.old`）。直接刪除、不留副本；`.metadata.json` 寫入前備份到 `backups/plato/`。
先寫書庫資料、成功後才刪檔：書庫資料寫不進去時什麼都不刪；刪檔失敗時列出沒刪掉的檔案（結束碼 1）。

## 批次改標題（rename-batch）

一次改多本書的 Kobo 標題（`content.Title`），不改檔名；書城書一律拒絕。改法四選一：

- `--template`：命名樣板，例如 `春演-{#} {title}`、`{#}. {title}`、`{title} ({#})`。
  `{#}` 是編號（依列出的順序，從 `--start` 起算，預設 1；位數是 max(2, 最大編號的位數)）、`{#:n}` 指定 n 位（1–9，放不下就拒絕）、
  `{title}` 是目前標題、`{file}` 是檔名去掉副檔名（`.kepub.epub` 整段去掉）；字面的大括號寫 `{{`、`}}`。
  樣板至少要有 `{#}`、`{title}`、`{file}` 其中之一，各最多一次，`{#}` 跟 `{title}`／`{file}` 之間至少隔一個字；
  不認得的寫法（`{Title}`、`{ title }`、落單的 `{`）會指出是第幾個字。只有 `{file}` 就是批次用檔名當標題。
- `--replace 文字 --with 文字`：字面取代（不是正規表示式、分大小寫、全部出現處；`--leading-only` 只取代開頭），結果去掉前後空白。
- `--strip-prefix 前綴`：去掉字面前綴，結果去掉前後空白。
- `--from-csv 對照表`：套用之前存下的對照表；`--reverse` 把新標題改回舊標題。

**重跑不會疊加編號**：套用樣板前，目前標題已經符合同一個樣板（`{#}` 當成任意位數的數字、其他照字面比）時，先還原出原本的標題再套，
所以同一組書、同樣的順序再跑一次沒有變化，換順序會重新編號；預覽會標出「已移除舊編號 07」。限制：

- 原本的標題剛好長得像套過樣板（例：`{#} {title}` 遇到「2046 年的愛」）會被當成舊編號拿掉；看預覽的標記確認。
- 換一個樣板重跑會疊加在舊的上面；先用 `--from-csv … --reverse`，或先 `--replace`／`--strip-prefix` 拿掉舊的。
- 書名本來就有同樣的前綴（例：檔名就是「春演-山谷之歌」）時，分兩次做：先 `--strip-prefix 春演-`，再 `--template "春演-{#} {title}"`
  （兩次寫入、兩份備份）。

**全有或全無**：任何一本有問題（找不到、對到多本、書城書、重複列出、改完是空的或含控制字元、對照表過期、同名）就一本都不寫，
並一次列出全部問題（結束碼 1）。改完跟書庫裡其他書同名（不分大小寫）時要加 `--allow-duplicates` 才寫入。
整批沒有變化時不寫入、不備份，結束碼 0。整批一個交易、一份備份，走跟其他寫入相同的流程（見 [internals.md](internals.md) 的「寫入資料庫」），
交易裡再確認每本的標題還是預覽時的樣子，被改過就整批不寫。

**對照表**（CSV，UTF-8、RFC 4180，欄位 `ContentID,舊標題,新標題`）：`--save-csv` 把預覽存到電腦上（不能存到 Kobo），
檔案已存在時拒絕（結束碼 2），要覆寫得加 `--overwrite-csv`：分兩步做時請用不同檔名，第二步才不會蓋掉第一步的對照表。
對照表在寫入資料庫之前存；寫入沒成功（被拒、失敗已還原）時會刪掉它，因為它描述的改動沒有發生（還原也失敗時留著，給手動復原參考）。
之後 `--from-csv 檔案 --reverse --apply` 復原標題；套用前目前標題必須等於表上的舊標題（反向時是新標題），否則算過期、整批拒絕。
套用時新標題跟單本改標題一樣修掉前後空白，反向時舊標題照原樣寫回。
同一份表也能當順序檔：`--order-file` 只看第一欄的 ContentID，依序選書。
完整復原（含所有欄位）是用寫入時印出的備份蓋回（照做前不要再執行任何寫入）：
`cp ~/.local/share/kobo-management/backups/db/KoboReader-<時間>.sqlite /Volumes/KOBOeReader/.kobo/KoboReader.sqlite`，
再刪掉 `/Volumes/KOBOeReader/.kobo/KoboReader.sqlite-wal` 與 `-shm`（若存在），然後退出 USB。

## 書籍資料（edit-meta、mark-read、mark-unread、book-info）

改 Kobo 書庫裡的書籍資料（`content` 書那一列），不改書檔；書城書一律拒絕（同步會蓋回）。`book-info` 只讀，
列出可改的欄位、閱讀統計（累計時間、最後閱讀…）與檔案資訊（路徑、格式、大小、建立日期 `DateCreated`、來源、是否已下載）。

- 欄位：標題（不能清空）、作者、出版社、簡介（可多行）、語言、ISBN、系列與集數；`--clear 欄位` 清空（設成 NULL）。
  格式檢查：語言代碼（`zh`、`zh-TW`、`zh-Hant`，大小寫自動整理）、ISBN-10／13 的長度與檢查碼（存成不含連字號）、
  集數是 0 以上的數字（存最短寫法，`03` → `3`）；不對是用法錯誤（結束碼 2），一次列出全部問題。
- 改作者時，作者欄有值的章節列（`ContentType` 9）在同一個交易裡一起改；改標題／作者時 `titleKana`／`attributionKana`
  有值就一併清空（預覽會標出來）。
- 系列四欄一起寫：`Series`、`SeriesID`（沿用書庫裡同名系列已有的 ID，沒有就用系列名稱，同 Kobo Utilities）、
  `SeriesNumber`、`SeriesNumberFloat`；清除是前三欄 NULL、`SeriesNumberFloat` 0.0（跟 Kobo 匯入沒有系列的書一樣）。
  多本一起設定系列時不能給集數，各本保留原本的集數。
- `mark-read`／`mark-unread` 是兩個動作（不能任意改進度），照 Kobo Utilities 改的欄位組、只改書那一列，不碰 `Event`：
  已讀＝`ReadStatus` 2、`FirstTimeReading` false（進度與位置保留）；未讀＝`ReadStatus` 0、`___PercentRead` 0、
  `DateLastRead` 與 `ChapterIDBookmarked` 清空、`FirstTimeReading` true。Kobo 連網同步時可能改回伺服器上的狀態。
- 系列與已讀／未讀照 Kobo Utilities 的寫法，預覽會附上提醒；有問題時用寫入時印出的備份蓋回。
- 多本一起改時只能改作者、出版社、語言、系列（不含集數）。全有或全無：找不到、對到多本、重複列出、書城書、
  `--expect` 不符（目前的值不是指定的值，算過期）就一本都不寫（結束碼 1）。整批一個交易、一份備份，
  交易裡再確認每個要改的欄位還是預覽時的值，被改過就整批不寫；改標題（`rename` 與視窗的儲存）也有同樣的確認。

`reading-log` 匯出閱讀紀錄（Markdown）：每本有紀錄的書的累計閱讀時間、最後閱讀時間（Kobo 記的 UTC）、進度，
與書籤、折角、畫線、筆記（章節、章節內位置、原文與筆記）；最近讀的在前。只讀不寫 Kobo：資料庫讀暫存複本，
`--output` 指到 Kobo 上會被拒絕（結束碼 2）；沒帶 `--output` 印到 stdout。

`notes` 列出書籤與標註（折角、畫線、筆記、手寫；隱藏的不列），依書名、章節順序與章節內位置排；`words` 列出生字本（`WordList`，新加入的在前）。
`--book`／`--kind`／`--dictionary`／`--search`（不分大小寫）篩選，`--format` 選 Markdown（依書分組）、CSV
（UTF-8、RFC 4180、CRLF；存成檔案時開頭加 BOM 讓 Excel 認得，印到 stdout 不加；以 `=`、`+`、`-`、`@` 開頭的欄位前加單引號，
試算表才不會當成公式，所以負數（`-3`）與國際電話（`+886…`）開頭的欄位也會多一個單引號）
或 Anki 匯入檔（tab 分隔、欄位是 HTML、第 3 欄是標籤；標註的正面是原文、背面是筆記與出處，沒有原文的折角略過；生字的背面是書名；
欄位開頭的 `#` 寫成 `&#35;`，Anki 才不會把那行當成註解）。
只讀不寫 Kobo：`--output` 指到 Kobo 上、或檔案已存在而沒加 `--overwrite` 都拒絕（結束碼 2）；沒帶 `--output` 印到 stdout。
欄位用 `PRAGMA table_info` 動態讀，韌體上沒有 `Bookmark`／`WordList` 表時是空清單加說明（存檔的摘要也寫出原因）。
真機目前只有折角、生字本是空的：畫線、筆記與生字本的欄位依研究與合成資料。

`delete-notes` 刪除書籤與標註、`delete-words` 從整個生字本刪除單字（`WordList` 以 `Text` 為主鍵，同一個字只有一列），預設 dry-run：

- 只刪側載書（`file:///mnt/onboard/` 底下，含 Google Drive 下載的）的折角、畫線、筆記。書城書的標註會跟帳號同步、
  手寫（`Type = 'markup'`）連著 `.kobo/markups/` 的檔案，兩者都不刪：選到時略過並寫出原因，全部都不能刪時拒絕（結束碼 3）。
  隱藏（`Hidden`）的列不列出也不刪（`--id` 指到它時找不到，結束碼 2）。
- `delete-notes` 用 `--id`（dry-run 清單括號裡的 `BookmarkID`）、`--book`、`--kind`、`--search` 指定範圍，至少要一個；同時帶時取交集。
  用了 `--book`／`--kind`／`--search` 時，`--apply` 一定要帶 dry-run 印出的 `--expect <確認碼>`（沒帶是用法錯誤，結束碼 2），
  只用 `--id` 或 `delete-words` 時可以不帶。
- `Bookmark`、`WordList` 都是真的刪列（`delete`），不是標記刪除。
- 交易內再確認：書籤的 `BookmarkID`＋`Text`＋`Annotation` 仍跟預覽相同、沒被隱藏，生字仍在；有一筆不符整批不寫（結束碼 1）。
  帶 `--expect` 時，交易內用同一套篩選重算要刪的內容並比對確認碼，跟那次 dry-run 不同（中間在 Kobo 上改過、多了或少了符合的）就整批不寫。
- 被刪的整列（所有欄位，BLOB 寫成十六進位）在交易內、刪列前寫成暫存檔，寫入資料庫成功（一個交易一份資料庫備份）後才定案成
  `~/kobo-removed/<日期>/notes/<時間>.json`（同字型移除的位置，不覆蓋既有檔、只有本人能讀寫）；寫入失敗就刪掉暫存檔。
  **沒有加回去的指令**：這份 JSON 只供參考，真的要還原用這次的資料庫備份。

`markups` 列出手寫註解：`Bookmark` 的 `Type = 'markup'` 列，頁面截圖是 `.kobo/markups/<BookmarkID>.jpg`、筆跡是同名的 `.svg`
（`BookmarkID` 只收英數、`-`、`_` 才當檔名用），依書與章節內位置排，標出每頁的檔案在不在。`--png` 把每頁（筆跡依 SVG 的尺寸縮放到截圖大小、
疊上去；SVG 裡的 `<image>` 只收內嵌的 `data:`，不讀外部檔案）存成「<書名> 手寫 01.png」到已存在的資料夾，
`--pdf` 合成一份 PDF（一頁一張、不失真壓縮、以 300 DPI 換算頁面大小）；兩者都合成一頁就寫出（壓縮）一頁，不會全部頁同時在記憶體；
找不到檔案的頁略過並寫出頁數。只讀不寫 Kobo，存檔規則同 `notes --output`（不能存到 Kobo、既有檔要 `--overwrite`；`--png` 先檢查全部檔名，
有一個已存在就一個都不寫）。真機沒有手寫資料：檔案位置與格式依研究與合成樣本。

`fonts`／`screensaver` 管理 Kobo 上的自訂字型（`fonts/` 第一層的 .ttf、.otf）與螢幕保護程式圖片（`.kobo/screensaver/` 的 .png、.jpg）：

- `list`：字型列出家族、粗細與大小，標出 Kobo 目前的閱讀字型（`Kobo eReader.conf` 的 `readingFontFamily`，解開 Qt 的 `\x` 跳脫後跟字型各語言的家族名稱比對），家族缺哪些樣式只是說明；
  圖片列出尺寸，比 Kobo 的螢幕大很多時提示。`ShowBookCover=false` 時只提示，不改 Kobo 的設定。
- `add`：原樣複製（不轉檔），寫到暫存檔、fsync、比對雜湊再 rename；格式不符是用法錯誤（結束碼 2）。
  剩餘空間不夠時在複製前拒絕（結束碼 3）；同名而內容不同時不覆蓋，加 `--keep-both` 確認後另存成「名稱 (2).副檔名」，內容相同的略過。
- `remove`：移回 Mac 的 `~/kobo-removed/<日期>/<fonts|screensaver>/`（釋放 Kobo 的空間，需要時再加回去），不丟進 `.Trashes`；
  移除目前的閱讀字型前會警告。`~/kobo-removed/` 不會自動清理，確定不要了再自己刪。
- `screensaver rename 檔名 新檔名`：只改 `.kobo/screensaver/` 第一層的檔名，副檔名保留（新檔名寫不寫副檔名都可以）。
  不合法：空的、`/ \ : * ? " < > |`、控制字元、句點開頭、結尾是句點或空白、超過 255 個字元（一般錯誤，結束碼 1）；
  跟別的檔案同名（不分大小寫，FAT 不分）拒絕（結束碼 3）。只改大小寫也成立：先改成 `<舊名>.kobo-renaming` 再改成新名稱，
  改名前用檔案系統再確認新名稱與暫存名稱都沒有檔案（清單比對抓不到 Unicode 組合形式不同的同名），有就拒絕、不覆蓋。
  **中斷時圖片會停在 `<舊名>.kobo-renaming`**（這就是圖片本身，不會被當成暫存檔刪掉，也不會自動改回）：
  `list`（視窗的清單下方）會提示，請**手動**改回原名，例：`mv '/Volumes/KOBOeReader/.kobo/screensaver/a.png.kobo-renaming' '/Volumes/KOBOeReader/.kobo/screensaver/a.png'`
  （`.kobo` 在 Finder 看不到）。旁邊的 `._<舊名>` 一起改名。
  2026-11-25 在 FAT32 磁碟映像（`hdiutil create -fs MS-DOS`，macOS 以 msdos 掛載）實測：兩步改大小寫成功、內容逐位元組相同、
  延伸屬性還在，`._` 檔由 macOS 自動跟著改名；直接一步改大小寫在 msdos 上也成立，兩步是為了不依賴檔案系統。
  改之前重新確認 Kobo 沒有重新連線、檔案還在且大小沒變、新名稱還是沒人用，不是就拒絕。字型不能改名（用法錯誤）。
- `fonts/kobo/` 是韌體內建字型：不列出、不能移除（結束碼 3）、不寫入；`.kobo/fonts.sqlite` 由 Kobo 退出 USB 後自己重新掃描，不寫。
- 上次中斷留下的暫存檔（`*.kobo-writing`）`list` 會提示，下次加入或移除時刪掉。寫入後記得先退出 Kobo（`eject`）再拔 USB。

## 書庫匯出 CSV

書庫頁表格上方的「匯出…」依**目前顯示的欄位、排序與篩選**（已選／未選、搜尋、欄位篩選）匯出；`books --csv` 輸出表格的**預設欄位**
（標題、檔名、狀態、進度、書櫃）與預設順序（同 `books`），兩者用同一個函式（`gui/rows/export.rs`）。只讀不寫 Kobo。

- 寫法同筆記匯出：UTF-8、RFC 4180、CRLF；存成檔案時開頭加 BOM（Excel 才認得是 UTF-8），印到 stdout 不加；
  以 `=`、`+`、`-`、`@` 開頭的欄位前加單引號，開檔時才不會被當成公式。存檔不能存到 Kobo。
- 寫**原始值**，標題列註明單位：進度（%）是數字、大小（位元組）是位元組數、累計閱讀時間（秒）是秒數，
  加入日期與最後閱讀（UTC）是 UTC 的 ISO 8601（例：`2026-01-02T23:30:00Z`；Kobo 記的值讀不懂時照原樣）；一本書在多個書櫃時以「; 」分隔。
- **時區**：表格顯示的是這台 Mac 的本地時區（加入日期只到日期），CSV 一律是 UTC，同一本書的日期可能差一天。
- **沒有值就留空**：沒有檔案大小（書城書）、沒有閱讀時間（表格顯示「0 小時」）、沒有時間的格都是空的；進度一定有值（未讀是 0）。

## 換書封（cover）

預設只覆寫 Kobo 的封面快取 `.kobo-images/<dir1>/<dir2>/<ImageId> - N3_FULL|N3_LIBRARY_FULL|N3_LIBRARY_GRID.parsed`，
**不改書檔**（epub、PDF 都一樣）、不寫資料庫；帶 `--book-file` 才另外改寫書檔裡的封面（見下面）。**Kobo 重新產生縮圖時（書被重新匯入、快取被清）會回到原封面**；
PDF 的原封面是第一頁。Kobo 上沒變或顯示不對時用 `restore` 換回。

- `show`：三種快取檔的尺寸與原封面備份（只讀）。
- `set`：圖片（JPEG、PNG）等比例縮放到每種尺寸的框（全螢幕 1404×1872、書庫清單 355×530、書庫格狀 149×223，取自真機快照的實檔），
  透明處鋪白色，存成 JPEG，逐檔寫暫存檔、fsync、比對雜湊、rename；中途失敗時換回寫入前的內容（結束碼 4）。
  第一次換封面前把原本的快取檔備份到 `~/.local/share/kobo-management/backups/covers/<雜湊>/`（0600），之後再換不覆蓋這份備份。
- `restore`：從備份換回，換封面前不存在的尺寸刪掉（Kobo 會自己重新產生），成功後刪掉備份。
- 書城書（封面由 Kobo 管理）與還沒下載的書拒絕（結束碼 1）。

**改寫書檔裡的封面（`set --book-file`）是這個工具唯一會改書檔的地方**，每次都要明確帶旗標（視窗要勾選再確認）；資料庫不動。

- 只限側載（含 Google Drive 下載的）epub／kepub；有 `META-INF/encryption.xml`（DRM 或字型混淆）或 `rights.xml` 一律拒絕，PDF 只換快取。
  Drive 的書在 Drive 重新同步或重新下載時可能被雲端的原檔蓋回，或被 Kobo 當成新書。
- 已宣告封面（EPUB2 的 `meta name="cover"`、EPUB3 的 `properties="cover-image"`）時只換書檔裡找得到的 JPEG／PNG 封面：
  新圖（比 1404×1872 大時等比例縮小）轉成原本的格式寫回原本的路徑，不改 OPF 與 `dc:identifier`，檔名（ContentID）不變；宣告了卻找不到就拒絕。
- 完全沒宣告封面時（例：kaf-cli 沒帶 `-cover` 轉出的書）新增：JPEG 放在 OPF 同層（`cover.jpg`，撞名時 `cover-1.jpg`…，不分大小寫），
  OPF 只插入兩行——manifest 的 `<item id="cover-image" …>`（EPUB3 加 `properties="cover-image"`，id 撞名時加序號）與 metadata 的
  `<meta name="cover" content="…">`，縮排、換行（LF／CRLF）、命名空間前綴比照原檔，其餘位元組不動；插入後逐行比對必須只多這兩行。
  `</manifest>`、`</metadata>` 跟其他內容擠在同一行（壓成一行的 OPF）時無法只插入一行，拒絕；OPF 已有任何 `<meta name="cover">`
  （就算指不到東西）也拒絕，避免兩個封面宣告。新圖接在 zip 最後。新增的封面只在 OPF 宣告（Kobo 書庫用它），書裡不會多一頁封面。
  新封面的長寬比跟原封面不同時，書裡的封面頁可能變形或留白。
- 整個書檔在記憶體處理（上限 256 MiB）：其他項目的名稱、順序、本地標頭與資料逐位元組照抄，mimetype 保持第一且不壓縮；
  Zip64、分卷、加密項目、重複名稱、非 UTF-8 檔名、中央目錄沒有剛好接到結尾記錄拒絕。做好的新檔先驗證（解析、只有封面項變、OPF 可解析、封面項還在）才寫。
- 寫入比照設定檔：上次中斷的暫存檔（書檔旁的 `*.kobo-writing`）、預覽後書檔被改過、電腦或 Kobo 空間不夠 → 拒絕（結束碼 3）；
  備份在 `~/.local/share/kobo-management/backups/books/<雜湊>/`（0600）：最初的原書檔 `original.epub` 永遠保留、不參與輪替，之後每次改寫前的版本
  `book-<時間>.epub` 留最近 3 份；每份旁的 `.sha256` 記備份時的雜湊（備份後重讀比對，還原前再比對，損壞就拒絕）。
  Kobo 上的書被換成別的檔（例：Drive 重新下載）之後再改寫，那時的書檔變成新的原書檔，舊的另存成 `former-original-<時間>.epub`（也永遠保留）。
  判斷「Kobo 上的書是不是這個工具寫的」時，`written.sha256` 與每份中間版本的雜湊都算：換檔途中被強制結束（`written.sha256` 已是新值、
  Kobo 上還是上一版）也不會把上一版誤當成新的原書檔。
  寫到暫存檔、fsync、rename 取代、重讀比對。已動到書檔才失敗就換回寫入前的內容（結束碼 4），換回也失敗時保留備份並印出手動步驟（結束碼 5）。
- 先改書檔、再寫三種快取；書檔改好但快取失敗時訊息註明「書檔已改寫、封面快取沒有改」，可以不帶 `--book-file` 再換一次。
- `restore --book-file`：一律換回最初的原書檔；Kobo 上的書必須仍是這個工具最近一次寫的那份（比對 `written.sha256`），否則拒絕。
  封面快取另外用 `restore` 換回。

## 裝置設定（settings）

`settings list` 讀 Kobo 的設定檔 `.kobo/Kobo/Kobo eReader.conf`（Qt QSettings 的 ini 格式），依區段列出白名單裡的設定：
〔閱讀〕字型、字級、行距、左右邊界、對齊、全畫面刷新間隔（`numPartialUpdatePageTurns`）、閱讀進度列；
〔電源與休眠〕自動休眠、自動關機、休眠時顯示書封、書封拉滿全螢幕；〔功能〕匯出劃線；〔連線〕飛航模式（`AIRPLANE_MODE`）、語系（`CurrentLocale`，只顯示）、最後同步時間（`LastSyncTime`，只顯示；
Qt 的 `@Variant` 二進位格式，解開後換成這台 Mac 的時區並標出時差）。總覽「裝置」卡片讀的設定鍵也只經這份白名單。

- 只列檔案裡有的鍵；白名單外的鍵**只顯示個數，不顯示鍵名**（鍵名可能含帳號之類的個人資訊）。
- 每個設定標出能不能改：布林與整數可以改；字串、小數（字型、行距、對齊）只顯示；同一個區段裡出現兩次、
  或目前的值不是預期型別的也不能改。飛航模式標為警示級（關閉後退出 USB 會連網同步，可能把改動蓋回）。
- 以位元組讀檔、不重新產生：每個鍵記下值在檔案裡的範圍，Qt 的 `\x` 跳脫、`@Variant`、`@ByteArray`、換行與 BOM 原樣保留。
- 說明的來源是 MobileRead wiki 的 Kobo_Configuration_Options 與 calibre Kobo Utilities；查不到預設值的寫「未知」。

`settings set 鍵=值...` 改可以改的設定（布林是 `true`／`false`，整數是 0～9999），**只改檔案裡已經有的鍵、不新增**；
寫入後退出 Kobo（視窗左下角的「退出」或 `eject`），Kobo 才會讀到新的值。

- 全有或全無：不在白名單、只顯示、檔案裡沒有的鍵，值不對、重複指定，一次列出、什麼都不寫（結束碼 2）。值跟目前相同的略過，全部相同時不寫入。
- 只換掉要改的那幾行的值，其餘位元組完全不變（寫入前再確認整檔除了這幾行逐行相同）。
- 飛航模式（`AIRPLANE_MODE`）是警示級：`--apply` 時要再加 `--confirm-warning`，否則拒絕（結束碼 3）。
- 寫入的保護比照資料庫：留著上次中斷的暫存檔（`Kobo eReader.conf.kobo-writing`）時讀寫都停下並給出步驟（結束碼 3）；
  寫回前確認裝置上的檔案還是預覽時讀到的（被改過就拒絕，結束碼 3）、剩餘空間夠；
  備份到 `~/.local/share/kobo-management/backups/conf/Kobo eReader-<時間>.conf`（0600，保留最近 20 份）；寫到暫存檔、fsync、rename 取代、重讀比對；
  失敗時檔案沒動就刪掉這次的備份（結束碼 1），動到了就從備份還原（結束碼 4），還原也失敗印出手動步驟（結束碼 5）。

## 退出 Kobo（eject）

執行 `diskutil eject`，不改任何資料，所以不需要 `--apply`；只做一般退出，**不強制退出**。

- `--volume` 底下沒有 `.kobo` 資料夾（不是 Kobo）就拒絕（結束碼 3），不呼叫 diskutil。
- 先用 `diskutil info` 確認 `--volume` 是外接或可卸除、可退出的磁碟的掛載點，不是（內建磁碟上的資料夾、子資料夾）就拒絕（結束碼 3）。
- 有程式佔用（開著 Kobo 資料夾的 Finder、預覽、停在 Kobo 資料夾的終端機）時印出 diskutil 的原因（結束碼 1），關掉後再試。
- 有上次寫入中斷留下的暫存檔（資料庫的 `.kobo/KoboReader.sqlite.kobo-writing`、設定檔的 `Kobo eReader.conf.kobo-writing`、
  `fonts/`、`.kobo/screensaver/`、`.kobo-images/`（換書封）裡的，以及改寫書檔時書檔旁的 `*.kobo-writing`）時
  列出並拒絕（結束碼 3）：資料庫的暫存檔在時主檔可能不完整，退出後 Kobo 會用目前的主檔開機，建議先照 `report` 的步驟處理；
  確定要照樣退出時加 `--ignore-interrupted`。視窗是多一道「照樣退出」的確認。

| 結束碼 | 意思 |
| --- | --- |
| 0 | 成功 |
| 1 | 一般錯誤（寫入資料庫時代表已確認 Kobo 上的主檔沒被改動） |
| 2 | 用法錯誤 |
| 3 | 拒絕：上次中斷的暫存檔（唯讀的 `report`、`books`、`shelves`、`reading-log`、`notes`、`words` 與 `eject` 也會回 3）；`eject` 的目標不是外接／可卸除磁碟；寫入時另有有交易的 `-wal`、被鎖住、複製後被改過、空間不足（Kobo 沒被改動） |
| 4 | 寫入失敗，已從備份還原 |
| 5 | 寫入失敗且還原失敗：照訊息裡的步驟手動還原 |

