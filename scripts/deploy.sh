#!/bin/sh
# MiAirPlay 部署脚本（iStoreOS / OpenWrt）
# 用法: 在 192.168.50.2 上执行  sh /root/docker/miair_play/scripts/deploy.sh
# 只操作本项目: 添加虚拟音箱 IP 别名 + docker compose up；不改动其他服务。
set -e

DIR="$(cd "$(dirname "$0")/.." && pwd)"
BASE="${MIAIR_ADDRESS:-192.168.50.250}"
DEV="${MIAIR_DEV:-br-lan}"
# 虚拟 IP 池数量：与 miaird 的 MIAIR_IP_COUNT 保持一致（自动桥接按需占用）
COUNT="${MIAIR_IP_COUNT:-5}"

# 1) 虚拟音箱 IP 别名（幂等；从 BASE 起 COUNT 个，DHCP 池为 .100-.249）
BASE_PREFIX="${BASE%.*}"
BASE_LAST="${BASE##*.}"
i=0
while [ "$i" -lt "$COUNT" ]; do
    ADDR="${BASE_PREFIX}.$((BASE_LAST + i))"
    if ! ip -4 addr show dev "$DEV" | grep -q "$ADDR"; then
        ip addr add "$ADDR/24" dev "$DEV"
        echo "[deploy] added alias $ADDR on $DEV"
    fi
    i=$((i + 1))
done

# 2) 构建并启动
cd "$DIR"
docker compose up -d --build
docker compose ps
echo "[deploy] done. Logs: docker logs -f miair-play"
