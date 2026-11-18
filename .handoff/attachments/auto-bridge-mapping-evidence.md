# 自动发现 + 自动桥接 + 名字透传 + 可编辑映射（2026-11-17，ZCode 第 6 轮）

## 功能总览

- **自动模式（默认）**：无 `MIAIR_INSTANCES` env 时，自动浏览局域网 `_airplay/_raop`（mDNS 5353），
  每台发现的音箱自动创建映射（`auto_provision`）→ 从虚拟 IP 池分配 IP（首次分配即持久固化）→
  生成虚拟音箱实例（**名字透传真音箱名**）→ 自动桥接。
- **协议版本自动识别**：TXT 含 `pi=`（pairing ID）→ ap2；否则 classic。开通时**固化**具体模式。
- **映射编辑**：WebUI「设备」页——改名/启停/换模式/手动映射（任意 host:port），保存即差量生效
  （PUT /api/mappings → InstanceManager diff-apply），无需重启容器。
- **静态模式**：设置 `MIAIR_INSTANCES` 即完全按 env 装配（兼容旧行为）；一次性迁移：自动模式
  首启且 mappings.json 不存在时把 env 实例导入映射（保留 .252→PC 绑定）。

## 实现位置

| 文件 | 内容 |
|---|---|
| `miaird/src/discovery/airplay_browse.rs` | 新：DiscoveryService（60s 周期浏览 + 可达性探测 + 离线标记 + Notify 唤醒调度） |
| `miaird/src/discovery/airplay_names.rs` | BrowseBook 收集 TXT（rtype 16）；browse_all 全量导出 + ip:port 确定性合并；socket 加 REUSEPORT（cfg unix） |
| `miaird/src/mapping.rs` | 新：Mapping 模型 + /data/mappings.json 持久化 + 池分配 + compute_desired + auto_provision + import_from_specs（6 项单测） |
| `miaird/src/instance.rs` | 新：InstanceManager（spawn/stop/apply_desired diff + 30s 重试队列 + AppState.configs 同步） |
| `miaird/src/main.rs` | 双模式装配 + 调度循环 + 迁移；单实例 P1/P2 回退收紧（仅在显式 MIAIR_NAME/ADDRESS 时） |
| `miaird/src/web.rs` | configs→RwLock；GET/PUT /api/mappings；dashboard 加 discovered[]；rediscover 扩展发现刷新 |
| `webui/src/data/api.ts` + `pages/Devices.tsx` | 映射编辑器（改名/模式/启停/删除/手动映射，snake_case 字段对齐后端 serde） |
| `scripts/deploy.sh` + `docker-compose.yml` | MIAIR_IP_COUNT 池数量（默认 5）；compose 移除默认 env |

## 验证结果（真机）

```
虚拟音箱已上线: MiAirPlay-Rust        (A95000FC @ .252) → 192.168.50.10:5000         ← 迁移绑定保留
虚拟音箱已上线: SHIELD Android TV of LQJ+ (A95000FA @ .250) → classic://192.168.50.153:32879 ← 自动发现+桥接
虚拟音箱已上线: IStoreOS              (A95000FB @ .251) → classic://192.168.50.2:5000        ← 自动发现+桥接
```

- 发现→开通→实例上线全程 3s 内；真名透传（mDNS/lyra 广播实测抓包确认 `SHIELD Android TV of LQJ+`/`IStoreOS`）。
- 协议识别：两台在线音箱均正确判 classic。
- 手机投送 .250（自动桥接设备）：OpenDevice → WFD READY → classic RAOP → SHIELD，首个 PCM 169ms ✓。
- WebUI：禁用 SHIELD 映射 → `.250` 差量下线（8899 监听消失 + 日志）→ 重新启用恢复，保存即生效 ✓。
- SHIELD 休眠（AirConnect 停止广播）→ 发现列表自动标离线，映射保留，TV 醒来自动纠正模式重启实例（自愈）✓。
- cargo test 80 项全绿（新增 9 项）。

## 过程中发现并修复的 bug（勿重蹈）

1. **`_raop` 长度前缀错误**：`\x04_raop` 应为 `\x05_raop`（5 字符）——常量与测试都写错，
   mDNS 查询名损坏导致浏览失效。单测 `absorbs_txt_records` 抓出。
