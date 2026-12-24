import { useEffect, useMemo, useState } from "react";
import {
  api,
  type AccountsPayload,
  type PlatformInfo,
  type SystemStatus,
} from "@/lib/api";
import { AccountsPanel } from "@/components/AccountsPanel";
import { MigratePanel } from "@/components/MigratePanel";
import { PlatformSoon } from "@/components/PlatformSoon";
import { Badge } from "@/components/ui";
import { Logo, LogoMark, PlatformGlyph } from "@/components/brand";

const APP_VERSION = "0.2.0";

export default function App() {
  const [platforms, setPlatforms] = useState<PlatformInfo[]>([]);
  const [activeId, setActiveId] = useState<string>("workbuddy");
  const [payload, setPayload] = useState<AccountsPayload | null>(null);
  const [status, setStatus] = useState<SystemStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function refresh() {
    try {
      const [p, s] = await Promise.all([api.listAccounts(), api.systemStatus()]);
      setPayload(p);
      setStatus(s);
      setError(null);
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    }
  }

  useEffect(() => {
    refresh();
    api
      .platformsList()
      .then((r) => setPlatforms(r.platforms))
      .catch(() => {});
  }, []);

  const active = useMemo(
    () => platforms.find((p) => p.id === activeId) || null,
    [platforms, activeId]
  );

  const supportedCount = platforms.filter((p) => p.supported).length;
  const plannedCount = platforms.filter((p) => !p.supported).length;

  return (
    <div className="flex h-full w-full">
      {/* ================= 侧边栏 ================= */}
      <aside
        className="relative flex w-[232px] shrink-0 flex-col gap-4 border-r px-3.5 py-4"
        style={{ borderColor: "var(--border)", background: "var(--panel)" }}
      >
        <div className="pointer-events-none absolute inset-x-0 top-0 h-32 brand-grid opacity-60" />
        <div className="relative px-1">
          <Logo />
        </div>

        <div className="relative flex flex-col gap-1">
          <div className="px-2 pb-1 text-[10.5px] font-medium uppercase tracking-wider" style={{ color: "var(--muted)" }}>
            平台
          </div>
          {platforms.length === 0 ? (
            <div className="px-2 py-1 text-[12px]" style={{ color: "var(--muted)" }}>
              加载平台列表…
            </div>
          ) : (
            platforms.map((p) => {
              const on = p.id === activeId;
              return (
                <button
                  key={p.id}
                  onClick={() => setActiveId(p.id)}
                  className="group flex items-center gap-2.5 rounded-xl px-2 py-2 text-left transition-all"
                  style={{
                    background: on ? "var(--panel-2)" : "transparent",
                    border: `1px solid ${on ? "var(--border)" : "transparent"}`,
                  }}
                >
                  <PlatformGlyph name={p.name} size={26} active={on} />
                  <span className="min-w-0 flex-1">
                    <span
                      className="block truncate text-[13px] font-medium"
                      style={{ color: on ? "var(--text)" : "var(--muted)" }}
                    >
                      {p.name}
                    </span>
                    <span className="block truncate text-[10.5px]" style={{ color: "var(--muted)" }}>
                      {p.tagline}
                    </span>
                  </span>
                  {!p.supported ? (
                    <span
                      className="shrink-0 rounded-full px-1.5 py-0.5 text-[9.5px] font-medium"
                      style={{ background: "var(--warn-soft)", color: "var(--warn)" }}
                    >
                      规划
                    </span>
                  ) : null}
                </button>
              );
            })
          )}
        </div>

        <div className="mt-auto flex flex-col gap-2 rounded-xl p-2.5" style={{ background: "var(--panel-2)" }}>
          <div className="flex items-center gap-2">
            <LogoMark size={16} />
            <span className="text-[11px] font-medium">Nexum</span>
            <span className="ml-auto text-[10px]" style={{ color: "var(--muted)" }}>
              v{APP_VERSION}
            </span>
          </div>
          <p className="text-[10.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
            多智能体平台 · 账号与会话管理面板
          </p>
          <div className="flex items-center gap-1.5">
            <Badge tone="ok">{supportedCount} 已支持</Badge>
            <Badge tone="neutral">{plannedCount} 规划中</Badge>
          </div>
        </div>
      </aside>

      {/* ================= 主区 ================= */}
      <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header
          className="sticky top-0 z-10 flex items-center justify-between gap-4 border-b px-6 py-3.5 backdrop-blur"
          style={{
            borderColor: "var(--border)",
            background: "color-mix(in srgb, var(--bg) 78%, transparent)",
          }}
        >
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <h1 className="truncate text-[15px] font-semibold">
                {active ? active.name : "Nexum"}
              </h1>
              {active ? (
                <Badge tone={active.supported ? "ok" : "warn"}>
                  {active.supported ? "已支持" : "规划中"}
                </Badge>
              ) : null}
            </div>
            <p className="mt-0.5 truncate text-[12px]" style={{ color: "var(--muted)" }}>
              {active ? active.tagline : "AI 智能体平台 · 账号与会话管理"}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {status ? (
              <>
                <Badge tone={status.cn.hasDb ? "ok" : "neutral"}>
                  国内版 {status.cn.hasDb ? "已就绪" : "未发现"}
                </Badge>
                <Badge tone={status.ai.hasDb ? "ok" : "neutral"}>
                  国际版 {status.ai.hasDb ? "已就绪" : "未发现"}
                </Badge>
              </>
            ) : null}
          </div>
        </header>

        <div className="flex-1 overflow-auto px-6 py-5">
          <div className="mx-auto flex w-full max-w-4xl flex-col gap-4">
            {error ? (
              <div
                className="rounded-lg border p-3 text-[12.5px]"
                style={{
                  borderColor: "var(--danger)",
                  background: "var(--danger-soft)",
                  color: "var(--danger)",
                }}
              >
                加载失败：{error}
              </div>
            ) : null}

            {active && active.supported && status ? (
              <div
                className="flex flex-wrap gap-x-6 gap-y-1 text-[11.5px]"
                style={{ color: "var(--muted)" }}
              >
                <span>国内版数据根：{status.cn.dataRoot}</span>
                <span>国际版数据根：{status.ai.dataRoot}</span>
              </div>
            ) : null}

            {/* 内容区：按平台是否支持分流 */}
            {active && !active.supported ? (
              <PlatformSoon platform={active} />
            ) : (
              <>
                {payload ? <AccountsPanel payload={payload} onChanged={setPayload} /> : null}
                {payload ? <MigratePanel payload={payload} onMigrated={refresh} /> : null}
              </>
            )}

            <footer className="mt-1 pb-2 text-[11px]" style={{ color: "var(--muted)" }}>
              危险操作：切换 / 迁移不可逆，执行前会自动整库备份到 ~/.nexum/backups/。请勿在
              WorkBuddy 正在运行且保存内容时操作。
            </footer>
          </div>
        </div>
      </main>
    </div>
  );
}
