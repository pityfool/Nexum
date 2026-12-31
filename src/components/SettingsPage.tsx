import { useEffect, useState } from "react";
import { api, type SettingsPayload, type Theme } from "@/lib/api";
import { errText } from "@/lib/format";
import { Badge, Button, Card, Notice, Segmented, Spinner, Switch, inputStyle } from "./ui";
import { LogoMark } from "./brand";
import { OAuth2ConfigDialog } from "./OAuth2ConfigDialog";
import {
  DatabaseIcon,
  ExternalIcon,
  InfoIconCircle,
  PaletteIcon,
  SettingsIcon,
  ShieldIcon,
} from "./icons";

function formatBytes(bytes: number): string {
  if (!bytes) return "暂无备份";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

const THEME_OPTIONS: { value: Theme; label: string }[] = [
  { value: "system", label: "跟随系统" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
];

export function SettingsPage({
  settings,
  onChange,
}: {
  settings: SettingsPayload;
  onChange: (
    patch: Partial<
      Pick<
        SettingsPayload,
        "theme" | "checkUpdatesOnStart" | "backupBeforeWrite" | "onlyShowDetectedApps" | "proxy"
      >
    >
  ) => Promise<SettingsPayload | null>;
}) {
  const [proxyDraft, setProxyDraft] = useState(settings.proxy);
  const [savingProxy, setSavingProxy] = useState(false);
  const [hint, setHint] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [oauth2Open, setOauth2Open] = useState(false);

  useEffect(() => {
    setProxyDraft(settings.proxy);
  }, [settings.proxy]);

  async function saveProxy() {
    setSavingProxy(true);
    setError(null);
    setHint(null);
    const next = await onChange({ proxy: proxyDraft.trim() });
    setSavingProxy(false);
    if (next) setHint("网络代理已保存");
  }

  async function openDir(target?: "root" | "backups") {
    try {
      await api.openAppDir(target);
    } catch (e) {
      setError(errText(e));
    }
  }

  async function openRepo() {
    try {
      await api.openUrl(settings.repoUrl);
    } catch (e) {
      setError(errText(e));
    }
  }

  return (
    <div className="flex flex-col gap-3">
      {/* 外观 */}
      <Card className="flex flex-col gap-3">
        <SectionTitle icon={<PaletteIcon size={16} />} title="外观" desc="选择界面配色，立即生效" />
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <div className="text-[13px] font-medium">主题</div>
            <div className="mt-0.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
              跟随系统会随操作系统自动切换浅色 / 深色
            </div>
          </div>
          <Segmented
            value={settings.theme}
            options={THEME_OPTIONS}
            onChange={(v) => void onChange({ theme: v })}
          />
        </div>

        <div className="h-px" style={{ background: "var(--border)" }} />

        <div className="flex items-center justify-between gap-4">
          <div className="min-w-0">
            <div className="text-[13px] font-medium">侧边栏只显示有数据的应用</div>
            <div className="mt-0.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
              按本机是否存在该平台的用户数据过滤应用栏（例如识别到 WorkBuddy 数据才显示 WorkBuddy）；
              关闭时显示全部已适配应用
            </div>
          </div>
          <Switch
            checked={settings.onlyShowDetectedApps}
            onChange={(v) => void onChange({ onlyShowDetectedApps: v })}
          />
        </div>
      </Card>

      {/* 通用 */}
      <Card className="flex flex-col gap-3">
        <SectionTitle icon={<SettingsIcon size={16} />} title="通用" desc="启动行为与网络" />

        <div className="flex items-center justify-between gap-4">
          <div className="min-w-0">
            <div className="text-[13px] font-medium">启动时自动检查更新</div>
            <div className="mt-0.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
              有新版本时在侧边栏提示，不会自动下载或安装
            </div>
          </div>
          <Switch
            checked={settings.checkUpdatesOnStart}
            onChange={(v) => void onChange({ checkUpdatesOnStart: v })}
          />
        </div>

        <div className="h-px" style={{ background: "var(--border)" }} />

        <div className="flex flex-col gap-2">
          <div className="text-[13px] font-medium">网络代理</div>
          <div className="text-[11.5px]" style={{ color: "var(--muted)" }}>
            OAuth 扫码登录与检查更新会走此代理；留空表示跟随系统 / 环境变量。
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              style={{ ...inputStyle, flex: "1 1 240px" }}
              value={proxyDraft}
              onChange={(e) => setProxyDraft(e.target.value)}
              placeholder="http://127.0.0.1:7890（可选）"
              spellCheck={false}
            />
            <Button
              size="sm"
              variant="soft"
              onClick={() => void saveProxy()}
              disabled={savingProxy || proxyDraft.trim() === settings.proxy}
            >
              {savingProxy ? <Spinner size={13} /> : null}
              保存
            </Button>
          </div>
        </div>

        {hint ? <Notice tone="ok">{hint}</Notice> : null}
        {error ? <Notice tone="danger">{error}</Notice> : null}
      </Card>

      {/* 数据 */}
      <Card className="flex flex-col gap-3">
        <SectionTitle icon={<DatabaseIcon size={16} />} title="数据与备份" desc="所有数据只保存在你的电脑上" />

        <div className="flex items-center justify-between gap-4">
          <div className="min-w-0">
            <div className="text-[13px] font-medium">操作前自动备份</div>
            <div className="mt-0.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
              开启后，删除、改名、迁移、去重等改动平台数据前会先备份到下方备份目录；关闭后不再备份，请自行确认风险
            </div>
          </div>
          <Switch
            checked={settings.backupBeforeWrite}
            onChange={(v) => void onChange({ backupBeforeWrite: v })}
          />
        </div>

        <div className="h-px" style={{ background: "var(--border)" }} />

        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border px-3 py-2.5" style={{ borderColor: "var(--border)" }}>
          <div className="min-w-0">
            <div className="text-[13px] font-medium">数据目录</div>
            <div className="mt-1 break-all font-mono text-[11px]" style={{ color: "var(--muted)" }}>
              {settings.dataDir}
            </div>
          </div>
          <Button size="sm" variant="soft" onClick={() => void openDir("root")}>
            打开目录
          </Button>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border px-3 py-2.5" style={{ borderColor: "var(--border)" }}>
          <div className="min-w-0">
            <div className="text-[13px] font-medium">OAuth 2.0 平台配置</div>
            <div className="mt-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
              为已支持 OAuth 2.0 登录的平台（当前 Gemini CLI）配置授权码 + PKCE 端点与客户端凭据
            </div>
          </div>
          <Button size="sm" variant="soft" onClick={() => setOauth2Open(true)}>
            配置平台
          </Button>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border px-3 py-2.5" style={{ borderColor: "var(--border)" }}>
          <div className="min-w-0">
            <div className="text-[13px] font-medium">迁移备份</div>
            <div className="mt-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
              共 {settings.backupCount} 份 · {formatBytes(settings.backupBytes)}，用于出问题时恢复
            </div>
          </div>
          <Button size="sm" variant="soft" onClick={() => void openDir("backups")}>
            打开备份目录
          </Button>
        </div>

        <Notice tone="info">
          <span className="inline-flex items-center gap-1.5 font-medium">
            <ShieldIcon size={14} />
            安全提示
          </span>
          <div className="mt-1">
            为支持一键切换登录，账号库会在本机保存登录凭据，但不会上传到任何服务器。
            请勿把账号库文件或导出文件发给他人；导出的账号文件等同登录态。
          </div>
        </Notice>
      </Card>

      {/* 关于 */}
      <Card className="flex flex-col gap-3">
        <SectionTitle icon={<InfoIconCircle size={16} />} title="关于 Nexum" desc="多智能体平台 · 账号与会话管理面板" />
        <div className="flex flex-wrap items-center gap-3">
          <LogoMark size={40} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <span className="brand-text text-[16px] font-semibold">Nexum</span>
              <Badge tone="neutral">v{settings.appVersion}</Badge>
              <Badge tone="ok">MIT License</Badge>
            </div>
            <div className="mt-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
              AI AGENT CONTROL · 已适配 WorkBuddy、CodeBuddy 系列及 16 个 AI 工具
            </div>
          </div>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="soft" onClick={() => void openRepo()}>
            <ExternalIcon size={14} />
            GitHub 仓库
          </Button>
        </div>
      </Card>
      <OAuth2ConfigDialog open={oauth2Open} onClose={() => setOauth2Open(false)} />
    </div>
  );
}

function SectionTitle({
  icon,
  title,
  desc,
}: {
  icon: React.ReactNode;
  title: string;
  desc: string;
}) {
  return (
    <div className="flex items-center gap-2.5">
      <span
        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg"
        style={{ background: "var(--brand-soft)", color: "var(--accent)" }}
      >
        {icon}
      </span>
      <div className="min-w-0">
        <div className="text-[13px] font-semibold">{title}</div>
        <div className="mt-0.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
          {desc}
        </div>
      </div>
    </div>
  );
}