2. **auto_provision 缺失**：compute_desired 只处理已有映射，忘写「新发现音箱自动建映射」这一核心步骤。
3. **静态回退拉扯**：P1/P2 时代的单实例回退会从 settings.json 遗留 `outputTarget` 补齐实例，
   把自动模式拉回静态。收紧为仅显式 `MIAIR_NAME`/`MIAIR_ADDRESS` 时启用。
4. **模式抖动**：AirConnect 同时挂 `_airplay`（含 pi=）与 `_raop`（无 pi=）两条记录，不同浏览轮次
   交替被采 → 实例反复重启。修复：browse_all 按 ip:port 确定性合并（**有 _raop 记录即判 classic**，
   纯 _airplay+pi= 才 ap2）+ 开通时固化模式 + 非手动映射仅在有发现数据时写回。
5. **冷启动冻结**：开机首拍 found=None 的 ap2 兜底被写回映射，错杀 classic 设备。加 `found.is_some()` 守卫。
6. **前后端字段命名**：serde snake_case vs TS camelCase 不一致 → 虚拟 IP 显示「待分配」且保存会丢
   speaker_ip。统一 snake_case。

## 已知限制（如实）

- **手机端名字缓存**：手机按 device_id 缓存设备名，同一池 IP 被历史版本（如 Python 时代
  `MiAirPlay-Test`@.250）用过时，面板可能先显示旧名；广播层已是真名（tcpdump 实锤），手机
  缓存刷新后即显示真名。
- **pi= 启发式**：AirConnect 类双协议设备的 `_airplay` TXT 也带 pi=，单靠 pi= 会误判 ap2；
  已用「有 _raop 记录判 classic」规则覆盖，特殊设备仍可在 WebUI 手动指定模式。
- SHIELD 休眠期间其虚拟音箱实例按缓存 target 继续运行（投送无声音），TV 醒来自动恢复。


## 手机端显示名污染事故与修复（2026-11-17 深夜，必读）

**现象**：手机面板出现 5 台虚拟设备且名称全部错误（MiAirPlay-Test/Test-2/Rust-2 等旧名）。

**根因链**（四层，全部实锤）：
1. **shairport339 的 avahi 多接口反射**（host 网络）：同一 IStoreOS 服务在 br-lan 主地址 .2 与
   虚拟别名 .250-.254 上都有 A 记录应答；BrowseBook 的 addrs 是 HashMap 单值，不同轮次互相覆盖，
   A 漂移一次 auto_provision 就当新音箱开通一次 → 一台裂成 4 台（.2/.254/198.18…）。
2. **Clash TUN fake-ip**：服务器 utun（198.18.0.0/30）accept 任何 TCP，裸 connect 探测全通过 →
   fake-ip 目标被判 online 并桥接（占 .253）。
3. **横塘的电视** @.50:47000：电视自带 RAOP 兼容服务（真 RTSP，探测通过）——桥接本身合理，
   名字也正确，但当时叠加在混乱列表里加剧观感。
4. **手机按 device_id 持久缓存显示名**（数据库级）：池里 5 个 IP 全被历史实例用过（Python 时代
   Test/Test-2、Rust 0.x 时代 Rust/Rust-2），广播名再正确手机也只显示缓存。`pm clear --cache-only`
   已被 Android 移除、`pm trim-caches` 清不掉、**重启手机也清不掉**（实测）。

**修复（全部已部署验证）**：
- mDNS absorb 只信任 A 记录 **== 应答源 IP**（反射的别名 A 与源相等也吸收，但配合下一条全灭）；
- 发现结果**过滤虚拟池地址**（.250-.254 上的 AirPlay 服务 100% 是本机反射）；
- 可达性探测升级为 **RTSP OPTIONS 握手**（`RTSP/` 响应前缀才算 AirPlay；TUN 与私有端口全灭）；
- **存活门禁统一**（用户明确要求）：所有映射（手动+自动）每轮并发 RTSP 探测，离线一律停实例——
  面板上只出现「现在真正能出声」的设备；PC 接收器未开时 .252 不上线，开了 60s 内自动恢复；
