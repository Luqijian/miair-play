#!/bin/sh
# 在服务器上用 bookworm apt 版 shairport-sync 3.3.9 重建 classic RAOP 测试接收端
# 用法: ssh Home-PVE-iStoreOS 'sh /root/docker/miair_play/shairport339-setup.sh'
set -e

# 清理残留探测进程与旧容器
for p in $(ps | grep raop_play | grep -v grep | awk '{print $1}'); do kill $p 2>/dev/null || true; done
docker rm -f shairport-test shairport339 2>/dev/null || true

docker run -d --name shairport339 --network host --restart no \
  --entrypoint /bin/sh docker.m.daocloud.io/library/debian:bookworm-slim \
  -c "sed -i 's|deb.debian.org|mirrors.aliyun.com|g; s|security.debian.org|mirrors.aliyun.com|g' /etc/apt/sources.list.d/debian.sources \
   && apt-get update -qq \
   && apt-get install -y -qq --no-install-recommends shairport-sync socat dbus avahi-daemon \
   && mkdir -p /run/dbus /run/avahi-daemon \
   && rm -f /run/dbus/dbus.pid /run/avahi-daemon/pid \
   && dbus-uuidgen --ensure && dbus-daemon --system \
   && avahi-daemon --daemonize --no-chroot \
   && shairport-sync --help 2>&1 | head -5 \
   && shairport-sync -v -o stdout -- output_rate=44100 output_format=S16_LE output_channels=2 | socat -u - TCP-LISTEN:9999,reuseaddr,fork"

echo "container started, waiting for apt install..."
sleep 90
echo "=== status ==="
docker ps --filter name=shairport339 --format 'status: {{.Status}}'
netstat -tln 2>/dev/null | grep -E ':5000 |:9999 ' | head -3
echo "=== version/backend ==="
docker logs shairport339 2>&1 | grep -viE 'warning|warn:' | head -8
echo "=== fatal check ==="
docker logs shairport339 2>&1 | grep -ci 'fatal' || true
