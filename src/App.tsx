import { useEffect, useMemo, useState } from "react";
import {
  api,
  type AccountsPayload,
  type PlatformInfo,
  type SettingsPayload,
  type Theme,
  type UpdateInfo,
} from "@/lib/api";
import { AccountsPanel } from "@/components/AccountsPanel";
import { AgentAccountsPanel } from "@/components/AgentAccountsPanel";
import { AgentSessionsPage } from "@/components/AgentSessionsPage";
import { CrossMigratePanel } from "@/components/CrossMigratePanel";
import { ModelsPage } from "@/components/ModelsPage";
import { NativeModelsPage } from "@/components/NativeModelsPage";
import { PlatformSoon } from "@/components/PlatformSoon";
import { SessionsPage } from "@/components/SessionsPage";
import { SettingsPage } from "@/components/SettingsPage";
import { SpacesPage } from "@/components/SpacesPage";
import { TasksPage } from "@/components/TasksPage";
import { ToolAccountsPanel } from "@/components/ToolAccountsPanel";
import { ToolSessionsPage } from "@/components/ToolSessionsPage";
import { ToolSpacesPage } from "@/components/ToolSpacesPage";
import { UpdatesPage } from "@/components/UpdatesPage";
import { prefetchToolStatuses } from "@/lib/toolStatus";
import {
  isAgentToolPlatform as isAgentPlatformId,
  isToolPlatform as isToolPlatformId,
} from "@/lib/platformManifest";
import { Badge, Notice } from "@/components/ui";
import { LogoMark, PlatformGlyph } from "@/components/brand";
import {
  ChatIcon,
  ChecklistIcon,
  DownloadIcon,
  FolderIcon,
  ModelIcon,
  SettingsIcon,
  SparklesIcon,
  SwapIcon,
  UsersIcon,
} from "@/components/icons";

type Page =
  | "accounts"
  | "models"
  | "cross"
  | "sessions"
  | "tool-sessions"
  | "tool-spaces"
  | "spaces"
  | "tasks"
  | "overview"
  | "settings"
  | "updates";

/** 账号切换 + 会话管理的工具平台（不提供 WorkBuddy 的空间 / 任务管理）。 */
// 三个 CodeBuddy 平台的 id、会话来源、agent 标记统一由 @/lib/platformManifest 提供，
// 这里不再单独维护一份列表，避免与后端平台清单不一致。

const PAGE_META: Record<Page, { title: string; desc: string }> = {
  accounts: { title: "账号管理", desc: "管理你的账号：OAuth 扫码添加、导入导出，或一键切换登录" },
  models: {
    title: "模型管理",
    desc: "管理自定义模型：上游中转站的接口地址、API Key、协议、能力与上下文参数",
  },
  cross: { title: "跨平台迁移", desc: "把会话记录与项目分组在不同 AI 智能体平台之间迁移（例如 WorkBuddy ↔ Codex），规划中" },
  sessions: { title: "会话管理", desc: "查看、搜索、改标题、置顶、换空间 / 任务分组，软删可恢复" },
  "tool-sessions": {
    title: "会话管理",
    desc: "管理该应用保存在本机的会话：查看正文、重命名、置顶、移入回收站、恢复与彻底删除",
  },
  "tool-spaces": {
    title: "空间管理",
    desc: "按会话所在工作目录把会话归到一起：新建空间、绑定目录、置顶、合并同名与回收站",
  },
  spaces: { title: "空间管理", desc: "管理空间分组与目录，合并同名重复空间，删除进入回收站" },
  tasks: { title: "任务管理", desc: "用任务分组把一组会话归到一起，随时增删成员" },
  overview: { title: "平台介绍", desc: "该平台的能力规划与接入进度" },
  settings: { title: "设置", desc: "外观、更新与数据目录" },
  updates: { title: "应用更新", desc: "检查 Nexum 新版本并获取安装包" },
};

