# [GravitexAI] 只用来"编译"的环境（不跑服务）：Debian bookworm + Rust + Tauri 编译依赖。
# 服务器系统（Alibaba Cloud Linux 4）没有 webkit2gtk 开发包，没法直接编译，所以借这个容器编译，
# 编出来的二进制拷到宿主机直接运行（宿主机只装运行库）。只需构建一次，依赖变了再重建。
FROM rust:1-slim-bookworm
RUN sed -i 's/deb.debian.org/mirrors.aliyun.com/g' /etc/apt/sources.list.d/debian.sources \
 && apt-get update && apt-get install -y \
    pkg-config build-essential curl file libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev \
    libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
    perl cmake golang-go clang libclang-dev git ninja-build \
 && rm -rf /var/lib/apt/lists/*
RUN mkdir -p /usr/local/cargo && printf '[source.crates-io]\nreplace-with = "aliyun"\n\n[source.aliyun]\nregistry = "sparse+https://mirrors.aliyun.com/crates.io-index/"\n' > /usr/local/cargo/config.toml
ENV CARGO_HTTP_MULTIPLEXING=false
WORKDIR /src/src-tauri
