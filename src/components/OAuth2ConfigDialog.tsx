import { useEffect, useState } from "react";
import { api, type OAuth2Config, type OAuth2PlatformConfig } from "@/lib/api";
import { errText } from "@/lib/format";
import { supportsOAuth2Login } from "@/lib/platformManifest";
import { Badge, Button, Modal, Notice, Spinner, inputStyle } from "./ui";

const FIELDS: { key: keyof OAuth2Config; label: string; placeholder?: string; wide?: boolean }[] = [
  { key: "authorizeUrl", label: "授权端点 authorizeUrl", placeholder: "https://.../oauth/authorize", wide: true },
  { key: "tokenUrl", label: "令牌端点 tokenUrl", placeholder: "https://.../oauth/token", wide: true },
  { key: "userinfoUrl", label: "用户资料 userinfoUrl（可选）", placeholder: "https://.../userinfo", wide: true },
  { key: "clientId", label: "Client ID", placeholder: "在平台注册 OAuth 2.0 应用后填写", wide: true },
  { key: "clientSecret", label: "Client Secret（可选）", placeholder: "公开客户端留空", wide: true },
  { key: "scope", label: "Scope（空格分隔）", placeholder: "openid profile email", wide: true },
  { key: "redirectPath", label: "本机回调路径", placeholder: "/callback" },
  {
    key: "tokenAuthMethod",
    label: "令牌端点认证方式",
    placeholder: "none / client_secret_post / client_secret_basic",
  },
  { key: "extraAuthParams", label: "附加授权参数（JSON 对象）", placeholder: '{"access_type":"offline"}', wide: true },
  { key: "credentialFile", label: "凭据写回文件（可选，支持 ~/）", placeholder: "留空使用平台内置格式；或如 ~/.codex/auth.json", wide: true },
  {
    key: "credentialJson",
    label: "凭据 JSON 模板（可选）",
    placeholder: '{"access_token":"{{access_token}}","refresh_token":"{{refresh_token}}"}',
    wide: true,
  },
];

