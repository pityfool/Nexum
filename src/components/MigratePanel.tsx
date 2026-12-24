import { useEffect, useMemo, useState } from "react";
import {
  api,
  type AccountsPayload,
  type MigrationPreview,
  type SwitchReport,
  type Variant,
} from "@/lib/api";
import { Badge, Button, Card, Field, inputStyle } from "./ui";

type Step = "pick" | "confirm" | "done";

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
      <div>
        <h2 className="text-[15px] font-medium">一键切换并迁移</h2>
        <p className="mt-0.5 text-[12px]" style={{ color: "var(--muted)" }}>
          把当前登录账号的本地会话「搬家」给目标账号（含按组去重），随后直接切换登录到目标账号并重启 WorkBuddy。
        </p>
      </div>

      <div className="rounded-lg border p-3" style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}>
        <div className="flex items-center gap-2 text-[13px]">
          <span style={{ color: "var(--muted)" }}>来源（当前登录）</span>
          <span className="font-medium">
            {currentUid ? currentUid.slice(0, 8) + "…" : "未检测到登录态"}
          </span>
        </div>
      </div>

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

      <Field label="目标账号" hint="迁移后这些数据将归到该账号名下，并切换登录到该账号">
        <select style={inputStyle} value={targetUid} onChange={(e) => setTargetUid(e.target.value)}>
          <option value="">— 选择目标账号 —</option>
          {candidates.map((a) => (
            <option key={a.uid} value={a.uid}>
              {a.name}（{a.shortUid}…）{a.hasToken ? "" : " · 无凭据(仅能迁移)"}
            </option>
          ))}
        </select>
      </Field>

      {candidates.length === 0 ? (
        <p className="text-[12px]" style={{ color: "var(--warn)" }}>
          该档位下没有可选目标账号。请先在上方「账号库」捕获或加入至少两个账号。
        </p>
      ) : null}

      {targetAccount && !targetAccount.hasToken ? (
        <p className="text-[12px]" style={{ color: "var(--warn)" }}>
          该目标账号未保存凭据，只能迁移数据、无法自动切换登录。请在切换前先登录该账号并点「捕获当前登录」，或导入含凭据的账号文件。
        </p>
      ) : null}

      {step === "pick" ? (
        <Button onClick={doPreview} disabled={busy || !targetUid || !currentUid}>
          {busy ? "预检中…" : "预检迁移范围"}
        </Button>
      ) : null}

      {step !== "pick" && preview ? (
        <div className="flex flex-col gap-3">
          <div
            className="grid grid-cols-2 gap-2 rounded-lg border p-3 sm:grid-cols-4"
            style={{ borderColor: "var(--border)" }}
          >
            <Stat label="来源本地会话" value={preview.sessions.localActive} />
            <Stat label="目标已有会话" value={preview.sessions.targetLocalActive} />
            <Stat label="空间分组" value={preview.spaces} />
            <Stat label="映射库记录" value={preview.edgeMappingRows} />
          </div>

          {preview.dedup.hideCount > 0 ? (
            <div
              className="flex flex-col gap-2 rounded-lg border p-3"
              style={{ borderColor: "var(--warn)", background: "var(--warn-soft)" }}
            >
              <div className="flex items-center gap-2 text-[13px] font-medium" style={{ color: "var(--warn)" }}>
                <Badge tone="warn">去重</Badge>
                检测到 {preview.dedup.groups} 组重复会话
              </div>
              <div className="text-[12.5px]" style={{ color: "var(--warn)" }}>
                合并后 {preview.dedup.unionActive} 条会话中，有 {preview.dedup.hideCount} 条是同一逻辑会话的旧副本。
                将按关联组只保留最新一份，隐藏其余 {preview.dedup.hideCount} 条（可恢复），
                最终约 {preview.dedup.estimatedVisible} 条可见，避免侧栏大量同名重复。
              </div>
            </div>
          ) : (
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              未检测到重复会话，迁移后会话数不会额外膨胀。
            </p>
          )}

          {preview.sessions.cloud > 0 ? (
            <p className="text-[12px]" style={{ color: "var(--warn)" }}>
              另有 {preview.sessions.cloud} 条云端会话（transport=cloud）归属在服务端，
              不会被迁移，会原地保留在来源账号。
            </p>
          ) : null}
          {preview.linkMembers > 0 ? (
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              该账号在关联组中有 {preview.linkMembers} 个成员记录，迁移后会一并处理（避免悬空）。
            </p>
          ) : null}
        </div>
      ) : null}

      {step === "confirm" && preview ? (
        <div className="flex flex-col gap-3">
          <div
            className="rounded-lg border p-3 text-[12.5px] leading-relaxed"
            style={{ borderColor: "var(--danger)", background: "var(--danger-soft)", color: "var(--danger)" }}
          >
            <strong>此操作会关闭 WorkBuddy、改写数据库并切换登录账号，无法一键撤回（但会自动整库+登录态备份）。</strong>
            <br />
            来源账号 {preview.sourceShort}… 的 {preview.sessions.localActive} 条本地会话与{" "}
            {preview.spaces} 个空间分组将归到 {preview.targetName}。
            {preview.dedup.hideCount > 0
              ? `其中 ${preview.dedup.hideCount} 条重复副本会被隐藏（同组保留最新版，可恢复）。`
              : ""}
            {targetAccount && !targetAccount.hasToken
              ? "（目标账号无凭据：本次只迁移数据、不会切换登录。）"
              : "随后自动切换到目标账号登录并重启 WorkBuddy。"}
          </div>
          <Field
            label={`输入来源账号 uid 前 8 位以确认：${preview.sourceShort}`}
            hint="防止选错账号"
          >
            <input
              style={inputStyle}
              value={confirmText}
              onChange={(e) => setConfirmText(e.target.value)}
              placeholder={preview.sourceShort}
            />
          </Field>
          <div className="flex gap-2">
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

      {step === "done" && report ? (
        <div className="flex flex-col gap-3">
          <div
            className="flex items-center gap-2 rounded-lg p-3 text-[13px]"
            style={{ background: "var(--ok-soft)", color: "var(--ok)" }}
          >
            <Badge tone="ok">完成</Badge>
            <span>
              已迁移并切换到「{report.targetName}」
              {report.launched ? "，WorkBuddy 已重启" : "（请手动启动 WorkBuddy）"}
            </span>
          </div>
          {report.migration ? (
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
              <Stat label="已迁移会话" value={report.migration.sessionsMoved} />
              <Stat label="隐藏重复副本" value={report.migration.dedupHidden} />
              <Stat label="已迁移空间" value={report.migration.spacesMoved} />
              <Stat label="映射库更新" value={report.migration.edgeMappingMoved} />
            </div>
          ) : (
            <p className="text-[12.5px]" style={{ color: "var(--muted)" }}>
              本次未迁移数据（目标账号无凭据，已仅切换登录或跳过迁移）。
            </p>
          )}
          <div className="rounded-lg border p-3 text-[12px]" style={{ borderColor: "var(--border)" }}>
            <div style={{ color: "var(--muted)" }}>备份位置（整库 + 登录态 + 报告）</div>
            <div className="mt-1 break-all font-mono text-[11.5px]">{report.backup}</div>
          </div>
          <Button variant="soft" onClick={() => setStep("pick")}>
            再操作一次
          </Button>
        </div>
      ) : null}

      {error ? (
        <p className="whitespace-pre-wrap text-[12px]" style={{ color: "var(--danger)" }}>
          {error}
        </p>
      ) : null}
    </Card>
  );
}

function Stat({ label, value }: { label: string; value: number }) {
  return (
    <div className="flex flex-col items-center rounded-lg px-2 py-2" style={{ background: "var(--panel-2)" }}>
      <span className="text-[18px] font-semibold tabular-nums">{value}</span>
      <span className="mt-0.5 text-[11px]" style={{ color: "var(--muted)" }}>
        {label}
      </span>
    </div>
  );
}
