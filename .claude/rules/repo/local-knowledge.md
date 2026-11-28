# 本機資訊

- 進 git 的檔案（程式、文件、CLAUDE.md、rules）不寫本機的絕對路徑、使用者名稱、帳號、密鑰，或只在某台機器成立的做法。
  例外是這個工具本身的約定：Kobo 的掛載點 `/Volumes/KOBOeReader`、備份與視窗設定的 XDG 位置（`~/.local/share/kobo-management/`、`~/.config/kobo-management/`，舊的 `~/kobo-backup-db/` 只在遷移時讀）、移出 Kobo 的字型與圖片、刪掉的筆記與生字 `~/kobo-removed/`、安裝位置 `~/Applications`。
- 需要本機資訊時，在執行或打包當下取得，不寫死：例如轉檔工具的位置由 `packaging/package.sh` 用 `mise which` 找到、
  以 `KOBO_TOOL_PATH` 編進執行檔（只在建置產物裡，不進 git）。
- 個人的 mise 覆寫用 gitignored 的 `*.local.toml`，不改共用設定。
- commit 前的 hook 會用 betterleaks 掃描密鑰（`.config/git/betterleaks.toml`）。
