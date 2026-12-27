import { useMemo, useState } from "react";
import { api, type AgentSessionItem } from "@/lib/api";
import { formatTime } from "@/lib/format";
import { platformMeta } from "@/lib/platformManifest";
import { createAgentSessionAdapter, type AgentSessionMeta } from "@/lib/adapters/agentSessionAdapter";
import { SessionEditDialog } from "./SessionEditDialog";
import { SessionsView } from "./SessionsView";
import { TranscriptViewer } from "./TranscriptViewer";
import { Badge, Button, Modal, Notice, TextButton } from "./ui";

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** 各应用的展示名与数据位置统一由 @/lib/platformManifest 提供（与后端注册表对齐）。 */

/** 某个 AI 工具应用的「会话管理」：查看正文、重命名、置顶、回收站、恢复、彻底删除与复制恢复命令。 */
export function AgentSessionsPage({ platformId }: { platformId: string }) {
  const meta = platformMeta(platformId);
  const fallbackName = meta?.name ?? platformId;
  const dataPath = meta?.dataPath ?? "本机会话目录";
  const adapter = useMemo(() => createAgentSessionAdapter(platformId), [platformId]);

  const toolNameOf = (r: { meta?: unknown } | null) =>
    (r?.meta as AgentSessionMeta | undefined)?.toolName ?? fallbackName;

  async function copyResume(s: AgentSessionItem, h: { ok: (t: string) => void; fail: (e: unknown) => void }) {
    if (!s.resumeCommand) return;
    const done = await copyText(s.resumeCommand);
    if (done) h.ok(`已复制恢复命令：${s.resumeCommand}`);
    else h.fail(`复制失败，请手动复制：${s.resumeCommand}`);
  }

  return (
    <SessionsView
      adapter={adapter}
      title={(r) => `${toolNameOf(r)} 会话`}
      description={(r) =>
        `管理 ${toolNameOf(r)} 保存在本机的会话（${dataPath}）：查看正文按最新消息分页加载、向上滚动加载更早历史，支持重命名、置顶、移入回收站、恢复、彻底删除，并可一键复制恢复命令继续对话。`
      }
      searchPlaceholder="搜索标题、项目目录、会话 ID 或恢复命令…"
      loadingLabel={`正在扫描 ${fallbackName} 的会话…`}
      clear={{ label: "清空搜索" }}
      renderRowActionsBefore={(row, h) =>
        row.raw.resumeCommand ? (
          <TextButton
            onClick={() => void copyResume(row.raw, h)}
            disabled={h.busy}
            title={row.raw.resumeCommand}
          >
            复制命令
          </TextButton>
        ) : null
      }
      renderEdit={(row, close, saved) => (
        <SessionEditDialog<null>
          key={row.id}
          rawTitle={row.raw.rawTitle}
          customTitle={row.raw.customTitle}
          pinned={row.raw.pinned}
          subtitle="只调整标题与置顶，不会改动原始会话文件"
          titleMaxLength={120}
          initialExtra={null}
          note={
            <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
              自定义标题与置顶保存在 Nexum 本地状态文件（~/.nexum/agent-sessions-state.json），不会改写
              {row.raw.toolName} 自己的会话文件。
            </p>
          }
          onSave={async ({ title, pin, titleChanged, pinChanged }) => {
            const patch: { title?: string; pin?: boolean } = {};
            if (titleChanged) patch.title = title;
            if (pinChanged) patch.pin = pin;
            await api.agentSessionUpdate(row.raw.tool, row.raw.sid, patch);
          }}
          onClose={close}
          onSaved={saved}
        />
      )}
      renderViewer={(row, onClose) => <AgentSessionViewer session={row.raw} onClose={onClose} />}
      footerNote={() => (
        <>
          会话正文内容不会被修改；自定义标题与置顶保存在 ~/.nexum/agent-sessions-state.json。移入回收站会把会话文件
          （含 Claude 的侧目录、Copilot 的整个会话目录、Gemini 的同名 .json/.jsonl）移动到
          ~/.nexum/trash/agent-sessions/，恢复时移回原位置；彻底删除前会自动备份到
          ~/.nexum/backups/agent-sessions/。
        </>
      )}
    />
  );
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
    formatTime(session.lastActiveAt || session.createdAt),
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
