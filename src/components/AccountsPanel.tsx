import { useEffect, useMemo, useState } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  api,
  type AccountDataStats,
  type AccountItem,
  type AccountsPayload,
  type MergeScope,
  type MigrationReport,
  type ProbeResult,
} from "@/lib/api";
import { createWorkbuddyAccountAdapter } from "@/lib/adapters/workbuddyAccountAdapter";
import type { AccountRow } from "@/lib/adapters/types";
import { probeLine, probeTone } from "@/lib/credential";
import { errText } from "@/lib/format";
import { useFeedback } from "@/lib/hooks";
import { AccountsView, type AccountsViewHelpers } from "./AccountsView";
import { AddAccountDialog } from "./AddAccountDialog";
import { AccountDetailDialog } from "./AccountDetailDialog";
import { Avatar, Badge, Button, Modal, Notice, Spinner, Switch } from "./ui";

const JSON_FILTER = [{ name: "账号文件", extensions: ["json"] }];

function todayStamp() {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

export function AccountsPanel({
  payload,
  onChanged,
  onRefreshed,
}: {
  payload: AccountsPayload;
  onChanged: (next: AccountsPayload) => void;
  /** 切换 / 迁移后重新拉取账号列表与系统状态（当前登录标记、数据面板同步刷新）。 */
  onRefreshed?: () => void | Promise<void>;
}) {
  const fb = useFeedback();
  /** 行内「刷新 Token」的最近一次联网校验结果（按账号 uid）。 */
  const [probeResults, setProbeResults] = useState<Record<string, ProbeResult>>({});
  const adapter = useMemo(
    () => createWorkbuddyAccountAdapter(payload, probeResults),
    [payload, probeResults]
  );
  const [addOpen, setAddOpen] = useState(false);
  const [detailUid, setDetailUid] = useState<string | null>(null);
  const [pendingSwitch, setPendingSwitch] = useState<AccountItem | null>(null);
  const [scope, setScope] = useState<MergeScope | null>(null);
  const [scopeLoading, setScopeLoading] = useState(false);
  /** 切换时是否合并本机所有账号的本地数据（默认开启）。 */
  const [mergeData, setMergeData] = useState(true);
  const [switchReport, setSwitchReport] = useState<{
    name: string;
    launched: boolean;
    merged: boolean;
    stats?: AccountDataStats;
    migration?: MigrationReport;
  } | null>(null);
  const [busy, setBusy] = useState(false);

  // 账号数据变化（切换 / 导入 / 重新捕获）后，旧的联网校验结果不再可信，统一清空。
  useEffect(() => {
    setProbeResults((prev) => (Object.keys(prev).length > 0 ? {} : prev));
  }, [payload]);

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

  // 打开切换确认弹窗时，读取合并范围：目标账号 + 本机所有其它账号的数据量
  useEffect(() => {
    let alive = true;
    setScope(null);
    if (!pendingSwitch) return;
    setScopeLoading(true);
    api
      .mergePreview(pendingSwitch.variant, pendingSwitch.uid)
      .then((s) => {
        if (alive) setScope(s);
      })
      .catch(() => {
        if (alive) setScope(null);
      })
      .finally(() => {
        if (alive) setScopeLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [pendingSwitch]);

  async function openSwitch(acc: AccountItem) {
    setMergeData(true);
    setPendingSwitch(acc);
  }

  function notify(kind: "ok" | "danger", text: string) {
    if (kind === "ok") fb.ok(text);
    else fb.fail(text);
  }

  const detailAccount = useMemo(
    () => payload.accounts.find((a) => a.uid === detailUid) || null,
    [payload.accounts, detailUid]
  );

  async function doImport() {
    fb.clear();
    let path: string | null;
    try {
      const picked = await open({ multiple: false, directory: false, filters: JSON_FILTER });
      path = typeof picked === "string" ? picked : null;
    } catch (e) {
      fb.fail(`打开文件选择框失败：${e}`);
      return;
    }
    if (!path) return;
    setBusy(true);
    try {
      const res = await api.importAccounts(path);
      onChanged(res.payload);
      fb.ok(
        `已导入 ${res.imported} 个账号` + (res.skipped ? `，跳过 ${res.skipped} 个（已存在或信息不完整）` : "")
      );
    } catch (e) {
      fb.fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doExport() {
    fb.clear();
    if (payload.accounts.length === 0) {
      fb.fail("账号库是空的，没有可导出的账号");
      return;
    }
    let path: string | null;
    try {
      const picked = await save({
        defaultPath: `nexum-accounts-${todayStamp()}.json`,
        filters: JSON_FILTER,
      });
      path = typeof picked === "string" ? picked : null;
    } catch (e) {
      fb.fail(`打开保存框失败：${e}`);
      return;
    }
    if (!path) return;
    setBusy(true);
    try {
      const n = await api.exportAccounts(path);
      fb.ok(`已导出 ${n} 个账号（文件包含登录凭据，请妥善保管，勿分享给他人）`);
    } catch (e) {
      fb.fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doSwitch(acc: AccountItem, merge: boolean) {
    setBusy(true);
    fb.clear();
    setSwitchReport(null);
    try {
      const r = await api.switchAccount(acc.uid, acc.variant, merge);
      setSwitchReport({
        name: r.targetName,
        launched: r.launched,
        merged: merge,
        stats: r.targetStats,
        migration: r.migration,
      });
      setPendingSwitch(null);
      // 登录态已改：刷新账号列表 / 顶部状态，当前登录标记与「当前登录」名称立即更新，无需重启 Nexum。
      await onRefreshed?.();
    } catch (e) {
      fb.fail(e);
      setPendingSwitch(null);
    } finally {
      setBusy(false);
    }
  }

  return (
    <AccountsView
      adapter={adapter}
      busy={busy}
      feedback={fb}
      onPrimaryAction={() => setAddOpen(true)}
      onSecondaryAction={(key) => {
        if (key === "import") void doImport();
        else if (key === "export") void doExport();
      }}
      onSwitch={(row) => void openSwitch(row.raw)}
      onOpenDetail={(row) => setDetailUid(row.id)}
      onRefreshToken={(row, h) => void doRefreshToken(row, h)}
      renderFeedback={() =>
        switchReport ? (
          switchReport.migration && (switchReport.migration.accountsMerged ?? 0) > 0 ? (
            <Notice tone="ok">
              <div className="flex flex-col gap-1">
                <span className="font-medium">
                  已切换到「{switchReport.name}」
                  {switchReport.launched ? "，WorkBuddy 已重新启动" : "，请手动启动 WorkBuddy"}
                </span>
                <span>
                  已把本机 {switchReport.migration.accountsMerged} 个账号的{" "}
                  {switchReport.migration.sessionsMoved} 条本地会话、{switchReport.migration.spacesMoved} 个空间合并到该账号
                  {switchReport.migration.dedupHidden > 0
                    ? `（其中 ${switchReport.migration.dedupHidden} 条较旧的重复副本已移入回收站，每组只保留最新一份，可随时恢复）`
                    : ""}
                  {switchReport.migration.spacesMerged
                    ? `；自动合并了 ${switchReport.migration.spacesMerged} 个同名重复空间`
                    : ""}
                  。整库与原登录态已自动备份。
                </span>
              </div>
            </Notice>
          ) : !switchReport.merged &&
            switchReport.stats &&
            switchReport.stats.sessions === 0 &&
            switchReport.stats.spaces === 0 ? (
            <Notice tone="warn">
              <div className="flex flex-col gap-1">
                <span className="font-medium">
                  已仅切换登录到「{switchReport.name}」
                  {switchReport.launched ? "，WorkBuddy 已重新启动" : "，请手动启动 WorkBuddy"}
                </span>
                <span>
                  本次关闭了数据合并，而该账号在本机还没有本地会话与空间数据
                  {switchReport.stats.cloudSessions > 0
                    ? `（仅有 ${switchReport.stats.cloudSessions} 条云端 / 体验会话）`
                    : ""}
                  ，原账号的数据仍在原账号名下。想带上数据可再次切换并保持合并开启。
                </span>
              </div>
            </Notice>
          ) : (
            <Notice tone="ok">
              已切换到「{switchReport.name}」
              {switchReport.launched ? "，WorkBuddy 已重新启动" : "，请手动启动 WorkBuddy"}
              {switchReport.stats
                ? `；该账号在本机现有 ${switchReport.stats.sessions} 条本地会话、${switchReport.stats.spaces} 个空间`
                : ""}
              {switchReport.merged ? "，原登录态与整库已自动备份。" : "。原登录态已自动备份。"}
            </Notice>
          )
        ) : null
      }
      renderExtra={() => (
        <>
          {/* 添加账号 */}
          <AddAccountDialog
            open={addOpen}
            onClose={() => setAddOpen(false)}
            payload={payload}
            onChanged={onChanged}
            onNotify={notify}
          />

          {/* 账号详情 */}
          <AccountDetailDialog
            account={detailAccount}
            onClose={() => setDetailUid(null)}
            onChanged={onChanged}
            onNotify={notify}
          />

          {/* 切换确认 */}
          <Modal
            open={!!pendingSwitch}
            onClose={() => {
              if (!busy) setPendingSwitch(null);
            }}
            title="切换账号"
            width={480}
            dismissible={!busy}
            footer={
              <>
                <Button variant="soft" onClick={() => setPendingSwitch(null)} disabled={busy}>
                  取消
                </Button>
                <Button onClick={() => pendingSwitch && void doSwitch(pendingSwitch, mergeData)} disabled={busy}>
                  {busy ? <Spinner size={14} /> : null}
                  {busy
                    ? mergeData
                      ? "正在合并并切换…"
                      : "正在切换…"
                    : mergeData
                    ? "确认合并并切换"
                    : "仅切换登录"}
                </Button>
              </>
            }
          >
            {pendingSwitch ? (
              <div className="flex flex-col gap-3">
                <div className="flex items-center gap-3">
                  <Avatar label={pendingSwitch.name} src={pendingSwitch.avatarUrl} size={40} />
                  <div className="min-w-0">
                    <div className="truncate text-[13.5px] font-medium">{pendingSwitch.name}</div>
                    <div className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                      {pendingSwitch.variant === "cn" ? "国内版" : "国际版"}
                      {pendingSwitch.email ? ` · ${pendingSwitch.email}` : ""}
                    </div>
                  </div>
                </div>

                {scopeLoading ? (
                  <p className="flex items-center gap-1.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
                    <Spinner size={12} />
                    正在统计本机各账号的数据…
                  </p>
                ) : scope ? (
                  <div
                    className="flex flex-col gap-1.5 rounded-xl border px-3 py-2.5"
                    style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                  >
                    <div className="flex items-center justify-between gap-2 text-[11px]">
                      <span style={{ color: "var(--muted)" }}>本机数据归属（同一数据库内按账号标记）</span>
                      {mergeData && scope.mergeAccounts > 0 ? (
                        <Badge tone="ok">将合并 {scope.mergeAccounts} 个账号</Badge>
                      ) : null}
                    </div>
                    {scope.accounts.map((a) => (
                      <div key={a.uid} className="flex items-center justify-between gap-2 text-[11.5px]">
                        <span className="flex min-w-0 items-center gap-1.5">
                          <span className="truncate" style={{ color: "var(--text)" }}>
                            {a.name}
                          </span>
                          {a.isTarget ? <Badge tone="accent">目标</Badge> : null}
                          {a.isCurrent ? (
                            <Badge tone="ok" dot>
                              当前登录
                            </Badge>
                          ) : null}
                          {!a.isTarget && mergeData ? (
                            <span style={{ color: "var(--muted)" }}>→ 并入</span>
                          ) : null}
                        </span>
                        <span className="shrink-0 tabular-nums" style={{ color: "var(--muted)" }}>
                          {a.localSessions} 会话 · {a.spaces} 空间
                        </span>
                      </div>
                    ))}
                    <div
                      className="mt-0.5 border-t pt-1.5 text-[11.5px] leading-relaxed"
                      style={{ borderColor: "var(--border)", color: "var(--muted)" }}
                    >
                      {mergeData && scope.mergeAccounts > 0
                        ? `合并后「${pendingSwitch.name}」将拥有 ${
                            scope.targetLocalSessions + scope.localSessions
                          } 条本地会话、${scope.targetSpaces + scope.spaces} 个空间`
                        : `该账号在本机现有 ${scope.targetLocalSessions} 条本地会话、${scope.targetSpaces} 个空间`}
                      {scope.cloudSessions + scope.targetCloudSessions > 0
                        ? `；另有 ${
                            scope.cloudSessions + scope.targetCloudSessions
                          } 条云端 / 体验会话归属在服务端，不会迁移`
                        : ""}
                    </div>
                  </div>
                ) : null}

                <div
                  className="flex items-start justify-between gap-3 rounded-xl border px-3 py-2.5"
                  style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                >
                  <div className="min-w-0">
                    <div className="text-[12.5px] font-medium">
                      同时合并本机数据到「{pendingSwitch.name}」
                    </div>
                    <div className="mt-0.5 text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
                      默认开启：把本机所有账号的本地会话与空间统一归到目标账号（重复会话自动去重、同名空间自动合并）。
                      关闭后只切换登录态，不改数据归属。
                    </div>
                  </div>
                  <Switch checked={mergeData} onChange={setMergeData} disabled={busy} />
                </div>

                {!mergeData && scope && scope.targetLocalSessions === 0 && scope.targetSpaces === 0 ? (
                  <Notice tone="warn">
                    「{pendingSwitch.name}」在本机没有本地数据，且已关闭合并：切换后打开 WorkBuddy 侧栏会是空的。
                  </Notice>
                ) : null}

                <Notice tone={mergeData ? "info" : "warn"}>
                  {mergeData
                    ? `切换会关闭并重启 WorkBuddy：先把本机所有账号的本地数据合并到「${pendingSwitch.name}」名下（只保留每个会话的最新副本，同名重复空间合而为一），再以该账号登录。执行前自动备份整库与原登录态。`
                    : `切换会关闭并重启 WorkBuddy，并以「${pendingSwitch.name}」登录。仅切换登录账号，不会改动会话数据的归属。`}
                </Notice>
              </div>
            ) : null}
          </Modal>
        </>
      )}
    />
  );
}
