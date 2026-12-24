import { useState } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import { api, type AccountsPayload, type AccountItem, type SwitchReport, type Variant } from "@/lib/api";
import { Avatar, Badge, Button, Card, Field, Mono, Notice, inputStyle } from "./ui";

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
      {/* 标题 */}
      <div className="flex items-start justify-between gap-3">
        <div>
          <div className="flex items-center gap-2">
            <h2 className="text-[15px] font-semibold">账号库</h2>
            <Badge tone="neutral">{payload.accounts.length} 个账号</Badge>
          </div>
          <p className="mt-1 text-[12px]" style={{ color: "var(--muted)" }}>
            本机保存凭据以支持一键切换（不上传、不联网）· 请勿分享账号文件
          </p>
        </div>
      </div>

      {/* 操作工具栏 */}
      <div
        className="flex flex-wrap items-center gap-2 rounded-xl border p-2"
        style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
      >
        <span className="px-1.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
          捕获当前登录
        </span>
        <Button
          size="sm"
          onClick={() => captureCurrent("cn")}
          disabled={busy || !payload.currentUidCn}
          title={payload.currentUidCn ? "读取当前国内版登录态并存入账号库" : "未检测到国内版登录态"}
        >
          国内版
        </Button>
        <Button
          size="sm"
          onClick={() => captureCurrent("ai")}
          disabled={busy || !payload.currentUidAi}
          title={payload.currentUidAi ? "读取当前国际版登录态并存入账号库" : "未检测到国际版登录态"}
        >
          国际版
        </Button>
        <span className="mx-1 h-4 w-px" style={{ background: "var(--border)" }} />
        <Button size="sm" variant="soft" onClick={doImport} disabled={busy}>
          导入账号文件
        </Button>
        <Button size="sm" variant="soft" onClick={doExport} disabled={busy}>
          导出账号文件
        </Button>
      </div>

      {/* 账号库文件位置 */}
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 text-[11px]" style={{ color: "var(--muted)" }}>
        <span>账号库文件</span>
        <Mono>{payload.accountsFile}</Mono>
        <span>· 同构 JSON，可直接备份 / 恢复</span>
      </div>

      {!hasCurrent ? (
        <Notice tone="warn">
          未检测到 WorkBuddy 登录态。请先登录 WorkBuddy 后点上方「捕获当前登录」，或导入 / 手动添加 uid。
        </Notice>
      ) : null}

      {/* 账号列表 */}
      <div className="flex max-h-[340px] flex-col gap-1.5 overflow-y-auto pr-1">
        {payload.accounts.length === 0 ? (
          <div
            className="flex flex-col items-center gap-1.5 rounded-xl border border-dashed px-4 py-9 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <div
              className="flex h-9 w-9 items-center justify-center rounded-full text-[18px]"
              style={{ background: "var(--panel-2)", color: "var(--muted)" }}
            >
              +
            </div>
            <p className="text-[12.5px] font-medium">账号库还是空的</p>
            <p className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              点击上方「捕获当前登录」，或导入一份账号文件
            </p>
          </div>
        ) : (
          payload.accounts.map((a) => {
            const switching = pendingSwitch?.uid === a.uid;
            return (
              <div
                key={a.uid}
                className="rounded-xl border px-3 py-2.5 transition-colors"
                style={{
                  borderColor: a.isCurrent ? "var(--brand-border)" : "var(--border)",
                  background: a.isCurrent ? "var(--brand-soft)" : "var(--panel-2)",
                }}
              >
                <div className="flex items-center gap-3">
                  <Avatar label={a.name} active={a.isCurrent} />
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[13px] font-medium">{a.name}</span>
                      <Badge tone={a.variant === "cn" ? "neutral" : "accent"}>
                        {a.variant === "cn" ? "国内" : "国际"}
                      </Badge>
                      {a.isCurrent ? (
                        <Badge tone="ok" dot>
                          当前登录
                        </Badge>
                      ) : null}
                      {!a.hasToken ? <Badge tone="warn">无凭据</Badge> : null}
                    </div>
                    <div
                      className="mt-1 flex items-center gap-1.5 truncate font-mono text-[10.5px]"
                      style={{ color: "var(--muted)" }}
                    >
                      <span className="truncate">{a.uid}</span>
                      {a.note ? <span className="shrink-0">· {a.note}</span> : null}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    {!a.isCurrent && a.hasToken ? (
                      <button
                        type="button"
                        className="rounded-lg px-2.5 py-1.5 text-[12px] font-medium transition-all disabled:opacity-50"
                        style={{ background: "var(--brand-soft)", color: "var(--accent)" }}
                        disabled={busy}
                        onClick={() => setPendingSwitch(a)}
                      >
                        切换到此账号
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="rounded-lg px-2 py-1.5 text-[12px] transition-colors disabled:opacity-50"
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
                    className="mt-2.5 flex flex-col gap-2 rounded-lg border p-2.5"
                    style={{ borderColor: "var(--warn)", background: "var(--warn-soft)" }}
                  >
                    <span className="text-[12px] leading-relaxed" style={{ color: "var(--warn)" }}>
                      切换会关闭并重启 WorkBuddy，并以「{a.name}」身份登录。仅切换登录，不动数据归属（迁移请用下方「切换并迁移」）。
                    </span>
                    <div className="flex gap-2">
                      <Button size="sm" onClick={() => doSwitch(a)} disabled={busy}>
                        {busy ? "切换中…" : "确认切换"}
                      </Button>
                      <Button size="sm" variant="ghost" onClick={() => setPendingSwitch(null)} disabled={busy}>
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

      {/* 切换成功回执 */}
      {switchReport ? (
        <Notice tone="ok">
          <div className="flex flex-col gap-1">
            <span>
              已切换到「{switchReport.targetName}」
              {switchReport.launched ? "，WorkBuddy 已重启" : "（请手动启动 WorkBuddy）"}
            </span>
            <span className="break-all text-[11px] opacity-80">
              认证文件备份：{switchReport.authBackup || "（原无登录态文件，未备份）"}
            </span>
          </div>
        </Notice>
      ) : null}

      {/* 手动添加 */}
      <details className="rounded-xl border px-3.5 py-3" style={{ borderColor: "var(--border)" }}>
        <summary className="cursor-pointer select-none text-[12.5px] font-medium">
          手动添加账号
          <span className="ml-1.5 text-[11px] font-normal" style={{ color: "var(--muted)" }}>
            仅迁移目标，不含凭据
          </span>
        </summary>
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
          <div className="flex">
            <Button size="sm" onClick={addManual} disabled={busy}>
              添加
            </Button>
          </div>
        </div>
      </details>

      {error ? <Notice tone="danger">{error}</Notice> : null}
      {hint ? <Notice tone="ok">{hint}</Notice> : null}
    </Card>
  );
}
