import { Activity, Airplay, Radio, RefreshCw, Square, Volume2 } from "lucide-react";
import { Badge, Button, Card, CardTitle, CoverArt, ProgressBar, Stat } from "../components/ui";
import { formatUptime, rediscover, setCapture, useDashboard } from "../data/api";

export default function Overview({ onNavigate }: { onNavigate?: (page: "diagnostics") => void }) {
  const { activity, airplayTargets, nowPlaying, speakers, meta } = useDashboard();
  const onlineTargets = airplayTargets.filter((t) => t.online).length;
  const latest = activity?.[0];
  const captureEnabled = meta.captureEnabled !== false;

  return (
    <div className="space-y-4">
      {/* 状态横幅 */}
      <Card className="bg-gradient-to-br from-brand to-orange-600 text-white border-0">
        <div className="flex items-center justify-between">
          <div>
            <div className="flex items-center gap-2 text-sm text-white/85">
              <span className="relative flex h-2.5 w-2.5">
                <span className="absolute h-full w-full animate-ping rounded-full bg-white/60" />
                <span className="h-2.5 w-2.5 rounded-full bg-white" />
              </span>
              服务运行中 · 已运行 {formatUptime(meta.uptimeSeconds)}
            </div>
            <div className="mt-1 text-2xl font-semibold tracking-tight">MiAirplay 控制台</div>
            <div className="mt-1 text-sm text-white/80">
              {speakers.length} 台虚拟音箱 → {onlineTargets} 个 Airplay 目标
            </div>
          </div>
          <Radio className="h-12 w-12 text-white/70" strokeWidth={1.5} />
        </div>
      </Card>

      {/* 统计块 */}
      <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <Stat label="虚拟音箱" value={speakers.length} unit="台" />
        <Stat label="Airplay 目标" value={onlineTargets} unit="个" />
        <Stat label="活跃会话" value={meta.sessions} unit="路" accent />
        <Stat label="PCM 峰值" value={meta.pcmPeak || "—"} />
      </div>

      {/* 当前播放 */}
      <Card>
        <CardTitle
          right={
            <Badge tone="brand">
              <Airplay className="mr-1 h-3 w-3" /> 妙播投送中
            </Badge>
          }
        >
          当前播放
        </CardTitle>
        <div className="flex items-center gap-4">
          <CoverArt size="h-16 w-16" src={nowPlaying.coverUrl} />
          <div className="min-w-0 flex-1">
            <div className="truncate text-base font-semibold">{nowPlaying.track}</div>
            <div className="mt-0.5 truncate text-sm text-zinc-500 dark:text-zinc-400">
              {nowPlaying.artist} · {nowPlaying.album}
              {nowPlaying.sourceName ? ` · 来自 ${nowPlaying.sourceName}` : ""}
            </div>
            <div className="mt-2">
              <ProgressBar value={nowPlaying.progress} />
              <div className="mt-1 flex justify-between text-xs text-zinc-400">
                <span>{nowPlaying.elapsed}</span>
                <span>{nowPlaying.duration}</span>
              </div>
            </div>
          </div>
        </div>
        <div className="mt-4 grid grid-cols-2 gap-3 rounded-xl bg-zinc-50 p-3 text-sm dark:bg-zinc-800/60">
          <div>
            <div className="text-xs text-zinc-400">投送目标</div>
            <div className="mt-0.5 font-medium">
              {nowPlaying.targetSpeaker} → {nowPlaying.outputTarget}
            </div>
          </div>
          <div>
            <div className="text-xs text-zinc-400">流信息</div>
            <div className="mt-0.5 font-medium">
              PCM 44.1k ·{" "}
              {nowPlaying.bitrateKbps != null ? `${nowPlaying.bitrateKbps}kbps` : "—"} ·{" "}
              {nowPlaying.since} 起
            </div>
          </div>
        </div>
        <div className="mt-3 flex items-center gap-3">
          <Volume2 className="h-4 w-4 text-zinc-400" />
          {/* 音量取手机 SetVolume 上报的真实值；会话未上报时显示 "—"
              （此前硬编码 80% 是假数据）。 */}
          <div className="flex-1">
            {nowPlaying.volume != null ? <ProgressBar value={nowPlaying.volume / 100} /> : null}
          </div>
          <span className="text-xs text-zinc-400">
            {nowPlaying.volume != null ? `${nowPlaying.volume}%` : "—"}
          </span>
        </div>
      </Card>

      {/* 快捷操作 + 最近事件 */}
      <div className="grid gap-4 lg:grid-cols-2">
        <Card>
          <CardTitle>快捷操作</CardTitle>
          <div className="flex flex-wrap gap-2">
            <Button variant="brand" onClick={() => void rediscover()}>
              <RefreshCw className="h-4 w-4" /> 重新发现设备
            </Button>
            <Button onClick={() => void setCapture(!captureEnabled)}>
              <Square className="h-4 w-4" /> {captureEnabled ? "停止捕获" : "恢复捕获"}
            </Button>
            <Button variant="ghost" onClick={() => onNavigate?.("diagnostics")}>
              查看日志
            </Button>
          </div>
          <div className="mt-4 rounded-xl bg-zinc-50 p-3 text-xs text-zinc-500 dark:bg-zinc-800/60 dark:text-zinc-400">
            最近事件 · {latest ? `${latest.time} · ${latest.title}` : "暂无事件"}
          </div>
        </Card>
        <Card>
          <CardTitle right={<Activity className="h-4 w-4 text-zinc-400" />}>最近事件</CardTitle>
          <ul className="space-y-2.5">
            {activity.slice(0, 3).map((e) => (
              <li key={e.time} className="flex gap-2.5 text-sm">
                <span
                  className={`mt-1.5 h-1.5 w-1.5 shrink-0 rounded-full ${
                    e.level === "success"
                      ? "bg-emerald-500"
                      : e.level === "warn"
                        ? "bg-amber-500"
                        : e.level === "error"
                          ? "bg-red-500"
                          : "bg-zinc-400"
                  }`}
                />
                <div className="min-w-0">
                  <div className="truncate font-medium">{e.title}</div>
                  <div className="truncate text-xs text-zinc-400">{e.time} · {e.detail}</div>
                </div>
              </li>
            ))}
          </ul>
        </Card>
      </div>
    </div>
  );
}
