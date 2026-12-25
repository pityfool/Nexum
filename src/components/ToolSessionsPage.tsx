import { useCallback, useEffect, useMemo, useState } from "react";
import {
  api,
  type ToolSessionItem,
  type ToolSessionsPayload,
  type ToolSessionTranscript,
} from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Button, Card, Field, Modal, Notice, Spinner, Switch, TextButton, inputStyle } from "./ui";

/** 工具平台 id → 会话数据来源。 */
const PLATFORM_SOURCE: Record<string, string> = {
  "vscode-codebuddy": "vscode-ext",
  "codebuddy-cli": "codebuddy-cli",
  "codebuddy-ide": "codebuddy-ide",
};

const SOURCE_HINT: Record<string, string> = {
  "vscode-ext":
    "管理 VS Code 内 CodeBuddy 扩展保存在本机的会话（%LOCALAPPDATA%\\CodeBuddyExtension\\Data\\<账号>\\VSCode\\…）：重命名、置顶、移入回收站、恢复与彻底删除，写入扩展自己的会话目录（codebuddy.db）。",
  "codebuddy-cli":
    "浏览 CodeBuddy CLI 保存在本机的会话（~/.codebuddy/projects/…）。CLI 会话是本地 .jsonl 记录，当前版本仅支持浏览与查看对话内容。",
  "codebuddy-ide":
    "管理 CodeBuddy IDE 保存在本机的会话：重命名、置顶、移入回收站、恢复与彻底删除，写入 IDE 的扩展会话目录（codebuddy.db）。",
};

type Tab = "active" | "trash";
type ConfirmKind = "delete" | "purge";

const smallSelect: React.CSSProperties = { ...inputStyle, width: "auto", padding: "6px 9px", fontSize: 12 };

function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

function shortHash(hash: string): string {
  return hash.length > 10 ? `${hash.slice(0, 8)}…` : hash;
}

