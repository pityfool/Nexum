import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type React from "react";
import {
  api,
  type AccountItem,
  type AccountsPayload,
  type CodebuddyCliStatus,
  type IdeFlavorStatus,
  type ProbeResult,
  type VscodeExtStatus,
} from "@/lib/api";
import { createToolAccountAdapter, type ToolAccountSnapshot } from "@/lib/adapters/toolAccountAdapter";
import type { AccountRow } from "@/lib/adapters/types";
import { credentialBadge, credentialStatusText, probeLine, probeTone } from "@/lib/credential";
import { errText } from "@/lib/format";
import {
  getToolStatus,
  isToolStatusPending,
  refreshToolStatus,
  subscribeToolStatus,
  toolStatusVersion,
  type ToolPlatformKey,
} from "@/lib/toolStatus";
import { useFeedback } from "@/lib/hooks";
import { AccountsView, type AccountsViewHelpers } from "./AccountsView";
import { Avatar, Badge, Button, Card, Modal, Mono, Notice, Spinner, Switch } from "./ui";

/** 各工具平台的切换写入说明（账号页与工具状态卡共用）。 */
export const TOOL_DESC: Record<string, string> = {
  "codebuddy-ide": "按账号档位写入对应客户端：国内版账号 → CodeBuddy CN，国际版账号 → CodeBuddy。",
  "codebuddy-cli": "写入 ~/.codebuddy/settings.json 的认证环境变量，并按账号档位同步国内 / 国际端点缓存。",
  "vscode-codebuddy": "写入 VS Code 的 state.vscdb（CodeBuddy 插件 Safe Storage），运行中需先关闭或勾选自动重启。",
};

function StateLine({ label, children }: { label: string; children: React.ReactNode }) {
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

function CliStatusBlock({ cli }: { cli: CodebuddyCliStatus }) {
  return (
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
            <span style={{ color: "var(--muted)" }}>未匹配到账号库账号（可点「检测当前登录」）</span>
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
  );
}

function VscodeStatusBlock({ vscode }: { vscode: VscodeExtStatus }) {
  return (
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
            <span style={{ color: "var(--muted)" }}>未记录（可点「检测当前登录」）</span>
          )}
        </StateLine>
        <StateLine label="数据目录">
          {vscode.dataDir ? <Mono>{vscode.dataDir}</Mono> : <span style={{ color: "var(--muted)" }}>—</span>}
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
  );
}

/** 工具状态卡：诊断信息 + 「运行中时关闭并重启」开关。 */
function ToolStatusCard({
  platformId,
  ide,
  cli,
  vscode,
  restart,
  onRestartChange,
}: {
  platformId: string;
  ide: { cn: IdeFlavorStatus; ai: IdeFlavorStatus } | null;
  cli: CodebuddyCliStatus | null;
  vscode: VscodeExtStatus | null;
  restart: boolean;
  onRestartChange: (v: boolean) => void;
}) {
  return (
    <Card className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="text-[13px] font-semibold">工具状态</div>
        {platformId !== "codebuddy-cli" ? (
          <label className="flex shrink-0 items-center gap-2 text-[12px]">
            <span style={{ color: "var(--muted)" }}>运行中时关闭并重启</span>
            <Switch checked={restart} onChange={onRestartChange} />
          </label>
        ) : null}
      </div>
      <p className="text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
        {TOOL_DESC[platformId] ?? ""}
      </p>
      <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
        仅支持保存了明文 token 的账号；使用加密信封（$wbEncrypted）的账号需要重新扫码登录后才能用于此工具。切换只会改写对应工具的登录态，不会改动 WorkBuddy 的数据。
      </p>
      <div className="border-t pt-3" style={{ borderColor: "var(--border)" }}>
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
            <CliStatusBlock cli={cli} />
          ) : (
            <p className="flex items-center gap-1.5 text-[12px]" style={{ color: "var(--muted)" }}>
              <Spinner size={12} /> 正在读取 CodeBuddy CLI 状态…
            </p>
          )
        ) : null}
        {platformId === "vscode-codebuddy" ? (
          vscode ? (
            <VscodeStatusBlock vscode={vscode} />
          ) : (
            <p className="flex items-center gap-1.5 text-[12px]" style={{ color: "var(--muted)" }}>
              <Spinner size={12} /> 正在读取 VS Code 插件状态…
            </p>
          )
        ) : null}
      </div>
    </Card>
  );
}

