#!/usr/bin/env bash
# 取回构建运行镜像所需的两个外部二进制（不入仓库，体积大）。
#
# - ffmpeg：静态构建（自带全部编解码器），用于 MPEG-TS(AAC) → PCM(s16le)；
#   Debian 的 ffmpeg 会拖进 460MB 依赖，静态版只有单个 76MB 文件。
# - raop_play：classic AirPlay 1 / RAOP 输出用的外部播放器（来自旧 0.2.0 镜像）。
#
# 用法（在仓库根目录）：
#   SOCKS5=socks5://192.168.50.2:7893 ./scripts/fetch-static-ffmpeg.sh
#
# 目标目录 vendor-bin 已在 .dockerignore 之外，Dockerfile.p1 直接 COPY 它。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$ROOT/vendor-bin"
mkdir -p "$DEST"

PROXY_ARGS=()
if [[ -n "${SOCKS5:-}" ]]; then
  PROXY_ARGS=(-x "$SOCKS5")
fi

if [[ ! -x "$DEST/ffmpeg" ]]; then
  echo "== 下载静态 ffmpeg =="
  curl -fsSL "${PROXY_ARGS[@]}" -o "$DEST/ffmpeg.tar.xz" \
    https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-amd64-static.tar.xz
  tar -xJf "$DEST/ffmpeg.tar.xz" -C "$DEST"
  dir="$(find "$DEST" -maxdepth 1 -type d -name 'ffmpeg-*-static' | head -1)"
  install -m 0755 "$dir/ffmpeg" "$DEST/ffmpeg"
  rm -rf "$dir" "$DEST/ffmpeg.tar.xz"
fi
"$DEST/ffmpeg" -hide_banner -version | head -1

if [[ ! -x "$DEST/raop_play" ]]; then
  echo "== 从旧镜像提取 raop_play（可选，classic RAOP 才需要）=="
  if docker image inspect miair-play:0.2.0 >/dev/null 2>&1; then
    cid="$(docker create miair-play:0.2.0)"
    docker cp "$cid:/usr/local/lib/miair/raop_play-linux-x86_64" "$DEST/raop_play"
    docker rm -f "$cid" >/dev/null
    chmod +x "$DEST/raop_play"
  else
    echo "!! 未找到 miair-play:0.2.0，跳过 raop_play（classic 输出不可用）"
  fi
fi

ls -lh "$DEST"
