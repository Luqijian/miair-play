/**
 * WebUI 真实数据层（P6）：REST /api/dashboard + SSE /api/events。
 *
 * 用 useSyncExternalStore 做模块级共享 store，5 个页面各取所需但只发一份请求；
 * SSE 收到 refresh 事件时立即重取，另有 5s 轮询兜底。
 * 类型沿用 data/mock.ts 的契约（后端字段与之一一对应）。
 */
import { useSyncExternalStore } from "react";
import type {
  ActivityEvent,
  AirPlayTarget,
  CaptureFile,
  LogLine,
  Speaker,
} from "./mock";

export type NowPlaying = {
  track: string;
  artist: string;
  album: string;
  targetSpeaker: string;
  outputTarget: string;
  elapsed: string;
  duration: string;
  progress: number;
  /** 码率 kb/s：未实测时后端返回 null，前端显示 "—"。 */
  bitrateKbps: number | null;
  since: string;
  /** 封面图地址：后端代理的 /api/artwork，或手机原始 URL（可能不可达）。 */
  coverUrl?: string;
  /** 手机上报的发送设备名（如「横塘的 Mi 10 Pro」）。 */
  sourceName?: string;
};

/** 局域网里发现的一台 AirPlay/RAOP 音箱。 */
export type DiscoveredSpeaker = {
  /** 设备身份键（实例名@IP），后端 devices 接口用它定位 */
  key?: string;
  name: string;
  ip: string;
  port: number;
  /** 协议版本识别：ap2 | classic */
  mode: string;
  online: boolean;
  lastSeen: number;
};

/**
 * 一台被发现的 AirPlay 设备（桥接列表 = 发现结果镜像，与物理设备一一对应）。
 * 用户只能改 enabled / mode / name 三项；没有新增与删除。
 */
export type Device = {
  /** 设备身份键（实例名@IP） */
  key: string;
  /** 生效名（重命名或透传发现的设备名） */
  name: string;
  /** 发现到的原始设备名 */
  discoveredName: string;
  /** 是否被重命名 */
  renamed: boolean;
  /** 发现层推断的生效协议：ap2 | classic（仅供参考） */
  mode: string;
  /** 用户偏好：auto（每次实测）| ap2 | classic */
  modePref: string;
  /** 协议提示：aircast / airplay1 / airplay2 / airplay2+raop */
  protocolHint: string;
  /** 最近一次投送前实测摘要（如 "classic=500 ap2=失败 不可用"） */
  probe?: string | null;
  enabled: boolean;
  /** 已分配的虚拟 IP（空 = 待分配） */
  virtualIp: string;
  /** 目标 host:port */
  target: string;
  ip: string;
  port: number;
  /** 原生米联设备：手机妙播面板已有原生入口，不桥接 */
  native: boolean;
  online: boolean;
};

export type DevicesPayload = {
  devices: Device[];
  pool: { base: string; count: number };
};

export type Dashboard = {
  speakers: Speaker[];
  airplayTargets: AirPlayTarget[];
  discovered?: DiscoveredSpeaker[];
  nowPlaying: NowPlaying;
  activity: ActivityEvent[];
  logs: LogLine[];
  captures: CaptureFile[];
  meta: {
    version: string;
    uptimeSeconds: number;
    sessions: number;
    pcmPeak: number;
    captureEnabled?: boolean;
    artworkVersion?: number;
  };
};

const EMPTY: Dashboard = {
  speakers: [],
  airplayTargets: [],
  nowPlaying: {
    track: "连接中…",
    artist: "",
    album: "",
    targetSpeaker: "",
    outputTarget: "",
    elapsed: "00:00",
    duration: "—",
    progress: 0,
    bitrateKbps: 0,
    since: "",
    coverUrl: "",
    sourceName: "",
  },
  activity: [],
  logs: [],
  captures: [],
  meta: { version: "—", uptimeSeconds: 0, sessions: 0, pcmPeak: 0 },
};

let snapshot: Dashboard = EMPTY;
const listeners = new Set<() => void>();

function notify() {
  listeners.forEach((fn) => fn());
}

function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

function getSnapshot() {
  return snapshot;
}

