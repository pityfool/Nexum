import { useEffect, useMemo, useState } from "react";
import {
  api,
  type SessionDedupPreview,
  type ToolSessionItem,
  type WorkspaceMigrateResult,
} from "@/lib/api";
import { formatSessionTime } from "@/lib/format";
import { useFeedback } from "@/lib/hooks";
import { folderKey, toolSourceOf } from "@/lib/platformManifest";
import { createToolSessionAdapter, type ToolSessionMeta } from "@/lib/adapters/toolSessionAdapter";
import { ScopeBarShell } from "./AccountScope";
import { ConfirmDialog } from "./ConfirmDialog";
import { MergeIcon } from "./icons";
import { SessionDedupDialog } from "./SessionDedupDialog";
import { SessionEditDialog } from "./SessionEditDialog";
import { SessionOwnershipFields } from "./SessionOwnershipFields";
import { SessionsView } from "./SessionsView";
import { TranscriptViewer } from "./TranscriptViewer";
import { Badge, Button, Modal, Notice, inputStyle } from "./ui";

/** 编辑会话时的归属字段：选中空间绑定的目标工作目录（= 会话所属空间）。 */
interface ToolSessionEditExtra {
  workspace: string;
}

/** 保存时是否需要真正迁移工作目录（目标目录与当前目录不同）。 */
function wantsMigrate(currentWorkspace: string, extra: ToolSessionEditExtra): boolean {
  const next = extra.workspace.trim();
  if (!next) return false;
  return folderKey(next) !== folderKey(currentWorkspace);
}

