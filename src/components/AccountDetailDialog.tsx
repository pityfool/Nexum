import { useEffect, useState } from "react";
import { api, type AccountItem, type AccountsPayload } from "@/lib/api";
import { Avatar, Badge, Button, Field, Modal, Notice, Spinner, inputStyle } from "./ui";
import { CopyIcon, ChevronDownIcon } from "./icons";

export function AccountDetailDialog({
  account,
  onClose,
  onChanged,
  onNotify,
}: {
  account: AccountItem | null;
  onClose: () => void;
  onChanged: (next: AccountsPayload) => void;
  onNotify: (kind: "ok" | "danger", text: string) => void;
}) {
  const [name, setName] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!account) return;
    setName(account.name);
    setNote(account.note);
    setError(null);
    setConfirmRemove(false);
    setAdvancedOpen(false);
    setCopied(false);
  }, [account?.uid]);

  if (!account) return null;

  const dirty = name.trim() !== account.name || note.trim() !== account.note;
  const sourceLabel =
    account.source === "oauth"
      ? "OAuth 登录添加"
      : account.hasToken
      ? "本机捕获或导入"
      : "手动添加";

  async function save() {
    if (!account) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateAccount(account.uid, {
        name: name.trim(),
        note: note.trim(),
      });
      onChanged(next);
      onNotify("ok", "账号信息已保存");
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function remove() {
    if (!account) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.removeAccount(account.uid);
      onChanged(next);
      onNotify("ok", `已从账号库移除「${account.name}」`);
      onClose();
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    } finally {
      setBusy(false);
    }
  }

  async function copyUid() {
    try {
      await navigator.clipboard.writeText(account!.uid);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      setError("复制失败，请手动选中后复制");
    }
  }

  return (
    <Modal
      open={!!account}
      onClose={onClose}
      title="账号详情"
      width={452}
      dismissible={!busy}
      footer={
        <>
          <Button
            variant="ghost"
            size="sm"
            className="mr-auto"
            onClick={() => setConfirmRemove(true)}
            disabled={busy}
          >
            移除账号
          </Button>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            关闭
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        {/* 概要 */}
        <div
          className="flex items-center gap-3 rounded-xl border px-3 py-3"
          style={{
            borderColor: account.isCurrent ? "var(--brand-border)" : "var(--border)",
            background: account.isCurrent ? "var(--brand-soft)" : "var(--panel-2)",
          }}
        >
          <Avatar label={account.name} src={account.avatarUrl} size={46} active={account.isCurrent} />
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate text-[14px] font-semibold">{account.name}</span>
              <Badge tone={account.variant === "cn" ? "neutral" : "accent"}>
                {account.variant === "cn" ? "国内版" : "国际版"}
              </Badge>
              {account.isCurrent ? (
                <Badge tone="ok" dot>
                  当前登录
                </Badge>
              ) : null}
              {!account.hasToken ? <Badge tone="warn">仅迁移</Badge> : null}
            </div>
            <div className="mt-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
              {account.email || account.phone || sourceLabel}
            </div>
          </div>
        </div>

        {/* 资料 */}
        <div
          className="grid grid-cols-2 gap-y-2 rounded-xl border px-3 py-3 text-[12px]"
          style={{ borderColor: "var(--border)" }}
        >
          <InfoRow label="邮箱" value={account.email || "—"} />
          <InfoRow label="手机" value={account.phone || "—"} />
          <InfoRow label="档位" value={account.variant === "cn" ? "国内版" : "国际版"} />
          <InfoRow label="添加方式" value={sourceLabel} />
          <InfoRow
            label="登录凭据"
            value={account.hasToken ? "已保存，可一键切换" : "未保存，仅作迁移目标"}
          />
        </div>

        {/* 编辑 */}
        <div className="flex flex-col gap-2.5">
          <Field label="显示名">
            <input style={inputStyle} value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          <Field label="备注" hint="例如：工作号 / 测试号，仅在本地显示">
            <input
              style={inputStyle}
              value={note}
              onChange={(e) => setNote(e.target.value)}
              placeholder="可选"
            />
          </Field>
          {dirty ? (
            <div>
              <Button size="sm" onClick={() => void save()} disabled={busy}>
                {busy ? <Spinner size={13} /> : null}
                保存修改
              </Button>
            </div>
          ) : null}
        </div>

        {/* 高级信息（折叠，默认不打扰） */}
        <div className="rounded-xl border" style={{ borderColor: "var(--border)" }}>
          <button
            type="button"
            className="flex w-full items-center gap-2 px-3 py-2.5 text-left text-[12px]"
            onClick={() => setAdvancedOpen((v) => !v)}
            style={{ color: "var(--muted)" }}
          >
            <span className="flex-1 font-medium">高级信息</span>
            <span className={advancedOpen ? "rotate-180 transition-transform" : "transition-transform"}>
              <ChevronDownIcon size={14} />
            </span>
          </button>
          {advancedOpen ? (
            <div className="flex flex-col gap-2 border-t px-3 pb-3 pt-2.5" style={{ borderColor: "var(--border)" }}>
              <div className="text-[11px]" style={{ color: "var(--muted)" }}>
                账号 ID（用于排查问题或跨设备迁移，日常使用无需关注）
              </div>
              <div className="flex items-center gap-2">
                <code
                  className="min-w-0 flex-1 break-all rounded-lg px-2 py-1.5 font-mono text-[10.5px]"
                  style={{ background: "var(--panel-2)", border: "1px solid var(--border)", color: "var(--muted)" }}
                >
                  {account.uid}
                </code>
                <Button size="sm" variant="soft" onClick={() => void copyUid()}>
                  <CopyIcon size={13} />
                  {copied ? "已复制" : "复制"}
                </Button>
              </div>
            </div>
          ) : null}
        </div>

        {confirmRemove ? (
          <Notice tone="danger">
            <div className="flex flex-col gap-2">
              <span>
                确定从账号库移除「{account.name}」？
                {account.hasToken ? "移除后本机不再保存该账号的登录凭据。" : ""}不会影响 WorkBuddy 已登录状态。
              </span>
              <div className="flex gap-2">
                <Button size="sm" variant="danger" onClick={() => void remove()} disabled={busy}>
                  {busy ? <Spinner size={13} /> : null}
                  确认移除
                </Button>
                <Button size="sm" variant="ghost" onClick={() => setConfirmRemove(false)} disabled={busy}>
                  取消
                </Button>
              </div>
            </div>
          </Notice>
        ) : null}

        {error ? <Notice tone="danger">{error}</Notice> : null}
      </div>
    </Modal>
  );
}

function InfoRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="min-w-0 pr-3">
      <div className="text-[11px]" style={{ color: "var(--muted)" }}>
        {label}
      </div>
      <div className="mt-0.5 truncate" title={value}>
        {value}
      </div>
    </div>
  );
}
