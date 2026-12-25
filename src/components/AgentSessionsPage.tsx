import { useCallback, useEffect, useMemo, useState } from "react";
import {
  api,
  type AgentSessionItem,
  type AgentSessionsPayload,
} from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Button, Card, Field, Modal, Notice, Spinner, Switch, TextButton, inputStyle } from "./ui";
import { TranscriptViewer } from "./TranscriptViewer";

type Tab = "active" | "trash";
type ConfirmKind = "delete" | "purge";

function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** 各应用的展示名与数据位置（与后端 agent_sessions::TOOLS 对齐）。 */
const TOOL_META: Record<string, { name: string; path: string }> = {
  "claude-code": { name: "Claude Code", path: "~/.claude/projects/…" },
  codex: { name: "Codex", path: "~/.codex/sessions/…" },
  "gemini-cli": { name: "Gemini CLI", path: "~/.gemini/tmp/…" },
  "copilot-cli": { name: "GitHub Copilot CLI", path: "~/.copilot/session-state/…" },
  "qoder-cli": { name: "Qoder CLI", path: "~/.qoder/projects/…、~/.qoder-cn/projects/…" },
  opencode: { name: "OpenCode", path: "~/.local/share/opencode/opencode.db、storage/session/…" },
  openclaw: { name: "OpenClaw", path: "~/.openclaw/agents/<agent>/agent/openclaw-agent.sqlite" },
  hermes: { name: "Hermes", path: "%LOCALAPPDATA%\\hermes\\state.db、~/.hermes/sessions/…" },
  pi: { name: "Pi", path: "~/.pi/agent/sessions/…" },
  omp: { name: "Oh My Pi", path: "~/.omp/agent/sessions/…" },
  mcode: { name: "MiniMax Code", path: "~/.minimax/v2/sqlite/runtime-state.sqlite" },
  kimi: { name: "Kimi Code", path: "~/.kimi-code/sessions/…" },
  dsh: { name: "DeepSeek Harness", path: "~/.dsh/sessions/…/session[.vN].jsonl[.zstd]" },
  agy: { name: "Antigravity", path: "~/.gemini/antigravity*/brain/…" },
  grokbuild: { name: "Grok Build", path: "~/.grok/sessions/…、~/.grok/archived_sessions/…" },
  zcode: { name: "ZCode", path: "~/.zcode/cli/db/db.sqlite" },
};