/** 工具平台会话管理：搜索、账号筛选、正常 / 回收站、重命名、置顶、调整所属空间与工作目录、删除与恢复。 */
export function ToolSessionsPage({ platformId }: { platformId: string }) {
  const source = toolSourceOf(platformId);
  const adapter = useMemo(() => createToolSessionAdapter(platformId), [platformId]);
  const fb = useFeedback();
  const [uidFilter, setUidFilter] = useState("all");
  const [migrateResult, setMigrateResult] = useState<WorkspaceMigrateResult | null>(null);
  // 去重弹窗：打开时先只读扫描正文指纹，确认后把多余副本移入回收站
  const [dedupOpen, setDedupOpen] = useState(false);
  const [dedupLoading, setDedupLoading] = useState(false);
  const [dedupData, setDedupData] = useState<SessionDedupPreview | null>(null);
  const [dedupRunning, setDedupRunning] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);
  // 旧会话 → 插件 5.1（catalog）格式迁移确认
  const [v51Open, setV51Open] = useState(false);
  const [v51Busy, setV51Busy] = useState(false);
  const isExtSource = source === "vscode-ext" || source === "codebuddy-ide";

  useEffect(() => {
    setUidFilter("all");
    setMigrateResult(null);
    setDedupOpen(false);
    setDedupData(null);
    setV51Open(false);
  }, [platformId]);

  const filters = useMemo(() => ({ uid: uidFilter }), [uidFilter]);
  const dedupUid = uidFilter === "all" ? undefined : uidFilter;

  async function openDedup() {
    if (dedupLoading) return;
    setDedupOpen(true);
    setDedupData(null);
    setDedupLoading(true);
    try {
      setDedupData(await api.toolSessionsDedupPreview(source, dedupUid));
    } catch (e) {
      fb.fail(e);
      setDedupOpen(false);
    } finally {
      setDedupLoading(false);
    }
  }

  async function runDedup() {
    if (!dedupData || dedupData.duplicates === 0 || dedupRunning) return;
    setDedupRunning(true);
    try {
      const r = await api.toolSessionsDedupRun(source, dedupUid);
      setDedupOpen(false);
      const fail = r.failed?.length ? `；失败明细：${r.failed.slice(0, 3).join("；")}` : "";
      fb.ok(
        r.hidden > 0
          ? `已将 ${r.hidden} 条重复会话（${r.groups} 组）移入回收站，可在「回收站」中恢复或彻底删除${fail}`
          : `没有需要移入回收站的重复会话${fail}`
      );
      setReloadKey((k) => k + 1);
    } catch (e) {
      fb.fail(e);
    } finally {
      setDedupRunning(false);
    }
  }

  async function runV51Migrate() {
    if (v51Busy) return;
    setV51Busy(true);
    try {
      const r = await api.toolSessionsMigrateToV51(source);
      setV51Open(false);
      const parts: string[] = [];
      if (r.migrated > 0) parts.push(`已把 ${r.migrated} 条旧会话迁到插件 5.1 格式`);
      if (r.jsonlWritten > 0) parts.push(`新写正文 ${r.jsonlWritten} 条`);
      if (r.rowsInserted > 0) parts.push(`补目录记录 ${r.rowsInserted} 条`);
      if (r.runtimeRepaired && r.runtimeRepaired > 0)
        parts.push(`修复 ${r.runtimeRepaired} 条 5.1 正文关联`);
      if (r.legacyCleaned > 0) parts.push(`已备份并清除 ${r.legacyCleaned} 条旧副本`);
      if (r.cleanedOnly > 0) parts.push(`其中 ${r.cleanedOnly} 条仅清理了旧索引残留`);
      if (r.skipped.length > 0) parts.push(`${r.skipped.length} 条跳过（${r.skipped[0]?.reason ?? "无工作区信息"}）`);
      if (r.failed.length > 0) parts.push(`${r.failed.length} 条失败（${r.failed[0]?.error ?? "未知错误"}）`);
      const msg = parts.length > 0 ? parts.join("，") : "没有需要迁移的旧会话";
      if (r.failed.length > 0) fb.fail(new Error(msg));
      else fb.ok(msg);
      setReloadKey((k) => k + 1);
    } catch (e) {
      fb.fail(e);
    } finally {
      setV51Busy(false);
    }
  }

  return (
    <SessionsView
      adapter={adapter}
      feedback={fb}
      reloadKey={reloadKey}
      title="会话管理"
      description="按账号管理本机会话：重命名、置顶、调整所属空间（迁移工作目录），删除后可随时从回收站恢复。"
      searchPlaceholder="搜索标题或目录…"
      loadingLabel="正在读取会话…"
      searchDebounceMs={250}
      filters={filters}
      clear={{ label: "清空搜索" }}
      renderScopeBar={({ reload, loading, busy, result }) => {
        const accounts = (result?.meta as ToolSessionMeta | undefined)?.accounts ?? [];
        return (
          <ScopeBarShell
            busy={loading || busy}
            onRefresh={() => void reload()}
            left={
              <select
                aria-label="选择账号"
                value={uidFilter}
                onChange={(e) => setUidFilter(e.target.value)}
                style={{ ...inputStyle, width: 210, padding: "7px 10px" }}
              >
                <option value="all">全部账号</option>
                {accounts.map((a) => (
                  <option key={a.uid} value={a.uid}>
                    {a.label}
                  </option>
                ))}
              </select>
            }
            right={
              <>
                {isExtSource ? (
                  <Button
                    variant="soft"
                    title="把旧版 history 索引里的会话迁到插件 5.1 的 codebuddy.db + jsonl 格式，迁完备份并删除旧副本"
                    onClick={() => setV51Open(true)}
                    disabled={busy || v51Busy}
                  >
                    迁移到 5.1
                  </Button>
                ) : null}
                <Button
                  variant="soft"
                  title="扫描重复会话（同一段对话的多份副本），把多余副本移入回收站"
                  onClick={() => void openDedup()}
                  disabled={busy || dedupLoading}
                >
                  <MergeIcon size={15} />
                  去重
                </Button>
              </>
            }
          />
        );
      }}
      renderEdit={(row, close, saved, result) => {
        const s = row.raw;
        const spaces = (result?.meta as ToolSessionMeta | undefined)?.spaces ?? [];
        const currentWorkspace = (s.workspace ?? "").trim();
        return (
          <SessionEditDialog<ToolSessionEditExtra>
            key={row.id}
            rawTitle={s.rawTitle}
            customTitle={s.customTitle}
            pinned={s.pinned}
            subtitle="只调整标题、归属与置顶，不会改动会话内容"
            titleMaxLength={120}
            initialExtra={{ workspace: currentWorkspace }}
            isExtraChanged={(e) => wantsMigrate(currentWorkspace, e)}
            savedMessage={(p) => (wantsMigrate(currentWorkspace, p.extra) ? "已更新会话并迁移工作目录" : "会话已更新")}
            renderExtra={({ extra, setExtra, disabled }) => (
              <SessionOwnershipFields
                spaces={spaces}
                workspace={extra.workspace}
                onChange={(workspace) => setExtra({ workspace })}
                disabled={disabled}
                spaceHint="所属空间按会话的工作目录归属；换到别的空间后，保存时会把会话迁到该空间绑定的工作目录"
              />
            )}
            onSave={async ({ title, pin, extra, titleChanged, pinChanged }) => {
              // 先做高风险的工作目录迁移（会搬移正文目录 / 改写平台原始数据），
              // 成功后再写标题与置顶，避免迁移失败时标题已经落盘造成部分生效。
              if (wantsMigrate(currentWorkspace, extra)) {
                const r = await api.toolSessionMigrateWorkspace(source, s.id, extra.workspace.trim());
                setMigrateResult(r);
              }
              const patch: { title?: string; pin?: boolean } = {};
              if (titleChanged) patch.title = title;
              if (pinChanged) patch.pin = pin;
              if (Object.keys(patch).length > 0) await api.toolSessionUpdate(source, s.id, patch);
            }}
            onClose={close}
            onSaved={saved}
          />
        );
      }}
      renderViewer={(row, onClose) => <ToolSessionViewer source={source} session={row.raw} onClose={onClose} />}
      footerNote={(result) =>
        result?.canEdit
          ? "点击会话标题或内容区可查看对话记录（只读）。重命名 / 置顶 / 删除都可以直接操作：有目录记录的扩展会话写入 codebuddy.db（沿用扩展的 revision 与写入方标记），只存在于旧版索引的会话写入历史索引与本地状态，CLI 会话写入 .jsonl 与本地状态；在「编辑会话」里修改所属空间会真正改写平台原始数据（搬迁目录 / 文件 + 更新数据库工作区字段，迁移前自动备份）。会话正文内容不会被修改，彻底删除前会自动备份。"
          : "点击会话标题或内容区可查看对话记录（只读）。"
      }
      renderExtra={() => (
        <>
          <ConfirmDialog
            open={v51Open}
            title="迁移旧会话到插件 5.1 格式"
            busy={v51Busy}
            confirmLabel="开始迁移"
            busyLabel="正在迁移…"
            variant="primary"
            width={560}
            onCancel={() => setV51Open(false)}
            onConfirm={() => void runV51Migrate()}
          >
            <div className="flex flex-col gap-2 text-[12.5px] leading-relaxed">
              <span>
                把仍停留在旧版 <code>history/index.json</code> 里的会话，统一迁移到插件 5.1
                的存储格式：
              </span>
              <span>
                · 正文转成 <code>~/.codebuddy/projects/&lt;工作区&gt;/&lt;会话ID&gt;.jsonl</code>
                （与当前插件导出的行结构一致）；
              </span>
              <span>
                · 在 <code>codebuddy.db</code> 补齐会话目录记录并绑定 <code>runtime_provider = cbc</code>
                （否则插件点开时会去旧 history 找正文并报错），含标题 / 自定义标题 / 置顶 /
                回收站状态，递增 revision；
              </span>
              <span>
                · 迁移成功后，<b>备份并彻底删除旧版 history 会话目录与索引条目</b>，避免两套数据长期并存。
              </span>
              <span style={{ color: "var(--muted)" }}>
                执行前会自动备份 codebuddy.db 与将被清理的旧会话目录到
                ~/.nexum/backups/tool-sessions/；单条失败会回滚本次新建的正文与目录记录，
                并从备份恢复旧副本，可重复点击重试（幂等）。
              </span>
            </div>
          </ConfirmDialog>
          <SessionDedupDialog
            open={dedupOpen}
            loading={dedupLoading}
            data={dedupData}
            running={dedupRunning}
            scopeLabel={uidFilter === "all" ? "当前平台" : "所选账号下"}
            onClose={() => setDedupOpen(false)}
            onRun={() => void runDedup()}
          />
          {migrateResult ? (
            <WorkspaceMigrateResultDialog result={migrateResult} onClose={() => setMigrateResult(null)} />
          ) : null}
        </>
      )}
    />
  );
}

