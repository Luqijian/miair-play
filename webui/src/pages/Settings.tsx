import { useState } from "react";
import { Monitor, Moon, Sun } from "lucide-react";
import { Button, Card, CardTitle } from "../components/ui";
import { setArtwork, useDashboard } from "../data/api";

export type ThemeChoice = "light" | "dark" | "system";

export default function Settings({
  theme,
  onThemeChange,
}: {
  theme: ThemeChoice;
  onThemeChange: (t: ThemeChoice) => void;
}) {
  const { speakers, meta } = useDashboard();
  const [artworkUrl, setArtworkUrl] = useState("");
  const [artworkBusy, setArtworkBusy] = useState(false);
  const [artworkHint, setArtworkHint] = useState<string | null>(null);
  const themeOptions = [
    { id: "light", label: "浅色", icon: Sun },
    { id: "dark", label: "深色", icon: Moon },
    { id: "system", label: "跟随系统", icon: Monitor },
  ] as const;
  const applyArtwork = async (url: string) => {
    setArtworkBusy(true);
    setArtworkHint(null);
    const result = await setArtwork(url.trim());
    setArtworkBusy(false);
    setArtworkHint(
      result.ok
        ? url.trim()
          ? `已应用（${result.bytes ?? 0} 字节）；封面同步到 WebUI 与 PC 接收端`
          : "已清除，回到占位图"
        : `失败：${result.error ?? "未知错误"}`,
    );
  };

  return (
    <div className="space-y-4">
      <Card>
        <CardTitle>外观</CardTitle>
        <div className="grid grid-cols-3 gap-2">
          {themeOptions.map((opt) => {
            const Icon = opt.icon;
            const active = theme === opt.id;
            return (
              <button
                key={opt.id}
                onClick={() => onThemeChange(opt.id)}
                className={`flex flex-col items-center gap-1.5 rounded-xl border px-3 py-3 text-sm transition-colors ${
                  active
                    ? "border-brand bg-brand-soft font-medium text-brand-strong dark:bg-brand-dark-soft dark:text-brand"
                    : "border-zinc-200 text-zinc-500 hover:border-zinc-300 dark:border-zinc-700 dark:text-zinc-400"
                }`}
              >
                <Icon className="h-5 w-5" />
                {opt.label}
              </button>
            );
          })}
        </div>
      </Card>

      <Card>
        <CardTitle>封面</CardTitle>
        <div className="space-y-3">
          <label className="block">
            <span className="text-xs text-zinc-500 dark:text-zinc-400">封面图片 URL</span>
            <input
              value={artworkUrl}
              onChange={(event) => setArtworkUrl(event.target.value)}
              placeholder="https://…/cover.jpg"
              className="mt-1 w-full rounded-xl border border-zinc-200 bg-white px-3 py-2 font-mono text-xs outline-none focus:border-brand dark:border-zinc-700 dark:bg-zinc-800"
            />
          </label>
          <p className="text-xs text-zinc-400">
            手机妙播元数据不含封面（MIUI art 为空），桥端无图可显，平时显示占位图；
            此处手动指定的 URL 由桥取回后同步到 WebUI 与 PC 接收端。输入框留空点「应用」即清除。
          </p>
        </div>
        <div className="mt-3 flex items-center justify-between gap-3">
          <span className="text-xs text-zinc-400">
            {artworkHint ?? `当前封面版本：v${meta.artworkVersion ?? 0}`}
          </span>
          <div className="flex gap-2">
            <Button variant="ghost" onClick={() => void applyArtwork("")} disabled={artworkBusy}>
              清除
            </Button>
            <Button
              variant="brand"
              onClick={() => void applyArtwork(artworkUrl)}
              disabled={artworkBusy || !artworkUrl.trim()}
            >
              {artworkBusy ? "应用中…" : "应用封面"}
            </Button>
          </div>
        </div>
      </Card>

      <Card>
        <CardTitle>关于</CardTitle>
        <dl className="grid grid-cols-2 gap-y-2 text-sm">
          <dt className="text-zinc-500 dark:text-zinc-400">版本</dt>
          <dd className="text-right font-medium">miair-play {meta.version}</dd>
          <dt className="text-zinc-500 dark:text-zinc-400">虚拟音箱</dt>
          <dd className="text-right font-medium">
            {speakers.map((s) => s.name).join(" / ")}
          </dd>
          <dt className="text-zinc-500 dark:text-zinc-400">部署</dt>
          <dd className="text-right font-medium">192.168.50.2 · Docker 27.3.1</dd>
        </dl>
      </Card>
    </div>
  );
}
