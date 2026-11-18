# P7 进展：构建分层 + 歌曲元数据（2026-11-16 20:04–20:20）

本轮完成 P7 任务 1（Dockerfile 依赖分层）与任务 5（歌曲元数据），均真机验证。

## 1. Dockerfile 依赖分层

### 改动（`miaird/Dockerfile.p1`）

原来的顺序是 `COPY miaird/src` → `RUN cargo build --release`，**任何 `.rs` 改动都会让 cargo 层缓存失效、167 个 crate 全量重编译**。新结构分两层：

```dockerfile
# 第 1 层：依赖预编译（只在 Cargo.toml / Cargo.lock / build.rs / vendor 变化时失效）
COPY miaird/Cargo.toml miaird/Cargo.lock miaird/build.rs ./
COPY miaird/.cargo .cargo/
COPY miaird/vendor ./vendor
RUN mkdir -p src \
    && printf 'fn main() {}\n' > src/main.rs \
    && printf '\n' > src/lib.rs \
    && cargo build --release \
    && rm -rf src \
    && rm -f target/release/miaird \
    && rm -rf target/release/.fingerprint/miaird-* \
              target/release/deps/miaird-* \
              target/release/deps/libmiaird-*

# 第 2 层：业务源码（每次改 Rust 代码只重建此层及之后）
COPY miaird/src ./src
RUN cargo build --release
```

要点：
- 占位 `src/main.rs`/`src/lib.rs` 必须与 `Cargo.toml` 的 `[[bin]]`/`[lib]` 声明一致（本项目两者都叫 `miaird`，path 分别是 `src/main.rs`/`src/lib.rs`）。
- 占位编译后删除本 crate 的产物与 fingerprint，避免 cargo 复用空壳对象。
- `build.rs` 只编译 `vendor/kcp/ikcp.c`，不依赖 `src`，所以放在依赖层安全。

### 实测耗时

| 场景 | 之前 | 之后 |
|---|---|---|
| 首次（全量依赖） | 30–50 分钟 | **2 分 45 秒**（20:05:26→20:08:10） |
| 改 `src/*.rs` 后重建 | 30–50 分钟 | **34 秒**（20:11:31→20:12:05；20:16:10→20:16:44） |

补充：此前 30–50 分钟的主因不只是分层缺失，还有**服务器内存被遗留 tcpdump 占满导致 rustc 换页**（见 `latency-webui-fix-evidence.md` §3）。内存恢复到 2.2GB 后，全量编译本身只要 2 分 45 秒。

## 2. 歌曲元数据（`SetMediaInfo` 0x0012）

### 真机实测字段（2026-11-16 20:14 与 20:17 两次投送一致）

```
["mArtist", "mAlbum", "mTitle", "mDuration", "id", "mCoverUrl",
 "status", "volume", "mExtension", "mArt", "mSourceName", "mDeviceState"]
```

带字节长度的样例（`mTitle(24)` = "如诗一般的形容妳" 的 UTF-8 字节数）：

```
["mArtist(6)", "mAlbum(24)", "mTitle(24)", "mDuration(6)", "id(0)",
 "mCoverUrl(0)", "status(1)", "volume(2)", "mExtension(1)", "mArt(0)",
 "mSourceName(18)", "mDeviceState(1)"]
```

关键事实：
- **字段名带 `m` 前缀**（`mTitle`/`mArtist`/`mAlbum`/`mDuration`/`mCoverUrl`/`mSourceName`），最初按无前缀候选名匹配会全部落空 → 元数据被判定为空、不展示。
- `mDuration` 是**毫秒字符串**（"266000" → 266 秒 = 04:26），`parse_seconds` 对 >10000 的纯数字按毫秒处理。
- **`mSourceName` 是发送设备名**（实测 "横塘的Mi 10 Pro"），不是音乐 App 名。不要把它当 App 展示。
- `mCoverUrl` / `mArt` 本次长度均为 0 —— 该 App/系统不推封面，WebUI 保持占位图。
- `status`/`volume`/`mDeviceState` 是数字；`id`/`mExtension` 本次为空。