/** 迁移执行后的结果详情（成功 / 无需迁移 / 步骤 / 告警 / 备份位置）。 */
function WorkspaceMigrateResultDialog({
  result,
  onClose,
}: {
  result: WorkspaceMigrateResult;
  onClose: () => void;
}) {
  const title = result.changed ? "迁移完成" : "无需迁移";
  const summary = result.changed
    ? "会话已迁移到新的工作目录，平台原始数据已同步更新。"
    : "这条会话的正文已在目标工作区目录里，本次没有搬迁任何文件（未改写原平台数据）。";

  return (
    <Modal
      open
      onClose={onClose}
      title={title}
      subtitle={result.changed ? "已改写平台原始数据" : "未改动平台数据"}
      width={560}
      footer={<Button onClick={onClose}>完成</Button>}
    >
      <div className="flex flex-col gap-3">
        <Notice tone={result.changed ? "ok" : "info"}>{summary}</Notice>
        <div className="flex flex-col gap-1.5 text-[12px]" style={{ color: "var(--muted)" }}>
          {result.from ? (
            <div className="break-all">
              <span className="font-medium" style={{ color: "var(--text)" }}>
                原目录：
              </span>
              {result.from}
            </div>
          ) : null}
          <div className="break-all">
            <span className="font-medium" style={{ color: "var(--text)" }}>
              新目录：
            </span>
            {result.to}
          </div>
          {result.changed && result.oldDir && result.newDir ? (
            <div className="break-all">
              <span className="font-medium" style={{ color: "var(--text)" }}>
                目录位置：
              </span>
              {result.newDir}
            </div>
          ) : null}
        </div>
        {result.steps.length > 0 ? (
          <div>
            <div className="mb-1 text-[12px] font-medium">执行步骤</div>
            <ul className="flex flex-col gap-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
              {result.steps.map((s, i) => (
                <li key={i} className="flex gap-1.5">
                  <span>·</span>
                  <span className="break-all">{s}</span>
                </li>
              ))}
            </ul>
          </div>
        ) : null}
        {result.warnings.length > 0 ? (
          <Notice tone="warn">
            <ul className="flex flex-col gap-1">
              {result.warnings.map((w, i) => (
                <li key={i} className="break-all">
                  {w}
                </li>
              ))}
            </ul>
          </Notice>
        ) : null}
        {result.backup ? (
          <p className="break-all text-[11px]" style={{ color: "var(--muted)" }}>
            迁移前备份：{result.backup}
          </p>
        ) : null}
      </div>
    </Modal>
  );
}

