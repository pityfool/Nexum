import { useEffect, useMemo, useState } from "react";
import { api, type AgentSessionItem, type SessionDedupPreview } from "@/lib/api";
import { formatSessionTime } from "@/lib/format";
import { useFeedback } from "@/lib/hooks";
import { agentTitleWriteMode, folderKey, platformMeta } from "@/lib/platformManifest";
import {
  agentTrashMode,
  createAgentSessionAdapter,
  type AgentSessionMeta,
  type AgentTrashMode,
} from "@/lib/adapters/agentSessionAdapter";
import { ScopeBarShell } from "./AccountScope";
import { MergeIcon } from "./icons";
import { SessionDedupDialog } from "./SessionDedupDialog";
import { SessionEditDialog } from "./SessionEditDialog";
import { SessionOwnershipFields } from "./SessionOwnershipFields";
import { SessionsView } from "./SessionsView";
import { TranscriptViewer } from "./TranscriptViewer";
import { Badge, Button, Modal, Notice } from "./ui";

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** 各应用的展示名与数据位置统一由 @/lib/platformManifest 提供（与后端注册表对齐）。 */

/** 编辑会话时的归属字段：目标工作目录（= 所属空间绑定的目录）。 */
interface AgentSessionEditExtra {
  workspace: string;
}

/** 保存时是否需要真正修改工作目录（目标目录与当前不同）。 */
function wantsWorkspaceChange(currentWorkspace: string, extra: AgentSessionEditExtra): boolean {
  const next = extra.workspace.trim();
  if (!next) return false;
  return folderKey(next) !== folderKey(currentWorkspace);
}

