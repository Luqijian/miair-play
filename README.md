# MiAirPlay

把局域网内的 AirPlay 设备虚拟成小米妙播（MiPlay）音箱：小米手机妙播列表一键投送，音频经桥接转发到 AirPlay 输出。

## M1 状态（单虚拟音箱验证）

```bash
# 服务器上部署（host 网络 + IP 别名）
cd /root/docker/miair_play
docker compose up -d --build
```

- 虚拟音箱 IP：192.168.50.250（DHCP 池外空闲段）
- 手机妙播列表出现「MiAirPlay Test」→ 投送 → WAV 落盘 `data/`
- 协议实现：vendor CastFabric `miair/miplay`（MIT）+ 硬件验证行为补丁
  （NOTIFY 5/6/7、空 mediaInfoEx、SetMirrorKey、u16 交错帧、PES AES-128-CBC、
  5355 响应器、真机对齐的 mDNS TXT/appsData/lyra AppData）
