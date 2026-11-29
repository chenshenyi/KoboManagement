#!/usr/bin/env bash
# 打包成「Kobo 管理.app」。
#
#     packaging/package.sh            安裝到 ~/Applications（mise run package）
#     packaging/package.sh release    壓成 target/release/Kobo-Management-<版本>-macos-arm64.zip（mise run release）
#
# 1. 從 packaging/icon.svg 產生各尺寸 PNG，iconutil 合成 AppIcon.icns
# 2. cargo bundle 產生 .app。轉檔工具（opencc、kaf-cli、kepubify）不放進 .app（各自的授權另計），
#    執行時才在 PATH 與 Homebrew 的位置找（src/import/converters.rs）
# 3. 安裝：取代 ~/Applications 裡的舊版；發佈：執行檔裡的家目錄路徑換成 ~，確認沒有留下本機路徑後用 ditto 壓縮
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

# 編譯器會把原始碼路徑（panic 的位置、依賴套件的路徑）留在執行檔裡；發佈版把家目錄換成 ~
RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~" cargo bundle --release --format osx
binary="$BUNDLE_DIR/$APP_NAME/Contents/MacOS/kobo"
if strings "$binary" | grep -qF "$HOME"; then
    echo "執行檔裡還有本機路徑（$HOME），不壓縮：" >&2
    strings "$binary" | grep -F "$HOME" | head -5 >&2
    exit 1
fi

pkgid="$(cargo pkgid --quiet)"
version="${pkgid##*[#@]}"
zip_path="target/release/Kobo-Management-${version}-macos-${RELEASE_ARCH}.zip"
rm -f "$zip_path"
ditto -c -k --keepParent "$BUNDLE_DIR/$APP_NAME" "$zip_path"
echo "已產生：$zip_path"
