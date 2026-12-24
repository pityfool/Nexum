import { useEffect, useState } from "react";
import { api, type AccountsPayload, type Variant } from "@/lib/api";
import { Button, Modal, Notice, Spinner } from "./ui";
import { CheckCircleIcon, CopyIcon, ExternalIcon, GlobeIcon, ScanIcon } from "./icons";

const COPY = {
  cn: {
    title: "OAuth 扫码登录",
    desc: "在浏览器中打开授权页，使用 WorkBuddy 国内版扫码授权，完成后自动添加到账号库。",
    start: "开始扫码登录",
    waiting: "正在等待扫码授权，请在浏览器中完成操作…",
  },
  ai: {
    title: "OAuth 网页登录",
    desc: "在浏览器中打开授权页，完成 WorkBuddy 国际版网页登录授权，完成后自动添加到账号库。",
    start: "开始网页登录",
    waiting: "请在浏览器中完成登录授权，正在等待结果…",
  },
} as const;

type Phase = "intro" | "waiting" | "success" | "error";

export function OAuthLoginDialog({
  open,
  variant,
  onClose,
  onDone,
}: {
  open: boolean;
  variant: Variant;
  onClose: () => void;
  onDone: (payload: AccountsPayload, name: string) => void;
}) {
  const copy = COPY[variant];
  const [phase, setPhase] = useState<Phase>("intro");
  const [busy, setBusy] = useState(false);
  const [loginId, setLoginId] = useState<string | null>(null);
  const [uri, setUri] = useState("");
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");
  const [resultName, setResultName] = useState("");

  // 打开/档位变化时重置
  useEffect(() => {
    if (!open) return;
    setPhase("intro");
    setBusy(false);
    setLoginId(null);
    setUri("");
    setCopied(false);
    setError("");
    setResultName("");
  }, [open, variant]);

  // 轮询授权结果
  useEffect(() => {
    if (!open || !loginId) return;
    let cancelled = false;
    let timer: number | undefined;
    const poll = async () => {
      try {
        const res = await api.oauthPoll(loginId);
        if (cancelled) return;
        if (res.done) {
          if (res.result) {
            setResultName(res.result.name);
            setPhase("success");
            if (res.payload) onDone(res.payload, res.result.name);
          } else {
            setError(res.error || "登录失败，请重试");
            setPhase("error");
          }
          return;
        }
        timer = window.setTimeout(poll, 1500);
      } catch (e) {
        if (!cancelled) {
          setError(typeof e === "string" ? e : String(e));
          setPhase("error");
        }
      }
    };
    void poll();
    return () => {
      cancelled = true;
      if (timer !== undefined) window.clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, loginId]);

  async function start() {
    setBusy(true);
    setError("");
    try {
      const res = await api.oauthStart(variant);
      setLoginId(res.loginId);
      setUri(res.verificationUri);
      setPhase("waiting");
      // 国内版自动打开浏览器；国际版由用户复制到无痕窗口打开
      if (variant === "cn") {
        try {
          await api.openUrl(res.verificationUri);
        } catch {
          // 自动打开失败不影响：界面仍提供链接与「打开浏览器」按钮
        }
      }
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
      setPhase("error");
    } finally {
      setBusy(false);
    }
  }

  async function copyLink() {
    try {
      await navigator.clipboard.writeText(uri);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      setError("复制失败，请手动选中链接后复制");
    }
  }

  async function openAgain() {
    try {
      await api.openUrl(uri);
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
    }
  }

  const footer =
    phase === "success" ? (
      <Button onClick={onClose}>完成</Button>
    ) : phase === "waiting" ? (
      <Button variant="ghost" onClick={onClose}>
        取消
      </Button>
    ) : phase === "error" ? (
      <>
        <Button variant="ghost" onClick={onClose}>
          关闭
        </Button>
        <Button
          onClick={() => {
            setPhase("intro");
            setLoginId(null);
            setError("");
          }}
        >
          重新尝试
        </Button>
      </>
    ) : (
      <>
        <Button variant="ghost" onClick={onClose} disabled={busy}>
          取消
        </Button>
        <Button onClick={() => void start()} disabled={busy}>
          {busy ? <Spinner /> : null}
          {busy ? "正在发起登录…" : copy.start}
        </Button>
      </>
    );

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={`${copy.title} · ${variant === "cn" ? "国内版" : "国际版"}`}
      subtitle={copy.desc}
      width={468}
      dismissible={phase !== "waiting" || !busy}
      footer={footer}
    >
      {phase === "intro" ? (
        <div className="flex flex-col items-center gap-3 px-2 py-5 text-center">
          <div
            className="flex h-16 w-16 items-center justify-center rounded-2xl text-white"
            style={{ background: "var(--brand-grad)", boxShadow: "0 12px 30px -12px var(--ring)" }}
          >
            {variant === "cn" ? <ScanIcon size={30} /> : <GlobeIcon size={30} />}
          </div>
          <div className="text-[13px] font-medium">
            {variant === "cn" ? "使用手机扫码或网页授权" : "使用浏览器完成网页授权"}
          </div>
          <p className="max-w-[340px] text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
            {variant === "cn"
              ? "将打开 WorkBuddy 官方授权页，用手机扫码确认后自动完成登录，无需手动复制任何信息。"
              : "将生成官方授权链接，请复制链接到浏览器的无痕窗口打开，避免与已登录的账号冲突。"}
          </p>
          {error ? (
            <div className="w-full text-left">
              <Notice tone="danger">{error}</Notice>
            </div>
          ) : null}
        </div>
      ) : null}

      {phase === "waiting" ? (
        <div className="flex flex-col gap-3 py-1">
          {variant === "ai" ? (
            <Notice tone="warn">
              <div className="font-medium">请把链接复制到无痕窗口打开</div>
              <div className="mt-0.5">
                若浏览器已登录 WorkBuddy 国际版，授权页会直接跳到「登录成功」而不会绑定到 Nexum。
                请复制下方链接，粘贴到浏览器的无痕（隐私）窗口中完成登录。
              </div>
            </Notice>
          ) : null}

          <div
            className="rounded-xl border p-3"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            <div className="mb-1.5 text-[11px]" style={{ color: "var(--muted)" }}>
              授权链接
            </div>
            <div className="break-all font-mono text-[10.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {uri}
            </div>
            <div className="mt-2.5 flex flex-wrap gap-2">
              <Button size="sm" variant="soft" onClick={() => void copyLink()}>
                <CopyIcon size={13} />
                {copied ? "已复制" : "复制链接"}
              </Button>
              <Button size="sm" variant="soft" onClick={() => void openAgain()}>
                <ExternalIcon size={13} />
                打开浏览器
              </Button>
            </div>
          </div>

          <div
            className="flex items-center gap-2.5 rounded-xl border px-3 py-3 text-[12.5px]"
            style={{ borderColor: "var(--brand-border)", background: "var(--brand-soft)", color: "var(--accent)" }}
          >
            <Spinner size={16} />
            <span>{copy.waiting}</span>
          </div>
          {error ? <Notice tone="danger">{error}</Notice> : null}
        </div>
      ) : null}

      {phase === "success" ? (
        <div className="flex flex-col items-center gap-2.5 px-2 py-6 text-center">
          <div
            className="flex h-14 w-14 items-center justify-center rounded-full text-white"
            style={{ background: "var(--brand-grad)" }}
          >
            <CheckCircleIcon size={28} />
          </div>
          <div className="text-[14px] font-semibold">已添加账号「{resultName}」</div>
          <p className="text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
            登录凭据已保存到本机账号库，可随时在账号列表中一键切换。
          </p>
        </div>
      ) : null}

      {phase === "error" ? (
        <div className="py-2">
          <Notice tone="danger">{error || "登录失败，请重试"}</Notice>
        </div>
      ) : null}
    </Modal>
  );
}
