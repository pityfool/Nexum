import React, { useEffect, useState } from "react";
import { cn } from "@/lib/utils";
import type { BadgeSpec } from "@/lib/adapters/types";
import { ChevronRightIcon, CloseIcon, PinIcon, SpinnerIcon } from "./icons";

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

export function Spinner({ size = 14, className }: { size?: number; className?: string }) {
  return <SpinnerIcon size={size} className={cn("animate-spin", className)} />;
}

/* ============ 基础组件 ============ */

export function Card({
  className,
  children,
  style,
}: {
  className?: string;
  children: React.ReactNode;
  style?: React.CSSProperties;
}) {
  return (
    <div
      className={cn("rounded-xl border p-4", className)}
      style={{ background: "var(--panel)", borderColor: "var(--border)", boxShadow: "var(--shadow)", ...style }}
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
  variant?: "primary" | "ghost" | "danger" | "soft" | "outline";
  size?: "sm" | "md";
  className?: string;
  type?: "button" | "submit";
  title?: string;
}) {
  const base =
    "inline-flex items-center justify-center gap-1.5 rounded-lg font-medium transition-all disabled:cursor-not-allowed";
  const sizeCls = size === "sm" ? "px-2 py-1 text-[11.5px]" : "px-3 py-1.5 text-[12.5px]";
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
    : variant === "outline"
    ? { background: "transparent", color: "var(--text)", border: "1px solid var(--border)" }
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

/** 轻量文字按钮（行内操作：置顶、编辑、删除、恢复等）。 */
export function TextButton({
  children,
  onClick,
  tone = "muted",
  disabled,
  title,
}: {
  children: React.ReactNode;
  onClick?: () => void;
  tone?: "muted" | "danger" | "accent";
  disabled?: boolean;
  title?: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      className="inline-flex items-center gap-1 whitespace-nowrap rounded-lg px-2 py-1.5 text-[12px] font-medium transition-colors hover:bg-[var(--panel)] disabled:cursor-not-allowed disabled:opacity-40"
      style={{
        color: tone === "danger" ? "var(--danger)" : tone === "accent" ? "var(--accent)" : "var(--muted)",
      }}
    >
      {children}
    </button>
  );
}

/** 方形图标按钮（更多、关闭等）。 */export function IconButton({
  children,
  onClick,
  title,
  disabled,
  active = false,
  className,
}: {
  children: React.ReactNode;
  onClick?: () => void;
  title?: string;
  disabled?: boolean;
  active?: boolean;
  className?: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      aria-label={title}
      className={cn(
        "inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg transition-colors disabled:opacity-40",
        className
      )}
      style={{
        color: active ? "var(--accent)" : "var(--muted)",
        background: active ? "var(--brand-soft)" : "transparent",
      }}
      onMouseEnter={(e) => {
        if (!active) e.currentTarget.style.background = "var(--panel-2)";
      }}
      onMouseLeave={(e) => {
        if (!active) e.currentTarget.style.background = "transparent";
      }}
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

/** 渲染适配器产出的徽章列表（会话行 / 空间行共用，可带小图钉图标）。 */
export function BadgeList({ badges }: { badges: BadgeSpec[] }) {
  return (
    <>
      {badges.map((b, i) => (
        <Badge key={`${b.label}-${i}`} tone={b.tone ?? "neutral"} dot={b.dot}>
          {b.icon === "pin" ? <PinIcon size={11} /> : null}
          {b.label}
        </Badge>
      ))}
    </>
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
  borderRadius: 10,
  padding: "8px 11px",
  fontSize: 13,
  outline: "none",
  width: "100%",
};

/** 筛选栏里的小号下拉框（账号 / 空间 / 任务分组筛选等）。 */
export const smallSelect: React.CSSProperties = {
  ...inputStyle,
  width: "auto",
  padding: "6px 9px",
  fontSize: 12,
};

/**
 * 页签切换按钮组（正常 / 回收站、全部 / 本地 / 云端等）：
 * 统一的圆角分段样式，可带计数或自定义节点标签。
 */
export function TabButtons<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
}: {
  value: T;
  options: { value: T; label: React.ReactNode }[];
  onChange: (next: T) => void;
  ariaLabel?: string;
}) {
  return (
    <div
      className="inline-flex items-center gap-0.5 rounded-xl p-0.5"
      style={{ background: "var(--panel-2)", border: "1px solid var(--border)" }}
      role="group"
      aria-label={ariaLabel}
    >
      {options.map((o) => {
        const on = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            aria-pressed={on}
            onClick={() => onChange(o.value)}
            className="rounded-lg px-2.5 py-1 text-[12px] font-medium transition-all"
            style={
              on
                ? { background: "var(--panel)", color: "var(--text)", boxShadow: "var(--shadow-sm)" }
                : { color: "var(--muted)" }
            }
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}

/** 开关。 */
export function Switch({
  checked,
  onChange,
  disabled,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className="relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors disabled:opacity-50"
      style={{
        background: checked ? "var(--brand-grad)" : "var(--panel-2)",
        border: checked ? "1px solid transparent" : "1px solid var(--border)",
      }}
    >
      <span
        className="absolute h-[18px] w-[18px] rounded-full bg-white shadow-sm transition-all"
        style={{ left: checked ? 22 : 3 }}
      />
    </button>
  );
}

/** 分段选择器（主题等）。 */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: { value: T; label: React.ReactNode }[];
  onChange: (next: T) => void;
}) {
  return (
    <div
      className="inline-flex items-center gap-1 rounded-xl p-1"
      style={{ background: "var(--panel-2)", border: "1px solid var(--border)" }}
    >
      {options.map((o) => {
        const on = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            onClick={() => onChange(o.value)}
            className="inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-[12px] font-medium transition-all"
            style={
              on
                ? { background: "var(--panel)", color: "var(--text)", boxShadow: "var(--shadow-sm)" }
                : { color: "var(--muted)" }
            }
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}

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

/**
 * 账号头像：优先显示官方头像（`src`），无地址或加载失败（签名过期 / 离线）时
 * 回退为首字母色块，保持原有视觉与布局尺寸不变。
 */
export function Avatar({
  label,
  src,
  size = 34,
  active = false,
}: {
  label: string;
  src?: string | null;
  size?: number;
  active?: boolean;
}) {
  const url = (src ?? "").trim();
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    setFailed(false);
  }, [url]);

  const ch = (label || "?").trim().charAt(0).toUpperCase();
  const box: React.CSSProperties = {
    width: size,
    height: size,
    border: active ? "1px solid transparent" : "1px solid var(--border)",
    boxShadow: active ? "0 0 0 2px var(--brand-soft)" : undefined,
  };

  if (url && !failed) {
    return (
      <img
        src={url}
        alt=""
        draggable={false}
        referrerPolicy="no-referrer"
        onError={() => setFailed(true)}
        className="shrink-0 rounded-full object-cover"
        style={{ ...box, background: "var(--panel-2)" }}
      />
    );
  }

  return (
    <div
      className="flex shrink-0 items-center justify-center rounded-full font-semibold"
      style={{
        ...box,
        fontSize: size * 0.42,
        background: active ? "var(--brand-grad)" : "var(--panel)",
        color: active ? "#fff" : "var(--muted)",
      }}
      aria-hidden="true"
    >
      {ch}
    </div>
  );
}

/** 等宽代码块（路径等；仅出现在设置/高级信息中）。 */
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

/** 居中弹窗（遮罩 + Esc 关闭 + 滚动保护）。 */
export function Modal({
  open,
  onClose,
  title,
  subtitle,
  children,
  footer,
  width = 440,
  dismissible = true,
}: {
  open: boolean;
  onClose: () => void;
  title?: React.ReactNode;
  subtitle?: React.ReactNode;
  children: React.ReactNode;
  footer?: React.ReactNode;
  width?: number;
  dismissible?: boolean;
}) {
  useEffect(() => {
    if (!open || !dismissible) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, dismissible, onClose]);

  if (!open) return null;
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center p-5"
      style={{ background: "rgba(10, 10, 20, 0.46)", backdropFilter: "blur(4px)" }}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && dismissible) onClose();
      }}
      role="presentation"
    >
      <div
        role="dialog"
        aria-modal="true"
        className="flex max-h-[86vh] w-full flex-col overflow-hidden rounded-2xl border"
        style={{
          width,
          maxWidth: "100%",
          background: "var(--panel)",
          borderColor: "var(--border)",
          boxShadow: "var(--shadow)",
        }}
      >
        {title ? (
          <div className="flex items-start justify-between gap-3 px-5 pb-3 pt-4">
            <div className="min-w-0">
              <div className="text-[15px] font-semibold">{title}</div>
              {subtitle ? (
                <div className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
                  {subtitle}
                </div>
              ) : null}
            </div>
            <IconButton title="关闭" onClick={onClose} disabled={!dismissible}>
              <CloseIcon size={16} />
            </IconButton>
          </div>
        ) : null}
        <div className="min-h-0 flex-1 overflow-y-auto px-5 pb-4">{children}</div>
        {footer ? (
          <div
            className="flex items-center justify-end gap-2 border-t px-5 py-3"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            {footer}
          </div>
        ) : null}
      </div>
    </div>
  );
}

/** 「添加账号」方式选择卡片（WorkBuddy 与 AI 工具账号页共用同一套选项样式）。 */
export function OptionCard({
  icon,
  title,
  desc,
  badge,
  disabled,
  disabledReason,
  onClick,
}: {
  icon: React.ReactNode;
  title: string;
  desc: string;
  badge?: React.ReactNode;
  disabled?: boolean;
  disabledReason?: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={disabled ? disabledReason : undefined}
      className="flex w-full items-center gap-3 rounded-xl border px-3 py-2 text-left transition-all hover:shadow-sm disabled:cursor-not-allowed disabled:opacity-50"
      style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
      onMouseEnter={(e) => {
        if (!disabled) e.currentTarget.style.borderColor = "var(--brand-border)";
      }}
      onMouseLeave={(e) => {
        e.currentTarget.style.borderColor = "var(--border)";
      }}
    >
      <span
        className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl text-white"
        style={{ background: "var(--brand-grad)" }}
      >
        {icon}
      </span>
      <span className="min-w-0 flex-1">
        <span className="flex items-center gap-1.5">
          <span className="text-[13px] font-medium">{title}</span>
          {badge}
        </span>
        <span className="mt-0.5 block text-[11.5px]" style={{ color: "var(--muted)" }}>
          {desc}
        </span>
      </span>
      <span style={{ color: "var(--muted)" }}>
        <ChevronRightIcon size={16} />
      </span>
    </button>
  );
}