/** 某个 AI 工具应用的「会话管理」：查看正文、重命名、置顶、回收站、恢复、彻底删除与复制恢复命令。 */
export function AgentSessionsPage({ platformId }: { platformId: string }) {
  const fallbackMeta = TOOL_META[platformId] ?? { name: platformId, path: "本机会话目录" };
  const [data, setData] = useState<AgentSessionsPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [tab, setTab] = useState<Tab>("active");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [editing, setEditing] = useState<AgentSessionItem | null>(null);
  const [confirm, setConfirm] = useState<{ kind: ConfirmKind; ids: string[] } | null>(null);
  const [viewing, setViewing] = useState<AgentSessionItem | null>(null);

  const reload = useCallback(async () => {
    setLoading(true);
    try {
      const r = await api.agentSessionsList(platformId);
      setData(r);
      setError(null);
    } catch (e) {
      setError(errText(e));
      setData(null);
    } finally {
      setLoading(false);
    }
  }, [platformId]);

  useEffect(() => {
    void reload();
  }, [reload]);

  useEffect(() => {
    setSelected(new Set());
  }, [tab, query]);

  const scoped = useMemo(() => data?.sessions ?? [], [data]);

  const toolName = useMemo(
    () => data?.tools.find((t) => t.id === platformId)?.name ?? fallbackMeta.name,
    [data, platformId, fallbackMeta.name]
  );

  const counts = useMemo(() => {
    let active = 0;
    let deleted = 0;
    for (const s of scoped) {
      if (s.deletedAt !== null) deleted += 1;
      else active += 1;
    }
    return { active, deleted };
  }, [scoped]);

  const rows = useMemo(() => {
    const q = query.trim().toLowerCase();
    return scoped.filter((s) => {
      const inTab = tab === "trash" ? s.deletedAt !== null : s.deletedAt === null;
      if (!inTab) return false;
      if (!q) return true;
      return [s.title, s.rawTitle, s.projectDir ?? "", s.projectName ?? "", s.sid, s.toolName, s.resumeCommand ?? ""].some(
        (v) => v.toLowerCase().includes(q)
      );
    });
  }, [scoped, tab, query]);

  const total = data?.total ?? 0;
  const filtered = query.trim() !== "";
  const visibleIds = useMemo(() => rows.map((r) => r.id), [rows]);
  const allChecked = visibleIds.length > 0 && visibleIds.every((id) => selected.has(id));
  const confirmCount = confirm?.ids.length ?? 0;

  function ok(text: string) {
    setHint(text);
    setError(null);
  }

  function fail(e: unknown) {
    setError(errText(e));
    setHint(null);
  }

  function toggleAll() {
    if (allChecked) {
      const next = new Set(selected);
      for (const id of visibleIds) next.delete(id);
      setSelected(next);
      return;
    }
    const next = new Set(selected);
    for (const id of visibleIds) next.add(id);
    setSelected(next);
  }

  function toggleOne(id: string) {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setSelected(next);
  }

  async function quickPin(s: AgentSessionItem) {
    setBusy(true);
    try {
      await api.agentSessionUpdate(s.tool, s.sid, { pin: !s.pinned });
      ok(s.pinned ? "已取消置顶" : "已置顶会话");
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function copyResume(s: AgentSessionItem) {
    if (!s.resumeCommand) return;
    const done = await copyText(s.resumeCommand);
    if (done) ok(`已复制恢复命令：${s.resumeCommand}`);
    else fail(`复制失败，请手动复制：${s.resumeCommand}`);
  }

  async function doDelete(kind: ConfirmKind, ids: string[]) {
    setBusy(true);
    try {
      const r = await api.agentSessionsDelete(ids, kind === "purge");
      const warn = r.failed.length > 0 ? `；${r.failed.join("；")}` : "";
      if (kind === "purge") {
        ok(
          `已彻底删除 ${r.changed} 条会话${r.backup ? "（删除前已自动备份到 ~/.nexum/backups/agent-sessions/）" : ""}${warn}`
        );
      } else {
        ok(`已把 ${r.changed} 条会话移入回收站，可在「回收站」里恢复${warn}`);
      }
      setConfirm(null);
      setSelected(new Set());
      await reload();
    } catch (e) {
      setConfirm(null);
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doRestore(ids: string[]) {
    setBusy(true);
    try {
      const r = await api.agentSessionsRestore(ids);
      const warn = r.failed.length > 0 ? `；${r.failed.join("；")}` : "";
      ok(`已从回收站恢复 ${r.changed} 条会话${warn}`);
      setSelected(new Set());
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <Card className="flex flex-col gap-4">
        {/* 标题 */}
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[14px] font-semibold">{toolName} 会话</h2>
              {data ? (
                <>
                  <Badge tone="neutral">{counts.active} 条会话</Badge>
                  {counts.deleted > 0 ? <Badge tone="neutral">回收站 {counts.deleted}</Badge> : null}
                </>
              ) : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              管理 {toolName} 保存在本机的会话（{fallbackMeta.path}）：查看正文按最新消息分页加载、向上滚动加载更早历史，
              支持重命名、置顶、移入回收站、恢复、彻底删除，并可一键复制恢复命令继续对话。
            </p>
          </div>
          <Button variant="soft" onClick={() => void reload()} disabled={loading || busy} title="重新扫描本机会话">
            {loading ? (
              <>
                <Spinner size={13} />
                刷新中…
              </>
            ) : (
              "刷新"
            )}
          </Button>
        </div>

        {/* 搜索与状态筛选 */}
        <div className="flex flex-wrap items-center gap-2">
          <input
            aria-label="搜索会话"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索标题、项目目录、会话 ID 或恢复命令…"
            style={{ ...inputStyle, flex: "1 1 200px", minWidth: 160, padding: "7px 10px" }}
          />
          <div
            className="inline-flex items-center gap-0.5 rounded-xl p-0.5"
            style={{ background: "var(--panel-2)", border: "1px solid var(--border)" }}
            role="group"
            aria-label="按会话状态筛选"
          >
            {(
              [
                { key: "active", label: "正常" },
                { key: "trash", label: "回收站" },
              ] as { key: Tab; label: string }[]
            ).map((t) => {
              const on = tab === t.key;
              return (
                <button
                  key={t.key}
                  type="button"
                  aria-pressed={on}
                  onClick={() => setTab(t.key)}
                  className="rounded-lg px-2.5 py-1 text-[12px] font-medium transition-all"
                  style={
                    on
                      ? { background: "var(--panel)", color: "var(--text)", boxShadow: "var(--shadow-sm)" }
                      : { color: "var(--muted)" }
                  }
                >
                  {t.label}
                </button>
              );
            })}
          </div>
          {filtered ? (
            <TextButton onClick={() => setQuery("")}>清空搜索</TextButton>
          ) : null}
        </div>

        {error ? <Notice tone="danger">{error}</Notice> : null}
        {hint ? <Notice tone="ok">{hint}</Notice> : null}

        {/* 批量操作条 */}
        {selected.size > 0 ? (
          <div
            className="flex flex-wrap items-center gap-2 rounded-xl border px-3 py-2"
            style={{ borderColor: "var(--brand-border)", background: "var(--brand-soft)" }}
          >
            <span className="text-[12px] font-medium">已选 {selected.size} 条</span>
            {tab === "active" ? (
              <TextButton
                tone="danger"
                disabled={busy}
                onClick={() => setConfirm({ kind: "delete", ids: [...selected] })}
              >
                移入回收站
              </TextButton>
            ) : (
              <>
                <Button size="sm" variant="soft" onClick={() => void doRestore([...selected])} disabled={busy}>
                  恢复所选
                </Button>
                <TextButton
                  tone="danger"
                  disabled={busy}
                  onClick={() => setConfirm({ kind: "purge", ids: [...selected] })}
                >
                  彻底删除
                </TextButton>
              </>
            )}
            <TextButton onClick={() => setSelected(new Set())}>取消选择</TextButton>
          </div>
        ) : null}

        {/* 列表 */}
        {loading && !data ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={15} />
            正在扫描 {toolName} 的会话…
          </div>
        ) : rows.length === 0 ? (
          <div
            className="flex flex-col items-center gap-1.5 rounded-2xl border border-dashed px-4 py-10 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <p className="text-[13px] font-medium">
              {tab === "trash"
                ? "回收站是空的"
                : total > 0
                  ? "没有符合条件的会话"
                  : `本机还没有 ${toolName} 的会话`}
            </p>
            <p className="text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {tab === "trash"
                ? "删除的会话会先进入回收站，可在这里恢复或彻底删除"
                : total > 0
                  ? "试试清空搜索词"
                  : `在 ${toolName} 里开始一次对话后，会话会自动出现在这里。`}
            </p>
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2 px-1">
              <label
                className="inline-flex cursor-pointer items-center gap-2 text-[12px]"
                style={{ color: "var(--muted)" }}
              >
                <input
                  type="checkbox"
                  checked={allChecked}
                  onChange={toggleAll}
                  aria-label="全选"
                  disabled={visibleIds.length === 0}
                />
                全选
              </label>
              <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                {tab === "active"
                  ? `共 ${rows.length} 条，置顶优先、按最近活跃时间排序`
                  : `回收站 ${rows.length} 条`}
              </span>
            </div>
            {rows.map((s) => (
              <div
                key={s.id}
                className="flex items-start gap-3 rounded-2xl border px-3.5 py-3 transition-all"
                style={{
                  borderColor: selected.has(s.id) ? "var(--brand-border)" : "var(--border)",
                  background: selected.has(s.id) ? "var(--brand-soft)" : "var(--panel-2)",
                }}
              >
                <input
                  type="checkbox"
                  className="mt-1"
                  checked={selected.has(s.id)}
                  onChange={() => toggleOne(s.id)}
                  disabled={busy}
                  aria-label={`选择会话 ${s.title}`}
                />
                <button
                  type="button"
                  className="min-w-0 flex-1 cursor-pointer text-left"
                  title="点击查看会话内容"
                  aria-label={`查看会话内容 ${s.title}`}
                  onClick={() => setViewing(s)}
                >
                  <span className="flex flex-wrap items-center gap-1.5">
                    <span className="min-w-0 break-words text-[13.5px] font-medium hover:underline">{s.title}</span>
                    {s.pinned ? <Badge tone="accent">置顶</Badge> : null}
                    {s.deletedAt !== null ? <Badge tone="danger">回收站</Badge> : null}
                    <Badge tone="neutral">{s.toolName}</Badge>
                  </span>
                  <span
                    className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11.5px]"
                    style={{ color: "var(--muted)" }}
                  >
                    <span>{s.projectName ? `项目 · ${s.projectName}` : "未识别项目目录"}</span>
                    <span>{s.sid.length > 12 ? `${s.sid.slice(0, 8)}…` : s.sid}</span>
                    <span>{formatTime(s.lastActiveAt || s.createdAt)}</span>
                    {s.deletedAt !== null ? <span>{formatTime(s.deletedAt)} 移入回收站</span> : null}
                  </span>
                </button>
                <div className="flex shrink-0 flex-wrap items-center justify-end gap-0.5">
                  {s.deletedAt === null ? (
                    <>
                      {s.resumeCommand ? (
                        <TextButton onClick={() => void copyResume(s)} disabled={busy} title={s.resumeCommand}>
                          复制命令
                        </TextButton>
                      ) : null}
                      <TextButton
                        onClick={() => void quickPin(s)}
                        disabled={busy}
                        title={s.pinned ? "取消置顶" : "置顶会话"}
                      >
                        {s.pinned ? "取消置顶" : "置顶"}
                      </TextButton>
                      <Button size="sm" variant="soft" onClick={() => setEditing(s)} disabled={busy}>
                        编辑
                      </Button>
                      <TextButton
                        tone="danger"
                        disabled={busy}
                        onClick={() => setConfirm({ kind: "delete", ids: [s.id] })}
                      >
                        删除
                      </TextButton>
                    </>
                  ) : (
                    <>
                      <Button size="sm" variant="soft" onClick={() => void doRestore([s.id])} disabled={busy}>
                        恢复
                      </Button>
                      <TextButton
                        tone="danger"
                        disabled={busy}
                        onClick={() => setConfirm({ kind: "purge", ids: [s.id] })}
                      >
                        彻底删除
                      </TextButton>
                    </>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}

        <p className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
          会话正文内容不会被修改；自定义标题与置顶保存在 ~/.nexum/agent-sessions-state.json。移入回收站会把会话文件
          （含 Claude 的侧目录、Copilot 的整个会话目录、Gemini 的同名 .json/.jsonl）移动到
          ~/.nexum/trash/agent-sessions/，恢复时移回原位置；彻底删除前会自动备份到
          ~/.nexum/backups/agent-sessions/。
        </p>
      </Card>

      {viewing ? <AgentSessionViewer session={viewing} onClose={() => setViewing(null)} /> : null}

      {editing ? (
        <AgentSessionEditDialog
          key={editing.id}
          session={editing}
          onClose={() => setEditing(null)}
          onSaved={(msg) => {
            setEditing(null);
            ok(msg);
            void reload();
          }}
        />
      ) : null}

      {/* 删除 / 彻底删除确认 */}
      <Modal
        open={!!confirm}
        onClose={() => {
          if (!busy) setConfirm(null);
        }}
        title={confirm?.kind === "purge" ? "彻底删除会话" : "移入回收站"}
        width={440}
        dismissible={!busy}
        footer={
          <>
            <Button variant="soft" onClick={() => setConfirm(null)} disabled={busy}>
              取消
            </Button>
            <Button
              variant="danger"
              onClick={() => confirm && void doDelete(confirm.kind, confirm.ids)}
              disabled={busy}
            >
              {busy ? <Spinner size={14} /> : null}
              {busy ? "处理中…" : confirm?.kind === "purge" ? "确认彻底删除" : "确认移入回收站"}
            </Button>
          </>
        }
      >
        {confirm?.kind === "purge" ? (
          <Notice tone="danger">
            将彻底删除 {confirmCount} 条会话：清理回收站中的会话文件（含消息正文与附件），无法恢复。
            删除前会自动备份到 ~/.nexum/backups/agent-sessions/。
          </Notice>
        ) : (
          <p className="text-[13px] leading-relaxed">
            将把 {confirmCount} 条会话移入回收站（~/.nexum/trash/agent-sessions/），之后可以在「回收站」里恢复。
            会话正文不会被删除。
          </p>
        )}
      </Modal>
    </>
  );
}

/** 编辑单条会话：标题（留空恢复默认标题）与置顶。 */
function AgentSessionEditDialog({
  session,
  onClose,
  onSaved,
}: {
  session: AgentSessionItem;
  onClose: () => void;
  onSaved: (msg: string) => void;
}) {
  const [title, setTitle] = useState(session.customTitle ?? "");
  const [pinned, setPinned] = useState(session.pinned);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function save() {
    setBusy(true);
    setError(null);
    try {
      const patch: { title?: string; pin?: boolean } = {};
      const nextTitle = title.trim();
      if (nextTitle !== (session.customTitle ?? "")) patch.title = nextTitle;
      if (pinned !== session.pinned) patch.pin = pinned;
      if (Object.keys(patch).length === 0) {
        onClose();
        return;
      }
      await api.agentSessionUpdate(session.tool, session.sid, patch);
      onSaved("会话已更新");
    } catch (e) {
      setError(errText(e));
      setBusy(false);
    }
  }

  return (
    <Modal
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title="编辑会话"
      subtitle="只调整标题与置顶，不会改动原始会话文件"
      width={460}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            取消
          </Button>
          <Button onClick={() => void save()} disabled={busy}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? "保存中…" : "保存"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        {error ? <Notice tone="danger">{error}</Notice> : null}
        <Field label="会话标题" hint={`留空则使用默认标题「${session.rawTitle || "未命名会话"}」`}>
          <input
            style={inputStyle}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={session.rawTitle || "未命名会话"}
            autoFocus
            autoComplete="off"
            maxLength={120}
          />
        </Field>
        <div
          className="flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5"
          style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
        >
          <div>
            <div className="text-[12.5px] font-medium">置顶会话</div>
            <div className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              置顶后会排在会话列表最前面
            </div>
          </div>
          <Switch checked={pinned} onChange={setPinned} disabled={busy} />
        </div>
        <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
          自定义标题与置顶保存在 Nexum 本地状态文件（~/.nexum/agent-sessions-state.json），不会改写
          {session.toolName} 自己的会话文件。
        </p>
      </div>
    </Modal>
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
        <div className="mb-3 flex flex-col gap-1 rounded-xl border px-3 py-2 text-[11.5px]" style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}>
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