/** 只读查看单条工具会话的对话内容：默认最新消息，向上滚动懒加载更早的消息。 */
function ToolSessionViewer({
  source,
  session,
  onClose,
}: {
  source: string;
  session: ToolSessionItem;
  onClose: () => void;
}) {
  const meta = [
    session.uid ? session.accountLabel : null,
    session.workspace ? `工作区 · ${session.workspace}` : null,
    session.messageCount > 0 ? `${session.messageCount} 条消息` : null,
    formatSessionTime(session.lastMessageAt || session.createdAt),
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <Modal
      open
      onClose={onClose}
      title={
        <span className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 break-words">{session.title}</span>
          {session.type ? <Badge tone="neutral">{session.type}</Badge> : null}
          {session.model ? <Badge tone="neutral">{session.model}</Badge> : null}
        </span>
      }
      subtitle={meta}
      width={760}
      footer={
        <>
          <span className="mr-auto text-[11px]" style={{ color: "var(--muted)" }}>
            只读查看，不会修改会话内容
          </span>
          <Button variant="soft" onClick={onClose}>
            关闭
          </Button>
        </>
      }
    >
      <TranscriptViewer
        resetKey={`${source}:${session.id}`}
        load={(before) => api.toolSessionTranscript(source, session.id, before)}
        notFound={
          <Notice tone="info">
            本机没有找到这条会话的正文文件，可能已被清理或只保留了索引记录。
          </Notice>
        }
        empty={
          <Notice tone="info">
            这个会话里没有可显示的用户 / 助手消息（可能只有工具调用，或对话尚未开始）。
          </Notice>
        }
      />
    </Modal>
  );
}