/** 工具平台会话管理：搜索、账号筛选、正常 / 回收站、重命名、置顶、删除与恢复。 */
export function ToolSessionsPage({ platformId }: { platformId: string }) {
  const source = PLATFORM_SOURCE[platformId] ?? platformId;
  const [data, setData] = useState<ToolSessionsPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [uidFilter, setUidFilter] = useState("all");
  const [tab, setTab] = useState<Tab>("active");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [editing, setEditing] = useState<ToolSessionItem | null>(null);
  const [confirm, setConfirm] = useState<{ kind: ConfirmKind; ids: string[] } | null>(null);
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
    setTab("active");
    setSelected(new Set());
    setEditing(null);
    setConfirm(null);
    setViewing(null);
    setError(null);
    setHint(null);
    void reload();
  }, [reload]);

  useEffect(() => {
    setSelected(new Set());
  }, [tab, uidFilter, query]);

  /** 账号 / 命名空间选项（扩展按登录账号区分，CLI 只有一个本机来源）。 */
  const accounts = useMemo(() => {
    const map = new Map<string, string>();
    for (const s of data?.sessions ?? []) {
      if (!map.has(s.uid)) map.set(s.uid, s.accountLabel);
    }
    return [...map.entries()].map(([uid, label]) => ({ uid, label }));
  }, [data]);

  const scoped = useMemo(
    () => (data?.sessions ?? []).filter((s) => uidFilter === "all" || s.uid === uidFilter),
    [data, uidFilter]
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
      return [s.title, s.rawTitle, s.workspace ?? "", s.cwdLabel ?? "", s.convId, s.accountLabel, s.model ?? ""].some(
        (v) => v.toLowerCase().includes(q)
      );
    });
  }, [scoped, tab, query]);

  const editable = useMemo(() => (data?.sessions ?? []).some((s) => s.canEdit), [data]);
  const total = data?.total ?? 0;
  const filtered = query.trim() !== "" || uidFilter !== "all";
  const visibleIds = useMemo(() => rows.filter((r) => r.canEdit).map((r) => r.id), [rows]);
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

  async function quickPin(s: ToolSessionItem) {
    setBusy(true);
    try {
      await api.toolSessionUpdate(source, s.id, { pin: !s.pinned });
      ok(s.pinned ? "已取消置顶" : "已置顶会话");
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doDelete(kind: ConfirmKind, ids: string[]) {
    setBusy(true);
    try {
      const r = await api.toolSessionsDelete(source, ids, kind === "purge");
      if (kind === "purge") {
        const warn = r.warnings && r.warnings.length > 0 ? `；${r.warnings.join("；")}` : "";
        ok(
          `已彻底删除 ${r.changed} 条会话${r.backup ? "（删除前已备份扩展会话数据库）" : ""}${warn}`
        );
      } else {
        ok(`已把 ${r.changed} 条会话移入回收站，可在「回收站」里恢复`);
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
      const r = await api.toolSessionsRestore(source, ids);
      ok(`已从回收站恢复 ${r.changed} 条会话`);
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
              <h2 className="text-[14px] font-semibold">会话管理</h2>
              {data ? (
                <>
                  <Badge tone="neutral">{counts.active} 条会话</Badge>
                  {counts.deleted > 0 ? <Badge tone="neutral">回收站 {counts.deleted}</Badge> : null}
                </>
              ) : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {SOURCE_HINT[source] ?? "浏览该工具保存在本机的会话。"}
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
        {hint ? <Notice tone="ok">{hint}</Notice> : null}

        {/* 批量操作条 */}
        {editable && selected.size > 0 ? (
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
            正在读取本地会话…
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
                  : "本机没有找到这个工具的会话记录"}
            </p>
            <p className="text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {tab === "trash"
                ? "删除的会话会先进入回收站，可在这里恢复或彻底删除"
                : total > 0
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
              {editable ? (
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
              ) : (
                <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                  仅浏览
                </span>
              )}
              <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                {tab === "active" ? `共 ${rows.length} 条，置顶优先、按最近消息时间排序` : `回收站 ${rows.length} 条`}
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
                {editable ? (
                  <input
                    type="checkbox"
                    className="mt-1"
                    checked={selected.has(s.id)}
                    onChange={() => toggleOne(s.id)}
                    disabled={!s.canEdit || busy}
                    aria-label={`选择会话 ${s.title}`}
                  />
                ) : null}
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
                    {s.type ? <Badge tone="neutral">{s.type}</Badge> : null}
                    {s.model ? <Badge tone="neutral">{s.model}</Badge> : null}
                    {s.deletedAt !== null ? <Badge tone="danger">回收站</Badge> : null}
                    {!s.dbBacked && editable ? <Badge tone="neutral">旧版索引</Badge> : null}
                    {editable && !s.canEdit ? <Badge tone="warn">只读</Badge> : null}
                  </span>
                  <span
                    className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11.5px]"
                    style={{ color: "var(--muted)" }}
                  >
                    {s.uid ? <span>{s.accountLabel}</span> : null}
                    <span>{s.cwdLabel ? `工作区 · ${s.cwdLabel}` : `工作区 · ${shortHash(s.workspaceHash)}`}</span>
                    <span>{s.messageCount > 0 ? `${s.messageCount} 条消息` : "暂无消息"}</span>
                    <span>{formatTime(s.lastMessageAt || s.createdAt)}</span>
                  </span>
                </button>
                {editable && s.canEdit ? (
                  <div className="flex shrink-0 flex-wrap items-center justify-end gap-0.5">
                    {s.deletedAt === null ? (
                      <>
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
                ) : null}
              </div>
            ))}
          </div>
        )}

        <p className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
          {editable
            ? "点击会话标题或内容区可查看对话记录（只读）。重命名 / 置顶 / 删除会直接写入扩展自己的会话目录（codebuddy.db），并沿用扩展的版本号（revision）与写入方标记；如果 VS Code（或 CodeBuddy IDE）正打开对应工作区，重新加载窗口后即可看到变化。会话正文内容不会被修改，彻底删除前会自动备份扩展会话数据库。"
            : "点击会话标题或内容区可查看对话记录（只读）。"}
        </p>
      </Card>

      {viewing ? <ToolSessionViewer source={source} session={viewing} onClose={() => setViewing(null)} /> : null}

      {/* 编辑会话 */}
      {editing ? (
        <ToolSessionEditDialog
          key={editing.id}
          source={source}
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
            将彻底删除 {confirmCount} 条会话：删除扩展会话目录记录（及关联记录），并删除本机的历史会话目录（含消息正文与附件），无法恢复。
            删除前会自动备份扩展会话数据库（~/.nexum/backups/tool-sessions/）。
          </Notice>
        ) : (
          <p className="text-[13px] leading-relaxed">
            将把 {confirmCount} 条会话移入回收站，之后可以在「回收站」里恢复。会话正文不会被删除。
          </p>
        )}
      </Modal>
    </>
  );
}

/** 编辑单条扩展会话：标题（留空恢复默认标题）与置顶。 */
function ToolSessionEditDialog({
  source,
  session,
  onClose,
  onSaved,
}: {
  source: string;
  session: ToolSessionItem;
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
      await api.toolSessionUpdate(source, session.id, patch);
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
      subtitle="只调整标题与置顶，不会改动会话内容"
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
        {!session.dbBacked ? (
          <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
            这条会话目前只存在于旧版历史索引中，保存时会按扩展的导入格式在扩展会话目录里补一条记录。
          </p>
        ) : null}
      </div>
    </Modal>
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
