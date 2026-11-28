#!/usr/bin/env bash
# 打包成「Kobo 管理.app」並安裝到 ~/Applications（mise run package 呼叫）。
#
# 1. 從 packaging/icon.svg 產生各尺寸 PNG，iconutil 合成 AppIcon.icns
# 2. 把 mise 裝的 opencc、kaf-cli 所在目錄編進執行檔：從 Finder 開 .app 時 PATH 裡沒有它們
# 3. cargo bundle 產生 .app，取代 ~/Applications 裡的舊版
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

APP_NAME="Kobo 管理.app"
ICON_DIR="target/icon"
ICONSET="$ICON_DIR/AppIcon.iconset"
INSTALL_DIR="$HOME/Applications"

rm -rf "$ICON_DIR"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
    resvg -w "$size" -h "$size" packaging/icon.svg "$ICONSET/icon_${size}x${size}.png"
    resvg -w "$((size * 2))" -h "$((size * 2))" packaging/icon.svg "$ICONSET/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$ICON_DIR/AppIcon.icns"

tool_dir() { dirname "$(mise which "$1")"; }
KOBO_TOOL_PATH="$(tool_dir opencc):$(tool_dir kaf-cli)"
export KOBO_TOOL_PATH
cargo bundle --release --format osx

mkdir -p "$INSTALL_DIR"
rm -rf "${INSTALL_DIR:?}/$APP_NAME"
ditto "target/release/bundle/osx/$APP_NAME" "$INSTALL_DIR/$APP_NAME"
echo "已安裝：${INSTALL_DIR}/${APP_NAME}（Kobo 用 USB 接上後打開即可）"
