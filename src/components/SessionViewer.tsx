import { useEffect, useState } from "react";
import { api, type SessionItem, type SessionTranscript, type Variant } from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Button, Modal, Notice, Spinner } from "./ui";

/**
 * 只读查看单个会话的对话内容（解析本机 `projects/*.jsonl`）。
 * 用于会话管理列表与空间详情内点击某条会话时打开。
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
  const [loading, setLoading] = useState(true);
  const [data, setData] = useState<SessionTranscript | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setData(null);
    setError(null);
    api
      .sessionTranscript(variant, session.id)
      .then((r) => {
        if (!alive) return;
        setData(r);
      })
      .catch((e) => {
        if (!alive) return;
        setError(typeof e === "string" ? e : String(e));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [variant, session.id]);

  const meta = [
    session.deleted ? "回收站中的会话" : null,
    session.spaceName ? `空间 · ${session.spaceName}` : "未归入空间",
    session.groupTitle ? `任务 · ${session.groupTitle}` : null,
    session.cwdLabel ? `目录 · ${session.cwdLabel}` : null,
    formatTime(session.lastActivityAt ?? session.updatedAt),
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
      {loading ? (
        <div className="flex flex-col items-center gap-2 py-12 text-[12px]" style={{ color: "var(--muted)" }}>
          <Spinner size={16} />
          <span>正在读取会话内容…</span>
        </div>
      ) : error ? (
        <Notice tone="danger">读取会话内容失败：{error}</Notice>
      ) : !data || !data.found ? (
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
      ) : data.messages.length === 0 ? (
        <Notice tone="info">这个会话的正文文件里没有可显示的消息内容。</Notice>
      ) : (
        <div className="flex flex-col gap-3">
          {data.truncated ? (
            <Notice tone="warn">
              会话内容较长，仅显示前 {data.messages.length} 条消息（共 {data.totalMessages} 条），超长单条消息也已截断。
            </Notice>
          ) : null}
          {data.messages.map((m, i) => {
            const isUser = m.role === "user";
            const label = isUser ? "你" : m.role === "assistant" ? "助手" : m.role;
            return (
              <div key={i} className="flex flex-col gap-1">
                <div className="flex items-center gap-2 text-[11px]" style={{ color: "var(--muted)" }}>
                  <Badge tone={isUser ? "accent" : "neutral"}>{label}</Badge>
                  {m.timestamp ? <span>{formatTime(m.timestamp)}</span> : null}
                </div>
                <div
                  className="whitespace-pre-wrap break-words rounded-xl border px-3.5 py-2.5 text-[13px] leading-relaxed"
                  style={{
                    borderColor: isUser ? "var(--brand-border)" : "var(--border)",
                    background: isUser ? "var(--brand-soft)" : "var(--panel-2)",
                  }}
                >
                  {m.text}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </Modal>
  );
}
