#!/bin/bash
# [GravitexAI] 在服务器上执行：把编好的程序和前端放进 APP_DIR，保留上一版，重启服务并自检
set -euo pipefail
APP_DIR=${APP_DIR:-/workplace/antigravity}
SRC=/root/agm-build
SERVICE=$(basename "$APP_DIR")   # /workplace/antigravity → 服务名 antigravity

mkdir -p "$APP_DIR"/{data,logs,releases}
if [ ! -f "$APP_DIR/.env" ]; then
  echo "❌ $APP_DIR/.env 不存在：先把 .env.manager 上传成 $APP_DIR/.env"; exit 1
fi

# 保留上一版，回滚用：APP_DIR/releases/antigravity-tools.<时间>
TS=$(date +%Y%m%d-%H%M%S)
if [ -f "$APP_DIR/antigravity-tools" ]; then cp "$APP_DIR/antigravity-tools" "$APP_DIR/releases/antigravity-tools.$TS"; fi
{ ls -1t "$APP_DIR"/releases/antigravity-tools.* 2>/dev/null || true; } | tail -n +6 | xargs -r rm -f   # 只留最近 5 版

install -m 755 "$SRC/out/antigravity-tools" "$APP_DIR/antigravity-tools.new"
rm -rf "$APP_DIR/dist.new" && cp -r "$SRC/dist" "$APP_DIR/dist.new"

# 首次安装 systemd 服务（崩溃自动拉起、开机自启）
UNIT=/etc/systemd/system/$SERVICE.service
if [ ! -f "$UNIT" ]; then
  cat > "$UNIT" <<UNIT_EOF
[Unit]
Description=Antigravity Manager ($APP_DIR)
After=network-online.target

[Service]
WorkingDirectory=$APP_DIR
ExecStart=$APP_DIR/antigravity-tools --headless
Environment=MALLOC_ARENA_MAX=2
Restart=always
RestartSec=3
LimitNOFILE=1048576
StandardOutput=append:$APP_DIR/logs/console.log
StandardError=append:$APP_DIR/logs/console.log

[Install]
WantedBy=multi-user.target
UNIT_EOF
  systemctl daemon-reload
  systemctl enable "$SERVICE" >/dev/null 2>&1
fi

systemctl stop "$SERVICE" 2>/dev/null || true
mv -f "$APP_DIR/antigravity-tools.new" "$APP_DIR/antigravity-tools"
rm -rf "$APP_DIR/dist" && mv "$APP_DIR/dist.new" "$APP_DIR/dist"
systemctl start "$SERVICE"

PORT=$(grep -E '^PORT=' "$APP_DIR/.env" | cut -d= -f2); PORT=${PORT:-8045}
for i in $(seq 1 30); do
  if curl -sf --max-time 2 "http://127.0.0.1:$PORT/health" >/dev/null; then
    echo "✅ 启动成功（端口 $PORT，服务 $SERVICE）"
    tail -n 5 "$APP_DIR/logs/console.log" | grep -E "Storage|Env" || true
    exit 0
  fi
  sleep 2
done
echo "❌ 60 秒内没起来，看日志：tail -100 $APP_DIR/logs/console.log"
exit 1
