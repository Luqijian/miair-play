# MiAirPlay — 小米妙播 -> AirPlay 桥接（含 raop_play 发送端）

# 阶段 1: 收集 raop_play 二进制与依赖动态库（libraop, MIT）
FROM miair-raop-play:0.1.0 AS raop
RUN mkdir -p /out && cp /src/libraop/build/raop_play-linux-x86_64 /out/ && \
    find /src/libraop/build -maxdepth 2 -name "*.so*" -exec cp {} /out/ \; 2>/dev/null; ls /out

# 阶段 2: 运行镜像
FROM python:3.12-slim

# Debian 源换境内镜像（路由器网络环境）
RUN set -eux; \
    sed -i 's|deb.debian.org|mirrors.ustc.edu.cn|g; s|security.debian.org|mirrors.ustc.edu.cn|g' /etc/apt/sources.list.d/debian.sources 2>/dev/null || true; \
    sed -i 's|deb.debian.org|mirrors.ustc.edu.cn|g; s|security.debian.org|mirrors.ustc.edu.cn|g' /etc/apt/sources.list 2>/dev/null || true

RUN apt-get update && apt-get install -y --no-install-recommends \
        ffmpeg \
    && rm -rf /var/lib/apt/lists/*

COPY --from=raop /out/ /usr/local/lib/miair/
RUN ln -sf /usr/local/lib/miair/raop_play-linux-x86_64 /usr/local/bin/raop_play && ldconfig

WORKDIR /app
COPY pyproject.toml README.md ./
COPY src ./src
RUN pip install --no-cache-dir -i https://pypi.tuna.tsinghua.edu.cn/simple .

RUN mkdir -p /data

ENTRYPOINT ["python", "-m", "miair_play.main"]
CMD ["--name", "MiAirPlay", "--address", "192.168.50.250", "--capture-dir", "/data"]