/** 只读账号详情：账号资料在 WorkBuddy 账号页维护，这里只展示并引导去切换。 */
function ToolAccountDetailDialog({
  platformId,
  row,
  onClose,
}: {
  platformId: string;
  row: AccountRow<AccountItem>;
  onClose: () => void;
}) {
  const a = row.raw;
  const credBadge = credentialBadge(a.credential);

  return (
    <Modal
      open
      onClose={onClose}
      title={
        <span className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 break-words">{a.name}</span>
          <Badge tone={a.variant === "cn" ? "neutral" : "accent"}>{a.variant === "cn" ? "国内版" : "国际版"}</Badge>
          {row.isCurrent ? (
            <Badge tone="ok" dot>
              当前
            </Badge>
          ) : null}
          {credBadge ? <Badge tone={credBadge.tone ?? "warn"}>{credBadge.label}</Badge> : null}
        </span>
      }
      subtitle={TOOL_DESC[platformId] ?? undefined}
      width={480}
      footer={
        <Button variant="soft" onClick={onClose}>
          关闭
        </Button>
      }
    >
      <div className="flex flex-col gap-3">
        <HintNotice />
        <div className="flex items-center gap-3">
          <Avatar label={a.name} src={a.avatarUrl} size={40} active={row.isCurrent} />
          <div className="min-w-0">
            <div className="truncate text-[13px] font-medium">{a.name}</div>
            <div className="truncate text-[11.5px]" style={{ color: "var(--muted)" }}>
              {a.email || a.phone || a.note || "本机账号"}
            </div>
          </div>
        </div>
        <div className="flex flex-col gap-1">
          <StateLine label="邮箱">{a.email || "—"}</StateLine>
          <StateLine label="手机">{a.phone || "—"}</StateLine>
          <StateLine label="备注">{a.note || "—"}</StateLine>
          <StateLine label="登录凭据">
            {a.plainToken ? "明文 token，可注入此工具" : "加密凭据（$wbEncrypted），需重新登录"}
          </StateLine>
          <StateLine label="凭据状态">{credentialStatusText(a.credential)}</StateLine>
          <StateLine label="目标">
            {platformId === "codebuddy-ide"
              ? a.variant === "cn"
                ? "CodeBuddy CN"
                : "CodeBuddy"
              : platformId === "codebuddy-cli"
                ? "CodeBuddy CLI 配置"
                : "VS Code CodeBuddy 插件 Safe Storage"}
          </StateLine>
        </div>
      </div>
    </Modal>
  );
}

function HintNotice() {
  return (
    <Notice tone="info">账号资料与登录凭据在 WorkBuddy 的「账号管理」里维护；这里只做展示与一键切换。</Notice>
  );
}

/**
 * 工具平台的「账号管理」页：与 WorkBuddy / AI 工具应用账号页共用同一个 `AccountsView`，
 * 账号行、空态与提示由 `toolAccountAdapter` 提供；附加区展示工具状态（诊断信息 + 重启开关）。
 */
