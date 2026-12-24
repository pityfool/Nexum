import React from "react";
import { cn } from "@/lib/utils";

/* ============ 图标（极简内联 SVG，避免引入图标库） ============ */

export function CheckIcon({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M3.5 8.5 6.6 11.5 12.5 4.5"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function AlertIcon({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M8 2.2 14.2 12.8H1.8L8 2.2Z" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round" />
      <path d="M8 6.4v3" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
      <circle cx="8" cy="11.1" r="0.85" fill="currentColor" />
    </svg>
  );
}

export function InfoIcon({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <circle cx="8" cy="8" r="6" stroke="currentColor" strokeWidth="1.4" />
      <path d="M8 7.2v3.6" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
      <circle cx="8" cy="5" r="0.85" fill="currentColor" />
    </svg>
  );
}

export function ArrowRightIcon({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M3 8h10M9 4l4 4-4 4"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

/* ============ 基础组件 ============ */

export function Card({ className, children }: { className?: string; children: React.ReactNode }) {
  return (
    <div
      className={cn("rounded-2xl border p-5", className)}
      style={{ background: "var(--panel)", borderColor: "var(--border)", boxShadow: "var(--shadow)" }}
    >
      {children}
    </div>
  );
}

export function Button({
  children,
  onClick,
  disabled,
  variant = "primary",
  size = "md",
  className,
  type = "button",
  title,
}: {
  children: React.ReactNode;
  onClick?: () => void;
  disabled?: boolean;
  variant?: "primary" | "ghost" | "danger" | "soft";
  size?: "sm" | "md";
  className?: string;
  type?: "button" | "submit";
  title?: string;
}) {
  const base =
    "inline-flex items-center justify-center gap-1.5 rounded-lg font-medium transition-all disabled:cursor-not-allowed";
  const sizeCls = size === "sm" ? "px-2.5 py-1.5 text-[12px]" : "px-3.5 py-2 text-[13px]";
  const style: React.CSSProperties = disabled
    ? {
        background: "var(--panel-2)",
        color: "var(--muted)",
        border: "1px solid var(--border)",
        boxShadow: "none",
      }
    : variant === "primary"
    ? { background: "var(--brand-grad)", color: "#fff", boxShadow: "0 6px 18px -8px var(--ring)" }
    : variant === "danger"
    ? { background: "var(--danger)", color: "#fff" }
    : variant === "soft"
    ? { background: "var(--panel-2)", color: "var(--text)", border: "1px solid var(--border)" }
    : { background: "transparent", color: "var(--muted)" };
  return (
    <button
      type={type}
      onClick={onClick}
      disabled={disabled}
      title={title}
      className={cn(base, sizeCls, className)}
      style={style}
    >
      {children}
    </button>
  );
}

export function Badge({
  children,
  tone = "neutral",
  dot = false,
}: {
  children: React.ReactNode;
  tone?: "neutral" | "ok" | "warn" | "danger" | "accent";
  dot?: boolean;
}) {
  const map: Record<string, React.CSSProperties> = {
    neutral: { background: "var(--panel-2)", color: "var(--muted)" },
    ok: { background: "var(--ok-soft)", color: "var(--ok)" },
    warn: { background: "var(--warn-soft)", color: "var(--warn)" },
    danger: { background: "var(--danger-soft)", color: "var(--danger)" },
    accent: { background: "var(--brand-soft)", color: "var(--accent)" },
  };
  return (
    <span
      className="inline-flex items-center gap-1.5 whitespace-nowrap rounded-full px-2 py-0.5 text-[11px] font-medium"
      style={map[tone]}
    >
      {dot ? <span className="h-1.5 w-1.5 rounded-full" style={{ background: "currentColor" }} /> : null}
      {children}
    </span>
  );
}

export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: React.ReactNode;
}) {
  return (
    <label className="flex flex-col gap-1.5">
      <span className="text-[12.5px] font-medium">{label}</span>
      {children}
      {hint ? (
        <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
          {hint}
        </span>
      ) : null}
    </label>
  );
}

export const inputStyle: React.CSSProperties = {
  background: "var(--panel-2)",
  color: "var(--text)",
  border: "1px solid var(--border)",
  borderRadius: 8,
  padding: "8px 10px",
  fontSize: 13,
  outline: "none",
  width: "100%",
};

/* ============ 展示型组件 ============ */

/** 小号提示条：统一 ok / warn / danger / info 四种语义化样式。 */
export function Notice({
  tone = "info",
  children,
  className,
}: {
  tone?: "ok" | "warn" | "danger" | "info";
  children: React.ReactNode;
  className?: string;
}) {
  const map: Record<string, { style: React.CSSProperties; icon: React.ReactNode }> = {
    ok: {
      style: { background: "var(--ok-soft)", color: "var(--ok)", borderColor: "transparent" },
      icon: <CheckIcon />,
    },
    warn: {
      style: { background: "var(--warn-soft)", color: "var(--warn)", borderColor: "transparent" },
      icon: <AlertIcon />,
    },
    danger: {
      style: { background: "var(--danger-soft)", color: "var(--danger)", borderColor: "transparent" },
      icon: <AlertIcon />,
    },
    info: {
      style: { background: "var(--panel-2)", color: "var(--muted)", borderColor: "var(--border)" },
      icon: <InfoIcon />,
    },
  };
  const m = map[tone];
  return (
    <div
      className={cn("flex items-start gap-2 rounded-xl border px-3 py-2.5 text-[12px] leading-relaxed", className)}
      style={m.style}
      role={tone === "danger" || tone === "warn" ? "alert" : "status"}
    >
      <span className="mt-[1px] shrink-0">{m.icon}</span>
      <div className="min-w-0 flex-1 break-words">{children}</div>
    </div>
  );
}

/** 数字统计卡（概览、迁移结果）。 */
export function StatTile({
  label,
  value,
  hint,
}: {
  label: string;
  value: React.ReactNode;
  hint?: string;
}) {
  return (
    <div
      className="rounded-xl border px-3 py-2.5"
      style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
    >
      <div className="truncate text-[18px] font-semibold leading-tight tabular-nums">{value}</div>
      <div className="mt-1 truncate text-[11px]" style={{ color: "var(--muted)" }}>
        {label}
        {hint ? ` · ${hint}` : ""}
      </div>
    </div>
  );
}

/** 账号首字母头像。 */
export function Avatar({ label, size = 34, active = false }: { label: string; size?: number; active?: boolean }) {
  const ch = (label || "?").trim().charAt(0).toUpperCase();
  return (
    <div
      className="flex shrink-0 items-center justify-center rounded-full font-semibold"
      style={{
        width: size,
        height: size,
        fontSize: size * 0.42,
        background: active ? "var(--brand-grad)" : "var(--panel)",
        color: active ? "#fff" : "var(--muted)",
        border: active ? "1px solid transparent" : "1px solid var(--border)",
      }}
      aria-hidden="true"
    >
      {ch}
    </div>
  );
}

/** 等宽代码块（路径等）。 */
export function Mono({ children, className }: { children: React.ReactNode; className?: string }) {
  return (
    <code
      className={cn("break-all rounded-md px-1.5 py-0.5 font-mono text-[10.5px]", className)}
      style={{ background: "var(--panel-2)", border: "1px solid var(--border)", color: "var(--muted)" }}
    >
      {children}
    </code>
  );
}
