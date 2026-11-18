import { useMemo, useState } from "react";
import { Badge, Card, CardTitle } from "../components/ui";
import { useDashboard } from "../data/api";

const LEVEL_FILTERS = ["全部", "INFO", "WARN", "ERROR", "DEBUG"] as const;
const levelColor = {
  INFO: "text-sky-600 dark:text-sky-400",
  WARN: "text-amber-600 dark:text-amber-400",
  ERROR: "text-red-600 dark:text-red-400",
  DEBUG: "text-zinc-400",
} as const;

export default function Diagnostics() {
  const { captures, logs } = useDashboard();
  const [filter, setFilter] = useState<(typeof LEVEL_FILTERS)[number]>("全部");
  const shown = useMemo(
    () => (filter === "全部" ? logs : logs.filter((l) => l.level === filter)),
    [filter, logs]
  );

  return (
    <div className="space-y-4">
      <Card>
        <CardTitle
          right={
            <div className="flex gap-1.5">
              {LEVEL_FILTERS.map((f) => (
                <button
                  key={f}
                  onClick={() => setFilter(f)}
                  className={`rounded-full px-2.5 py-1 text-xs transition-colors ${
                    filter === f
                      ? "bg-brand font-medium text-white"
                      : "bg-zinc-100 text-zinc-500 hover:bg-zinc-200 dark:bg-zinc-800 dark:text-zinc-400"
                  }`}
                >
                  {f}
                </button>
              ))}
            </div>
          }
        >
          日志查看器
        </CardTitle>
        <div className="scrollbar-thin max-h-80 overflow-y-auto rounded-xl bg-zinc-950 p-3 font-mono text-[11px] leading-5 text-zinc-300">
          {shown.map((l) => (
            <div key={`${l.time}-${l.message}`} className="whitespace-pre-wrap">
              <span className="text-zinc-500">{l.time}</span>{" "}
              <span className={levelColor[l.level]}>{l.level.padEnd(5)}</span>{" "}
              <span className="text-zinc-400">[{l.module}]</span> {l.message}
            </div>
          ))}
        </div>
      </Card>

      <Card>
        <CardTitle right={<Badge tone="neutral">{captures.length} 份</Badge>}>
          WAV 捕获（assert_wav 校验）
        </CardTitle>
        <div className="overflow-x-auto">
          <table className="w-full text-sm">
            <thead>
              <tr className="text-left text-xs text-zinc-400">
                <th className="pb-2 font-medium">文件</th>
                <th className="pb-2 font-medium">大小</th>
                <th className="pb-2 font-medium">时长</th>
                <th className="pb-2 font-medium">峰值</th>
                <th className="pb-2 text-right font-medium">校验</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-100 dark:divide-zinc-800">
              {captures.map((c) => (
                <tr key={c.name}>
                  <td className="py-2 font-mono text-xs">{c.name}</td>
                  <td className="py-2 text-zinc-500">{c.sizeMb} MB</td>
                  <td className="py-2 text-zinc-500">{c.seconds}s</td>
                  <td className="py-2 text-zinc-500">{c.peak}</td>
                  <td className="py-2 text-right">
                    <Badge tone={c.verdict === "PASS" ? "green" : "red"}>{c.verdict}</Badge>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Card>
    </div>
  );
}
