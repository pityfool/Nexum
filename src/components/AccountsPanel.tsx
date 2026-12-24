import { useState } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import { api, type AccountsPayload, type AccountItem, type SwitchReport, type Variant } from "@/lib/api";
import { Badge, Button, Card, Field, inputStyle } from "./ui";

const JSON_FILTER = [{ name: "账号文件", extensions: ["json"] }];

function todayStamp() {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

export function AccountsPanel({
  payload,
  onChanged,
}: {
  payload: AccountsPayload;
  onChanged: (next: AccountsPayload) => void;
}) {
  const [uid, setUid] = useState("");
  const [name, setName] = useState("");
  const [variant, setVariant] = useState<Variant>("cn");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [pendingSwitch, setPendingSwitch] = useState<AccountItem | null>(null);
  const [switchReport, setSwitchReport] = useState<SwitchReport | null>(null);

  function fail(e: unknown) {
    setError(typeof e === "string" ? e : String(e));
  }

  async function guard(fn: () => Promise<AccountsPayload>) {
    setBusy(true);
    setError(null);
    setHint(null);
    try {
      const next = await fn();
      onChanged(next);
      return true;
    } catch (e) {
      fail(e);
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function captureCurrent(v: Variant) {
    const ok = await guard(() => api.captureCurrentAccount(v));
    if (ok) setHint(`已捕获 ${v === "cn" ? "国内版" : "国际版"} 当前登录账号（含凭据，可切换）`);
  }

  async function addManual() {
    if (!uid.trim()) {
      setError("请填写 uid");
      return;
    }
    const ok = await guard(() => api.addAccount(uid.trim(), name, variant, note));
    if (ok) {
      setUid("");
      setName("");
      setNote("");
      setHint("账号已加入（手动添加不含凭据，仅可作迁移目标，不能切换）");
    }
  }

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
      setHint(
        `已导入 ${res.imported} 个账号` + (res.skipped ? `，跳过 ${res.skipped} 个（重复或缺少 uid）` : "")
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
      setError("账号库是空的，没有可导出的账号");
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
      setHint(`已导出 ${n} 个账号到 ${path}（含凭据，请妥善保管）`);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doSwitch(acc: AccountItem) {
    setPendingSwitch(null);
    setSwitchReport(null);
    setBusy(true);
    setError(null);
    setHint(null);
    try {
      const r = await api.switchAccount(acc.uid, acc.variant);
      setSwitchReport(r);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  const hasCurrent = !!payload.currentUidCn || !!payload.currentUidAi;

  return (
    <Card className="flex flex-col gap-4">
      <div className="flex items-center justify-between">
        <div>
          <h2 className="text-[15px] font-medium">账号库</h2>
          <p className="mt-0.5 text-[12px]" style={{ color: "var(--muted)" }}>
            本机保存凭据以支持一键切换（不上传、不联网）；请勿分享账号文件
          </p>
        </div>
        <Badge tone="neutral">{payload.accounts.length} 个</Badge>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <Button variant="primary" onClick={() => captureCurrent("cn")} disabled={busy || !payload.currentUidCn}>
          捕获当前国内版登录
        </Button>
        <Button variant="primary" onClick={() => captureCurrent("ai")} disabled={busy || !payload.currentUidAi}>
          捕获当前国际版登录
        </Button>
        <span className="mx-1 h-5 w-px" style={{ background: "var(--border)" }} />
        <Button variant="soft" onClick={doImport} disabled={busy}>
          导入账号文件
        </Button>
        <Button variant="soft" onClick={doExport} disabled={busy}>
          导出账号文件
        </Button>
      </div>

      <p className="text-[11.5px]" style={{ color: "var(--muted)" }}>
        Nexum 账号文件为同构 JSON 数组（含凭据），可直接互导备份。本工具运行时不上传、不联网。
        账号库文件：{payload.accountsFile}
      </p>

      {!hasCurrent ? (
        <p className="text-[12px]" style={{ color: "var(--warn)" }}>
          未检测到 WorkBuddy 登录态。请先登录 WorkBuddy 后点「捕获当前登录」，或导入/手动添加 uid。
        </p>
      ) : null}

      <div
        className="flex max-h-[320px] flex-col gap-2 overflow-auto rounded-lg border p-2"
        style={{ borderColor: "var(--border)" }}
      >
        {payload.accounts.length === 0 ? (
          <p className="p-3 text-center text-[13px]" style={{ color: "var(--muted)" }}>
            账号库还是空的，捕获当前登录或导入一份账号文件
          </p>
        ) : (
          payload.accounts.map((a) => {
            const switching = pendingSwitch?.uid === a.uid;
            return (
              <div key={a.uid} className="rounded-lg px-3 py-2" style={{ background: "var(--panel-2)" }}>
                <div className="flex items-center justify-between gap-2">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="truncate text-[13px] font-medium">{a.name}</span>
                      <Badge tone={a.variant === "cn" ? "neutral" : "accent"}>
                        {a.variant === "cn" ? "国内" : "国际"}
                      </Badge>
                      {a.isCurrent ? <Badge tone="ok">当前登录</Badge> : null}
                      {!a.hasToken ? <Badge tone="warn">无凭据</Badge> : null}
                    </div>
                    <div className="mt-0.5 truncate text-[11px]" style={{ color: "var(--muted)" }}>
                      {a.uid}
                      {a.note ? ` · ${a.note}` : ""}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-3">
                    {!a.isCurrent && a.hasToken ? (
                      <button
                        className="text-[12px] font-medium"
                        style={{ color: "var(--accent)" }}
                        disabled={busy}
                        onClick={() => setPendingSwitch(a)}
                      >
                        切换到此账号
                      </button>
                    ) : null}
                    <button
                      className="text-[12px]"
                      style={{ color: "var(--danger)" }}
                      disabled={busy}
                      onClick={() => guard(() => api.removeAccount(a.uid))}
                    >
                      移除
                    </button>
                  </div>
                </div>

                {switching ? (
                  <div
                    className="mt-2 flex flex-col gap-2 rounded-lg border p-2.5"
                    style={{ borderColor: "var(--warn)", background: "var(--warn-soft)" }}
                  >
                    <span className="text-[12px]" style={{ color: "var(--warn)" }}>
                      切换会关闭并重启 WorkBuddy，并以「{a.name}」身份登录。仅切换登录，不动数据归属（迁移请用下方「切换并迁移」）。
                    </span>
                    <div className="flex gap-2">
                      <Button variant="primary" onClick={() => doSwitch(a)} disabled={busy}>
                        {busy ? "切换中…" : "确认切换"}
                      </Button>
                      <Button variant="ghost" onClick={() => setPendingSwitch(null)} disabled={busy}>
                        取消
                      </Button>
                    </div>
                  </div>
                ) : null}
              </div>
            );
          })
        )}
      </div>

      {switchReport ? (
        <div
          className="flex flex-col gap-1 rounded-lg p-3 text-[12.5px]"
          style={{ background: "var(--ok-soft)", color: "var(--ok)" }}
        >
          <div className="flex items-center gap-2">
            <Badge tone="ok">切换成功</Badge>
            <span>
              已切换到「{switchReport.targetName}」
              {switchReport.launched ? "，WorkBuddy 已重启" : "（请手动启动 WorkBuddy）"}
            </span>
          </div>
          <span className="break-all text-[11px]" style={{ color: "var(--muted)" }}>
            认证文件备份：{switchReport.authBackup || "（原无登录态文件，未备份）"}
          </span>
        </div>
      ) : null}

      <details className="rounded-lg border p-3" style={{ borderColor: "var(--border)" }}>
        <summary className="cursor-pointer text-[13px] font-medium">手动添加账号（仅迁移目标，不含凭据）</summary>
        <div className="mt-3 flex flex-col gap-2.5">
          <Field label="uid" hint="WorkBuddy 账号的 uid（不是昵称）">
            <input style={inputStyle} value={uid} onChange={(e) => setUid(e.target.value)} placeholder="例如 41fdcf69-..." />
          </Field>
          <div className="flex gap-2.5">
            <Field label="展示名">
              <input style={inputStyle} value={name} onChange={(e) => setName(e.target.value)} placeholder="可选" />
            </Field>
            <Field label="档位">
              <select style={inputStyle} value={variant} onChange={(e) => setVariant(e.target.value as Variant)}>
                <option value="cn">国内版</option>
                <option value="ai">国际版</option>
              </select>
            </Field>
          </div>
          <Field label="备注">
            <input style={inputStyle} value={note} onChange={(e) => setNote(e.target.value)} placeholder="可选" />
          </Field>
          <Button onClick={addManual} disabled={busy}>
            添加
          </Button>
        </div>
      </details>

      {error ? (
        <p className="whitespace-pre-wrap text-[12px]" style={{ color: "var(--danger)" }}>
          {error}
        </p>
      ) : null}
      {hint ? (
        <p className="text-[12px]" style={{ color: "var(--ok)" }}>
          {hint}
        </p>
      ) : null}
    </Card>
  );
}
