import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import type React from "react";
import {
  api,
  type AccountItem,
  type AccountsPayload,
  type IdeFlavorStatus,
} from "@/lib/api";
import {
  getToolStatus,
  isToolStatusPending,
  refreshToolStatus,
  subscribeToolStatus,
  toolStatusVersion,
  type ToolPlatformKey,
} from "@/lib/toolStatus";
import { Avatar, Badge, Button, Card, Mono, Notice, Spinner, Switch } from "./ui";

function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

const TOOL_DESC: Record<string, string> = {
  "codebuddy-ide": "按账号档位写入对应客户端：国内版账号 → CodeBuddy CN，国际版账号 → CodeBuddy。",
  "codebuddy-cli": "写入 ~/.codebuddy/settings.json 的认证环境变量，并按账号档位同步国内 / 国际端点缓存。",
  "vscode-codebuddy": "写入 VS Code 的 state.vscdb（CodeBuddy 插件 Safe Storage），运行中需先关闭或勾选自动重启。",
};

function StateLine({
  label,
  children,
}: {
  label: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex items-start justify-between gap-3 text-[12px]">
      <span className="shrink-0" style={{ color: "var(--muted)" }}>
        {label}
      </span>
      <span className="min-w-0 text-right">{children}</span>
    </div>
  );
}

function FlavorCard({ flavor }: { flavor: IdeFlavorStatus }) {
  return (
    <div
      className="flex flex-col gap-2.5 rounded-xl border p-3.5"
      style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
    >
      <div className="flex items-center justify-between gap-2">
        <div className="min-w-0">
          <div className="truncate text-[13px] font-semibold">
            {flavor.label} · {flavor.product}
          </div>
          <div className="mt-0.5 truncate text-[11px]" style={{ color: "var(--muted)" }}>
            {flavor.installed ? "已检测到客户端" : "未检测到客户端安装"}
          </div>
        </div>
        <div className="flex shrink-0 flex-wrap items-center justify-end gap-1">
          <Badge tone={flavor.installed ? "ok" : "neutral"} dot>
            {flavor.installed ? "已安装" : "未安装"}
          </Badge>
          <Badge tone={flavor.running ? "accent" : "neutral"} dot>
            {flavor.running ? "运行中" : "未运行"}
          </Badge>
          <Badge tone={flavor.loggedIn ? "ok" : "neutral"} dot>
            {flavor.loggedIn ? "已登录" : "未登录"}
          </Badge>
        </div>
      </div>
      <div className="flex flex-col gap-1">
        <StateLine label="当前账号">
          {flavor.activeAccountName ? (
            <span className="font-medium">{flavor.activeAccountName}</span>
          ) : (
            <span style={{ color: "var(--muted)" }}>未记录（可点「检测当前登录」）</span>
          )}
        </StateLine>
        <StateLine label="数据目录">
          {flavor.dataDir ? <Mono>{flavor.dataDir}</Mono> : <span style={{ color: "var(--muted)" }}>—</span>}
        </StateLine>
        <StateLine label="状态数据库">
          {flavor.dbPath ? (
            <Mono>
              {flavor.dbPath}
              {flavor.dbExists ? "" : "（尚未生成）"}
            </Mono>
          ) : (
            <span style={{ color: "var(--muted)" }}>—</span>
          )}
        </StateLine>
      </div>
    </div>
  );
}

