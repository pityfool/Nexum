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
import { Badge, Mono, Notice, StatTile } from "@/components/ui";
import { LogoMark, PlatformGlyph } from "@/components/brand";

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
        className="relative flex w-[236px] shrink-0 flex-col border-r"
        style={{ borderColor: "var(--border)", background: "var(--panel)" }}
      >
        <div className="pointer-events-none absolute inset-x-0 top-0 h-40 brand-grid opacity-50" />

        {/* 品牌 */}
        <div className="relative flex items-center gap-2.5 px-4 pb-4 pt-5">
          <LogoMark size={30} />
          <div className="leading-none">
            <div className="brand-text text-[17px] font-semibold tracking-tight">Nexum</div>
            <div className="mt-1 text-[9.5px] tracking-[0.18em]" style={{ color: "var(--muted)" }}>
              AI AGENT CONTROL
            </div>
          </div>
        </div>

        {/* 平台导航 */}
        <div className="relative px-3">
          <div
            className="px-2 pb-1.5 text-[10px] font-medium uppercase tracking-[0.16em]"
            style={{ color: "var(--muted)" }}
          >
            平台 · Platforms
          </div>
          <nav className="flex flex-col gap-1">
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
                    type="button"
                    onClick={() => setActiveId(p.id)}
                    title={p.tagline}
                    className="group relative flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2 text-left transition-all"
                    style={{
                      background: on ? "var(--brand-soft)" : "transparent",
                      border: `1px solid ${on ? "var(--brand-border)" : "transparent"}`,
                    }}
                  >
                    <PlatformGlyph id={p.id} name={p.name} size={28} active={on} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-[13px] font-medium">{p.name}</span>
                      <span className="block truncate text-[10.5px]" style={{ color: "var(--muted)" }}>
                        {p.supported ? "已支持" : "规划中"}
                      </span>
                    </span>
                    <span
                      className="h-1.5 w-1.5 shrink-0 rounded-full"
                      style={{ background: p.supported ? "var(--ok)" : "var(--border)" }}
                    />
                  </button>
                );
              })
            )}
          </nav>
        </div>

        {/* 底部信息 */}
        <div className="mt-auto p-3">
          <div
            className="rounded-xl border p-3"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            <div className="flex items-center gap-1.5">
              <LogoMark size={14} />
              <span className="text-[11.5px] font-semibold">Nexum</span>
              <span
                className="ml-auto rounded-md px-1.5 py-0.5 font-mono text-[10px]"
                style={{
                  background: "var(--panel)",
                  border: "1px solid var(--border)",
                  color: "var(--muted)",
                }}
              >
                v{APP_VERSION}
              </span>
            </div>
            <p className="mt-2 text-[10.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
              多智能体平台 · 账号与会话管理面板
            </p>
            <div className="mt-2.5 flex flex-wrap items-center gap-1.5">
              <Badge tone="ok" dot>
                {supportedCount} 已支持
              </Badge>
              <Badge tone="neutral" dot>
                {plannedCount} 规划中
              </Badge>
            </div>
          </div>
        </div>
      </aside>

      {/* ================= 主区 ================= */}
      <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header
          className="sticky top-0 z-10 flex items-center justify-between gap-4 border-b px-6 py-3 backdrop-blur"
          style={{
            borderColor: "var(--border)",
            background: "color-mix(in srgb, var(--bg) 76%, transparent)",
          }}
        >
          <div className="flex min-w-0 items-center gap-3">
            {active ? (
              <PlatformGlyph id={active.id} name={active.name} size={34} active />
            ) : (
              <LogoMark size={30} />
            )}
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
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {status ? (
              <>
                <Badge tone={status.cn.hasDb ? "ok" : "neutral"} dot>
                  国内版 {status.cn.hasDb ? "已就绪" : "未发现"}
                </Badge>
                <Badge tone={status.ai.hasDb ? "ok" : "neutral"} dot>
                  国际版 {status.ai.hasDb ? "已就绪" : "未发现"}
                </Badge>
              </>
            ) : null}
          </div>
        </header>

        <div className="flex-1 overflow-auto px-6 py-5">
          <div className="mx-auto flex w-full max-w-4xl flex-col gap-4">
            {error ? <Notice tone="danger">加载失败：{error}</Notice> : null}

            {active && active.supported ? (
              <>
                {payload ? <Overview payload={payload} /> : null}
                {status ? (
                  <div
                    className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[11px]"
                    style={{ color: "var(--muted)" }}
                  >
                    <span>
                      国内版数据根 <Mono>{status.cn.dataRoot}</Mono>
                    </span>
                    <span>
                      国际版数据根 <Mono>{status.ai.dataRoot}</Mono>
                    </span>
                  </div>
                ) : null}
                {payload ? <AccountsPanel payload={payload} onChanged={setPayload} /> : null}
                {payload ? <MigratePanel payload={payload} onMigrated={refresh} /> : null}
              </>
            ) : active ? (
              <PlatformSoon platform={active} />
            ) : null}

            <footer className="pb-2 text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
              切换与迁移会改写本地登录态与数据库，执行前自动整库备份到 ~/.nexum/backups/。
              建议在 WorkBuddy 未保存内容时操作。
            </footer>
          </div>
        </div>
      </main>
    </div>
  );
}

/** 概览数据条：账号库规模、可切换数量、两档当前登录。 */
function Overview({ payload }: { payload: AccountsPayload }) {
  const total = payload.accounts.length;
  const switchable = payload.accounts.filter((a) => a.hasToken).length;
  const cn = payload.accounts.find((a) => a.uid === payload.currentUidCn);
  const ai = payload.accounts.find((a) => a.uid === payload.currentUidAi);
  const label = (acc: AccountsPayload["accounts"][number] | undefined, uid: string | null) =>
    acc ? acc.name : uid ? `${uid.slice(0, 8)}…` : "未登录";
  return (
    <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
      <StatTile label="账号库" value={total} hint="个账号" />
      <StatTile label="可一键切换" value={switchable} hint="含凭据" />
      <StatTile label="当前登录 · 国内版" value={label(cn, payload.currentUidCn)} />
      <StatTile label="当前登录 · 国际版" value={label(ai, payload.currentUidAi)} />
    </div>
  );
}