- **dismissed 机制**：用户删除的自动映射记入 mappings.json 的 dismissed 集，auto_provision 不再
  复活（IStoreOS 测试接收端已按此移除）；
- **MIAIR_ID_GEN 身份代际**（当前=1）：device_id = MAC[2:6]，MAC 第 5 字节从 00 改为代际号——
  全员换新 ID，IP/池/协议零改动，手机立即显示广播真名（实测 SHIELD/电视桥全部正确）。以后任何
  缓存污染，compose 里 MIAIR_ID_GEN+1 重启即全员刷新。

**修复后手机面板实测**：本机 + 真音箱组 + 真电视 + 横塘的电视桥(真名) + SHIELD Android TV of
LQJ+ 桥(真名)，无任何旧名残留。cargo test 80 项全绿。


## 封面终极破案与实现（2026-11-17，用户启用电视 ADB 后突破）

**之前「手机结构性不发封面」的结论只对了一半**——妙播通道确实不发 mCoverUrl，但**会发内嵌位图**，
触发条件是 deviceType：

| deviceInfo 宣告 | 手机 SetMediaInfo 行为（实测） |
|---|---|
| deviceType=4（音箱，我们旧配置）+ needAblum=1 + needLrc=1 | mCoverUrl="" / mArt=""（恒空，与手机本地有无封面无关） |
| **deviceType=2（电视，带屏设备）** + needAblum=1 + needLrc=1 | **mArt=7737B Base64(WebP 位图) + mLrc=3244B 歌词全文 + mPackageName** |

电视端 ADB（192.168.50.50:5555，MiTV-ANSP0）拿到铁证：`com.xiaomi.mitv.smartshare` 的
`genDevInfoData` 宣告 `deviceType:2 / needAblum:1 / needLrc:1`；`ListMiPlayMgr -> tvMediaMetaData`
收到 `mArt=android.graphics.Bitmap`、`mLrc=歌词全文`。电视是**同族妙播接收器**（MiPlayMgr/hyperDLNA
渲染器），此前「电视=AirPlay/云中转」的推断均错误——手机↔电视直连流量抓不到是 iStoreOS br-lan
**桥内硬件交换不经 CPU** 所致（路由器 tcpdump 对桥内单播天然不可见）。

**实现**（全部已部署验证）：
- `MIAIR_DEVICE_TYPE` env（默认 **2**）：`tcp.rs:100` 从硬编码 "4" 改为 env；
- `MIAIR_NEED_ALBUM`/`MIAIR_NEED_LRC` env（默认 1）：need 字段可配；
- `control.rs` JSON 分支提取 `mArt` Base64 → `artwork::submit_bytes(bytes)`（FNV 校验和去重，
  sniff_mime 识别 WebP/JPEG/PNG）；
- `artwork.rs` 新增 `submit_bytes`（内嵌位图免取回直接入库）；
- 封面 URL 防缓存：`/api/artwork?v=N&e={进程启动秒}`（重启后 version 重置会与浏览器缓存撞 key，
  实测撞出旧测试图）。

**验证**：手机投桥（.253/.254 任一）→ `SetMediaInfo` 带 mArt(7737B) → 日志「封面已获取: UklGR…(5KB)」
→ dashboard `coverUrl=/api/artwork?v=1&e=93` → `GET /api/artwork` 200 image/webp 5726B →
WebUI「当前播放」显示真实专辑封面（浏览器截图验证）。歌词 mLrc 也已到达（暂未展示，数据在手）。

**注意/边界**：
- deviceType=2 的副作用：手机面板上桥的图标变为 TV 样式（可接受；面板行为/音量语义无变化）。
- PC 接收端（airplay2onwin）用 GDI+ 加载 artwork，**不支持 WebP**——PC 端封面显示需后续把
  WebP 转码（引入 image crate，离线 vendor 一次性操作）或换解码库；WebUI/浏览器不受影响。
- 每次切歌手机会重推 mArt（同一封面校验和去重，不重复入库）。


## 进度条机制定位（2026-11-17，MIAIR_CMD_TRACE 命令流对比）

**现象**：WebUI 进度从投放时间点起走，非歌曲实际位置。

