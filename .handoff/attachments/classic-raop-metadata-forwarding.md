# Classic RAOP 元数据/进度转发（2026-11-18）

## 问题

SHIELD（AirCast，classic://192.168.50.153:32879）能出声，但端上**封面全黑、无歌名、无进度条**。

根因：libraop 库的元数据 API 齐全（`rtsp_client.c`/`raop_client.c`：
`raopcl_set_daap` / `raopcl_set_artwork` / `raopcl_set_progress_ms`），但上游 CLI
`cliraop.c` 从不调用它们 —— stdin 只吃 PCM，没有任何元数据输入通道；
`-m 0,2` 只是声明能力位（`md_caps`），纯摆设。

## 方案：cliraop.c 控制文件通道（vendor 补全，非改第三方接收端）

### 协议

`raop_play -C <file>` 指定控制文件。桥侧每次写入**多行命令**（temp+rename 原子替换）：

```
DAAP <duration_ms> <b64 title> <b64 artist> <b64 album>
ART <content-type> <b64 image>
PROGRESS <elapsed_ms> <duration_ms>
```

- 文本字段全部 base64（STANDARD，带 padding；libraop `base64_decode` 标准 alphabet），
  避免标题含空格/引号破坏行解析。
- cliraop 主循环每 **500ms** `ctl_poll`：读整个文件 → 逐行 `ctl_apply` → 读后 `unlink`。
- **失败重试语义**（关键设计）：`raopcl_set_*` 返回 false（设备 state 未到
  FLUSHED/STREAMING）的行保留在 `ctl_pending` 内存里下个 tick 重试 → 元数据永不丢；
  **base64 解码失败的行直接丢弃 + LOG_WARN**（格式非法重试无意义）。新文件覆盖旧 pending。
- `strtok` 会改写入参 → `ctl_poll` 每行 malloc 拷贝再喂 `ctl_apply`，pending 缓冲只读
  （否则被拒行被截断、重试解析残缺）。

### 桥侧驱动（audio.rs `run_classic_output`）

- 参数：`-m 0,1,2`（声明 text+artwork+progress）、`-C /tmp/miair_raop_cmd_{pid}_{port}.cmd`。
- 主循环改为 `tokio::select!`（`biased` 音频优先）：
  - 音频分支照旧写 stdin；
  - 500ms tick：`web::media_info()`（≥meaningful 才发）→ DAAP 变化才写；
    `artwork::snapshot()` → version 变化才写 ART；PROGRESS 每秒重发
    （`pos_ms = position_secs*1000 + updated.elapsed()`，与 AP2 相同的锚点+墙钟外推；
    `raopcl_set_progress_ms` 用 elapsed 重锚接收端 started_ts）。
  - 控制文件写入失败 → 整批状态复位，下一 tick 重发全部。
- 会话结束删除控制文件。

### 附带修复（上游 bug）

`cliraop.c` 参数解析 `-t` 误设 `am`、`-o` 误设 `md`（与 usage 相反）→ 已改为
`-t → et`、`-o → am`。

## 冒烟验证（服务器 shairport339 @ 192.168.50.254:5000，2026-11-18 13:34）

```
DAAP 'Test Song' / 'Test Artist' / 'Test Album' (180000 ms) accepted
PROGRESS 3000/180000 ms accepted
ART 247 bytes (image/jpeg) accepted
```

三条命令都被接收端 200 OK 接受（accepted = `raopcl_set_*` 返回 true）。
首测 ART 静默失败的教训：手工拼的 jpeg base64 不合法 → 解码失败 → 当时是静默
永久重试；这就是"格式非法丢弃+告警"语义的由来。重测用 ffmpeg 生成合法 JPEG 通过。

## 构建方式（服务器）

```sh
scp downloads/libraop/src/cliraop.c 服务器:/root/docker/miair_play/libraop/src/cliraop.c
cd /root/docker/miair_play
docker build -f Dockerfile.libraop --network host .   # 必须 --network host，bridge 网络不通镜像源
docker create --name e <img> && docker cp e:/src/libraop/build/raop_play-linux-x86_64 ./vendor-bin/raop_play
docker compose up -d --build miaird
```

注意：`Dockerfile.libraop` 里的 apt sed 只改 `/etc/apt/sources.list`（该镜像仍是旧格式，
没问题）；失败原因只有网络——**必须 `--network host`**（与 miaird compose 的
`network: host` 一致）。

## SHIELD 延迟说明

Classic RAOP 发送端日志实测 `player latency is 1250 ms`（libraop 对 AirPort Express
类的固定值，约 55296 帧 @44.1k）。这是协议固有的接收端缓冲，不是桥的 bug；shairport-sync
3.3.9 实测链路音频精确还原。若想压延迟可试 `raop_play -l <frames>`（更小值），但部分
接收端会欠载爆音——默认不动。

## 遗留观察点（待真实手机投送确认）

1. SHIELD 是否显示歌名/封面/进度（AirCast 对 SET_PARAMETER 的 DMAP+artwork 处理）。
2. 封面若仍黑：手机 `mArt` 是 **WebP**，classic 通道会以 `Content-Type: image/webp`
   转发；AirCast/上游 renderer 可能只认 jpeg/png。届时在桥侧加 webp→jpeg 转码
   （artwork.rs 出口处），或优先取 `mCoverUrl`（http 源，通常 jpeg）。
3. 手机 adb 当前不可用（PC `adb devices` 空、电视 5555 拒连），投送需用户手动发起。
