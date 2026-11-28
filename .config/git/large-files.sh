#!/usr/bin/env bash
# 擋下沒有走 Git LFS 的大檔：LFS 的指標檔只有幾百位元組，進 git 的 blob 超過上限就表示漏設 .gitattributes。
#   large-files.sh          檢查整個 index
#   large-files.sh --staged 只檢查這次要 commit 的檔案（pre-commit 呼叫）
set -euo pipefail
LIMIT_BYTES=$((512 * 1024))

if [ "${1:-}" = "--staged" ]; then
    paths=$(git diff --cached --name-only --diff-filter=AM -z | tr '\0' '\n')
else
    paths=$(git ls-files)
fi

failed=0
while IFS= read -r path; do
    [ -z "$path" ] && continue
    size=$(git cat-file -s ":$path" 2>/dev/null || echo 0)
    if [ "$size" -gt "$LIMIT_BYTES" ]; then
        echo "large-files: ${path} 有 ${size} 位元組（上限 ${LIMIT_BYTES}），請在 .gitattributes 加上 LFS 規則" >&2
        failed=1
    fi
done <<< "$paths"
exit $failed
