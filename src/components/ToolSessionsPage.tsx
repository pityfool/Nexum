import { useCallback, useEffect, useMemo, useState } from "react";
import {
  api,
  type ToolSessionItem,
  type ToolSessionsPayload,
  type ToolSessionTranscript,
} from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Button, Card, Modal, Notice, Spinner, TextButton, inputStyle } from "./ui";

/** 工具平台 id → 会话数据来源。 */
const PLATFORM_SOURCE: Record<string, string> = {
  "vscode-codebuddy": "vscode-ext",
  "codebuddy-cli": "codebuddy-cli",
  "codebuddy-ide": "codebuddy-ide",
};

const SOURCE_HINT: Record<string, string> = {
  "vscode-ext":
    "只读浏览 VS Code 内 CodeBuddy 扩展保存在本机的会话（%LOCALAPPDATA%\\CodeBuddyExtension\\Data\\<账号>\\VSCode\\…），不会修改任何内容。",
  "codebuddy-cli": "只读浏览 CodeBuddy CLI 保存在本机的会话（~/.codebuddy/projects/…），不会修改任何内容。",
  "codebuddy-ide": "只读浏览 CodeBuddy IDE 保存在本机的会话，不会修改任何内容。",
};

const smallSelect: React.CSSProperties = { ...inputStyle, width: "auto", padding: "6px 9px", fontSize: 12 };

function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

function shortHash(hash: string): string {
  return hash.length > 10 ? `${hash.slice(0, 8)}…` : hash;
}

/** 工具平台会话列表（只读）：搜索、按账号筛选、点击查看对话内容。 */
export function ToolSessionsPage({ platformId }: { platformId: string }) {
  const source = PLATFORM_SOURCE[platformId] ?? platformId;
  const [data, setData] = useState<ToolSessionsPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [uidFilter, setUidFilter] = useState("all");
  const [viewing, setViewing] = useState<ToolSessionItem | null>(null);

  const reload = useCallback(async () => {
    setLoading(true);
    try {
      const r = await api.toolSessionsList(source);
      setData(r);
      setError(null);
    } catch (e) {
      setError(errText(e));
      setData(null);
    } finally {
      setLoading(false);
    }
  }, [source]);

  useEffect(() => {
    setData(null);
    setQuery("");
    setUidFilter("all");
    setViewing(null);
    void reload();
  }, [reload]);

  /** 账号 / 命名空间选项（扩展按登录账号区分，CLI 只有一个本机来源）。 */
  const accounts = useMemo(() => {
    const map = new Map<string, string>();
    for (const s of data?.sessions ?? []) {
      if (!map.has(s.uid)) map.set(s.uid, s.accountLabel);
    }
    return [...map.entries()].map(([uid, label]) => ({ uid, label }));
  }, [data]);

  const rows = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (data?.sessions ?? []).filter((s) => {
      if (uidFilter !== "all" && s.uid !== uidFilter) return false;
      if (!q) return true;
      return [s.title, s.workspace ?? "", s.cwdLabel ?? "", s.convId, s.accountLabel, s.model ?? ""].some((v) =>
        v.toLowerCase().includes(q)
      );
    });
  }, [data, query, uidFilter]);

  const total = data?.total ?? 0;

  return (
    <>
      <Card className="flex flex-col gap-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[14px] font-semibold">会话管理</h2>
              {data ? <Badge tone="neutral">{total} 条会话</Badge> : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {SOURCE_HINT[source] ?? "只读浏览该工具保存在本机的会话。"}
            </p>
          </div>
          <Button variant="soft" onClick={() => void reload()} disabled={loading} title="重新扫描本机会话">
            {loading ? "刷新中…" : "刷新"}
          </Button>
        </div>

        {/* 搜索与筛选 */}
        <div className="flex flex-wrap items-center gap-2">
          <input
            aria-label="搜索会话"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索标题、工作区或会话 ID…"
            style={{ ...inputStyle, flex: "1 1 200px", minWidth: 160, padding: "7px 10px" }}
          />
          {accounts.length > 1 ? (
            <select
              aria-label="按账号筛选"
              value={uidFilter}
              onChange={(e) => setUidFilter(e.target.value)}
              style={smallSelect}
            >
              <option value="all">全部账号</option>
              {accounts.map((a) => (
                <option key={a.uid} value={a.uid}>
                  {a.label}
                </option>
              ))}
            </select>
          ) : null}
          {query || uidFilter !== "all" ? (
            <TextButton
              onClick={() => {
                setQuery("");
                setUidFilter("all");
              }}
            >
              清空筛选
            </TextButton>
          ) : null}
        </div>

        {error ? <Notice tone="danger">{error}</Notice> : null}

        {loading && !data ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={15} />
            正在读取本地会话…
          </div>
        ) : rows.length === 0 ? (
          <div
            className="flex flex-col items-center gap-1.5 rounded-2xl border border-dashed px-4 py-10 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <p className="text-[13px] font-medium">
              {total > 0 ? "没有符合条件的会话" : "本机没有找到这个工具的会话记录"}
            </p>
            <p className="text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {total > 0
                ? "试试清空搜索词或切换账号筛选"
                : "在对应工具里开始一次对话后，会话会出现在这里；也可以确认该工具是否已在本机使用过。"}
            </p>
            {total === 0 && data?.root ? (
              <p className="mt-1 max-w-full break-all text-[11px]" style={{ color: "var(--muted)" }}>
                扫描目录：{data.root}
              </p>
            ) : null}
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2 px-1">
              <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                共 {rows.length} 条，按最近消息时间排序
              </span>
            </div>
            {rows.map((s) => (
              <button
                key={s.id}
                type="button"
                onClick={() => setViewing(s)}
                title="点击查看会话内容"
                aria-label={`查看会话内容 ${s.title}`}
                className="flex w-full flex-col gap-1 rounded-2xl border px-3.5 py-3 text-left transition-all hover:shadow-sm"
                style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
              >
                <span className="flex flex-wrap items-center gap-1.5">
                  <span className="min-w-0 break-words text-[13.5px] font-medium hover:underline">{s.title}</span>
                  {s.type ? <Badge tone="neutral">{s.type}</Badge> : null}
                  {s.model ? <Badge tone="neutral">{s.model}</Badge> : null}
                </span>
                <span
                  className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11.5px]"
                  style={{ color: "var(--muted)" }}
                >
                  {s.uid ? <span>{s.accountLabel}</span> : null}
                  <span>
                    {s.cwdLabel
                      ? `工作区 · ${s.cwdLabel}`
                      : `工作区 · ${shortHash(s.workspaceHash)}`}
                  </span>
                  <span>{s.messageCount > 0 ? `${s.messageCount} 条消息` : "暂无消息"}</span>
                  <span>{formatTime(s.lastMessageAt || s.createdAt)}</span>
                </span>
              </button>
            ))}
          </div>
        )}
      </Card>

      {viewing ? (
        <ToolSessionViewer source={source} session={viewing} onClose={() => setViewing(null)} />
      ) : null}
    </>
  );
}

