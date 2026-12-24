import React from "react";
import { cn } from "@/lib/utils";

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
  className,
  type = "button",
}: {
  children: React.ReactNode;
  onClick?: () => void;
  disabled?: boolean;
  variant?: "primary" | "ghost" | "danger" | "soft";
  className?: string;
  type?: "button" | "submit";
}) {
  const base =
    "inline-flex items-center justify-center gap-1.5 rounded-lg px-3.5 py-2 text-sm font-medium transition-all disabled:opacity-50 disabled:cursor-not-allowed";
  const style: React.CSSProperties =
    variant === "primary"
      ? { background: "var(--brand-grad)", color: "#fff", boxShadow: "0 6px 18px -8px var(--ring)" }
      : variant === "danger"
      ? { background: "var(--danger)", color: "#fff" }
      : variant === "soft"
      ? { background: "var(--panel-2)", color: "var(--text)", border: "1px solid var(--border)" }
      : { background: "transparent", color: "var(--muted)" };
  return (
    <button type={type} onClick={onClick} disabled={disabled} className={cn(base, className)} style={style}>
      {children}
    </button>
  );
}

export function Badge({
  children,
  tone = "neutral",
}: {
  children: React.ReactNode;
  tone?: "neutral" | "ok" | "warn" | "danger" | "accent";
}) {
  const map: Record<string, React.CSSProperties> = {
    neutral: { background: "var(--panel-2)", color: "var(--muted)" },
    ok: { background: "var(--ok-soft)", color: "var(--ok)" },
    warn: { background: "var(--warn-soft)", color: "var(--warn)" },
    danger: { background: "var(--danger-soft)", color: "var(--danger)" },
    accent: { background: "var(--accent)", color: "var(--accent-fg)" },
  };
  return (
    <span
      className="inline-flex items-center rounded-full px-2 py-0.5 text-[11px] font-medium"
      style={map[tone]}
    >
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
      <span className="text-[13px] font-medium">{label}</span>
      {children}
      {hint ? (
        <span className="text-[12px]" style={{ color: "var(--muted)" }}>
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
