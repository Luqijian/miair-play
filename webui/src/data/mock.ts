/** 原型阶段的 mock 数据：结构对齐后续 FastAPI REST/SSE 契约。 */

export type Speaker = {
  id: string;
  name: string;
  address: string;
  port: number;
  online: boolean;
  target: string;
  mode: "ap2" | "classic";
  sessions: number;
};

export type AirPlayTarget = {
  host: string;
  port: number;
  mode: "ap2" | "classic";
  label: string;
  online: boolean;
  latencyMs: number;
};

export type ActivityEvent = {
  time: string;
  level: "info" | "warn" | "error" | "success";
  title: string;
  detail: string;
};

export type LogLine = {
  time: string;
  level: "INFO" | "WARN" | "ERROR" | "DEBUG";
  module: string;
  message: string;
};

export type CaptureFile = {
  name: string;
  sizeMb: number;
  seconds: number;
  peak: number;
  verdict: "PASS" | "FAIL";
};

export const speakers: Speaker[] = [
  {
    id: "A95000FA",
    name: "MiAirPlay-Test",
    address: "192.168.50.250",
    port: 8899,
    online: true,
    target: "192.168.50.10:5000",
    mode: "ap2",
    sessions: 3,
  },
  {
    id: "A95000FB",
    name: "MiAirPlay-Test-2",
    address: "192.168.50.251",
    port: 8899,
    online: true,
    target: "192.168.50.153:53205",
    mode: "classic",
    sessions: 1,
  },
];

export const airplayTargets: AirPlayTarget[] = [
  {
    host: "192.168.50.10",
    port: 5000,
    mode: "ap2",
    label: "YMZS-AirPlay2-PC（本机音箱）",
    online: true,
    latencyMs: 2,
  },
  {
    host: "192.168.50.153",
    port: 53205,
    mode: "classic",
    label: "SHIELD Android TV of LQJ+",
    online: true,
    latencyMs: 6,
  },
];

export const nowPlaying = {
  track: "如诗一般的形容妳",
  artist: "曹杨",
  album: "如诗一般的形容妳",
  targetSpeaker: "MiAirPlay-Test-2",
  outputTarget: "SHIELD Android TV of LQJ+",
  elapsed: "01:57",
  duration: "04:26",
  progress: 0.426,
  bitrateKbps: 256,
  since: "13:02:33",
  volume: 64,
};

export const activity: ActivityEvent[] = [
  {
    time: "13:03:10",
    level: "info",
    title: "新投送会话已建立",
    detail: "MiAirPlay-Test（A95000FA）← 手机 192.168.50.166，WFD 就绪",
  },
  {
    time: "13:02:34",
    level: "success",
    title: "检测到非静音 PCM",
    detail: "MiAirPlay-Test-2 → SHIELD Android TV：输入后 128ms，peak=12610",
  },
  {
    time: "13:02:33",
    level: "info",
    title: "SetMirrorKey 密钥交付",
    detail: "streamKey=1c37…407b 已通过 Safety 通道接收",
  },
  {
    time: "13:01:49",
    level: "info",
    title: "虚拟音箱已上线",
    detail: "MiAirPlay-Test @ 192.168.50.250:8899 / MiAirPlay-Test-2 @ 192.168.50.251:8899",
  },
  {
    time: "12:58:20",
    level: "warn",
    title: "AirPlay 目标暂不可达",
    detail: "192.168.50.153:53205 连接超时 3 次，已标记离线（1 分钟后恢复）",
  },
];

export const logs: LogLine[] = [
  { time: "13:03:10.374", level: "INFO", module: "miair", message: "SetMirrorKey 解析: streamKey=58d8…4610 authKey=2bfc…406b" },
  { time: "13:03:10.375", level: "INFO", module: "miair", message: "WFD 回连 192.168.50.166:43389（第 1 条连接，源 192.168.50.250）" },
  { time: "13:03:10.383", level: "INFO", module: "miair", message: "WFD 回连 192.168.50.166:43389（第 3 条连接，源 192.168.50.250）" },
  { time: "13:03:10.612", level: "DEBUG", module: "miair", message: "RTSP 处理 accepted=True ready=True reason=WFD source ready writes=1" },
  { time: "13:03:11.021", level: "INFO", module: "miair", message: "MiPlay FFmpeg 首个 PCM: MPEG-TS 输入后 133ms" },
  { time: "13:03:11.022", level: "INFO", module: "miair", message: "MiPlay 检测到非静音 PCM: 输入后 134ms, peak=24338" },
  { time: "13:03:38.446", level: "INFO", module: "miair_play.lyra", message: "mDNS 组播通告 #31 已发送" },
  { time: "13:02:58.123", level: "WARN", module: "miair_play.audio", message: "AP2 UDP 发送失败 1 帧（继续）" },
  { time: "13:02:20.455", level: "ERROR", module: "miair_play.audio", message: "RaopSink 写入失败（子进程退出）" },
  { time: "13:01:49.869", level: "INFO", module: "miair_play", message: "虚拟音箱已上线: MiAirPlay-Test-2 (A95000FB @ 192.168.50.251:8899)" },
];

export const captures: CaptureFile[] = [
  { name: "capture-130310-A95000FA.wav", sizeMb: 12.9, seconds: 41.6, peak: 24338, verdict: "PASS" },
  { name: "capture-130233-A95000FB.wav", sizeMb: 22.1, seconds: 72.3, peak: 12610, verdict: "PASS" },
  { name: "capture-124433-A95000FA.wav", sizeMb: 177.9, seconds: 92.4, peak: 32768, verdict: "PASS" },
  { name: "capture-121812-A95000FB.wav", sizeMb: 4.3, seconds: 11.2, peak: 87, verdict: "FAIL" },
];
