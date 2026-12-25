import { useEffect, useMemo, useState } from "react";
import {
  api,
  type AccountsPayload,
  type MigrationPreview,
  type SwitchReport,
  type Variant,
} from "@/lib/api";
import { Avatar, Badge, Button, Card, Field, Notice, Spinner, StatTile, inputStyle } from "./ui";
import { ChevronDownIcon, ExternalIcon } from "./icons";

type Step = "pick" | "confirm" | "done";

const STEPS: { key: Step; label: string }[] = [
  { key: "pick", label: "选择目标" },
  { key: "confirm", label: "预检与确认" },
  { key: "done", label: "完成" },
];

function StepBar({ step }: { step: Step }) {
  const idx = STEPS.findIndex((s) => s.key === step);
  return (
    <div className="hidden shrink-0 items-center gap-1.5 whitespace-nowrap sm:flex">
      {STEPS.map((s, i) => {
        const done = i < idx;
        const active = i === idx;
        return (
          <div key={s.key} className="flex items-center gap-1.5">
            <span
              className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[10px] font-semibold"
              style={{
                background: done || active ? "var(--brand-grad)" : "var(--panel-2)",
                color: done || active ? "#fff" : "var(--muted)",
                border: done || active ? "none" : "1px solid var(--border)",
              }}
            >
              {done ? "✓" : i + 1}
            </span>
            <span className="whitespace-nowrap text-[11px]" style={{ color: active ? "var(--text)" : "var(--muted)" }}>
              {s.label}
            </span>
            {i < STEPS.length - 1 ? (
              <span className="mx-0.5 h-px w-4 shrink-0" style={{ background: "var(--border)" }} />
            ) : null}
          </div>
        );
      })}
    </div>
  );
}

