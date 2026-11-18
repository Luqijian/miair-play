import type { ReactNode } from "react";

export function Card({ children, className = "" }: { children: ReactNode; className?: string }) {
  return <div className={`card p-4 sm:p-5 ${className}`}>{children}</div>;
}

export function CardTitle({ children, right }: { children: ReactNode; right?: ReactNode }) {
  return (
    <div className="mb-3 flex items-center justify-between">
      <h2 className="text-sm font-semibold text-zinc-500 dark:text-zinc-400">{children}</h2>
      {right}
    </div>
  );
}

export function Badge({
  children,
  tone = "neutral",
}: {
  children: ReactNode;
  tone?: "neutral" | "brand" | "green" | "red" | "amber";
}) {
  const tones = {
    neutral:
      "bg-zinc-100 text-zinc-600 dark:bg-zinc-800 dark:text-zinc-300",
    brand: "bg-brand-soft text-brand-strong dark:bg-brand-dark-soft dark:text-brand",
    green: "bg-emerald-50 text-emerald-600 dark:bg-emerald-950 dark:text-emerald-400",
    red: "bg-red-50 text-red-600 dark:bg-red-950 dark:text-red-400",
    amber: "bg-amber-50 text-amber-600 dark:bg-amber-950 dark:text-amber-400",
  } as const;
  return (
    <span className={`inline-flex items-center rounded-full px-2 py-0.5 text-xs font-medium ${tones[tone]}`}>
      {children}
    </span>
  );
}

export function StatusDot({ ok, className = "" }: { ok: boolean; className?: string }) {
  return (
    <span className={`inline-flex h-2 w-2 rounded-full ${ok ? "bg-emerald-500" : "bg-zinc-400"} ${className}`}>
      {ok && <span className="h-2 w-2 animate-pulse rounded-full bg-emerald-400" />}
    </span>
  );
}

export function Button({
  children,
  variant = "default",
  onClick,
  disabled = false,
}: {
  children: ReactNode;
  variant?: "default" | "brand" | "ghost";
  onClick?: () => void;
  disabled?: boolean;
}) {
  const styles = {
    default:
      "bg-white text-zinc-700 border border-zinc-200 hover:bg-zinc-50 dark:bg-zinc-800 dark:text-zinc-200 dark:border-zinc-700 dark:hover:bg-zinc-700",
    brand: "bg-brand text-white hover:bg-brand-strong shadow-sm",
    ghost: "text-zinc-500 hover:text-zinc-800 dark:text-zinc-400 dark:hover:text-zinc-100",
  } as const;
  return (
    <button
      onClick={onClick}
      disabled={disabled}
      className={`inline-flex items-center gap-1.5 rounded-xl px-3 py-1.5 text-sm font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-60 ${styles[variant]}`}
    >
      {children}
    </button>
  );
}

export function Stat({
  label,
  value,
  unit,
  accent = false,
}: {
  label: string;
  value: string | number;
  unit?: string;
  accent?: boolean;
}) {
  return (
    <div className="card p-4">
      <div className="text-xs text-zinc-500 dark:text-zinc-400">{label}</div>
      <div
        className={`mt-1 text-2xl font-semibold tracking-tight ${
          accent ? "text-brand" : "text-zinc-900 dark:text-zinc-50"
        }`}
      >
        {value}
        {unit && <span className="ml-1 text-sm font-normal text-zinc-400">{unit}</span>}
      </div>
    </div>
  );
}

export function ProgressBar({ value }: { value: number }) {
  return (
    <div className="h-1.5 w-full overflow-hidden rounded-full bg-zinc-200 dark:bg-zinc-800">
      <div
        className="h-full rounded-full bg-brand transition-all"
        style={{ width: `${Math.min(100, Math.max(0, value * 100))}%` }}
      />
    </div>
  );
}

export function CoverArt({ size = "h-14 w-14", src }: { size?: string; src?: string }) {
  if (src) {
    return (
      <img
        src={src}
        alt="封面"
        loading="lazy"
        className={`${size} shrink-0 rounded-xl bg-zinc-100 object-cover shadow-inner dark:bg-zinc-800`}
        onError={(event) => {
          // 封面失效时不裂图：隐藏后由容器渐变兜底
          event.currentTarget.style.visibility = "hidden";
        }}
      />
    );
  }
  return (
    <div
      className={`${size} shrink-0 rounded-xl bg-gradient-to-br from-brand via-orange-500 to-rose-500 shadow-inner`}
    >
      <svg viewBox="0 0 24 24" className="h-full w-full p-3 text-white/90" fill="currentColor">
        <path d="M12 3v10.55A4 4 0 1 0 14 17V7h4V3h-6z" />
      </svg>
    </div>
  );
}
