import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import type { TranscriptMessage, TranscriptPage } from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Notice, Spinner } from "./ui";

function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

/**
 * 会话正文懒加载视图：首屏只展示最新一页，向上滚动到顶时按游标加载更早一页。
 * 较早一页插入后会补偿滚动高度，保持当前阅读位置不跳动。
 */
export function TranscriptViewer({
  resetKey,
  load,
  notFound,
  empty,
}: {
  /** 切换会话时变化，用于重置状态并重新加载最新一页。 */
  resetKey: string;
  /** 加载一页正文：`null` 取最新一页，传入游标取更早一页。 */
  load: (before: number | null) => Promise<TranscriptPage>;
  notFound: ReactNode;
  empty: ReactNode;
}) {
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [found, setFound] = useState(false);
  const [messages, setMessages] = useState<TranscriptMessage[]>([]);
  const [total, setTotal] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [cursor, setCursor] = useState<number | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const [moreError, setMoreError] = useState<string | null>(null);

  const loadRef = useRef(load);
  loadRef.current = load;
  const scrollRef = useRef<HTMLDivElement | null>(null);
  /** 首屏加载完成后需要滚到底部（最新消息）。 */
  const pendingBottomRef = useRef(false);
  /** 插入较早一页前的滚动高度 / 位置，用于补偿保持视图不跳。 */
  const anchorRef = useRef<{ oldHeight: number; oldTop: number } | null>(null);
  const loadingMoreRef = useRef(false);
  const hasMoreRef = useRef(false);
  const cursorRef = useRef<number | null>(null);
  const moreErrorRef = useRef<string | null>(null);
  const genRef = useRef(0);

  hasMoreRef.current = hasMore;
  cursorRef.current = cursor;
  moreErrorRef.current = moreError;

  // 切换会话：重新加载最新一页
  useEffect(() => {
    const gen = ++genRef.current;
    let alive = true;
    setLoading(true);
    setError(null);
    setFound(false);
    setMessages([]);
    setTotal(0);
    setHasMore(false);
    setCursor(null);
    setLoadingMore(false);
    setMoreError(null);
    loadingMoreRef.current = false;
    anchorRef.current = null;
    pendingBottomRef.current = true;
    loadRef
      .current(null)
      .then((r) => {
        if (!alive || gen !== genRef.current) return;
        setFound(r.found);
        setTotal(r.totalMessages);
        setHasMore(r.hasMore);
        setCursor(r.nextCursor);
        setMessages(r.messages);
      })
      .catch((e) => {
        if (!alive || gen !== genRef.current) return;
        setError(errText(e));
      })
      .finally(() => {
        if (alive && gen === genRef.current) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [resetKey]);

  async function loadOlder(force = false) {
    const before = cursorRef.current;
    if (before === null || loadingMoreRef.current || !hasMoreRef.current) return;
    if (!force && moreErrorRef.current) return;
    loadingMoreRef.current = true;
    const gen = genRef.current;
    setLoadingMore(true);
    setMoreError(null);
    const el = scrollRef.current;
    const oldHeight = el?.scrollHeight ?? 0;
    const oldTop = el?.scrollTop ?? 0;
    try {
      const r = await loadRef.current(before);
      if (gen !== genRef.current) return;
      if (!r.found) {
        setHasMore(false);
        setCursor(null);
        return;
      }
      if (el) anchorRef.current = { oldHeight, oldTop };
      setMessages((prev) => {
        const seen = new Set(prev.map((m) => m.seq));
        const older = r.messages.filter((m) => !seen.has(m.seq));
        return [...older, ...prev];
      });
      setTotal(r.totalMessages);
      setHasMore(r.hasMore);
      setCursor(r.nextCursor);
    } catch (e) {
      if (gen === genRef.current) setMoreError(errText(e));
    } finally {
      loadingMoreRef.current = false;
      if (gen === genRef.current) setLoadingMore(false);
    }
  }

  // 首屏滚到最新消息；插入更早消息后补偿滚动位置；内容不足一屏时自动继续加载更早的消息
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    if (pendingBottomRef.current && messages.length > 0) {
      pendingBottomRef.current = false;
      el.scrollTop = el.scrollHeight;
      return;
    }
    const anchor = anchorRef.current;
    if (anchor) {
      anchorRef.current = null;
      el.scrollTop = anchor.oldTop + (el.scrollHeight - anchor.oldHeight);
      return;
    }
    if (
      !loading &&
      hasMore &&
      !loadingMore &&
      !moreError &&
      el.scrollHeight <= el.clientHeight + 8
    ) {
      void loadOlder();
    }
  });

  function handleScroll() {
    if (loadingMoreRef.current || !hasMoreRef.current || moreErrorRef.current) return;
    const el = scrollRef.current;
    if (!el) return;
    // 滚动到接近顶部时加载更早的一页
    if (el.scrollTop <= 80) void loadOlder();
  }

  if (loading) {
    return (
      <div className="flex flex-col items-center gap-2 py-12 text-[12px]" style={{ color: "var(--muted)" }}>
        <Spinner size={16} />
        <span>正在读取会话内容…</span>
      </div>
    );
  }
  if (error) return <Notice tone="danger">读取会话内容失败：{error}</Notice>;
  if (!found) return <>{notFound}</>;
  if (messages.length === 0) return <>{empty}</>;

  return (
    <div
      ref={scrollRef}
      onScroll={handleScroll}
      className="max-h-[62vh] overflow-y-auto overscroll-contain pr-1"
    >
      <div className="flex flex-col gap-3 pb-1">
        <div
          className="flex items-center justify-center gap-1.5 py-1 text-center text-[11.5px]"
          style={{ color: "var(--muted)" }}
        >
          {loadingMore ? (
            <>
              <Spinner size={12} />
              <span>正在加载更早的消息…</span>
            </>
          ) : moreError ? (
            <button
              type="button"
              className="cursor-pointer underline"
              onClick={() => void loadOlder(true)}
            >
              加载更早的消息失败：{moreError}（点击重试）
            </button>
          ) : hasMore ? (
            <button
              type="button"
              className="cursor-pointer underline"
              onClick={() => void loadOlder(true)}
            >
              向上滚动加载更早的消息（已加载 {messages.length} / 共 {total} 条）
            </button>
          ) : (
            <span>已加载全部 {total} 条消息</span>
          )}
        </div>
        {messages.map((m) => {
          const isUser = m.role === "user";
          const label = isUser ? "你" : m.role === "assistant" ? "助手" : m.role;
          return (
            <div key={m.seq} className="flex flex-col gap-1">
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
    </div>
  );
}
