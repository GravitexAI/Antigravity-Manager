#!/bin/bash
# [GravitexAI] 本地执行：打包前端 + 上传源码 → 服务器编译 → 替换程序 → 重启
# 用法：
#   ./deploy/gravitex/deploy.sh            # 完整流程
#   SKIP_WEB=1 ./deploy/gravitex/deploy.sh # 只改了后端，跳过前端打包（直接用现有 dist）
set -euo pipefail
cd "$(dirname "$0")/../.."

SERVER=${SERVER:-root@47.84.191.22}
PEM=${PEM:-$HOME/gravitexSpace/_antigravity-manager.pem}
APP_DIR=${APP_DIR:-/workplace/antigravity}
SSH="ssh -o ConnectTimeout=20 -o ServerAliveInterval=30 -i $PEM $SERVER"

if [ "${SKIP_WEB:-0}" != "1" ]; then
  echo "==> 1/4 打包前端（npm run build → dist/）"
  npm run build >/dev/null
fi

echo "==> 2/4 上传源码（约 15MB）"
TMP=$(mktemp -d)
COPYFILE_DISABLE=1 tar --no-xattrs -czf "$TMP/src.tgz" --exclude=src-tauri/target --exclude=src-tauri/tests \
  src-tauri src/locales dist deploy/gravitex
scp -q -i "$PEM" "$TMP/src.tgz" "$SERVER:/root/agm-src.tgz"
rm -rf "$TMP"
$SSH "mkdir -p /root/agm-build && cd /root/agm-build && rm -rf dist src-tauri/src deploy && tar xzf /root/agm-src.tgz"

echo "==> 3/4 服务器编译（后台进行，日志 /root/agm-build/build.log；断网也不影响，重跑脚本会重新编译）"
$SSH "rm -f /root/agm-build/out/build.status; nohup bash /root/agm-build/deploy/gravitex/server-build.sh > /root/agm-build/build.log 2>&1 < /dev/null &"
START=$(date +%s)
while true; do
  sleep 20
  STATUS=$($SSH "cat /root/agm-build/out/build.status 2>/dev/null" || true)
  [ "$STATUS" = "ok" ] && break
  if [ "$STATUS" = "failed" ]; then
    echo "❌ 编译失败，最后 40 行日志："
    $SSH "tail -40 /root/agm-build/build.log"
    exit 1
  fi
  echo "   编译中… 已 $(( ($(date +%s) - START) / 60 )) 分钟"
done

echo "==> 4/4 替换程序并重启"
$SSH "APP_DIR=$APP_DIR bash /root/agm-build/deploy/gravitex/server-install.sh"
