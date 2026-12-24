import { useEffect, useMemo, useState } from "react";
import {
  api,
  type AccountsPayload,
  type MigrationPreview,
  type SwitchReport,
  type Variant,
} from "@/lib/api";
import { Avatar, Badge, Button, Card, Field, Notice, StatTile, inputStyle } from "./ui";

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

  const targetAccount = candidates.find((a) => a.uid === targetUid) || null;

  useEffect(() => {
    setTargetUid("");
    setStep("pick");
    setPreview(null);
    setReport(null);
    setError(null);
  }, [variant]);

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
      onMigrated();
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card className="flex flex-col gap-4">
      {/* 标题 + 步骤条 */}
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0">
          <h2 className="text-[15px] font-semibold">一键切换并迁移</h2>
          <p className="mt-1 text-[12px]" style={{ color: "var(--muted)" }}>
            把当前登录账号的本地会话「搬家」给目标账号（含按组去重），随后直接切换登录到目标账号并重启 WorkBuddy。
          </p>
        </div>
        <StepBar step={step} />
      </div>

      {/* 来源账号 */}
      <div
        className="flex items-center gap-3 rounded-xl border px-3 py-2.5"
        style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
      >
        <Avatar
          label={currentAccount?.name ?? (currentUid ? currentUid.slice(0, 1) : "?")}
          active={!!currentUid}
        />
        <div className="min-w-0 flex-1">
          <div className="text-[10.5px] tracking-wide" style={{ color: "var(--muted)" }}>
            来源账号（当前登录）
          </div>
          <div className="mt-0.5 truncate text-[13px] font-medium">
            {currentAccount?.name ?? (currentUid ? `${currentUid.slice(0, 8)}…` : "未检测到登录态")}
          </div>
          {currentUid ? (
            <div className="mt-0.5 truncate font-mono text-[10.5px]" style={{ color: "var(--muted)" }}>
              {currentUid}
            </div>
          ) : null}
        </div>
        <Badge tone={currentUid ? "ok" : "warn"} dot>
          {variant === "cn" ? "国内版" : "国际版"}
        </Badge>
      </div>

      {/* 档位 + 目标 */}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field label="档位">
          <select
            style={inputStyle}
            value={variant}
            onChange={(e) => setVariant(e.target.value as Variant)}
          >
            <option value="cn">国内版（~/.workbuddy）</option>
            <option value="ai">国际版（~/.workbuddy-ai）</option>
          </select>
        </Field>

        <Field label="目标账号">
          <select style={inputStyle} value={targetUid} onChange={(e) => setTargetUid(e.target.value)}>
            <option value="">— 选择目标账号 —</option>
            {candidates.map((a) => (
              <option key={a.uid} value={a.uid}>
                {a.name}（{a.shortUid}…）{a.hasToken ? "" : " · 无凭据(仅能迁移)"}
              </option>
            ))}
          </select>
        </Field>
      </div>
      <p className="-mt-1 text-[11px]" style={{ color: "var(--muted)" }}>
        迁移后这些数据将归到目标账号名下，并切换登录到该账号。
      </p>

      {candidates.length === 0 ? (
        <Notice tone="warn">
          该档位下没有可选目标账号。请先在上方「账号库」捕获或加入至少两个账号。
        </Notice>
      ) : null}

      {targetAccount && !targetAccount.hasToken ? (
        <Notice tone="warn">
          该目标账号未保存凭据，只能迁移数据、无法自动切换登录。请在切换前先登录该账号并点「捕获当前登录」，或导入含凭据的账号文件。
        </Notice>
      ) : null}

      {step === "pick" ? (
        <div className="flex flex-wrap items-center gap-2">
          <Button onClick={doPreview} disabled={busy || !targetUid || !currentUid}>
            {busy ? "预检中…" : "预检迁移范围"}
          </Button>
          {!currentUid ? (
            <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              未检测到当前登录态，请先登录 WorkBuddy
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
            <StatTile label="来源本地会话" value={preview.sessions.localActive} />
            <StatTile label="目标已有会话" value={preview.sessions.targetLocalActive} />
            <StatTile label="空间分组" value={preview.spaces} />
            <StatTile label="映射库记录" value={preview.edgeMappingRows} />
          </div>

          {preview.dedup.hideCount > 0 ? (
            <Notice tone="warn">
              <div className="flex flex-col gap-1">
                <span className="font-medium">
                  检测到 {preview.dedup.groups} 组重复会话，将隐藏 {preview.dedup.hideCount} 条旧副本
                </span>
                <span>
                  合并后 {preview.dedup.unionActive} 条会话中，有 {preview.dedup.hideCount} 条是同一逻辑会话的旧副本。
                  将按关联组只保留最新一份，隐藏其余 {preview.dedup.hideCount} 条（可恢复），最终约{" "}
                  {preview.dedup.estimatedVisible} 条可见，避免侧栏大量同名重复。
                </span>
              </div>
            </Notice>
          ) : (
            <Notice tone="info">未检测到重复会话，迁移后会话数不会额外膨胀。</Notice>
          )}

          {preview.sessions.cloud > 0 ? (
            <Notice tone="warn">
              另有 {preview.sessions.cloud} 条云端会话（transport=cloud）归属在服务端，不会被迁移，会原地保留在来源账号。
            </Notice>
          ) : null}
          {preview.linkMembers > 0 ? (
            <Notice tone="info">
              该账号在关联组中有 {preview.linkMembers} 个成员记录，迁移后会一并处理（避免悬空）。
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
                此操作会关闭 WorkBuddy、改写数据库并切换登录账号，无法一键撤回（会自动做整库 + 登录态备份）。
              </span>
              <span>
                来源账号 {preview.sourceShort}… 的 {preview.sessions.localActive} 条本地会话与 {preview.spaces}{" "}
                个空间分组将归到 {preview.targetName}。
                {preview.dedup.hideCount > 0
                  ? `其中 ${preview.dedup.hideCount} 条重复副本会被隐藏（同组保留最新版，可恢复）。`
                  : ""}
                {targetAccount && !targetAccount.hasToken
                  ? "（目标账号无凭据：本次只迁移数据、不会切换登录。）"
                  : "随后自动切换到目标账号登录并重启 WorkBuddy。"}
              </span>
            </div>
          </Notice>
          <Field label={`输入来源账号 uid 前 8 位以确认：${preview.sourceShort}`} hint="防止选错账号">
            <input
              style={inputStyle}
              value={confirmText}
              onChange={(e) => setConfirmText(e.target.value)}
              placeholder={preview.sourceShort}
            />
          </Field>
          <div className="flex flex-wrap gap-2">
            <Button
              variant="danger"
              onClick={doRun}
              disabled={busy || confirmText.trim() !== preview.sourceShort}
            >
              {busy
                ? "处理中…"
                : targetAccount && !targetAccount.hasToken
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
            已迁移并切换到「{report.targetName}」
            {report.launched ? "，WorkBuddy 已重启" : "（请手动启动 WorkBuddy）"}
          </Notice>
          {report.migration ? (
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
              <StatTile label="已迁移会话" value={report.migration.sessionsMoved} />
              <StatTile label="隐藏重复副本" value={report.migration.dedupHidden} />
              <StatTile label="已迁移空间" value={report.migration.spacesMoved} />
              <StatTile label="映射库更新" value={report.migration.edgeMappingMoved} />
            </div>
          ) : (
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              本次未迁移数据（目标账号无凭据，已仅切换登录或跳过迁移）。
            </p>
          )}
          <div
            className="rounded-xl border px-3 py-2.5"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            <div className="text-[11px]" style={{ color: "var(--muted)" }}>
              备份位置（整库 + 登录态 + 报告）
            </div>
            <div className="mt-1 break-all font-mono text-[11px]">{report.backup}</div>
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