**根因（命令流铁证，MIAIR_CMD_TRACE=1 对比电视端 logcat）**：
- 手机对**电视**（带屏）：推 SetMediaInfo(11.5KB) + Resume + **SetPosition(0x0056, 8B 大端毫秒, 每秒一帧)**
- 手机对**桥**（type=2 音频设备）：SetMediaInfo ✓（含 mArt/mLrc）+ **GetMediaInfo(0x0014) 每 0.5s 轮询** + GetState(0x001C) + 0x0040(len69) + 心跳——**无 SetPosition**
- 即：手机对带屏设备**推位置**，对音频设备只**拉状态**。位置数据协议上不存在，WebUI 从投送点走墙钟是数据缺失下的合理行为。
- 附带发现：切歌瞬间 SetMediaInfo 的 mTitle 为中间态残片（mLrc 已更新 mTitle 未跟上），WebUI 会短暂显示残片后自愈。

**已实现**：SetPosition(0x0056) 宽松解析+进度重锚（`control.rs set_position` + `web.rs set_media_position`）——若未来手机版本开始推位置（或对其它 type=2 设备推），桥即刻支持，无需再改。MIAIR_CMD_TRACE/MIAIR_DUMP_MEDIA 两个诊断开关保留（默认关）。

**同轮修复（PC 接收器无法桥接）**：
1. 桥探测 OPTIONS 缺 Active-Remote 头 → airplay2onwin 抛 KeyNotFoundException 且连接泄漏（CLOSE_WAIT 堆满 backlog 拒绝一切新连接）→ 桥探测改带合法头；
2. PC 端 airplay2onwin 容错化（HeadersCollection.TryGetValue + AirTunesListener 缺头路径）已编译（`-r win-x64`），**待用户手动启动 exe 替换验证**（自动启动多次失败：PowerShell 管道杀子进程/portable deps 组合崩，rid 版产物在 `Temp/airplay2onwin-src/AirPlay/bin/Release/net8.0-windows/win-x64/`）；
3. 注意：桌面目录有 `coreclr/hostfxr/hostpolicy.dll.selfcontained-bak`（原 self-contained 三件套被改名）——修复布局时已从全局 8.0.34 复制 coreclr/hostpolicy 回应用目录。
4. PC 的 mDNS 广播 A=10.0.0.10（双网卡直连段），从服务器不可达——发现列表恒 offline 属正常，PC 走 .252 手动映射。


## 设备级归并（instance_key）+ ap2 优先（2026-11-17 深夜，用户驱动）

**问题**：PC（airplay2onwin）同时广播 `_raop`(:5000) 与 `_airplay`(:7000) 两条记录，
且 hostname 不同（raop 带 `112233445566@` 前缀 + `.raop.local`，airplay 是 `.airplay.local`），
按 hostname 归并失败 → PC 裂成两条发现（:7000 ap2 + :5000 classic）→ auto_provision 给
LAN2 地址（10.0.0.10:7000）开了一条不可达的重复桥。

**修复**：
1. 归并键 = **剥离后的实例名**（instance_label：剥 MAC@ 前缀+服务后缀，`YMZS-AirPlay2-Win`
   两种记录一致）；DiscoveredSpeaker 加 `instance_key` 字段；
2. 归并规则（用户定调）：**模式 ap2 优先**（新协议优先，AP2 握手失败可 WebUI 手动切 classic）；
   端口 5000 优先（RAOP 标准 RTSP 端口，桥两种模式均连它）；名字/hostname 补空；
3. 删除 airplay_names 的「唯一实例兜底」——多设备环境下窗口只采到一台时会把其它目标
   全部误标（实测所有目标被标成「横塘的电视」）；
4. browse entry 诊断日志升 info 级（MIAIR_CMD_TRACE 之外的第二双眼睛）。

**验证**：PC 双记录归并为一条 `YMZS-AirPlay2-Win 10.0.0.10:5000 ap2`；电视双记录（_airplay+
_raop）归并为一条 ap2。cargo test 80 项全绿。

