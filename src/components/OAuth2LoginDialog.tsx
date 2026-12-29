import { useEffect, useState } from "react";
import { api, type OAuth2PlatformConfig } from "@/lib/api";
import { errText } from "@/lib/format";
import { Button, Modal, Notice, Spinner } from "./ui";
import { CheckCircleIcon, CopyIcon, ExternalIcon, GlobeIcon } from "./icons";

type Phase = "load" | "intro" | "waiting" | "success" | "error";

/** 全平台标准 OAuth 2.0 授权码 + PKCE 登录弹窗。 */
export function OAuth2LoginDialog({
  open,
  platform,
  platformName,
  onClose,
  onDone,
}: {
  open: boolean;
  platform: string;
  platformName?: string;
  onClose: () => void;
  onDone: () => void;
}) {
  const [phase, setPhase] = useState<Phase>("load");
  const [config, setConfig] = useState<OAuth2PlatformConfig | null>(null);
  const [resolvedName, setResolvedName] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [loginId, setLoginId] = useState<string | null>(null);
  const [uri, setUri] = useState("");
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState("");
  const [resultName, setResultName] = useState("");
  const [warnings, setWarnings] = useState<string[]>([]);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setPhase("load");
    setConfig(null);
    setBusy(false);
    setLoginId(null);
    setUri("");
    setCopied(false);
    setError("");
    setResultName("");
    setWarnings([]);
    void Promise.all([api.getOAuth2Configs(), api.platformsList()])
      .then(([res, platforms]) => {
        if (cancelled) return;
        const item = res.platforms.find((p) => p.platform === platform) ?? null;
        const name = platforms.platforms?.find((p) => p.id === platform)?.name ?? platform;
        setConfig(item);
        setResolvedName(name);
        setPhase(item?.ready ? "intro" : "error");
        if (!item?.ready) {
          setError(
            `${platformName ?? name} 尚未配置 OAuth 2.0：请到「设置 → OAuth 2.0 平台配置」填写 Client ID / Client Secret（Gemini CLI 也可用环境变量 NEXUM_GEMINI_CLIENT_ID / NEXUM_GEMINI_CLIENT_SECRET 提供）。`
          );
        }
      })
      .catch((e) => {
        if (!cancelled) {
          setError(errText(e));
          setPhase("error");
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, platform]);

  // 轮询本地回环回调状态
  useEffect(() => {
    if (!open || !loginId) return;
    let cancelled = false;
    let timer: number | undefined;
    const poll = async () => {
      try {
        const res = await api.oauth2Poll(loginId);
        if (cancelled) return;
        if (res.done) {
          if (res.result) {
            setResultName(res.result.name);
            setWarnings(res.result.warnings ?? []);
            setPhase("success");
            onDone();
          } else {
            setError(res.error || "授权失败，请重试");
            setPhase("error");
          }
          return;
        }
        timer = window.setTimeout(() => void poll(), 1200);
      } catch (e) {
        if (!cancelled) {
          setError(errText(e));
          setPhase("error");
        }
      }
    };
    void poll();
    return () => {
      cancelled = true;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [open, loginId, onDone]);

  function close() {
    if (loginId) void api.oauth2Cancel(loginId).catch(() => undefined);
    onClose();
  }

  async function start() {
    setBusy(true);
    setError("");
    try {
      const res = await api.oauth2Start(platform);
      setLoginId(res.loginId);
      setUri(res.authorizationUri);
      setPhase("waiting");
      try {
        await api.openUrl(res.authorizationUri);
      } catch {
        // 自动打开失败时仍可手动复制链接
      }
    } catch (e) {
      setError(errText(e));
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

  const displayName = platformName ?? resolvedName ?? platform;

  const footer =
    phase === "success" ? (
      <Button onClick={onClose}>完成</Button>
    ) : phase === "waiting" ? (
      <Button variant="ghost" onClick={close}>
        取消授权
      </Button>
    ) : (
      <>
        <Button variant="ghost" onClick={onClose} disabled={busy}>
          关闭
        </Button>
        {phase === "intro" ? (
          <Button onClick={() => void start()} disabled={busy}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? "正在发起授权…" : "打开浏览器授权"}
          </Button>
        ) : null}
      </>
    );

  return (
    <Modal
      open={open}
      onClose={close}
      title={`OAuth 2.0 登录 · ${displayName}`}
      subtitle="标准授权码 + PKCE（S256），授权回调由本机临时回环端口接收"
      width={492}
      dismissible={phase !== "waiting"}
      footer={footer}
    >
      {phase === "load" ? (
        <div className="flex items-center justify-center gap-2 py-8 text-[12.5px]" style={{ color: "var(--muted)" }}>
          <Spinner size={16} />
          正在读取 OAuth 2.0 配置…
        </div>
      ) : null}

      {phase === "intro" ? (
        <div className="flex flex-col gap-3 py-1">
          <Notice tone="info">
            <div className="font-medium">本机回环回调，无第三方中转</div>
            <div className="mt-0.5">
              点击授权后会在浏览器打开 {config?.config.authorizeUrl}；授权成功后令牌直接回调到
              Nexum 本机端口，并按平台原始凭据格式写回。
            </div>
          </Notice>
          {config?.config.note ? (
            <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {config.config.note}
            </p>
          ) : null}
        </div>
      ) : null}

      {phase === "waiting" ? (
        <div className="flex flex-col gap-3 py-1">
          <div
            className="flex items-center gap-2.5 rounded-xl border px-3 py-2 text-[12.5px]"
            style={{ borderColor: "var(--brand-border)", background: "var(--brand-soft)", color: "var(--accent)" }}
          >
            <Spinner size={16} />
            <span>请在浏览器中完成登录与授权，正在等待回调…</span>
          </div>
          <div
            className="rounded-xl border p-3"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            <div className="mb-1.5 text-[11px]" style={{ color: "var(--muted)" }}>
              授权链接（浏览器未自动打开时可手动复制）
            </div>
            <div className="break-all font-mono text-[10.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {uri}
            </div>
            <div className="mt-2.5 flex flex-wrap gap-2">
              <Button size="sm" variant="soft" onClick={() => void copyLink()}>
                <CopyIcon size={13} />
                {copied ? "已复制" : "复制链接"}
              </Button>
              <Button
                size="sm"
                variant="soft"
                onClick={() => void api.openUrl(uri).catch((e) => setError(errText(e)))}
              >
                <ExternalIcon size={13} />
                再次打开浏览器
              </Button>
            </div>
          </div>
          {error ? <Notice tone="danger">{error}</Notice> : null}
        </div>
      ) : null}

      {phase === "success" ? (
        <div className="flex flex-col items-center gap-2.5 px-2 py-5 text-center">
          <div
            className="flex h-14 w-14 items-center justify-center rounded-full text-white"
            style={{ background: "var(--brand-grad)" }}
          >
            <CheckCircleIcon size={28} />
          </div>
          <div className="text-[13px] font-semibold">已通过 OAuth 2.0 授权「{resultName}」</div>
          <p className="text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
            凭据已按平台原始格式写回，并更新到账号列表。
          </p>
          {warnings.length > 0 ? (
            <div className="w-full text-left">
              <Notice tone="warn">{warnings.join("；")}</Notice>
            </div>
          ) : null}
        </div>
      ) : null}

      {phase === "error" ? (
        <div className="flex flex-col gap-3 py-1">
          <div className="flex items-center gap-2 text-[13px] font-medium">
            <GlobeIcon size={16} />
            需要配置 OAuth 2.0 应用
          </div>
          <Notice tone="danger">{error || "授权失败，请重试"}</Notice>
          {config?.config.note ? (
            <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {config.config.note}
            </p>
          ) : null}
          <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
            在设置页「OAuth 2.0 平台配置」中填写该平台的授权端点、令牌端点、Client ID（可选
            Client Secret / Scope / 凭据写回路径），保存后即可返回此页发起授权。
          </p>
        </div>
      ) : null}
    </Modal>
  );
}