export function useDashboard(): Dashboard {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/** 后端字段做一次兜底归一化，避免某个数组/对象缺失时整棵 React 树崩成白屏。 */
function normalize(raw: Partial<Dashboard> | null): Dashboard {
  const list = <T,>(v: T[] | undefined): T[] => (Array.isArray(v) ? v : []);
  return {
    speakers: list(raw?.speakers),
    airplayTargets: list(raw?.airplayTargets),
    discovered: list(raw?.discovered),
    nowPlaying: { ...EMPTY.nowPlaying, ...(raw?.nowPlaying ?? {}) },
    activity: list(raw?.activity),
    logs: list(raw?.logs),
    captures: list(raw?.captures),
    meta: { ...EMPTY.meta, ...(raw?.meta ?? {}) },
  };
}

export async function refresh() {
  try {
    const response = await fetch("/api/dashboard", { cache: "no-store" });
    if (!response.ok) return;
    snapshot = normalize((await response.json()) as Partial<Dashboard>);
    notify();
  } catch {
    // 后端未就绪时保留上一份快照
  }
}

let started = false;

/** 在 App 挂载时调用一次：启动轮询 + SSE。 */
export function startDashboardSync() {
  if (started) return () => {};
  started = true;
  void refresh();
  const timer = window.setInterval(() => void refresh(), 5000);
  let stream: EventSource | null = null;
  try {
    stream = new EventSource("/api/events");
    stream.onmessage = () => void refresh();
  } catch {
    stream = null;
  }
  return () => {
    window.clearInterval(timer);
    stream?.close();
    started = false;
  };
}

/** 让虚拟音箱立即重发 mDNS/5355 公告，手机可更快重新发现。 */
export async function rediscover() {
  try {
    await fetch("/api/rediscover", { method: "POST" });
  } finally {
    void refresh();
  }
}

/** 开关 WAV 落盘（不影响音频转发）。 */
export async function setCapture(enabled: boolean) {
  try {
    await fetch(`/api/capture/${enabled ? "start" : "stop"}`, { method: "POST" });
  } finally {
    void refresh();
  }
}

export type SettingsSnapshot = {
  speakerName: string;
  controlPort: number;
  address: string;
  outputTarget: string;
  webPort: number;
  captureEnabled: boolean;
  instances: { name: string; address: string; port: number; target: string }[];
};

/** 读取设置（含后端当前生效值）。 */
export async function loadSettings(): Promise<SettingsSnapshot | null> {
  try {
    const response = await fetch("/api/settings", { cache: "no-store" });
    if (!response.ok) return null;
    return (await response.json()) as SettingsSnapshot;
  } catch {
    return null;
  }
}

/** 保存设置：即时生效的字段（捕获开关）立刻应用，其余需重启容器。 */
export async function saveSettings(
  payload: Partial<Pick<SettingsSnapshot, "speakerName" | "controlPort" | "outputTarget" | "webPort" | "captureEnabled">>
): Promise<{ ok: boolean; restartRequired?: boolean }> {
  try {
    const response = await fetch("/api/settings", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    if (!response.ok) return { ok: false };
    return (await response.json()) as { ok: boolean; restartRequired?: boolean };
  } catch {
    return { ok: false };
  }
}

/** 读取当前发现到的设备与各自偏好。 */
export async function getDevices(): Promise<DevicesPayload | null> {
  try {
    const response = await fetch("/api/devices", { cache: "no-store" });
    if (!response.ok) return null;
    return (await response.json()) as DevicesPayload;
  } catch {
    return null;
  }
}

/** 保存设备偏好（启用/协议版本/重命名），后端立即差量生效。 */
export async function saveDevices(
  devices: Array<Pick<Device, "key"> & Partial<Pick<Device, "name" | "mode" | "enabled">>>
): Promise<{ ok: boolean; devices?: Device[]; error?: string }> {
  try {
    const response = await fetch("/api/devices", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ devices }),
    });
    return (await response.json()) as { ok: boolean; devices?: Device[]; error?: string };
  } catch {
    return { ok: false, error: "网络错误" };
  }
}

/** 手动设置封面（url 为空串 = 清除，回到占位图）。手机妙播元数据不带封面时用。 */
export async function setArtwork(
  url: string
): Promise<{ ok: boolean; bytes?: number; cleared?: boolean; error?: string }> {
  try {
    const response = await fetch("/api/artwork", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ url }),
    });
    return (await response.json()) as { ok: boolean; bytes?: number; cleared?: boolean; error?: string };
  } catch {
    return { ok: false, error: "网络错误" };
  }
}

export function formatUptime(seconds: number) {
  if (seconds < 60) return `${seconds} 秒`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)} 分钟`;
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  return `${hours} 小时 ${minutes} 分钟`;
}
