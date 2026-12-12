#!/bin/bash
# [GravitexAI] 在服务器上执行：回滚到上一版程序
#   bash rollback.sh                 # 回到最近一次替换前的版本
#   bash rollback.sh <文件名>         # 指定 releases 里的某个版本
set -euo pipefail
APP_DIR=${APP_DIR:-/workplace/antigravity}
SERVICE=$(basename "$APP_DIR")
TARGET=${1:-$(ls -1t "$APP_DIR"/releases/antigravity-tools.* | head -1)}
[ -f "$TARGET" ] || TARGET="$APP_DIR/releases/$TARGET"
echo "回滚到 $TARGET"
systemctl stop "$SERVICE"
cp "$TARGET" "$APP_DIR/antigravity-tools"
systemctl start "$SERVICE"
systemctl --no-pager status "$SERVICE" | head -5
