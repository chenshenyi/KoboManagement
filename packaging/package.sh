#!/usr/bin/env bash
# 打包成「Kobo 管理.app」。
#
#     packaging/package.sh            安裝到 ~/Applications（mise run package）
#     packaging/package.sh release    壓成 target/release/Kobo-Management-<版本>-macos-arm64.zip（mise run release）
#
# 1. 從 packaging/icon.svg 產生各尺寸 PNG，iconutil 合成 AppIcon.icns
# 2. cargo bundle 產生 .app。轉檔工具（opencc、kaf-cli、kepubify）不放進 .app（各自的授權另計），
#    執行時才在 PATH 與 Homebrew 的位置找（src/import/converters.rs）
# 3. 安裝：取代 ~/Applications 裡的舊版；發佈：執行檔裡的 repo 與家目錄路徑換成 . 與 ~，確認沒有本機路徑與使用者名稱後
#    用 ditto 壓縮（不帶資源分支與延伸屬性），再確認 zip 裡只有預期的檔案
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

MODE="${1:-install}"
APP_NAME="Kobo 管理.app"
BUNDLE_DIR="target/release/bundle/osx"
ICON_DIR="target/icon"
ICONSET="$ICON_DIR/AppIcon.iconset"
INSTALL_DIR="$HOME/Applications"
RELEASE_ARCH="arm64"

case "$MODE" in
    install | release) ;;
    *)
        echo "用法：packaging/package.sh [release]" >&2
        exit 2
        ;;
esac

if [[ "$MODE" == release && "$(uname -m)" != "$RELEASE_ARCH" ]]; then
    echo "發佈版只在 Apple 晶片（$RELEASE_ARCH）的 Mac 上打包；這台是 $(uname -m)" >&2
    exit 1
fi

rm -rf "$ICON_DIR"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
    resvg -w "$size" -h "$size" packaging/icon.svg "$ICONSET/icon_${size}x${size}.png"
    resvg -w "$((size * 2))" -h "$((size * 2))" packaging/icon.svg "$ICONSET/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$ICON_DIR/AppIcon.icns"

if [[ "$MODE" == install ]]; then
    cargo bundle --release --format osx
    mkdir -p "$INSTALL_DIR"
    rm -rf "${INSTALL_DIR:?}/$APP_NAME"
    ditto "$BUNDLE_DIR/$APP_NAME" "$INSTALL_DIR/$APP_NAME"
    echo "已安裝：${INSTALL_DIR}/${APP_NAME}（Kobo 用 USB 接上後打開即可）"
    exit 0
fi

# 編譯器會把原始碼路徑留在執行檔裡：依賴套件（家目錄下的 cargo registry）、Slint 產生的 target/…/out/app.rs（repo 的路徑）。
# 發佈版把 repo 換成 .、家目錄換成 ~（rustc 對同一路徑套用最後一條符合的，repo 放後面）
RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~ --remap-path-prefix=$PWD=." cargo bundle --release --format osx
binary="$BUNDLE_DIR/$APP_NAME/Contents/MacOS/kobo"
for local_text in "$PWD" "$HOME" "$(id -un)"; do
    if strings "$binary" | grep -qF "$local_text"; then
        echo "執行檔裡還有本機資訊（$local_text），不壓縮：" >&2
        strings "$binary" | grep -F "$local_text" | head -5 >&2
        exit 1
    fi
done

pkgid="$(cargo pkgid --quiet)"
version="${pkgid##*[#@]}"
zip_path="target/release/Kobo-Management-${version}-macos-${RELEASE_ARCH}.zip"
rm -f "$zip_path"
# 不帶資源分支與延伸屬性（Finder 資訊、quarantine 等本機的屬性）
ditto -c -k --norsrc --noextattr --keepParent "$BUNDLE_DIR/$APP_NAME" "$zip_path"

# zip 裡只能有這些（頂層的 .app 資料夾名稱另外比；unzip 不認得 UTF-8 檔名，比對時去掉第一段）
expected_entries="Contents/
Contents/Info.plist
Contents/MacOS/
Contents/MacOS/kobo
Contents/Resources/
Contents/Resources/AppIcon.icns"
entries="$(zipinfo -1 "$zip_path")"
top_levels="$(LC_ALL=C cut -d/ -f1 <<<"$entries" | LC_ALL=C sort -u | wc -l | tr -d ' ')"
inner="$(LC_ALL=C sed -n 's|^[^/]*/||p' <<<"$entries" | LC_ALL=C grep -v '^$' | LC_ALL=C sort)"
if [[ "$top_levels" != 1 || "$inner" != "$(LC_ALL=C sort <<<"$expected_entries")" ]]; then
    echo "zip 的內容不是預期的檔案，刪掉 $zip_path：" >&2
    echo "$entries" >&2
    rm -f "$zip_path"
    exit 1
fi
echo "已產生：$zip_path"
