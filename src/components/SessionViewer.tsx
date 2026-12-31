import { api, type SessionItem, type Variant } from "@/lib/api";
import { formatSessionTime } from "@/lib/format";
import { Badge, Button, Modal, Notice } from "./ui";
import { TranscriptViewer } from "./TranscriptViewer";

/**
 * 只读查看单个会话的对话内容（解析本机 `projects/*.jsonl`）。
 * 用于会话管理列表与空间详情内点击某条会话时打开：默认展示最新消息，向上滚动加载更早的消息。
 */
export function SessionViewer({
  variant,
  session,
  onClose,
}: {
  variant: Variant;
  session: SessionItem;
  onClose: () => void;
}) {
  const meta = [
    session.deleted ? "回收站中的会话" : null,
    session.spaceName ? `空间 · ${session.spaceName}` : "未归入空间",
    session.groupTitle ? `任务 · ${session.groupTitle}` : null,
    session.cwdLabel ? `目录 · ${session.cwdLabel}` : null,
    formatSessionTime(session.lastActivityAt ?? session.updatedAt),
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
          {session.pinned ? <Badge tone="accent">置顶</Badge> : null}
          {session.cloud ? <Badge tone="neutral">云端</Badge> : null}
          {!session.cloud && !session.hasBody ? <Badge tone="neutral">无正文</Badge> : null}
          {session.deleted ? <Badge tone="danger">回收站</Badge> : null}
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
        resetKey={`${variant}:${session.id}`}
        load={(before) => api.sessionTranscript(variant, session.id, before)}
        notFound={
          session.cloud ? (
            <Notice tone="info">
              这是云端会话，对话内容保存在云端，本机没有对应的本地正文文件；可以在 WorkBuddy 中打开查看。
            </Notice>
          ) : (
            <Notice tone="info">
              本机没有找到这条会话的正文文件：可能是正文已被清理，或迁移 / 合并时没有带过来，目前只保留了会话记录。
              如果确认不需要，可以在会话列表里把它移入回收站。
            </Notice>
          )
        }
        empty={<Notice tone="info">这个会话的正文文件里没有可显示的消息内容。</Notice>}
      />
    </Modal>
  );
}