function applyTheme(theme: Theme) {
  const root = document.documentElement;
  if (theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", theme);
}

export default function App() {
  const [platforms, setPlatforms] = useState<PlatformInfo[]>([]);
  const [activeId, setActiveId] = useState<string>("workbuddy");
  const [page, setPage] = useState<Page>("accounts");
  const [payload, setPayload] = useState<AccountsPayload | null>(null);
  const [status, setStatus] = useState<Awaited<ReturnType<typeof api.systemStatus>> | null>(null);
  const [settings, setSettings] = useState<SettingsPayload | null>(null);
  const [update, setUpdate] = useState<UpdateInfo | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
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

  async function runCheckUpdate(silent = false) {
    setCheckingUpdate(true);
    try {
      const r = await api.checkUpdate();
      setUpdate(r);
      if (!silent && !r.ok) setError(r.error || "检查更新失败");
      else if (!silent) setError(null);
    } catch (e) {
      if (!silent) setError(typeof e === "string" ? e : String(e));
    } finally {
      setCheckingUpdate(false);
    }
  }

  useEffect(() => {
    void refresh();
    api
      .platformsList()
      .then((r) => setPlatforms(r.platforms))
      .catch(() => {});
    api
      .getSettings()
      .then((s) => {
        setSettings(s);
        applyTheme(s.theme);
        if (s.checkUpdatesOnStart) void runCheckUpdate(true);
      })
      .catch((e) => setError(typeof e === "string" ? e : String(e)));
    // 启动后在后台预取工具平台状态：首次切到 CodeBuddy IDE / CLI / VS Code 插件时无需等待。
    const prefetchTimer = window.setTimeout(() => prefetchToolStatuses(), 400);
    return () => window.clearTimeout(prefetchTimer);
  }, []);

  async function changeSettings(
    patch: Partial<
      Pick<
        SettingsPayload,
        "theme" | "checkUpdatesOnStart" | "backupBeforeWrite" | "onlyShowDetectedApps" | "proxy"
      >
    >
  ) {
    try {
      const next = await api.updateSettings(patch);
      setSettings(next);
      applyTheme(next.theme);
      setError(null);
      return next;
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
      return settings;
    }
  }

  const onlyShowDetectedApps = !!settings?.onlyShowDetectedApps;
  // 侧边栏应用栏：开关开启时只显示本机探测到用户数据的平台；关闭时保持全量展示。
  const visiblePlatforms = useMemo(
    () => (onlyShowDetectedApps ? platforms.filter((p) => p.hasData) : platforms),
    [platforms, onlyShowDetectedApps]
  );

  // 开关切换时重新探测一次本机数据，并保证当前选中的应用仍在可见列表里。
  useEffect(() => {
    if (!onlyShowDetectedApps) return;
    api.platformsList().then((r) => setPlatforms(r.platforms)).catch(() => {});
  }, [onlyShowDetectedApps]);

  useEffect(() => {
    if (!onlyShowDetectedApps || !platforms.length) return;
    const visible = platforms.filter((p) => p.hasData);
    if (visible.length > 0 && !visible.some((p) => p.id === activeId)) {
      setActiveId(visible[0].id);
      setPage("accounts");
    }
  }, [platforms, onlyShowDetectedApps, activeId]);

  const active = useMemo(() => platforms.find((p) => p.id === activeId) || null, [platforms, activeId]);
  const isToolPlatform = !!active && isToolPlatformId(active.id);
  const isAgentToolPlatform = !!active && isAgentPlatformId(active.id);

  function selectPlatform(p: PlatformInfo) {
    setActiveId(p.id);
    // 有账号切换能力的进账号页；仅会话管理的直接进入该应用的「会话管理」；其余展示平台介绍。
    if (p.accounts) setPage("accounts");
    else if (p.sessions) setPage("tool-sessions");
    else setPage("overview");
  }

  const updateReady = !!(update?.ok && update.hasUpdate);
  const meta =
    isToolPlatform && page === "accounts" && active
      ? { title: "账号管理", desc: active.tagline }
      : isAgentToolPlatform && page === "accounts" && active
        ? { title: "账号管理", desc: `${active.name} · 捕获本机登录 / 配置并一键切换，切换前自动备份` }
        : isAgentToolPlatform && page === "tool-sessions" && active
          ? { title: "会话管理", desc: `${active.name} · 查看正文、重命名、置顶、移入回收站与彻底删除` }
          : isAgentToolPlatform && page === "tool-spaces" && active
            ? { title: "空间管理", desc: `${active.name} · 按工作目录把会话归入空间，新建 / 绑定目录 / 置顶 / 合并 / 回收站` }
            : page === "tool-spaces" && active
              ? { title: "空间管理", desc: `${active.name} · 按工作目录把会话归入空间，新建 / 绑定目录 / 置顶 / 合并 / 回收站` }
              : PAGE_META[page];
  const showStatus = page === "accounts" && activeId === "workbuddy";

  return (
    <div className="flex h-full w-full">
      {/* ================= 一级侧栏：应用（平台）切换 ================= */}
      <aside
        className="relative z-10 flex w-[74px] shrink-0 flex-col items-center gap-0.5 overflow-y-auto border-r px-1.5 pb-3 pt-3.5"
        style={{ background: "var(--panel-2)", borderColor: "var(--border)" }}
      >
        <div className="mb-2.5" title="Nexum · AI Agent Control">
          <LogoMark size={26} />
        </div>
        <div
          className="mb-1 text-[8.5px] font-medium uppercase tracking-[0.16em]"
          style={{ color: "var(--muted)" }}
        >
          应用
        </div>
        <nav className="flex w-full flex-col items-center gap-0.5">
          {visiblePlatforms.map((p) => {
            const on = p.id === activeId;
            return (
              <button
                key={p.id}
                type="button"
                onClick={() => selectPlatform(p)}
                title={p.name + (p.supported ? "" : "（规划中）")}
                className="flex w-full flex-col items-center gap-0.5 rounded-lg px-0.5 py-1 transition-all"
                style={{
                  background: on ? "var(--panel)" : "transparent",
                  border: `1px solid ${on ? "var(--brand-border)" : "transparent"}`,
                  boxShadow: on ? "var(--shadow-sm)" : "none",
                }}
              >
                <PlatformGlyph id={p.id} name={p.name} size={24} active={on} />
                <span
                  className="line-clamp-2 w-full text-center text-[8.5px] leading-[1.1]"
                  style={{ color: on ? "var(--text)" : "var(--muted)", fontWeight: on ? 600 : 400 }}
                >
                  {p.name}
                </span>
              </button>
            );
          })}
        </nav>
        {onlyShowDetectedApps && visiblePlatforms.length === 0 ? (
          <div
            className="mt-3 px-1 text-center text-[9.5px] leading-relaxed"
            style={{ color: "var(--muted)" }}
            title="未检测到任何应用数据，可在「设置 → 外观」关闭该过滤"
          >
            未检测到应用数据，可在设置中关闭过滤
          </div>
        ) : null}
      </aside>

      {/* ================= 二级侧栏：当前应用的导航 ================= */}
      <aside
        className="relative flex w-[196px] shrink-0 flex-col border-r"
        style={{ background: "var(--panel)", borderColor: "var(--border)" }}
      >
        <div className="pointer-events-none absolute inset-x-0 top-0 h-24 brand-grid opacity-40" />
        {/* 当前应用 */}
        <div className="relative flex items-center gap-2 px-3 pb-3 pt-4">
          {active ? (
            <PlatformGlyph id={active.id} name={active.name} size={30} active />
          ) : (
            <LogoMark size={28} />
          )}
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-[13px] font-semibold">{active ? active.name : "Nexum"}</span>
              {active && !active.supported ? <Badge tone="warn">规划</Badge> : null}
            </div>
            <div className="mt-0.5 truncate text-[10.5px]" style={{ color: "var(--muted)" }}>
              {active ? active.tagline : "多智能体管理面板"}
            </div>
          </div>
        </div>

        <div className="mx-3 h-px" style={{ background: "var(--border)" }} />

        <nav className="flex flex-1 flex-col gap-3 overflow-y-auto px-2 py-3">
          {/* 平台功能 */}
          <div className="flex flex-col gap-0.5">
            <div
              className="px-2 pb-1 text-[9px] font-medium uppercase tracking-[0.12em]"
              style={{ color: "var(--muted)" }}
            >
              {active ? active.name : "平台"}
            </div>
            {active?.supported ? (
              active.id === "workbuddy" ? (
                <>
                  <NavItem
                    icon={<UsersIcon size={15} />}
                    label="账号管理"
                    active={page === "accounts"}
                    onClick={() => setPage("accounts")}
                  />
                  <NavItem
                    icon={<ModelIcon size={15} />}
                    label="模型管理"
                    active={page === "models"}
                    onClick={() => setPage("models")}
                  />
                  <NavItem
                    icon={<ChatIcon size={15} />}
                    label="会话管理"
                    active={page === "sessions"}
                    onClick={() => setPage("sessions")}
                  />
                  <NavItem
                    icon={<FolderIcon size={15} />}
                    label="空间管理"
                    active={page === "spaces"}
                    onClick={() => setPage("spaces")}
                  />
                  <NavItem
                    icon={<ChecklistIcon size={15} />}
                    label="任务管理"
                    active={page === "tasks"}
                    onClick={() => setPage("tasks")}
                  />
                </>
              ) : (
                <>
                  {active.accounts ? (
                    <NavItem
                      icon={<UsersIcon size={15} />}
                      label="账号管理"
                      active={page === "accounts"}
                      onClick={() => setPage("accounts")}
                    />
                  ) : null}
                  <NavItem
                    icon={<ModelIcon size={15} />}
                    label="模型管理"
                    active={page === "models"}
                    onClick={() => setPage("models")}
                  />
                  {active.sessions ? (
                    <NavItem
                      icon={<ChatIcon size={15} />}
                      label="会话管理"
                      active={page === "tool-sessions"}
                      onClick={() => setPage("tool-sessions")}
                    />
                  ) : null}
                  {active.sessions ? (
                    <NavItem
                      icon={<FolderIcon size={15} />}
                      label="空间管理"
                      active={page === "tool-spaces"}
                      onClick={() => setPage("tool-spaces")}
                    />
                  ) : null}
                </>
              )
            ) : (
              <NavItem
                icon={<SparklesIcon size={15} />}
                label="平台介绍"
                active={page === "overview"}
                onClick={() => setPage("overview")}
              />
            )}
          </div>

          {/* 全局功能 */}
          <div className="flex flex-col gap-0.5">
            <div
              className="px-2 pb-1 text-[9px] font-medium uppercase tracking-[0.12em]"
              style={{ color: "var(--muted)" }}
            >
              应用
            </div>
            <NavItem
              icon={<SwapIcon size={15} />}
              label="跨平台迁移"
              active={page === "cross"}
              onClick={() => setPage("cross")}
            />
            <NavItem
              icon={<SettingsIcon size={15} />}
              label="设置"
              active={page === "settings"}
              onClick={() => setPage("settings")}
            />
            <NavItem
              icon={<DownloadIcon size={15} />}
              label="应用更新"
              active={page === "updates"}
              onClick={() => setPage("updates")}
              badge={updateReady ? <Badge tone="accent">新版本</Badge> : null}
            />
          </div>
        </nav>

        {/* 底部版本信息 */}
        <div className="p-2.5">
          <button
            type="button"
            onClick={() => setPage("updates")}
            className="flex w-full items-center gap-2 rounded-lg border px-2 py-1.5 text-left transition-all hover:shadow-sm"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
            title="查看应用更新"
          >
            <LogoMark size={15} />
            <span className="min-w-0 flex-1">
              <span className="block truncate text-[11px] font-semibold">
                Nexum {settings ? `v${settings.appVersion}` : ""}
              </span>
              <span className="block truncate text-[9.5px]" style={{ color: "var(--muted)" }}>
                {updateReady
                  ? `发现新版本 v${update?.latest}`
                  : checkingUpdate
                  ? "正在检查更新…"
                  : "已是最新版本"}
              </span>
            </span>
            {updateReady ? (
              <span
                className="h-2 w-2 shrink-0 rounded-full"
                style={{ background: "var(--brand-1)" }}
              />
            ) : null}
          </button>
        </div>
      </aside>

      {/* ================= 主内容区 ================= */}
      <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex items-center justify-between gap-4 px-6 pb-3 pt-4">
          <div className="min-w-0">
            <h1 className="truncate text-[17px] font-semibold tracking-tight">{meta.title}</h1>
            <p className="mt-0.5 truncate text-[12px]" style={{ color: "var(--muted)" }}>
              {page === "overview" && active ? active.tagline : meta.desc}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {showStatus && status ? (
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

        <div className="flex-1 overflow-auto px-6 pb-6">
          <div className="mx-auto flex w-full max-w-[880px] flex-col gap-3.5">
            {error ? <Notice tone="danger">{error}</Notice> : null}

            {page === "accounts" && active?.supported && isToolPlatform ? (
              <ToolAccountsPanel platformId={active.id} payload={payload} onRefreshed={refresh} />
            ) : null}

            {page === "accounts" && activeId === "workbuddy" && active?.supported && payload ? (
              <AccountsPanel payload={payload} onChanged={setPayload} onRefreshed={refresh} />
            ) : null}

            {page === "accounts" && isAgentToolPlatform && active ? (
              <AgentAccountsPanel key={active.id} platformId={active.id} />
            ) : null}

            {page === "models" && active?.supported && active ? (
              activeId === "workbuddy" || activeId === "vscode-codebuddy" ? (
                <ModelsPage
                  key={activeId}
                  platform={activeId === "vscode-codebuddy" ? "vscode-codebuddy" : "workbuddy"}
                />
              ) : (
                <NativeModelsPage key={activeId} platform={activeId} productName={active.name} />
              )
            ) : null}

            {page === "cross" ? <CrossMigratePanel platforms={platforms} /> : null}

            {page === "sessions" && active?.supported && payload ? (
              <SessionsPage payload={payload} />
            ) : null}

            {page === "tool-sessions" && isToolPlatform && active ? (
              <ToolSessionsPage platformId={active.id} />
            ) : null}

            {page === "tool-sessions" && isAgentToolPlatform && active ? (
              <AgentSessionsPage key={active.id} platformId={active.id} />
            ) : null}

            {page === "tool-spaces" && isToolPlatform && active ? (
              <ToolSpacesPage key={active.id} platformId={active.id} platformName={active.name} />
            ) : null}

            {page === "tool-spaces" && isAgentToolPlatform && active ? (
              <ToolSpacesPage key={active.id} platformId={active.id} platformName={active.name} />
            ) : null}

            {page === "spaces" && active?.supported && payload ? (
              <SpacesPage payload={payload} />
            ) : null}

            {page === "tasks" && active?.supported && payload ? (
              <TasksPage payload={payload} />
            ) : null}

            {page === "overview" && active && !active.supported ? (
              <PlatformSoon platform={active} />
            ) : null}

            {page === "settings" && settings ? (
              <SettingsPage settings={settings} onChange={changeSettings} />
            ) : null}

            {page === "updates" && settings ? (
              <UpdatesPage
                settings={settings}
                update={update}
                checking={checkingUpdate}
                onCheck={() => void runCheckUpdate(false)}
              />
            ) : null}

            {page === "accounts" && activeId === "workbuddy" && active?.supported ? (
              <p className="px-1 pb-1 text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
                切换与合并会改写本机登录态与数据库，执行前会自动备份；建议在 WorkBuddy 未保存内容时操作。
              </p>
            ) : null}
            {page === "accounts" && isToolPlatform ? (
              <p className="px-1 pb-1 text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
                切换只会改写对应工具的登录态，不会改动 WorkBuddy 的数据；勾选「关闭并重启」时请先保存客户端里未保存的内容。
              </p>
            ) : null}
          </div>
        </div>
      </main>
    </div>
  );
}

function NavItem({
  icon,
  label,
  active,
  badge,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  active: boolean;
  badge?: React.ReactNode;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="flex w-full items-center gap-2 rounded-lg px-2 py-[5px] text-left text-[12px] transition-all hover:bg-[var(--panel-2)]"
      style={
        active
          ? { background: "var(--brand-soft)", color: "var(--accent)", border: "1px solid var(--brand-border)" }
          : { color: "var(--text)", border: "1px solid transparent" }
      }
    >
      <span style={{ color: active ? "var(--accent)" : "var(--muted)" }}>{icon}</span>
      <span className="flex-1 font-medium">{label}</span>
      {badge}
    </button>
  );
}