export function MigratePanel({
  payload,
  onMigrated,
}: {
  payload: AccountsPayload;
  onMigrated: () => void;
}) {
  const currentCn = payload.currentUidCn;
  const currentAi = payload.currentUidAi;

  const [variant, setVariant] = useState<Variant>(currentCn ? "cn" : currentAi ? "ai" : "cn");
  const currentUid = variant === "cn" ? currentCn : currentAi;
  const currentAccount = payload.accounts.find((a) => a.uid === currentUid) || null;

  const candidates = useMemo(
    () => payload.accounts.filter((a) => a.variant === variant && a.uid !== currentUid),
    [payload.accounts, variant, currentUid]
  );

  const [targetUid, setTargetUid] = useState<string>("");
  const [step, setStep] = useState<Step>("pick");
  const [preview, setPreview] = useState<MigrationPreview | null>(null);
  const [confirmText, setConfirmText] = useState("");
  const [report, setReport] = useState<SwitchReport | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [backupOpen, setBackupOpen] = useState(false);

  const targetAccount = candidates.find((a) => a.uid === targetUid) || null;

  useEffect(() => {
    setTargetUid("");
    setStep("pick");
    setPreview(null);
    setReport(null);
    setError(null);
  }, [variant]);

  async function captureCurrent() {
    setBusy(true);
    setError(null);
    try {
      await api.captureCurrentAccount(variant);
      onMigrated();
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function doPreview() {
    if (!targetUid) {
      setError("请选择目标账号");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const p = await api.previewMigration(targetUid, variant);
      setPreview(p);
      setStep("confirm");
      setConfirmText("");
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function doRun() {
    if (!preview) return;
    setBusy(true);
    setError(null);
    try {
      if (targetAccount && !targetAccount.hasToken) {
        // 目标无凭据：只迁移数据，不切换登录
        const r = await api.runMigration(targetUid, variant, confirmText.trim());
        setReport({
          ok: true,
          mode: "migrate-and-switch",
          variant,
          targetUid,
          targetName: preview ? preview.targetName : targetUid,
          targetShort: preview ? preview.targetShort : "",
          sourceUid: r.sourceUid,
          appWasRunning: r.appWasRunning,
          launched: false,
          backup: r.backup,
          authBackup: null,
          migration: r,
        });
      } else {
        // 一键切换并迁移：迁移数据 + 写入目标登录态 + 重启 WorkBuddy
        const r = await api.migrateAndSwitch(targetUid, variant, confirmText.trim());
        setReport(r);
      }
      setStep("done");
      setBackupOpen(false);
      onMigrated();
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function openBackup() {
    if (!report) return;
    setError(null);
    try {
      await api.openBackupPath(report.backup);
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    }
  }

  const targetHasToken = targetAccount?.hasToken ?? false;
  const confirmOk = !!preview && confirmText.trim() === preview.sourceName;

  return (
    <Card className="flex flex-col gap-4">
      {/* 标题 + 步骤条 */}
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0">
          <h2 className="whitespace-nowrap text-[14px] font-semibold">一键切换并迁移</h2>
          <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
            把本机所有账号的本地会话数据统一合并到目标账号（自动去重、合并同名空间），随后切换到目标账号登录并重启 WorkBuddy。
          </p>
        </div>
        <StepBar step={step} />
      </div>

      {/* 来源账号 */}
      <div
        className="flex items-center gap-3 rounded-2xl border px-3.5 py-3"
        style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
      >
        <Avatar label={currentAccount?.name || "?"} active={!!currentAccount} size={38} />
        <div className="min-w-0 flex-1">
          <div className="text-[11px]" style={{ color: "var(--muted)" }}>
            来源账号（当前登录）
          </div>
          <div className="mt-0.5 truncate text-[13.5px] font-medium">
            {currentAccount
              ? currentAccount.name
              : currentUid
              ? "当前登录账号（尚未加入账号库）"
              : "未检测到登录状态"}
          </div>
        </div>
        <Badge tone={currentUid ? "ok" : "warn"} dot>
          {variant === "cn" ? "国内版" : "国际版"}
        </Badge>
      </div>

      {currentUid && !currentAccount ? (
        <Notice tone="warn">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span>当前登录的账号还没有保存到账号库，先把 ta 保存进来才能选择迁移目标。</span>
            <Button size="sm" onClick={() => void captureCurrent()} disabled={busy}>
              {busy ? <Spinner size={13} /> : null}
              捕获当前登录
            </Button>
          </div>
        </Notice>
      ) : null}

      {/* 档位 + 目标 */}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field label="档位">
          <select
            style={inputStyle}
            value={variant}
            onChange={(e) => setVariant(e.target.value as Variant)}
          >
            <option value="cn">国内版</option>
            <option value="ai">国际版</option>
          </select>
        </Field>

        <Field label="目标账号">
          <select style={inputStyle} value={targetUid} onChange={(e) => setTargetUid(e.target.value)}>
            <option value="">选择目标账号</option>
            {candidates.map((a) => (
              <option key={a.uid} value={a.uid}>
                {a.name}
                {a.hasToken ? "" : "（仅迁移数据，不含登录凭据）"}
              </option>
            ))}
          </select>
        </Field>
      </div>
      <p className="-mt-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
        合并完成后，本机各账号的本地会话数据都会归到目标账号名下，并登录到目标账号。
      </p>

      {candidates.length === 0 && (currentUid ? currentAccount : true) ? (
        <Notice tone="warn">
          这个档位下还没有其他账号可以作为目标。请先到「账号管理」添加或捕获另一个账号。
        </Notice>
      ) : null}

      {targetAccount && !targetHasToken ? (
        <Notice tone="warn">
          该目标账号未保存登录凭据，因此只能迁移数据，无法自动切换登录。之后可在目标账号登录后捕获当前登录，或导入含凭据的账号文件。
        </Notice>
      ) : null}

      {step === "pick" ? (
        <div className="flex flex-wrap items-center gap-2">
          <Button onClick={() => void doPreview()} disabled={busy || !targetUid || !currentAccount}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? "预检中…" : "预检迁移范围"}
          </Button>
          {!currentUid ? (
            <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              未检测到当前登录账号，请先登录 WorkBuddy
            </span>
          ) : !currentAccount ? (
            <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              请先捕获当前登录账号
            </span>
          ) : !targetUid ? (
            <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              请选择目标账号
            </span>
          ) : null}
        </div>
      ) : null}

      {/* 预检结果 */}
      {step !== "pick" && preview ? (
        <div className="flex flex-col gap-3">
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
            <StatTile label="当前账号会话" value={preview.sessions.localActive} />
            <StatTile label="将并入户数" value={preview.scope?.mergeAccounts ?? 0} />
            <StatTile label="合计并入会话" value={preview.scope?.localSessions ?? 0} />
            <StatTile label="目标已有会话" value={preview.sessions.targetLocalActive} />
          </div>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
            <StatTile label="空间分组" value={preview.spaces} />
            <StatTile label="目标已有空间" value={preview.scope?.targetSpaces ?? 0} />
            <StatTile label="关联记录" value={preview.edgeMappingRows} />
          </div>

          {preview.scope && preview.scope.mergeAccounts > 0 ? (
            <Notice tone="info">
              <div className="flex flex-col gap-1">
                <span className="font-medium">
                  本机还有 {preview.scope.mergeAccounts} 个账号的数据会一并合并到「{preview.targetName}」
                </span>
                <span>
                  {preview.scope.accounts
                    .filter((a) => !a.isTarget)
                    .map((a) => `${a.name}（${a.localSessions} 会话 · ${a.spaces} 空间）`)
                    .join("、")}
                  。合并后各账号名下的本地会话都会归到目标账号，侧栏变成一个完整的会话库。
                </span>
              </div>
            </Notice>
          ) : null}

          {preview.dedup.hideCount > 0 ? (
            <Notice tone="warn">
              <div className="flex flex-col gap-1">
                <span className="font-medium">
                  发现 {preview.dedup.groups} 组重复会话，将隐藏 {preview.dedup.hideCount} 条旧副本
                </span>
                <span>
                  同一段会话在多个账号下都有记录时，只保留最新的一份，其余 {preview.dedup.hideCount} 条会自动隐藏（可恢复）。
                  合并后大约可见 {preview.dedup.estimatedVisible} 条会话，避免列表里出现大量重复。
                </span>
              </div>
            </Notice>
          ) : (
            <Notice tone="info">未发现重复会话，合并后会话列表不会出现重复。</Notice>
          )}

          {preview.sessions.cloud > 0 ? (
            <Notice tone="warn">
              另有 {preview.sessions.cloud} 条云端会话归属在服务端，不会被迁移，会继续留在原账号。
            </Notice>
          ) : null}

          {preview.spaceMerge && preview.spaceMerge.mergedSpaces > 0 ? (
            <Notice tone="info">
              <div className="flex flex-col gap-1">
                <span className="font-medium">
                  发现 {preview.spaceMerge.mergedGroups} 组同名重复空间，将自动合并 {preview.spaceMerge.mergedSpaces} 个
                </span>
                <span>
                  迁移后同一账号下不会出现两个同名空间；重复空间里的会话与目录会并入保留的那个（优先保留会话更多、目录更完整的一项），
                  被合并的空壳会移入空间回收站，可在「空间管理」中恢复。
                </span>
              </div>
            </Notice>
          ) : null}
        </div>
      ) : null}

      {/* 确认 */}
      {step === "confirm" && preview ? (
        <div className="flex flex-col gap-3">
          <Notice tone="danger">
            <div className="flex flex-col gap-1">
              <span className="font-semibold">
                此操作会关闭 WorkBuddy、改写本地数据并切换登录账号，执行前会自动备份原数据。
              </span>
              <span>
                {(preview.scope?.mergeAccounts ?? 0) > 0
                  ? `本机 ${preview.scope?.mergeAccounts} 个账号的 ${
                      preview.scope?.localSessions ?? 0
                    } 条本地会话与 ${preview.spaces} 个空间分组将统一合并到「${preview.targetName}」。`
                  : `本机其余账号没有可合并的本地数据，仅对「${preview.targetName}」自身的数据做去重与重复空间整理。`}
                {preview.dedup.hideCount > 0
                  ? `其中 ${preview.dedup.hideCount} 条重复副本会被隐藏。`
                  : ""}
                {preview.spaceMerge && preview.spaceMerge.mergedSpaces > 0
                  ? `合并时还会自动归并 ${preview.spaceMerge.mergedSpaces} 个同名重复空间。`
                  : ""}
                {targetAccount && !targetHasToken
                  ? "目标账号没有登录凭据，本次只迁移数据，不会切换登录。"
                  : "随后自动切换到目标账号登录并重启 WorkBuddy。"}
              </span>
            </div>
          </Notice>
          <Field
            label={`输入当前账号名称「${preview.sourceName}」以确认`}
            hint="防止选错账号，请输入上方显示的名称"
          >
            <input
              style={inputStyle}
              value={confirmText}
              onChange={(e) => setConfirmText(e.target.value)}
              placeholder={preview.sourceName}
              autoComplete="off"
            />
          </Field>
          <div className="flex flex-wrap gap-2">
            <Button variant="danger" onClick={() => void doRun()} disabled={busy || !confirmOk}>
              {busy ? <Spinner size={14} /> : null}
              {busy
                ? "处理中…"
                : targetAccount && !targetHasToken
                ? "确认迁移（不切换登录）"
                : "确认切换并迁移"}
            </Button>
            <Button variant="ghost" onClick={() => setStep("pick")} disabled={busy}>
              返回
            </Button>
          </div>
        </div>
      ) : null}

      {/* 完成 */}
      {step === "done" && report ? (
        <div className="flex flex-col gap-3">
          <Notice tone="ok">
            已完成{report.migration ? "迁移并" : ""}切换到「{report.targetName}」
            {report.launched ? "，WorkBuddy 已重新启动" : "，请手动启动 WorkBuddy"}
          </Notice>
          {report.migration ? (
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
              <StatTile label="合并账号" value={report.migration.accountsMerged ?? 0} />
              <StatTile label="已迁移会话" value={report.migration.sessionsMoved} />
              <StatTile label="隐藏重复副本" value={report.migration.dedupHidden} />
              <StatTile label="已迁移空间" value={report.migration.spacesMoved} />
              <StatTile label="关联记录更新" value={report.migration.edgeMappingMoved} />
              {report.migration.spacesMerged ? (
                <StatTile label="合并重复空间" value={report.migration.spacesMerged} />
              ) : null}
            </div>
          ) : null}
          <div
            className="rounded-xl border px-3.5 py-3"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="text-[12px]">
                <span className="font-medium">已自动备份</span>
                <span className="ml-1.5" style={{ color: "var(--muted)" }}>
                  如果出现异常，可从备份恢复
                </span>
              </div>
              <div className="flex gap-2">
                <Button size="sm" variant="soft" onClick={() => void openBackup()}>
                  <ExternalIcon size={13} />
                  打开备份目录
                </Button>
              </div>
            </div>
            <button
              type="button"
              className="mt-2 inline-flex items-center gap-1 text-[11px]"
              style={{ color: "var(--muted)" }}
              onClick={() => setBackupOpen((v) => !v)}
            >
              <span className={backupOpen ? "rotate-180 transition-transform" : "transition-transform"}>
                <ChevronDownIcon size={13} />
              </span>
              {backupOpen ? "收起备份位置" : "查看备份位置"}
            </button>
            {backupOpen ? (
              <div className="mt-1.5 break-all font-mono text-[10.5px]" style={{ color: "var(--muted)" }}>
                {report.backup}
              </div>
            ) : null}
          </div>
          <div className="flex">
            <Button variant="soft" size="sm" onClick={() => setStep("pick")}>
              再操作一次
            </Button>
          </div>
        </div>
      ) : null}

      {error ? <Notice tone="danger">{error}</Notice> : null}
    </Card>
  );
}