export function ToolPlatformPanel({
  platformId,
  payload,
  onRefreshed,
}: {
  platformId: string;
  payload: AccountsPayload | null;
  onRefreshed?: () => void | Promise<void>;
}) {
  // 状态来自模块级缓存（见 lib/toolStatus）：切换平台先展示缓存，再后台静默刷新。
  useSyncExternalStore(subscribeToolStatus, toolStatusVersion);
  const ide = getToolStatus("codebuddy-ide") ?? null;
  const cli = getToolStatus("codebuddy-cli") ?? null;
  const vscode = getToolStatus("vscode-codebuddy") ?? null;
  const loading = isToolStatusPending(platformId as ToolPlatformKey);
  const [busyUid, setBusyUid] = useState<string | null>(null);
  const [detecting, setDetecting] = useState(false);
  const [restart, setRestart] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [detectLines, setDetectLines] = useState<string[]>([]);

  const load = useCallback(async () => {
    if (!TOOL_DESC[platformId]) return;
    try {
      await refreshToolStatus(platformId as ToolPlatformKey);
      setError(null);
    } catch (e) {
      setError(errText(e));
    }
  }, [platformId]);

  useEffect(() => {
    setHint(null);
    setError(null);
    setDetectLines([]);
    setRestart(false);
    void load();
  }, [load]);

  async function doDetect() {
    setDetecting(true);
    setError(null);
    setDetectLines([]);
    try {
      if (platformId === "codebuddy-ide") {
        const r = await api.codebuddyIdeDetect();
        setDetectLines([r.cn.message, r.ai.message].filter(Boolean) as string[]);
      } else if (platformId === "codebuddy-cli") {
        const r = await api.codebuddyCliDetect();
        if (r.message) setDetectLines([r.message]);
      } else if (platformId === "vscode-codebuddy") {
        const r = await api.vscodeExtDetect();
        if (r.message) setDetectLines([r.message]);
      }
      await load();
      await onRefreshed?.();
    } catch (e) {
      setError(errText(e));
    } finally {
      setDetecting(false);
    }
  }

  async function doSwitch(acc: AccountItem) {
    setBusyUid(acc.uid);
    setError(null);
    setHint(null);
    try {
      const res =
        platformId === "codebuddy-ide"
          ? await api.codebuddyIdeSwitch(acc.uid, restart)
          : platformId === "codebuddy-cli"
          ? await api.codebuddyCliSwitch(acc.uid)
          : await api.vscodeExtSwitch(acc.uid, restart);
      setHint(res.message);
      await load();
      await onRefreshed?.();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusyUid(null);
    }
  }

  const accounts = payload?.accounts ?? [];

  function targetFlavor(acc: AccountItem): IdeFlavorStatus | null {
    if (!ide) return null;
    return acc.variant === "cn" ? ide.cn : ide.ai;
  }

  function isCurrentFor(acc: AccountItem): boolean {
    if (platformId === "codebuddy-ide") return targetFlavor(acc)?.activeAccountId === acc.uid;
    if (platformId === "codebuddy-cli") return cli?.activeAccountId === acc.uid;
    if (platformId === "vscode-codebuddy") return vscode?.activeAccountId === acc.uid;
    return false;
  }

  function switchDisabledReason(acc: AccountItem): string | null {
    if (!acc.plainToken) return "该账号保存的是加密凭据（$wbEncrypted），无法注入此工具";
    if (platformId === "codebuddy-ide") {
      const target = targetFlavor(acc);
      if (target && !target.installed) return `未检测到 ${target.product} 安装`;
    }
    if (platformId === "vscode-codebuddy" && vscode && !vscode.installed) {
      return "未检测到 VS Code 用户数据目录";
    }
    return null;
  }

  return (
    <div className="flex flex-col gap-4">
      {/* ============ 状态 ============ */}
      <Card>
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="text-[13.5px] font-semibold">工具状态</div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {TOOL_DESC[platformId] ?? ""}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button variant="soft" size="sm" onClick={() => void load()} disabled={loading}>
              {loading ? <Spinner size={13} /> : null}
              刷新状态
            </Button>
            <Button variant="soft" size="sm" onClick={() => void doDetect()} disabled={detecting}>
              {detecting ? <Spinner size={13} /> : null}
              检测当前登录
            </Button>
          </div>
        </div>

        <div className="mt-4">
          {platformId === "codebuddy-ide" ? (
            ide ? (
              <div className="grid gap-3 md:grid-cols-2">
                <FlavorCard flavor={ide.cn} />
                <FlavorCard flavor={ide.ai} />
              </div>
            ) : (
              <p className="flex items-center gap-1.5 text-[12px]" style={{ color: "var(--muted)" }}>
                <Spinner size={12} /> 正在读取 CodeBuddy IDE 状态…
              </p>
            )
          ) : null}

          {platformId === "codebuddy-cli" ? (
            cli ? (
              <div className="flex flex-col gap-2.5">
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge tone={cli.configured ? "ok" : "warn"} dot>
                    {cli.configured ? "已配置认证" : "未配置认证"}
                  </Badge>
                  <Badge tone={cli.running ? "accent" : "neutral"} dot>
                    {cli.running ? `运行中（${cli.runningCount} 个进程）` : "未运行"}
                  </Badge>
                  {cli.region ? <Badge tone="neutral">档位 {cli.region}</Badge> : null}
                  {cli.syncPending ? <Badge tone="warn">认证待同步</Badge> : null}
                </div>
                {cli.environmentOverride ? (
                  <Notice tone="warn">
                    检测到进程环境变量 CODEBUDDY_AUTH_TOKEN，它会覆盖 settings.json。请先删除该用户或系统环境变量并重启后再切换。
                  </Notice>
                ) : null}
                <div className="flex flex-col gap-1">
                  <StateLine label="当前账号">
                    {cli.activeAccountName ? (
                      <span className="font-medium">{cli.activeAccountName}</span>
                    ) : (
                      <span style={{ color: "var(--muted)" }}>
                        未匹配到账号库账号（可点「检测当前登录」）
                      </span>
                    )}
                  </StateLine>
                  <StateLine label="配置文件">
                    <Mono>
                      {cli.settingsPath}
                      {cli.settingsPresent ? "" : "（尚未生成）"}
                    </Mono>
                  </StateLine>
                  <StateLine label="状态记录">
                    <Mono>{cli.statePath}</Mono>
                  </StateLine>
                </div>
              </div>
            ) : (
              <p className="flex items-center gap-1.5 text-[12px]" style={{ color: "var(--muted)" }}>
                <Spinner size={12} /> 正在读取 CodeBuddy CLI 状态…
              </p>
            )
          ) : null}

          {platformId === "vscode-codebuddy" ? (
            vscode ? (
              <div className="flex flex-col gap-2.5">
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge tone={vscode.installed ? "ok" : "neutral"} dot>
                    {vscode.installed ? "已安装 VS Code" : "未检测到 VS Code"}
                  </Badge>
                  <Badge tone={vscode.extensionInstalled ? "ok" : "neutral"} dot>
                    {vscode.extensionInstalled ? "插件已安装" : "插件未检测到"}
                  </Badge>
                  <Badge tone={vscode.running ? "accent" : "neutral"} dot>
                    {vscode.running ? "运行中" : "未运行"}
                  </Badge>
                  <Badge tone={vscode.loggedIn ? "ok" : "neutral"} dot>
                    {vscode.loggedIn ? "已登录插件" : "未登录插件"}
                  </Badge>
                </div>
                <div className="flex flex-col gap-1">
                  <StateLine label="当前账号">
                    {vscode.activeAccountName ? (
                      <span className="font-medium">{vscode.activeAccountName}</span>
                    ) : (
                      <span style={{ color: "var(--muted)" }}>
                        未记录（可点「检测当前登录」）
                      </span>
                    )}
                  </StateLine>
                  <StateLine label="数据目录">
                    {vscode.dataDir ? (
                      <Mono>{vscode.dataDir}</Mono>
                    ) : (
                      <span style={{ color: "var(--muted)" }}>—</span>
                    )}
                  </StateLine>
                  <StateLine label="状态数据库">
                    {vscode.dbPath ? (
                      <Mono>
                        {vscode.dbPath}
                        {vscode.dbExists ? "" : "（尚未生成）"}
                      </Mono>
                    ) : (
                      <span style={{ color: "var(--muted)" }}>—</span>
                    )}
                  </StateLine>
                </div>
              </div>
            ) : (
              <p className="flex items-center gap-1.5 text-[12px]" style={{ color: "var(--muted)" }}>
                <Spinner size={12} /> 正在读取 VS Code 插件状态…
              </p>
            )
          ) : null}
        </div>

        {detectLines.length > 0 ? (
          <div className="mt-3">
            <Notice tone="info">
              <div className="flex flex-col gap-0.5">
                {detectLines.map((line, i) => (
                  <span key={i}>{line}</span>
                ))}
              </div>
            </Notice>
          </div>
        ) : null}
      </Card>

      {/* ============ 切换账号 ============ */}
      <Card>
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="text-[13.5px] font-semibold">从账号库切换</div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              仅支持保存了明文 token 的账号；使用加密信封（$wbEncrypted）的账号需要重新扫码登录后才能用于此工具。
            </p>
          </div>
          {platformId !== "codebuddy-cli" ? (
            <label className="flex shrink-0 items-center gap-2 text-[12px]">
              <span style={{ color: "var(--muted)" }}>运行中时关闭并重启</span>
              <Switch checked={restart} onChange={setRestart} />
            </label>
          ) : null}
        </div>

        {error ? (
          <div className="mt-3">
            <Notice tone="danger">{error}</Notice>
          </div>
        ) : null}
        {hint ? (
          <div className="mt-3">
            <Notice tone="ok">{hint}</Notice>
          </div>
        ) : null}

        <div className="mt-4 flex flex-col gap-1.5">
          {accounts.length === 0 ? (
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              账号库为空。请先切回 WorkBuddy 平台添加账号（扫码登录或从本机捕获）。
            </p>
          ) : (
            accounts.map((a) => {
              const disabledReason = switchDisabledReason(a);
              const current = isCurrentFor(a);
              const busy = busyUid === a.uid;
              return (
                <div
                  key={a.uid}
                  className="flex items-center gap-3 rounded-xl border px-3 py-2.5"
                  style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                >
                  <Avatar label={a.name} src={a.avatarUrl} size={34} active={current} />
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[13px] font-medium">{a.name}</span>
                      <Badge tone={a.variant === "cn" ? "neutral" : "accent"}>
                        {a.variant === "cn" ? "国内版" : "国际版"}
                      </Badge>
                      {current ? (
                        <Badge tone="ok" dot>
                          当前
                        </Badge>
                      ) : null}
                      {!a.plainToken ? <Badge tone="warn">加密凭据</Badge> : null}
                    </div>
                    <div className="mt-0.5 truncate text-[11px]" style={{ color: "var(--muted)" }}>
                      {a.email || a.phone || a.note || a.uid}
                      {platformId === "codebuddy-ide"
                        ? ` · 目标 ${a.variant === "cn" ? "CodeBuddy CN" : "CodeBuddy"}`
                        : ""}
                    </div>
                  </div>
                  <Button
                    size="sm"
                    variant="soft"
                    disabled={!!disabledReason || busyUid !== null}
                    title={disabledReason ?? undefined}
                    onClick={() => void doSwitch(a)}
                  >
                    {busy ? <Spinner size={13} /> : null}
                    {busy ? "切换中…" : "切换"}
                  </Button>
                </div>
              );
            })
          )}
        </div>
      </Card>
    </div>
  );
}
