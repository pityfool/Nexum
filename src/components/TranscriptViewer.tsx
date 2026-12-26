import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import type { TranscriptMessage, TranscriptPage, TranscriptQuestion } from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Notice, Spinner } from "./ui";

function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

/**
 * 会话正文懒加载视图：首屏只展示最新一页，向上滚动到顶时按游标加载更早一页。
 * 较早一页插入后会补偿滚动高度，保持当前阅读位置不跳动。
 *
 * 右侧附带「历史提问」导航：列出本会话全部用户提问，点击可快速跳转到对应消息
 * （若目标还未加载，会自动向前翻页直到出现）。当前阅读位置对应的提问会高亮。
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
  const [questions, setQuestions] = useState<TranscriptQuestion[]>([]);
  const [activeSeq, setActiveSeq] = useState<number | null>(null);
  const [total, setTotal] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [cursor, setCursor] = useState<number | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const [moreError, setMoreError] = useState<string | null>(null);

  const loadRef = useRef(load);
  loadRef.current = load;
  const scrollRef = useRef<HTMLDivElement | null>(null);
  /** 消息 seq → DOM 节点，用于定位与高亮。 */
  const msgRefs = useRef<Map<number, HTMLDivElement>>(new Map());
  /** 首屏加载完成后需要滚到底部（最新消息）。 */
  const pendingBottomRef = useRef(false);
  /** 待跳转的提问 seq（目标尚未加载时，加载到后自动定位）。 */
  const pendingJumpRef = useRef<number | null>(null);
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
    setQuestions([]);
    setActiveSeq(null);
    setTotal(0);
    setHasMore(false);
    setCursor(null);
    setLoadingMore(false);
    setMoreError(null);
    loadingMoreRef.current = false;
    anchorRef.current = null;
    pendingJumpRef.current = null;
    pendingBottomRef.current = true;
    msgRefs.current.clear();
    loadRef
      .current(null)
      .then((r) => {
        if (!alive || gen !== genRef.current) return;
        setFound(r.found);
        setTotal(r.totalMessages);
        setHasMore(r.hasMore);
        setCursor(r.nextCursor);
        setMessages(r.messages);
        setQuestions(r.questions ?? []);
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
      // 跳转中不做滚动补偿（稍后会直接定位到目标提问）
      if (el && pendingJumpRef.current == null) anchorRef.current = { oldHeight, oldTop };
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

  /** 把某条消息滚动到可视区顶部附近。返回是否成功（节点已渲染）。 */
  function scrollSeqIntoView(seq: number): boolean {
    const el = scrollRef.current;
    const node = msgRefs.current.get(seq);
    if (!el || !node) return false;
    const top =
      node.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop - 6;
    el.scrollTop = Math.max(0, top);
    return true;
  }

  /** 点击历史提问：已加载则直接跳；未加载则登记待跳转并向前翻页。 */
  function jumpTo(seq: number) {
    if (scrollSeqIntoView(seq)) {
      setActiveSeq(seq);
      return;
    }
    pendingJumpRef.current = seq;
    if (hasMoreRef.current && !loadingMoreRef.current && !moreErrorRef.current) {
      void loadOlder();
    } else if (!hasMoreRef.current) {
      pendingJumpRef.current = null;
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
    if (anchorRef.current) {
      const anchor = anchorRef.current;
      anchorRef.current = null;
      el.scrollTop = anchor.oldTop + (el.scrollHeight - anchor.oldHeight);
      return;
    }
    if (
      pendingJumpRef.current == null &&
      !loading &&
      hasMore &&
      !loadingMore &&
      !moreError &&
      el.scrollHeight <= el.clientHeight + 8
    ) {
      void loadOlder();
    }
  });

  // 处理「待跳转」：目标已加载则定位并高亮，否则继续向前翻页
  useLayoutEffect(() => {
    const seq = pendingJumpRef.current;
    if (seq == null) return;
    if (scrollSeqIntoView(seq)) {
      pendingJumpRef.current = null;
      setActiveSeq(seq);
      return;
    }
    if (hasMore && !loadingMore && !moreError) {
      void loadOlder();
    } else if (!hasMore || moreError) {
      pendingJumpRef.current = null;
    }
  }, [messages, hasMore, loadingMore, moreError]);

  /** 依据滚动位置计算当前所在提问，用于高亮。 */
  function computeActive() {
    const el = scrollRef.current;
    if (!el || questions.length === 0) return;
    const containerTop = el.getBoundingClientRect().top;
    let active: number | null = null;
    for (const q of questions) {
      const node = msgRefs.current.get(q.seq);
      if (!node) continue;
      const top = node.getBoundingClientRect().top - containerTop;
      if (top <= 12) active = q.seq;
    }
    if (active === null) active = questions[0]?.seq ?? null;
    setActiveSeq(active);
  }

  function handleScroll() {
    computeActive();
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

  const showNav = questions.length > 0;

  return (
    <div className="flex gap-3">
      <div
        ref={scrollRef}
        onScroll={handleScroll}
        className="min-w-0 flex-1 max-h-[62vh] overflow-y-auto overscroll-contain pr-1"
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
            const isActive = isUser && activeSeq === m.seq;
            return (
              <div
                key={m.seq}
                ref={(node) => {
                  if (node) msgRefs.current.set(m.seq, node);
                  else msgRefs.current.delete(m.seq);
                }}
                className="flex flex-col gap-1"
              >
                <div className="flex items-center gap-2 text-[11px]" style={{ color: "var(--muted)" }}>
                  <Badge tone={isUser ? "accent" : "neutral"}>{label}</Badge>
                  {m.timestamp ? <span>{formatTime(m.timestamp)}</span> : null}
                </div>
                <div
                  className="whitespace-pre-wrap break-words rounded-xl border px-3.5 py-2 text-[12.5px] leading-relaxed transition-shadow"
                  style={{
                    borderColor: isUser ? "var(--brand-border)" : "var(--border)",
                    background: isUser ? "var(--brand-soft)" : "var(--panel-2)",
                    boxShadow: isActive ? "0 0 0 2px var(--ring)" : undefined,
                  }}
                >
                  {m.text}
                </div>
              </div>
            );
          })}
        </div>
      </div>

      {showNav ? (
        <nav
          aria-label="历史提问快速跳转"
          className="w-[180px] shrink-0 max-h-[62vh] overflow-y-auto border-l pl-2.5"
          style={{ borderColor: "var(--border)" }}
        >
          <div className="flex flex-col gap-0.5">
            {questions.map((q) => {
              const on = activeSeq === q.seq;
              return (
                <button
                  key={q.seq}
                  type="button"
                  onClick={() => jumpTo(q.seq)}
                  title={q.text}
                  className="flex items-center gap-2 rounded-md px-1 py-[3px] text-right text-[11.5px] leading-snug transition-colors hover:bg-[var(--panel-2)]"
                  style={{ color: on ? "var(--text)" : "var(--muted)" }}
                >
                  <span
                    className="min-w-0 flex-1 line-clamp-2"
                    style={{
                      fontWeight: on ? 600 : 400,
                      textDecoration: on ? "underline" : undefined,
                      textUnderlineOffset: 3,
                    }}
                  >
                    {q.summary || "（空提问）"}
                  </span>
                  <span
                    className="shrink-0 select-none tabular-nums"
                    style={{ color: "var(--muted)", opacity: on ? 0.9 : 0.5 }}
                    aria-hidden="true"
                  >
                    —
                  </span>
                </button>
              );
            })}
          </div>
        </nav>
      ) : null}
    </div>
  );
}
