import { useEffect, useState } from "react";
import {
  Activity,
  Airplay,
  Gauge,
  Monitor,
  Moon,
  Settings as SettingsIcon,
  Sun,
} from "lucide-react";
import Overview from "./pages/Overview";
import Devices from "./pages/Devices";
import ActivityPage from "./pages/Activity";
import SettingsPage, { type ThemeChoice } from "./pages/Settings";
import Diagnostics from "./pages/Diagnostics";
import { startDashboardSync, useDashboard } from "./data/api";

type PageId = "overview" | "devices" | "activity" | "settings" | "diagnostics";

const NAV = [
  { id: "overview", label: "概览", icon: Gauge },
  { id: "devices", label: "设备", icon: Airplay },
  { id: "activity", label: "活动", icon: Activity },
  { id: "settings", label: "设置", icon: SettingsIcon },
  { id: "diagnostics", label: "诊断", icon: Monitor },
] as const;

const PAGE_TITLES: Record<PageId, string> = {
  overview: "概览",
  devices: "设备",
  activity: "活动",
  settings: "设置",
  diagnostics: "诊断",
};

function useTheme() {
  // 持久化到 localStorage：刷新/重开页面保持上次选择（否则每次回到默认 light）。
  const [theme, setTheme] = useState<ThemeChoice>(() => {
    const saved = window.localStorage.getItem("miair.theme");
    return saved === "dark" || saved === "light" || saved === "system"
      ? saved
      : "system";
  });
  useEffect(() => {
    window.localStorage.setItem("miair.theme", theme);
    const apply = (dark: boolean) =>
      document.documentElement.classList.toggle("dark", dark);
    if (theme === "dark") apply(true);
    else if (theme === "light") apply(false);
    else {
      const mq = window.matchMedia("(prefers-color-scheme: dark)");
      apply(mq.matches);
      const onChange = (e: MediaQueryListEvent) => apply(e.matches);
      mq.addEventListener("change", onChange);
      return () => mq.removeEventListener("change", onChange);
    }
  }, [theme]);
  return [theme, setTheme] as const;
}

export default function App() {
  const [page, setPage] = useState<PageId>("overview");
  const { meta } = useDashboard();
  const [theme, setTheme] = useTheme();

  useEffect(() => startDashboardSync(), []);

  return (
    <div className="min-h-dvh">
      {/* 桌面侧栏 */}
      <aside className="fixed inset-y-0 left-0 z-30 hidden w-60 flex-col border-r border-zinc-200 bg-white px-3 py-4 dark:border-zinc-800 dark:bg-zinc-900 lg:flex">
        <div className="flex items-center gap-2.5 px-2 pb-5">
          <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-brand text-white">
            <Airplay className="h-5 w-5" />
          </div>
          <div>
            <div className="text-sm font-semibold">MiAirplay</div>
            <div className="text-xs text-zinc-400">妙播 → Airplay 桥</div>
          </div>
        </div>
        <nav className="space-y-1">
          {NAV.map((item) => {
            const Icon = item.icon;
            const active = page === item.id;
            return (
              <button
                key={item.id}
                onClick={() => setPage(item.id)}
                className={`flex w-full items-center gap-3 rounded-xl px-3 py-2.5 text-sm transition-colors ${
                  active
                    ? "bg-brand-soft font-medium text-brand-strong dark:bg-brand-dark-soft dark:text-brand"
                    : "text-zinc-500 hover:bg-zinc-100 dark:text-zinc-400 dark:hover:bg-zinc-800"
                }`}
              >
                <Icon className="h-4.5 w-4.5" />
                {item.label}
              </button>
            );
          })}
        </nav>
        <div className="mt-auto flex items-center gap-2 px-2 text-xs text-zinc-400">
          <span className="h-2 w-2 animate-pulse rounded-full bg-emerald-500" />
          桥运行中 · v{meta.version}
        </div>
      </aside>

      {/* 主内容 */}
      <div className="lg:pl-60">
        {/* 移动/平板顶栏 */}
        <header className="sticky top-0 z-20 flex items-center justify-between border-b border-zinc-200/80 bg-white/90 px-4 py-3 backdrop-blur dark:border-zinc-800 dark:bg-zinc-900/90 lg:hidden">
          <div className="flex items-center gap-2.5">
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-brand text-white">
              <Airplay className="h-4.5 w-4.5" />
            </div>
            <span className="font-semibold">{PAGE_TITLES[page]}</span>
          </div>
          <button
            onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
            className="rounded-lg p-2 text-zinc-500 hover:bg-zinc-100 dark:text-zinc-400 dark:hover:bg-zinc-800"
            aria-label="切换深浅色"
          >
            {theme === "dark" ? <Sun className="h-5 w-5" /> : <Moon className="h-5 w-5" />}
          </button>
        </header>

        <main className="mx-auto max-w-5xl px-4 pb-28 pt-4 lg:px-8 lg:pb-10 lg:pt-8">
          {/* 桌面页头 */}
          <div className="mb-5 hidden items-center justify-between lg:flex">
            <h1 className="text-xl font-semibold tracking-tight">{PAGE_TITLES[page]}</h1>
            <div className="flex items-center gap-1 rounded-full border border-zinc-200 bg-white p-1 dark:border-zinc-700 dark:bg-zinc-900">
              <ThemeButton active={theme === "light"} onClick={() => setTheme("light")}>
                <Sun className="h-4 w-4" />
              </ThemeButton>
              <ThemeButton active={theme === "dark"} onClick={() => setTheme("dark")}>
                <Moon className="h-4 w-4" />
              </ThemeButton>
              <ThemeButton active={theme === "system"} onClick={() => setTheme("system")}>
                <Monitor className="h-4 w-4" />
              </ThemeButton>
            </div>
          </div>

          {page === "overview" && <Overview onNavigate={setPage} />}
          {page === "devices" && <Devices />}
          {page === "activity" && <ActivityPage />}
          {page === "settings" && <SettingsPage theme={theme} onThemeChange={setTheme} />}
          {page === "diagnostics" && <Diagnostics />}
        </main>
      </div>

      {/* 移动/平板底部导航 */}
      <nav className="fixed inset-x-0 bottom-0 z-30 border-t border-zinc-200 bg-white/95 pb-[env(safe-area-inset-bottom)] backdrop-blur dark:border-zinc-800 dark:bg-zinc-900/95 lg:hidden">
        <div className="grid grid-cols-5">
          {NAV.map((item) => {
            const Icon = item.icon;
            const active = page === item.id;
            return (
              <button
                key={item.id}
                onClick={() => setPage(item.id)}
                className={`flex flex-col items-center gap-0.5 py-2.5 text-[11px] transition-colors ${
                  active ? "font-medium text-brand" : "text-zinc-400"
                }`}
              >
                <Icon className="h-5 w-5" />
                {item.label}
              </button>
            );
          })}
        </div>
      </nav>
    </div>
  );
}

function ThemeButton({
  active,
  onClick,
  children,
}: {
  active: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      aria-pressed={active}
      className={`rounded-full p-1.5 transition-colors ${
        active
          ? "bg-brand text-white"
          : "text-zinc-400 hover:text-zinc-600 dark:hover:text-zinc-200"
      }`}
    >
      {children}
    </button>
  );
}
