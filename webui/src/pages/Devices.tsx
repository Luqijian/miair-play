import { useCallback, useEffect, useRef, useState } from "react";
import { Speaker } from "lucide-react";
import { Badge, Card, CardTitle, StatusDot } from "../components/ui";
import { getDevices, saveDevices, type Device } from "../data/api";

/**
 * 设备页 = 发现结果镜像（2026-11-18 重构）。
 *
 * - 列表完全由局域网扫描结果决定：扫描到的每台 AirPlay 设备一行，与物理设备
 *   一一对应；扫描不到的设备立即从列表消失并停止桥接（不保留、不可手工添加）。
 * - 只允许三项操作：启用/停用、协议版本、重命名。名称留空即透传发现到的设备名。
 * - 勾选与下拉立即生效；重命名 600ms 防抖后自动保存（无保存按钮）。
 */

/** 底层 mode/protocolHint 值 → 用户可读标注（S1-01 诚实标注；底层值不变）。 */
function modeLabel(raw: string): string {
  switch (raw) {
    case "ap2":
    case "airplay2":
    case "airplay2+raop":
      return "AP2 兼容 (experimental)";
    case "classic":
    case "airplay1":
      return "Classic RAOP";
    case "aircast":
      return "AirCast";
    default:
      return raw;
  }
}

export default function Devices() {
  const [devices, setDevices] = useState<Device[]>([]);
  const [pool, setPool] = useState<{ base: string; count: number } | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  // 重命名草稿：key -> 输入值（仅本地，防抖后提交）
  const drafts = useRef<Record<string, string>>({});
  const timers = useRef<Record<string, number>>({});

  const refresh = useCallback(async () => {
    const payload = await getDevices();
    if (!payload) return;
    setDevices(payload.devices);
    setPool(payload.pool);
    setLoaded(true);
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 4000);
    return () => {
      window.clearInterval(timer);
      Object.values(timers.current).forEach((t) => window.clearTimeout(t));
    };
  }, [refresh]);

  const commit = useCallback(
    async (
      patch: Array<Pick<Device, "key"> & Partial<Pick<Device, "name" | "mode" | "enabled">>>
    ) => {
      const result = await saveDevices(patch);
      if (!result.ok) {
        setHint(`保存失败：${result.error ?? "未知错误"}`);
        return;
      }
      if (result.devices) setDevices(result.devices);
      setHint("已生效");
      window.setTimeout(() => setHint(null), 1500);
    },
    []
  );

  const onToggle = (device: Device, enabled: boolean) => {
    setDevices((prev) => prev.map((d) => (d.key === device.key ? { ...d, enabled } : d)));
    void commit([{ key: device.key, enabled }]);
  };

  const onMode = (device: Device, mode: string) => {
    setDevices((prev) => prev.map((d) => (d.key === device.key ? { ...d, mode } : d)));
    void commit([{ key: device.key, mode }]);
  };

  const onName = (device: Device, value: string) => {
    drafts.current[device.key] = value;
    setDevices((prev) => prev.map((d) => (d.key === device.key ? { ...d, name: value } : d)));
    const existing = timers.current[device.key];
    if (existing) window.clearTimeout(existing);
    timers.current[device.key] = window.setTimeout(() => {
      void commit([{ key: device.key, name: drafts.current[device.key] ?? "" }]);
    }, 600);
  };

  return (
    <div className="space-y-4">
      <Card>
        <CardTitle
          right={
            <div className="flex items-center gap-2">
              <Badge tone="green">{devices.filter((d) => d.enabled).length} 台桥接中</Badge>
              {pool ? (
                <Badge tone="neutral">
                  IP 池 {pool.base} × {pool.count}
                </Badge>
              ) : null}
            </div>
          }
        >
          AirPlay 设备
        </CardTitle>

        {loaded && devices.length === 0 ? (
          <p className="py-8 text-center text-sm text-zinc-400">
            未扫描到 AirPlay 设备。设备开机后会自动出现在这里；也可在概览页点「重新发现设备」立即扫描。
          </p>
        ) : (
          <ul className="divide-y divide-zinc-100 dark:divide-zinc-800">
            {devices.map((device) => (
              <li key={device.key} className="space-y-2 py-3 first:pt-0 last:pb-0">
                <div className="flex flex-wrap items-center gap-2">
                  <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-brand-soft dark:bg-brand-dark-soft">
                    <Speaker className="h-4.5 w-4.5 text-brand" />
                  </div>
                  {device.native ? (
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <span className="truncate font-medium">{device.name}</span>
                      <Badge tone="neutral">原生米联设备</Badge>
                    </div>
                  ) : (
                  <>
                  <input
                    value={device.name}
                    onChange={(event) => onName(device, event.target.value)}
                    placeholder={device.discoveredName || "透传发现的设备名"}
                    aria-label="设备名称"
                    className="min-w-0 flex-1 rounded-xl border border-zinc-200 bg-white px-3 py-2 text-sm outline-none focus:border-brand dark:border-zinc-700 dark:bg-zinc-800"
                  />
                  <select
                    value={device.modePref}
                    onChange={(event) => onMode(device, event.target.value)}
                    aria-label="协议版本"
                    className="rounded-xl border border-zinc-200 bg-white px-2 py-2 text-sm outline-none focus:border-brand dark:border-zinc-700 dark:bg-zinc-800"
                  >
                    <option value="auto">自动（每次实测）</option>
                    <option value="ap2">AP2 兼容 (experimental)</option>
                    <option value="classic">Classic RAOP</option>
                  </select>
                  {device.modePref === "classic" && (
                    <span className="w-full pl-11 text-xs text-amber-600 dark:text-amber-400">
                      classic 目标暂不支持手机音量同步（音量请在接收端调节）
                    </span>
                  )}
                  <label className="flex items-center gap-1.5 text-xs text-zinc-500 dark:text-zinc-400">
                    <input
                      type="checkbox"
                      checked={device.enabled}
                      onChange={(event) => onToggle(device, event.target.checked)}
                      className="h-4 w-4 accent-[var(--color-brand)]"
                    />
                    启用
                  </label>
                  </>
                  )}
                </div>
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1 pl-11 text-xs text-zinc-400">
                  <span className="inline-flex items-center gap-1">
                    <StatusDot ok={device.online} />
                    {device.online ? "在线" : "离线"}
                  </span>
                  <span className="rounded-lg bg-zinc-100 px-2 py-0.5 font-mono dark:bg-zinc-800">
                    虚拟 IP {device.virtualIp || "待分配"}
                  </span>
                  {device.native ? <Badge tone="neutral">原生米联</Badge> : null}
                  {device.protocolHint ? (
                    <Badge tone="brand">{modeLabel(device.protocolHint)}</Badge>
                  ) : null}
                  <span className="font-mono">→ {device.target}</span>
                  {device.probe ? <span className="font-mono">{device.probe}</span> : null}
                  {device.renamed ? (
                    <button
                      className="text-zinc-400 underline underline-offset-2 hover:text-zinc-600 dark:hover:text-zinc-300"
                      onClick={() => onName(device, "")}
                    >
                      恢复透传名「{device.discoveredName}」
                    </button>
                  ) : null}
                </div>
              </li>
            ))}
          </ul>
        )}
        <div className="mt-2 text-xs text-zinc-400">
          {hint ??
            "列表自动跟随局域网扫描结果：扫描到的设备才会出现；名称留空即使用设备自身广播的名字。"}
        </div>
      </Card>
    </div>
  );
}
