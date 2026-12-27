import { useState, type ReactNode } from "react";
import type { SettingsPayload, UpdateInfo } from "@/lib/api";
import { api } from "@/lib/api";
import { errText } from "@/lib/format";
import { Badge, Button, Card, Notice, Spinner, Switch } from "./ui";
import { CheckCircleIcon, DownloadIcon, ExternalIcon, RefreshIcon } from "./icons";

function formatDate(iso?: string): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleDateString("zh-CN", { year: "numeric", month: "long", day: "numeric" });
}

function formatTime(ms?: number): string {
  if (!ms) return "";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  return d.toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" });
}

function formatSize(bytes: number): string {
  if (!bytes) return "";
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

export function UpdatesPage({
  settings,
  update,
  checking,
  onCheck,
  onToggleAuto,
}: {
  settings: SettingsPayload;
  update: UpdateInfo | null;
  checking: boolean;
  onCheck: () => void;
  onToggleAuto: (v: boolean) => void;
}) {
  const [openError, setOpenError] = useState<string | null>(null);

  async function openUrl(url?: string | null) {
    if (!url) return;
    setOpenError(null);
    try {
      await api.openUrl(url);
    } catch (e) {
      setOpenError(errText(e));
    }
  }

  const hasUpdate = !!(update?.ok && update.hasUpdate);
  const upToDate = !!(update?.ok && !update.hasUpdate);
  const failed = !!(update && !update.ok);

  const statusLine = checking
    ? "正在检查更新…"
    : hasUpdate
    ? `发现新版本 v${update?.latest}，建议更新`
    : upToDate
    ? "当前已是最新版本"
    : failed
    ? "检查更新失败"
    : "点击右侧按钮检查是否有新版本";

  return (
    <div className="flex flex-col gap-3">
      <Card className="flex flex-col gap-3">
        {/* 版本信息 */}
        <div className="flex flex-wrap items-center gap-3.5">
          <div
            className="flex h-12 w-12 shrink-0 items-center justify-center rounded-xl text-white"
            style={{ background: "var(--brand-grad)", boxShadow: "0 12px 28px -14px var(--ring)" }}
          >
            <DownloadIcon size={24} />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[15px] font-semibold">Nexum</span>
              <Badge tone="neutral">当前版本 v{settings.appVersion}</Badge>
              {hasUpdate ? (
                <Badge tone="accent" dot>
                  有新版本
                </Badge>
              ) : upToDate ? (
                <Badge tone="ok" dot>
                  已是最新
                </Badge>
              ) : null}
            </div>
            <p className="mt-1 text-[12px]" style={{ color: "var(--muted)" }}>
              {statusLine}
            </p>
          </div>
          <Button variant="soft" onClick={onCheck} disabled={checking}>
            {checking ? <Spinner size={14} /> : <RefreshIcon size={15} />}
            {checking ? "检查中…" : "检查更新"}
          </Button>
        </div>

        {/* 发现新版本 */}
        {hasUpdate && update ? (
          <>
            <div
              className="rounded-xl border p-3"
              style={{ borderColor: "var(--brand-border)", background: "var(--brand-soft)" }}
            >
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="min-w-0">
                  <div className="text-[14px] font-semibold">发现新版本 v{update.latest}</div>
                  <div className="mt-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
                    {update.title ? `${update.title} · ` : ""}
                    {update.publishedAt ? `发布于 ${formatDate(update.publishedAt)}` : ""}
                    {update.prerelease ? " · 预览版" : ""}
                  </div>
                </div>
                <div className="flex flex-wrap gap-2">
                  {update.downloadUrl ? (
                    <Button onClick={() => void openUrl(update.downloadUrl)}>
                      <DownloadIcon size={15} />
                      下载安装包
                    </Button>
                  ) : null}
                  {update.url ? (
                    <Button variant="soft" onClick={() => void openUrl(update.url)}>
                      <ExternalIcon size={14} />
                      打开发布页
                    </Button>
                  ) : null}
                </div>
              </div>
              {update.downloadName ? (
                <div className="mt-2.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
                  推荐下载：{update.downloadName}
                  {update.assets?.find((a) => a.name === update.downloadName)
                    ? `（${formatSize(update.assets.find((a) => a.name === update.downloadName)?.size || 0)}）`
                    : ""}
                  。下载后运行安装包即可覆盖安装，账号与设置不会丢失。
                </div>
              ) : null}
            </div>

            {update.notes ? (
              <div>
                <div className="mb-2 text-[12px] font-medium" style={{ color: "var(--muted)" }}>
                  更新说明
                </div>
                <div
                  className="max-h-[280px] overflow-auto rounded-xl border px-3.5 py-3 text-[12px] leading-relaxed"
                  style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                >
                  <ReleaseNotes text={update.notes} />
                </div>
              </div>
            ) : null}

            {update.assets && update.assets.length > 0 ? (
              <details className="rounded-xl border px-3.5 py-3" style={{ borderColor: "var(--border)" }}>
                <summary className="cursor-pointer select-none text-[12px] font-medium">
                  全部安装包（{update.assets.length}）
                </summary>
                <div className="mt-2.5 flex flex-col gap-1.5">
                  {update.assets.map((a) => (
                    <div
                      key={a.name}
                      className="flex items-center gap-3 rounded-lg px-2 py-1.5"
                      style={{ background: "var(--panel-2)" }}
                    >
                      <span className="min-w-0 flex-1 truncate text-[12px]">{a.name}</span>
                      <span className="shrink-0 text-[11px]" style={{ color: "var(--muted)" }}>
                        {formatSize(a.size)}
                      </span>
                      <Button size="sm" variant="soft" onClick={() => void openUrl(a.url)}>
                        下载
                      </Button>
                    </div>
                  ))}
                </div>
              </details>
            ) : null}
          </>
        ) : null}

        {/* 已是最新 */}
        {upToDate && update ? (
          <Notice tone="ok">
            <span className="inline-flex items-center gap-1.5 font-medium">
              <CheckCircleIcon size={15} />
              当前已是最新版本（v{update.current}）
            </span>
            {update.checkedAt ? (
              <span className="ml-2 opacity-80">上次检查：{formatTime(update.checkedAt)}</span>
            ) : null}
          </Notice>
        ) : null}

        {/* 检查失败 */}
        {failed && update ? (
          <Notice tone="warn">
            <div>
              <span className="font-medium">检查更新失败：</span>
              {update.error || "未知错误"}
              <div className="mt-1 opacity-90">
                不影响正常使用。若网络受限，可在「设置 → 通用 → 网络代理」中填写代理后重试。
              </div>
            </div>
          </Notice>
        ) : null}

        {openError ? <Notice tone="danger">{openError}</Notice> : null}
      </Card>

      {/* 更新偏好 */}
      <Card className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <div className="text-[13px] font-medium">启动时自动检查更新</div>
          <div className="mt-0.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
            有新版本时在这里和侧边栏提示，不会自动下载或安装
          </div>
        </div>
        <Switch checked={settings.checkUpdatesOnStart} onChange={onToggleAuto} />
      </Card>

      <div
        className="flex flex-wrap items-center justify-between gap-2 px-1 text-[11px]"
        style={{ color: "var(--muted)" }}
      >
        <span>更新来源：GitHub Releases · {settings.repoUrl.replace(/^https?:\/\//, "")}</span>
        <button
          type="button"
          className="inline-flex items-center gap-1 underline-offset-2 hover:underline"
          onClick={() => void openUrl(settings.repoUrl + "/releases")}
        >
          查看全部版本
          <ExternalIcon size={12} />
        </button>
      </div>
    </div>
  );
}

/** 轻量渲染 Release 说明里的常见 Markdown：标题、列表、粗体、行内代码、分隔线。 */
function ReleaseNotes({ text }: { text: string }) {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let bullets: string[] = [];

  const flush = () => {
    if (bullets.length === 0) return;
    const items = bullets;
    bullets = [];
    blocks.push(
      <ul key={`ul-${blocks.length}`} className="my-1.5 flex flex-col gap-1.5">
        {items.map((b, i) => (
          <li key={i} className="flex gap-2">
            <span
              className="mt-[6px] h-1 w-1 shrink-0 rounded-full"
              style={{ background: "var(--muted)" }}
            />
            <span className="min-w-0 flex-1">{renderInline(b)}</span>
          </li>
        ))}
      </ul>
    );
  };

  lines.forEach((raw, i) => {
    const line = raw.trim();
    if (!line) {
      flush();
      return;
    }
    if (line.startsWith("### ")) {
      flush();
      blocks.push(
        <div key={i} className="mt-3 mb-1 text-[12.5px] font-semibold">
          {renderInline(line.slice(4))}
        </div>
      );
    } else if (line.startsWith("## ")) {
      flush();
      blocks.push(
        <div key={i} className="mt-3 mb-1 text-[13px] font-semibold first:mt-0">
          {renderInline(line.slice(3))}
        </div>
      );
    } else if (line.startsWith("# ")) {
      flush();
      blocks.push(
        <div key={i} className="mb-1 text-[13px] font-semibold">
          {renderInline(line.slice(2))}
        </div>
      );
    } else if (line === "---" || line === "***") {
      flush();
      blocks.push(<div key={i} className="my-2 h-px" style={{ background: "var(--border)" }} />);
    } else if (/^[-*]\s+/.test(line)) {
      bullets.push(line.replace(/^[-*]\s+/, ""));
    } else {
      flush();
      blocks.push(
        <p key={i} className="my-1">
          {renderInline(line)}
        </p>
      );
    }
  });
  flush();

  return <>{blocks}</>;
}

/** 行内格式：**粗体** 与 `代码`。 */
function renderInline(text: string): ReactNode {
  const parts = text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g).filter(Boolean);
  return parts.map((p, i) => {
    if (p.startsWith("**") && p.endsWith("**")) {
      return <strong key={i}>{p.slice(2, -2)}</strong>;
    }
    if (p.startsWith("`") && p.endsWith("`")) {
      return (
        <code
          key={i}
          className="rounded px-1 py-0.5 font-mono text-[11px]"
          style={{ background: "var(--panel)", border: "1px solid var(--border)" }}
        >
          {p.slice(1, -1)}
        </code>
      );
    }
    return <span key={i}>{p}</span>;
  });
}