/** 某个 AI 工具应用的「会话管理」：查看正文、重命名、置顶、调整所属空间（改工作目录）、回收站与恢复。 */
export function AgentSessionsPage({ platformId }: { platformId: string }) {
  const meta = platformMeta(platformId);
  const fallbackName = meta?.name ?? platformId;
  const dataPath = meta?.dataPath ?? "本机会话目录";
  const trashMode = agentTrashMode(platformId);
  const adapter = useMemo(() => createAgentSessionAdapter(platformId), [platformId]);
  const fb = useFeedback();
  const [dedupOpen, setDedupOpen] = useState(false);
  const [dedupLoading, setDedupLoading] = useState(false);
  const [dedupData, setDedupData] = useState<SessionDedupPreview | null>(null);
  const [dedupRunning, setDedupRunning] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);

  useEffect(() => {
    setDedupOpen(false);
    setDedupData(null);
  }, [platformId]);

  async function openDedup() {
    if (dedupLoading) return;
    setDedupOpen(true);
    setDedupData(null);
    setDedupLoading(true);
    try {
      setDedupData(await api.agentSessionsDedupPreview(platformId));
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
      const r = await api.agentSessionsDedupRun(platformId);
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

  const toolNameOf = (r: { meta?: unknown } | null) =>
    (r?.meta as AgentSessionMeta | undefined)?.toolName ?? fallbackName;

  return (
    <SessionsView
      adapter={adapter}
      feedback={fb}
      reloadKey={reloadKey}
      title="会话管理"
      description={(r) =>
        `按工具管理本机会话：重命名、置顶、调整所属空间（修改工作目录），删除后可随时从回收站恢复。当前工具 ${toolNameOf(r)} 的会话保存在 ${dataPath}。`
      }
      searchPlaceholder="搜索标题或项目目录…"
      loadingLabel="正在读取会话…"
      clear={{ label: "清空搜索" }}
      renderScopeBar={({ reload, loading, busy }) => (
        <ScopeBarShell
          busy={loading || busy}
          onRefresh={() => void reload()}
          right={
            <Button
              variant="soft"
              title="扫描重复会话（同一段对话的多份副本），把多余副本移入回收站"
              onClick={() => void openDedup()}
              disabled={busy || dedupLoading}
            >
              <MergeIcon size={15} />
              去重
            </Button>
          }
        />
      )}
      renderEdit={(row, close, saved, result) => {
        const spaces = (result?.meta as AgentSessionMeta | undefined)?.spaces ?? [];
        const currentWorkspace = (row.raw.projectDir ?? "").trim();
        return (
          <SessionEditDialog<AgentSessionEditExtra>
            key={row.id}
            rawTitle={row.raw.rawTitle}
            customTitle={row.raw.customTitle}
            pinned={row.raw.pinned}
            subtitle="只调整标题、归属与置顶，不会改动会话内容"
            titleMaxLength={120}
            initialExtra={{ workspace: currentWorkspace }}
            isExtraChanged={(e) => wantsWorkspaceChange(currentWorkspace, e)}
            savedMessage={(p) =>
              wantsWorkspaceChange(currentWorkspace, p.extra) ? "已更新会话并修改工作目录" : "会话已更新"
            }
            renderExtra={({ extra, setExtra, disabled }) => (
              <SessionOwnershipFields
                spaces={spaces}
                workspace={extra.workspace}
                onChange={(workspace) => setExtra({ workspace })}
                disabled={disabled}
                noWorkspaceTool={row.raw.tool === "agy"}
                topNotice={
                  row.raw.tool === "agy" ? (
                    <Notice tone="info">
                      Antigravity 的会话记录不保存工作目录，无法修改所属空间；仍可调整标题与置顶。
                    </Notice>
                  ) : null
                }
                spaceHint="所属空间按会话的工作目录（projectDir）归属；换到别的空间后，保存时会把工作目录改成该空间绑定的目录"
              />
            )}
            onSave={async ({ title, pin, extra, titleChanged, pinChanged }) => {
              // 先做高风险的工作目录迁移（会搬移会话文件 / 改写平台原始存储），
              // 成功后再写标题与置顶，避免迁移失败时标题已经落盘造成部分生效。
              if (wantsWorkspaceChange(currentWorkspace, extra)) {
                await api.agentSessionSetWorkspace(row.raw.tool, row.raw.sid, extra.workspace.trim());
              }
              const patch: { title?: string; pin?: boolean } = {};
              if (titleChanged) {
                if (agentTitleWriteMode(row.raw.tool) === "native") {
                  // 原生标题字段：直接写回工具原始存储；只有工具 / 会话格式没有该字段时才退回本地覆盖层
                  const r = await api.agentSessionSetTitle(row.raw.tool, row.raw.sid, title);
                  if (!r.native) patch.title = title;
                } else {
                  patch.title = title;
                }
              }
              if (pinChanged) patch.pin = pin;
              if (Object.keys(patch).length > 0) await api.agentSessionUpdate(row.raw.tool, row.raw.sid, patch);
            }}
            onClose={close}
            onSaved={saved}
          />
        );
      }}
      renderViewer={(row, onClose) => <AgentSessionViewer session={row.raw} onClose={onClose} />}
      renderExtra={() => (
        <SessionDedupDialog
          open={dedupOpen}
          loading={dedupLoading}
          data={dedupData}
          running={dedupRunning}
          scopeLabel="当前工具"
          backupHint="执行前会自动备份受影响的数据"
          onClose={() => setDedupOpen(false)}
          onRun={() => void runDedup()}
        />
      )}
      footerNote={() => (
        <>
          会话正文内容不会被修改；有原生标题字段的工具重命名会写回其自身会话存储（改写前备份到
          ~/.nexum/backups/agent-sessions/），Gemini CLI / DeepSeek Harness / Antigravity 等没有标题字段的工具与置顶保存在
          ~/.nexum/agent-sessions-state.json。在「编辑会话」里修改所属空间会真正改写该工具原始会话存储里的工作目录字段（改写前自动备份到
          ~/.nexum/backups/agent-sessions/）。{trashFooter(trashMode)}
        </>
      )}
    />
  );
}

/** 按回收站形态给出底部说明（虚拟 / 混合 / 文件型），避免把 SQLite 虚拟回收站写成搬移文件。 */
function trashFooter(mode: AgentTrashMode): string {
  if (mode === "virtual") {
    return "移入回收站是虚拟的：只在 ~/.nexum/agent-sessions-state.json 中标记删除，不会移动或改写工具数据库文件；彻底删除前会自动备份数据库到 ~/.nexum/backups/agent-sessions/，再清理库内记录并保留隐藏标记。";
  }
  if (mode === "mixed") {
    return "SQLite 型会话采用虚拟回收站（只在 ~/.nexum/agent-sessions-state.json 中标记，不改动数据库）；旧版文件型会话连同会话文件移动到 ~/.nexum/trash/agent-sessions/，恢复时移回原位置；彻底删除前自动备份。";
  }
  return "移入回收站会把会话文件（含 Claude 的侧目录、Copilot 的整个会话目录、Gemini 的同名 .json/.jsonl）移动到 ~/.nexum/trash/agent-sessions/，恢复时移回原位置；彻底删除前会自动备份。";
}

/** 查看单条会话的对话内容：默认最新消息，向上滚动懒加载更早的消息。 */
function AgentSessionViewer({
  session,
  onClose,
}: {
  session: AgentSessionItem;
  onClose: () => void;
}) {
  const [copyHint, setCopyHint] = useState<string | null>(null);
  const meta = [
    session.toolName,
    session.projectName ? `项目 · ${session.projectName}` : null,
    formatSessionTime(session.lastActiveAt || session.createdAt),
  ]
    .filter(Boolean)
    .join(" · ");

  async function copyResume() {
    if (!session.resumeCommand) return;
    const done = await copyText(session.resumeCommand);
    setCopyHint(done ? `已复制：${session.resumeCommand}` : `复制失败，请手动复制：${session.resumeCommand}`);
  }

  return (
    <Modal
      open
      onClose={onClose}
      title={
        <span className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 break-words">{session.title}</span>
          <Badge tone="neutral">{session.toolName}</Badge>
          {session.pinned ? <Badge tone="accent">置顶</Badge> : null}
          {session.deletedAt !== null ? <Badge tone="danger">回收站</Badge> : null}
        </span>
      }
      subtitle={meta}
      width={760}
      footer={
        <>
          <span className="mr-auto text-[11px]" style={{ color: "var(--muted)" }}>
            {copyHint ?? "只读查看，不会修改会话内容"}
          </span>
          {session.resumeCommand ? (
            <Button variant="soft" onClick={() => void copyResume()}>
              复制恢复命令
            </Button>
          ) : null}
          <Button variant="soft" onClick={onClose}>
            关闭
          </Button>
        </>
      }
    >
      {session.projectDir || session.resumeCommand ? (
        <div
          className="mb-3 flex flex-col gap-1 rounded-xl border px-3 py-2 text-[11.5px]"
          style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
        >
          {session.projectDir ? (
            <span className="break-all" style={{ color: "var(--muted)" }}>
              项目目录：{session.projectDir}
            </span>
          ) : null}
          {session.resumeCommand ? (
            <span className="break-all" style={{ color: "var(--muted)" }}>
              恢复命令：{session.resumeCommand}
            </span>
          ) : null}
        </div>
      ) : null}
      <TranscriptViewer
        resetKey={`${session.tool}:${session.sid}`}
        load={(before) => api.agentSessionTranscript(session.tool, session.sid, before)}
        notFound={
          <Notice tone="info">
            本机没有找到这条会话的正文文件，可能已被对应的工具清理或移动。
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