**遗留事实归档**：
- 「外部连不通 PC 5000」全是 **busybox sh 不支持 /dev/tcp 伪设备**造成的假阴性——pktmon 实测
  `.2→.10.5000` 80 次完整 TCP 会话，服务器→PC 一直可达。以后 PC 连通性测试用
  `powershell Test-NetConnection`（PC 侧）或 pktmon（PC 抓包），**勿用 busybox /dev/tcp**。
- 手机对音频设备（type=2 仍算）不推 SetPosition（每秒推送只发给带屏显示设备）——
  WebUI 进度从投送点走墙钟是数据缺失下的合理行为；SetPosition 解析+重锚已实现，
  手机未来推位置即生效。
- 手机切歌瞬间 SetMediaInfo 的 mTitle 是中间态残片（mLrc 先到），WebUI 短暂显示后自愈。


## AirPlay 协议嗅探与「每次实测选协议」（2026-11-18，按成熟实现重做）

**依据的开源实现**：shairport-sync `rtsp.c`/`common.c`（RAOP 报文与状态码）、pyatv
`protocols/airplay/utils.py`（features 位判定）、pyatv `airplayv2.py`（AP2 shk）、
libraop `raop_client.c`/`raop_server.c`（raop_play 真实行为）、AirConnect `aircast.c`。

**发现层修正**：
- 弃用「TXT 有 pi= 即 AP2」。改为：`supports_raop = 存在 _raop`；
  `supports_ap2 = features/ft & (1<<38 | 1<<48)`；`aircast = am=="aircast" || vn=="3"`；
  展示 `protocolHint`（aircast/airplay1/airplay2/airplay2+raop）。
- `BrowseBook` 记录 mDNS 应答源 IP（`srcs`），候选 IP = A 记录 ∪ src（防 mDNS 代理/多接口）。
- `instance_label` 去尾部 `+`（AirCast 名格式 `%s+`）。
- 移除「native MiPlay 不桥接」：用户要测 AirPlay，MiPlay 原生与桥接无关（native 仅 UI 标注）。

**投送层**：`auto://host:port` → 每次会话先实测：
1. `probe_classic`：OPTIONS + ANNOUNCE（ALAC SDP，**头集合与 raop_play 一致，不发 Active-Remote**）
   → 200 用 Classic；401/403/456 用 Classic+RSA(`-e -u`)；其他改测 AP2。
2. `probe_ap2`：OPTIONS + pair-verify + fp-setup（不建流）。
3. 结果写 `MIAIR_*` 日志与进程级 probe 表，`/api/devices` 的 `probe` 字段透出。
4. `raop_play` stderr 现在逐行落 `warn!`，退出码/播放字节数落日志（之前全被丢弃）。

**实测结论（2026-11-18）**：
| 设备 | dns-sd 指纹 | 实测 |
|---|---|---|
| SHIELD Android TV | `CCCCEBD4BA9D@…` + `a0d7b954-aircast.local`（**AirCast 虚拟设备**）@192.168.50.153:32879 | classic=200 → Classic RAOP 出声链路正常 |
| YMZS-AirPlay2-Win（PC） | `112233445566@…` @10.0.0.10:5000/7000 | classic 超时（libraop 无 Active-Remote，airplay2onwin 异常）→ **AP2=200 → AP2 直推** |
| 横塘的电视 | `6839430eb36c@横塘的电视` @192.168.50.50:47000（**电视自带 AirPlay**，非 AirCast） | classic 返回 `RTSP/1.0 <随机10位数>`（服务器打印未初始化状态码）、AP2 fp-setup 500 → **双协议均不可用** |

**电视不可桥接的证据**：`dns-sd -B _googlecast._tcp local` 只有 `SHIELD-Android-TV`——
AirCast 只为 Google Cast 设备建实例，电视不是 Cast 设备，所以 HAOS 上没有电视的 AirCast 实例；
`_raop` 里的「横塘的电视」是电视自带实现，其 ANNOUNCE 响应状态行是垃圾值（`RTSP/1.0 2345703792`、
`2356730224` 每次不同），标准 RAOP/AP2 客户端都无法驱动。手机投电视其实走的是**米联原生**（故有封面）。

**待用户确认**：SHIELD/PC 两路是否实际出声；电视是否保留在控制台并标注「不可用」。