/** 只读查看单条工具会话的对话内容。 */
function ToolSessionViewer({
  source,
  session,
  onClose,
}: {
  source: string;
  session: ToolSessionItem;
  onClose: () => void;
}) {
  const [loading, setLoading] = useState(true);
  const [data, setData] = useState<ToolSessionTranscript | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setData(null);
    setError(null);
    api
      .toolSessionTranscript(source, session.id)
      .then((r) => {
        if (alive) setData(r);
      })
      .catch((e) => {
        if (alive) setError(errText(e));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [source, session.id]);

  const meta = [
    session.uid ? session.accountLabel : null,
    session.workspace ? `工作区 · ${session.workspace}` : null,
    session.messageCount > 0 ? `${session.messageCount} 条消息` : null,
    formatTime(session.lastMessageAt || session.createdAt),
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
      {loading ? (
        <div className="flex flex-col items-center gap-2 py-12 text-[12px]" style={{ color: "var(--muted)" }}>
          <Spinner size={16} />
          <span>正在读取会话内容…</span>
        </div>
      ) : error ? (
        <Notice tone="danger">读取会话内容失败：{error}</Notice>
      ) : !data || !data.found ? (
        <Notice tone="info">本机没有找到这条会话的正文文件，可能已被清理或只保留了索引记录。</Notice>
      ) : data.messages.length === 0 ? (
        <Notice tone="info">这个会话里没有可显示的用户 / 助手消息（可能只有工具调用，或对话尚未开始）。</Notice>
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
