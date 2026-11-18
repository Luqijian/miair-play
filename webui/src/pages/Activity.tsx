import { Badge } from "../components/ui";
import { Card } from "../components/ui";
import { useDashboard } from "../data/api";

const toneByLevel = {
  info: "neutral",
  success: "green",
  warn: "amber",
  error: "red",
} as const;

export default function Activity() {
  const { activity } = useDashboard();
  return (
    <Card>
      <div className="mb-4 flex items-center justify-between">
        <h2 className="text-sm font-semibold text-zinc-500 dark:text-zinc-400">
          会话与系统事件
        </h2>
        <Badge tone="neutral">今日 {activity.length} 条</Badge>
      </div>
      <ol className="relative ml-2 space-y-0 border-l border-zinc-200 dark:border-zinc-800">
        {activity.map((e) => (
          <li key={e.time} className="relative pb-5 pl-5 last:pb-0">
            <span
              className={`absolute -left-[5px] top-1.5 h-2.5 w-2.5 rounded-full ring-4 ring-white dark:ring-zinc-900 ${
                e.level === "success"
                  ? "bg-emerald-500"
                  : e.level === "warn"
                    ? "bg-amber-500"
                    : e.level === "error"
                      ? "bg-red-500"
                      : "bg-zinc-400"
              }`}
            />
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-medium">{e.title}</span>
              <Badge tone={toneByLevel[e.level]}>
                {e.level === "success" ? "成功" : e.level === "warn" ? "警告" : e.level === "error" ? "错误" : "信息"}
              </Badge>
              <span className="ml-auto text-xs text-zinc-400">{e.time}</span>
            </div>
            <p className="mt-1 text-xs leading-relaxed text-zinc-500 dark:text-zinc-400">{e.detail}</p>
          </li>
        ))}
      </ol>
    </Card>
  );
}