### 实现

- `control.rs::set_media_info`（:390）：JSON 分支遍历对象、OPack 分支用 `opack_decode_fields`，统一转成 `Vec<(key, value)>`；**只记录键名与值长度**，不把听歌内容写进日志。
- `control.rs::media_info_from_pairs`（:540）：候选名大小写不敏感匹配，带 `m` 前缀的排在前面，同时保留无前缀别名兼容其它 App。
- `control.rs::parse_seconds`（:521）：纯数字自适应毫秒/秒，兼容 `mm:ss` 与 `hh:mm:ss`。
- `web.rs::MediaInfo`（:58）+ `set_media_info`（:190）：存进 `AppState.media_info`；会话结束时清空，避免下一会话沿用上一首。
- `web.rs::dashboard`（:306）：有元数据时用真实 title/artist/album/duration/position，逐字段回落；`progress` 用 `position + 元数据更新后经过秒数` 计算并 clamp。新增 `sourceName`/`coverUrl` 两个返回字段。
- 新增 5 项单测（`control.rs` 内 `tests`）：真实 MIUI 字段集解析、别名回落、无歌曲字段判定、时长三种格式、OPack 文本/整数解码。

### 验证

```
容器日志：MiPlay SetMediaInfo 字段: ["mArtist(6)", "mAlbum(24)", ...
WebUI API：track=如诗一般的形容妳, artist=曹杨, album=如诗一般的形容妳,
           elapsed=00:15, duration=04:26, progress=0.056, sourceName=横塘的Mi 10 Pro
无头浏览器：页面文本包含「如诗一般的形容妳 / 曹杨 · 如诗一般的形容妳 / 00:33 / 04:26」，ERRORS 0
本地测试：cargo test 53 项全绿（原 48 + 新增 5）
```

## 3. 附带观察

- 投送瞬间日志出现过一条 `控制通道 0x81 帧解密失败（试过 1 个密钥）`（`lyra::server`）。属重连时密钥轮换的既有现象，后续音频链路完全正常（非静音 PCM peak=15331、AP2 43 帧/s），可忽略；若频繁出现再查。
- 重启容器后 AP2 握手从 4.2 秒降到 **约 300ms**（`17:33:57.954` READY → `:58.251` 会话就绪），因为接收端 fp-setup 的 FairPlay 派生结果在重启后已缓存。这不改变「首次投送约 4 秒」的结论。

## 4. 本轮改动文件

| 文件 | 改动 |
|---|---|
| `miaird/Dockerfile.p1` | 依赖层 / 源码层拆分 |
| `miaird/src/miplay/control.rs` | `set_media_info` 提取字段 + `json_scalar`/`opack_scalar`/`pick_field`/`parse_seconds`/`media_info_from_pairs` + 5 项单测（649 行） |
| `miaird/src/web.rs` | `MediaInfo` 结构、`media_info` 状态、`set_media_info`/`media_info()`、`dashboard` 真实元数据、`mmss`（516 行） |

## 5. P7 剩余任务

1. runtime 镜像瘦身（当前仍 `FROM miair-play:0.2.0`，目标静态 ffmpeg + trixie-slim）。
2. 双实例真机门禁（`MIAIR_INSTANCES` 两台，5355 是否串台、8899 是否各自独立）。
3. classic RAOP 输出移植（`raop_sink.py` 参考；SHIELD `.153:53205`）。
4. 音量控制打通（手机 `SetVolume` → AP2 `SET_PARAMETER volume`；当前接收端音量恒为 1.0）。
5. WebUI 快捷操作与 Settings 持久化（按钮仍无 handler）。
6. Python 71 项 pytest 对等迁移 + 线上正式切 0.3.0。
