import { useEffect, useMemo, useState } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import { api, type AccountsPayload, type AccountDataStats, type AccountItem, type MergeScope } from "@/lib/api";
import { Avatar, Badge, Button, Card, Modal, Notice, Spinner, Switch } from "./ui";
import { MoreIcon, PlusIcon } from "./icons";
import { AddAccountDialog } from "./AddAccountDialog";
import { AccountDetailDialog } from "./AccountDetailDialog";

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
    migration?: import("@/lib/api").MigrationReport;
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);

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
    if (kind === "ok") {
      setHint(text);
      setError(null);
    } else {
      setError(text);
      setHint(null);
    }
  }

  function fail(e: unknown) {
    notify("danger", typeof e === "string" ? e : String(e));
  }

  const detailAccount = useMemo(
    () => payload.accounts.find((a) => a.uid === detailUid) || null,
    [payload.accounts, detailUid]
  );

  const currentMissing = useMemo(() => {
    const uids = new Set(payload.accounts.map((a) => a.uid));
    return (
      (!!payload.currentUidCn && !uids.has(payload.currentUidCn)) ||
      (!!payload.currentUidAi && !uids.has(payload.currentUidAi))
    );
  }, [payload]);

  const cnCurrent = payload.accounts.find((a) => a.uid === payload.currentUidCn);
  const aiCurrent = payload.accounts.find((a) => a.uid === payload.currentUidAi);

  async function doImport() {
    setError(null);
    setHint(null);
    let path: string | null;
    try {
      const picked = await open({ multiple: false, directory: false, filters: JSON_FILTER });
      path = typeof picked === "string" ? picked : null;
    } catch (e) {
      fail(`打开文件选择框失败：${e}`);
      return;
    }
    if (!path) return;
    setBusy(true);
    try {
      const res = await api.importAccounts(path);
      onChanged(res.payload);
      notify(
        "ok",
        `已导入 ${res.imported} 个账号` + (res.skipped ? `，跳过 ${res.skipped} 个（已存在或信息不完整）` : "")
      );
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doExport() {
    setError(null);
    setHint(null);
    if (payload.accounts.length === 0) {
      notify("danger", "账号库是空的，没有可导出的账号");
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
      fail(`打开保存框失败：${e}`);
      return;
    }
    if (!path) return;
    setBusy(true);
    try {
      const n = await api.exportAccounts(path);
      notify("ok", `已导出 ${n} 个账号（文件包含登录凭据，请妥善保管，勿分享给他人）`);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doSwitch(acc: AccountItem, merge: boolean) {
    setBusy(true);
    setError(null);
    setHint(null);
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
      fail(e);
      setPendingSwitch(null);
    } finally {
      setBusy(false);
    }
  }

  const total = payload.accounts.length;

  return (
    <>
      <Card className="flex flex-col gap-4">
        {/* 标题 + 操作 */}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <h2 className="text-[14px] font-semibold">我的账号</h2>
            <Badge tone="neutral">{total} 个</Badge>
            <span className="hidden text-[11.5px] sm:inline" style={{ color: "var(--muted)" }}>
              · 凭据仅保存在本机，不会上传
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button onClick={() => setAddOpen(true)} disabled={busy}>
              <PlusIcon size={15} />
              添加账号
            </Button>
            <Button variant="soft" size="sm" onClick={() => void doImport()} disabled={busy}>
              导入
            </Button>
            <Button variant="soft" size="sm" onClick={() => void doExport()} disabled={busy}>
              导出
            </Button>
          </div>
        </div>

        {/* 当前登录概览 */}
        {(cnCurrent || aiCurrent) && (
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
            <span className="inline-flex items-center gap-1.5">
              国内版当前登录：
              <span style={{ color: "var(--text)" }}>{cnCurrent ? cnCurrent.name : "未在账号库"}</span>
            </span>
            <span className="inline-flex items-center gap-1.5">
              国际版当前登录：
              <span style={{ color: "var(--text)" }}>{aiCurrent ? aiCurrent.name : "未在账号库"}</span>
            </span>
          </div>
        )}

        {currentMissing ? (
          <Notice tone="info">
            检测到本机有已登录的 WorkBuddy 账号尚未加入账号库。点击「添加账号 → 捕获当前登录」即可保存，随后可一键切换。
          </Notice>
        ) : null}

        {/* 账号列表 */}
        {total === 0 ? (
          <div
            className="flex flex-col items-center gap-2 rounded-2xl border border-dashed px-4 py-10 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <div
              className="flex h-12 w-12 items-center justify-center rounded-2xl text-white"
              style={{ background: "var(--brand-grad)", opacity: 0.9 }}
            >
              <PlusIcon size={22} />
            </div>
            <p className="mt-1 text-[13.5px] font-medium">还没有添加账号</p>
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              扫码登录添加账号，或捕获本机已登录的 WorkBuddy 账号，之后即可一键切换
            </p>
            <div className="mt-2 flex gap-2">
              <Button size="sm" onClick={() => setAddOpen(true)}>
                添加账号
              </Button>
              <Button size="sm" variant="soft" onClick={() => void doImport()} disabled={busy}>
                导入账号文件
              </Button>
            </div>
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            {payload.accounts.map((a) => {
              const sourceLabel =
                a.source === "oauth"
                  ? "OAuth 登录添加"
                  : a.hasToken
                  ? "已保存登录凭据"
                  : "仅作迁移目标";
              const rawSubtitle = a.email || a.phone || "";
              // 手机号脱敏后常与展示名相同，避免重复显示同一串字符
              const subtitle = rawSubtitle && rawSubtitle !== a.name ? rawSubtitle : sourceLabel;
              return (
                <div
                  key={a.uid}
                  className="flex items-center gap-3 rounded-2xl border px-3.5 py-3 transition-all"
                  style={{
                    borderColor: a.isCurrent ? "var(--brand-border)" : "var(--border)",
                    background: a.isCurrent ? "var(--brand-soft)" : "var(--panel-2)",
                  }}
                >
                  <button
                    type="button"
                    className="flex min-w-0 flex-1 items-center gap-3 text-left"
                    onClick={() => setDetailUid(a.uid)}
                    title="查看账号详情"
                  >
                    <Avatar label={a.name} src={a.avatarUrl} size={38} active={a.isCurrent} />
                    <span className="min-w-0 flex-1">
                      <span className="flex flex-wrap items-center gap-1.5">
                        <span className="truncate text-[13.5px] font-medium">{a.name}</span>
                        <Badge tone={a.variant === "cn" ? "neutral" : "accent"}>
                          {a.variant === "cn" ? "国内版" : "国际版"}
                        </Badge>
                        {a.isCurrent ? (
                          <Badge tone="ok" dot>
                            当前登录
                          </Badge>
                        ) : null}
                        {!a.hasToken ? <Badge tone="warn">仅迁移</Badge> : null}
                      </span>
                      <span
                        className="mt-1 flex items-center gap-1.5 truncate text-[11.5px]"
                        style={{ color: "var(--muted)" }}
                      >
                        <span className="truncate">{subtitle}</span>
                        {a.note ? <span className="shrink-0 truncate">· {a.note}</span> : null}
                      </span>
                    </span>
                  </button>

                  <div className="flex shrink-0 items-center gap-1">
                    {a.isCurrent ? null : a.hasToken ? (
                      <Button size="sm" variant="soft" onClick={() => openSwitch(a)} disabled={busy}>
                        切换
                      </Button>
                    ) : null}
                    <button
                      type="button"
                      className="flex h-8 w-8 items-center justify-center rounded-lg transition-colors hover:bg-[var(--panel)]"
                      style={{ color: "var(--muted)" }}
                      title="账号详情"
                      onClick={() => setDetailUid(a.uid)}
                    >
                      <MoreIcon size={17} />
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {switchReport ? (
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
        ) : null}
        {error ? <Notice tone="danger">{error}</Notice> : null}
        {hint ? <Notice tone="ok">{hint}</Notice> : null}
      </Card>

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
  );
}