export function ToolAccountsPanel({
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
  const fb = useFeedback();
  const { fail, clear } = fb;
  const [busy, setBusy] = useState(false);
  const [restart, setRestart] = useState(false);
  const [detectLines, setDetectLines] = useState<string[]>([]);
  const [detail, setDetail] = useState<AccountRow<AccountItem> | null>(null);
  /** 行内「刷新 Token」的最近一次联网校验结果（按账号 uid）。 */
  const [probeResults, setProbeResults] = useState<Record<string, ProbeResult>>({});

  const snapshot: ToolAccountSnapshot = useMemo(
    () => ({ payload, ide, cli, vscode }),
    [payload, ide, cli, vscode]
  );
  const adapter = useMemo(
    () => createToolAccountAdapter(platformId, snapshot, probeResults),
    [platformId, snapshot, probeResults]
  );

  // 切换平台或账号库变化后，旧的联网校验结果不再可信。
  useEffect(() => {
    setProbeResults((prev) => (Object.keys(prev).length > 0 ? {} : prev));
  }, [platformId, payload]);

  /** 列表行内「刷新 Token」：向平台官方接口重新校验该账号的令牌是否仍有效。 */
  async function doRefreshToken(row: AccountRow<AccountItem>, h: AccountsViewHelpers) {
    try {
      const res = await api.accountProbe(row.raw.uid);
      setProbeResults((prev) => ({ ...prev, [row.raw.uid]: res }));
      h.notify(probeTone(res), `${row.name}：${probeLine(res)}`);
    } catch (e) {
      h.notify("danger", errText(e));
    }
  }

  const onRefreshedRef = useRef(onRefreshed);
  onRefreshedRef.current = onRefreshed;
  const syncStatus = useCallback(
    async (h?: AccountsViewHelpers) => {
      try {
        await Promise.all([
          refreshToolStatus(platformId as ToolPlatformKey),
          Promise.resolve(onRefreshedRef.current?.()),
        ]);
      } catch (e) {
        if (h) h.fail(e);
        else fail(e);
      }
    },
    [platformId, fail]
  );

  useEffect(() => {
    setDetectLines([]);
    setRestart(false);
    setDetail(null);
    clear();
    void syncStatus();
  }, [platformId, clear, syncStatus]);

  async function doDetect(h: AccountsViewHelpers) {
    setBusy(true);
    setDetectLines([]);
    h.clear();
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
      await syncStatus(h);
    } catch (e) {
      h.fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doSwitch(row: AccountRow<AccountItem>, h: AccountsViewHelpers) {
    setBusy(true);
    h.clear();
    try {
      const res =
        platformId === "codebuddy-ide"
          ? await api.codebuddyIdeSwitch(row.raw.uid, restart)
          : platformId === "codebuddy-cli"
            ? await api.codebuddyCliSwitch(row.raw.uid)
            : await api.vscodeExtSwitch(row.raw.uid, restart);
      h.ok(res.message);
      await syncStatus(h);
    } catch (e) {
      h.fail(e);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <AccountsView<AccountItem>
        adapter={adapter}
        busy={busy}
        loading={loading || !payload}
        feedback={fb}
        onPrimaryAction={(h) => void doDetect(h)}
        onSecondaryAction={(key, h) => {
          if (key === "refresh") void syncStatus(h);
        }}
        onSwitch={(row, h) => void doSwitch(row, h)}
        onOpenDetail={(row) => setDetail(row)}
        onRefreshToken={(row, h) => void doRefreshToken(row, h)}
        renderFeedback={() =>
          detectLines.length > 0 ? (
            <Notice tone="info">
              <div className="flex flex-col gap-0.5">
                {detectLines.map((line, i) => (
                  <span key={i}>{line}</span>
                ))}
              </div>
            </Notice>
          ) : null
        }
        renderAfter={() => (
          <ToolStatusCard
            platformId={platformId}
            ide={ide}
            cli={cli}
            vscode={vscode}
            restart={restart}
            onRestartChange={setRestart}
          />
        )}
        renderExtra={() =>
          detail ? (
            <ToolAccountDetailDialog platformId={platformId} row={detail} onClose={() => setDetail(null)} />
          ) : null
        }
      />
    </>
  );
}