/** 逐平台 OAuth 2.0 配置编辑器（内置公开配置 + 用户覆盖）。 */
export function OAuth2ConfigDialog({
  open,
  onClose,
}: {
  open: boolean;
  onClose: () => void;
}) {
  const [items, setItems] = useState<OAuth2PlatformConfig[]>([]);
  const [names, setNames] = useState<Record<string, string>>({});
  const [selected, setSelected] = useState<string>("gemini-cli");
  const [draft, setDraft] = useState<OAuth2Config | null>(null);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [hint, setHint] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setLoading(true);
    setHint("");
    setError("");
    void Promise.all([api.getOAuth2Configs(), api.platformsList()])
      .then(([cfgRes, platformRes]) => {
        if (cancelled) return;
        // 只列出账号页真正提供「OAuth 2.0 登录」入口的平台，避免配置了却没有发起入口
        const supported = cfgRes.platforms.filter((p) => supportsOAuth2Login(p.platform));
        setItems(supported);
        setNames(
          Object.fromEntries(
            (platformRes.platforms ?? []).map((p) => [p.id, p.name])
          )
        );
        setSelected((prev) => {
          const chosen = supported.find((p) => p.platform === prev) ?? supported[0];
          if (chosen) setDraft({ ...chosen.config });
          return chosen?.platform ?? prev;
        });
      })
      .catch((e) => {
        if (!cancelled) setError(errText(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open]);

  const current = items.find((p) => p.platform === selected) ?? null;

  function selectPlatform(platform: string) {
    const item = items.find((p) => p.platform === platform);
    if (!item) return;
    setSelected(platform);
    setDraft({ ...item.config });
    setHint("");
    setError("");
  }

  async function save() {
    if (!draft) return;
    setSaving(true);
    setHint("");
    setError("");
    try {
      const updated = await api.updateOAuth2Config(selected, draft);
      setItems((prev) => prev.map((p) => (p.platform === selected ? updated : p)));
      setDraft({ ...updated.config });
      setHint(updated.ready ? "已保存，可直接发起 OAuth 2.0 登录" : "已保存；还需填写授权端点、令牌端点与 Client ID（client_secret_post 认证方式还需 Client Secret）");
    } catch (e) {
      setError(errText(e));
    } finally {
      setSaving(false);
    }
  }

  async function reset() {
    setSaving(true);
    setHint("");
    setError("");
    try {
      const updated = await api.resetOAuth2Config(selected);
      setItems((prev) => prev.map((p) => (p.platform === selected ? updated : p)));
      setDraft({ ...updated.config });
      setHint("已恢复该平台的内置配置");
    } catch (e) {
      setError(errText(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal
      open={open}
      onClose={onClose}
      title="OAuth 2.0 平台配置"
      subtitle="仅列出已支持 OAuth 2.0 登录的平台（当前 Gemini CLI）；其余平台尚未完成，暂不开放入口"
      width={860}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            关闭
          </Button>
          <Button variant="soft" onClick={() => void reset()} disabled={saving || !current?.customized}>
            恢复内置
          </Button>
          <Button onClick={() => void save()} disabled={saving || !draft}>
            {saving ? <Spinner size={14} /> : null}
            保存配置
          </Button>
        </>
      }
    >
      <div className="grid gap-3 sm:grid-cols-[210px_minmax(0,1fr)]">
        <div
          className="flex max-h-[460px] flex-col gap-1 overflow-y-auto rounded-xl border p-2"
          style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
        >
          {loading && items.length === 0 ? (
            <div className="flex items-center justify-center gap-2 py-6 text-[12px]" style={{ color: "var(--muted)" }}>
              <Spinner size={15} />
              加载中…
            </div>
          ) : null}
          {items.map((item) => (
            <button
              key={item.platform}
              type="button"
              onClick={() => selectPlatform(item.platform)}
              className="flex items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-[12px] transition-colors"
              style={{
                background: item.platform === selected ? "var(--brand-soft)" : "transparent",
                color: item.platform === selected ? "var(--accent)" : "var(--text)",
                fontWeight: item.platform === selected ? 600 : 400,
              }}
            >
              <span className="truncate">{names[item.platform] ?? item.platform}</span>
              <Badge tone={item.ready ? "ok" : "neutral"}>{item.ready ? "已就绪" : "待配置"}</Badge>
            </button>
          ))}
        </div>

        <div className="flex max-h-[460px] flex-col gap-2.5 overflow-y-auto pr-1">
          {current?.config.note ? <Notice tone="info">{current.config.note}</Notice> : null}
          {draft ? (
            <div className="grid gap-2.5 sm:grid-cols-2">
              {FIELDS.map((f) => (
                <label
                  key={f.key}
                  className="flex flex-col gap-1"
                  style={{ gridColumn: f.wide ? "1 / -1" : undefined }}
                >
                  <span className="text-[11.5px] font-medium">{f.label}</span>
                  <input
                    style={inputStyle}
                    value={String(draft[f.key] ?? "")}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, [f.key]: e.target.value } : prev
                      )
                    }
                    placeholder={f.placeholder}
                    spellCheck={false}
                  />
                </label>
              ))}
            </div>
          ) : null}
          <p className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
            模板占位符：<code>{"{{access_token}}"}</code> / <code>{"{{refresh_token}}"}</code> /{" "}
            <code>{"{{id_token}}"}</code> / <code>{"{{token_type}}"}</code> /{" "}
            <code>{"{{scope}}"}</code> / <code>{"{{expires_in}}"}</code> /{" "}
            <code>{"{{expiry_date}}"}</code>。当前内置可用的只有 Gemini CLI（公开客户端 +{" "}
            <code>~/.gemini/oauth_creds.json</code> 原生写回）；其余平台尚未完成，账号页不展示入口。
          </p>
          {hint ? <Notice tone="ok">{hint}</Notice> : null}
          {error ? <Notice tone="danger">{error}</Notice> : null}
        </div>
      </div>
    </Modal>
  );
}
