import { useEffect, useState } from "react";
import { api, type AccountsPayload, type Variant } from "@/lib/api";
import { Badge, Button, Field, Modal, Notice, Spinner, inputStyle } from "./ui";
import { CaptureIcon, ChevronDownIcon, ChevronRightIcon, GlobeIcon, ScanIcon } from "./icons";
import { OAuthLoginDialog } from "./OAuthLoginDialog";

export function AddAccountDialog({
  open,
  onClose,
  payload,
  onChanged,
  onNotify,
}: {
  open: boolean;
  onClose: () => void;
  payload: AccountsPayload;
  onChanged: (next: AccountsPayload) => void;
  onNotify: (kind: "ok" | "danger", text: string) => void;
}) {
  const [manualOpen, setManualOpen] = useState(false);
  const [uid, setUid] = useState("");
  const [name, setName] = useState("");
  const [variant, setVariant] = useState<Variant>("cn");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [oauth, setOauth] = useState<{ open: boolean; variant: Variant }>({
    open: false,
    variant: "cn",
  });

  useEffect(() => {
    if (!open) return;
    setManualOpen(false);
    setError(null);
    setUid("");
    setName("");
    setNote("");
    setVariant("cn");
  }, [open]);

  async function capture(v: Variant) {
    setBusy(true);
    setError(null);
    try {
      const next = await api.captureCurrentAccount(v);
      onChanged(next);
      const label = v === "cn" ? "国内版" : "国际版";
      onNotify("ok", `已捕获当前登录的${label}账号（含凭据，可一键切换）`);
      onClose();
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function addManual() {
    if (!uid.trim()) {
      setError("请填写账号 ID");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const next = await api.addAccount(uid.trim(), name, variant, note);
      onChanged(next);
      onNotify("ok", "账号已加入（不含凭据，仅作迁移目标）");
      onClose();
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    } finally {
      setBusy(false);
    }
  }

  const hasCn = !!payload.currentUidCn;
  const hasAi = !!payload.currentUidAi;

  return (
    <>
      <Modal
        open={open && !oauth.open}
        onClose={onClose}
        title="添加账号"
        subtitle="选择一种方式，把账号加入本机账号库"
        width={488}
        dismissible={!busy}
      >
        <div className="flex flex-col gap-2.5">
          {/* OAuth 扫码 */}
          <OptionCard
            icon={<ScanIcon size={20} />}
            title="扫码登录 · 国内版"
            desc="打开浏览器扫描二维码授权，自动保存登录凭据"
            badge={<Badge tone="accent">推荐</Badge>}
            onClick={() => setOauth({ open: true, variant: "cn" })}
          />
          <OptionCard
            icon={<GlobeIcon size={20} />}
            title="网页登录 · 国际版"
            desc="通过浏览器完成 WorkBuddy 国际版网页授权"
            onClick={() => setOauth({ open: true, variant: "ai" })}
          />

          {/* 捕获当前登录 */}
          <div
            className="rounded-xl border p-3"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            <div className="flex items-center gap-2.5">
              <span
                className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl"
                style={{ background: "var(--panel)", border: "1px solid var(--border)", color: "var(--muted)" }}
              >
                <CaptureIcon size={19} />
              </span>
              <div className="min-w-0 flex-1">
                <div className="text-[13px] font-medium">捕获当前登录</div>
                <div className="mt-0.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
                  直接读取本机已登录的 WorkBuddy 账号并保存
                </div>
              </div>
            </div>
            <div className="mt-2.5 flex gap-2">
              <Button
                size="sm"
                variant="soft"
                disabled={busy || !hasCn}
                onClick={() => void capture("cn")}
                title={hasCn ? "读取当前国内版登录态" : "未检测到国内版登录"}
              >
                {busy ? <Spinner size={13} /> : null}
                国内版{hasCn ? "" : "（未登录）"}
              </Button>
              <Button
                size="sm"
                variant="soft"
                disabled={busy || !hasAi}
                onClick={() => void capture("ai")}
                title={hasAi ? "读取当前国际版登录态" : "未检测到国际版登录"}
              >
                国际版{hasAi ? "" : "（未登录）"}
              </Button>
            </div>
          </div>

          {/* 手动添加（折叠） */}
          <div className="rounded-xl border" style={{ borderColor: "var(--border)" }}>
            <button
              type="button"
              className="flex w-full items-center gap-2 px-3 py-2.5 text-left"
              onClick={() => setManualOpen((v) => !v)}
            >
              <span className="flex-1 text-[12.5px] font-medium">
                手动添加
                <span className="ml-1.5 text-[11px] font-normal" style={{ color: "var(--muted)" }}>
                  仅作迁移目标，不含凭据
                </span>
              </span>
              <span style={{ color: "var(--muted)" }} className={manualOpen ? "rotate-180 transition-transform" : "transition-transform"}>
                <ChevronDownIcon size={15} />
              </span>
            </button>
            {manualOpen ? (
              <div className="flex flex-col gap-2.5 border-t px-3 pb-3 pt-3" style={{ borderColor: "var(--border)" }}>
                <Field label="账号 ID" hint="WorkBuddy 的账号唯一标识（不是昵称）">
                  <input
                    style={inputStyle}
                    value={uid}
                    onChange={(e) => setUid(e.target.value)}
                    placeholder="例如 41fdcf69-…"
                  />
                </Field>
                <div className="flex gap-2.5">
                  <Field label="显示名">
                    <input
                      style={inputStyle}
                      value={name}
                      onChange={(e) => setName(e.target.value)}
                      placeholder="可选"
                    />
                  </Field>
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
                </div>
                <Field label="备注">
                  <input
                    style={inputStyle}
                    value={note}
                    onChange={(e) => setNote(e.target.value)}
                    placeholder="可选，例如：工作号"
                  />
                </Field>
                <div>
                  <Button size="sm" onClick={() => void addManual()} disabled={busy}>
                    {busy ? <Spinner size={13} /> : null}
                    添加账号
                  </Button>
                </div>
              </div>
            ) : null}
          </div>

          {error ? <Notice tone="danger">{error}</Notice> : null}
        </div>
      </Modal>

      <OAuthLoginDialog
        open={oauth.open}
        variant={oauth.variant}
        onClose={() => setOauth((o) => ({ ...o, open: false }))}
        onDone={(next, name) => {
          onChanged(next);
          onNotify("ok", `已添加账号「${name}」`);
          setOauth((o) => ({ ...o, open: false }));
          onClose();
        }}
      />
    </>
  );
}

function OptionCard({
  icon,
  title,
  desc,
  badge,
  onClick,
}: {
  icon: React.ReactNode;
  title: string;
  desc: string;
  badge?: React.ReactNode;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="flex w-full items-center gap-3 rounded-xl border px-3 py-3 text-left transition-all hover:shadow-sm"
      style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
      onMouseEnter={(e) => {
        e.currentTarget.style.borderColor = "var(--brand-border)";
      }}
      onMouseLeave={(e) => {
        e.currentTarget.style.borderColor = "var(--border)";
      }}
    >
      <span
        className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl text-white"
        style={{ background: "var(--brand-grad)" }}
      >
        {icon}
      </span>
      <span className="min-w-0 flex-1">
        <span className="flex items-center gap-1.5">
          <span className="text-[13px] font-medium">{title}</span>
          {badge}
        </span>
        <span className="mt-0.5 block text-[11.5px]" style={{ color: "var(--muted)" }}>
          {desc}
        </span>
      </span>
      <span style={{ color: "var(--muted)" }}>
        <ChevronRightIcon size={16} />
      </span>
    </button>
  );
}
