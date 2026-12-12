#!/bin/bash
# [GravitexAI] 在服务器上执行：编译 /root/agm-build 里的源码，产物放 /root/agm-build/out/antigravity-tools
# 由本地 deploy.sh 在后台调用（日志 /root/agm-build/build.log），结束时写 out/build.status = ok / failed
# 手动跑：bash /root/agm-build/deploy/gravitex/server-build.sh
set -euo pipefail
SRC=/root/agm-build
cd "$SRC"
mkdir -p out
rm -f out/build.status
trap 'echo failed > "$SRC/out/build.status"' ERR

# 编译环境镜像只建一次（依赖变了删掉 agm-builder 镜像会自动重建）
if ! docker image inspect agm-builder >/dev/null 2>&1; then
  echo "==> 首次使用，构建编译环境 agm-builder（约 5 分钟）"
  docker build -t agm-builder -f deploy/gravitex/builder.Dockerfile deploy/gravitex
fi

echo "==> 编译（首次约 15 分钟，之后增量 3~8 分钟）"
docker run --rm \
  -v "$SRC":/src \
  -v agm-cargo-registry:/usr/local/cargo/registry \
  -v agm-cargo-git:/usr/local/cargo/git \
  -v agm-target:/src/src-tauri/target \
  agm-builder \
  bash -c 'cargo build --release --bin antigravity-tools && cp target/release/antigravity-tools /src/out/antigravity-tools'

ls -la out/antigravity-tools
echo ok > out/build.status
