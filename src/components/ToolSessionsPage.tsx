import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  type ToolSessionItem,
  type ToolSessionsPayload,
  type WorkspaceMigrateResult,
  type WorkspaceProbeResult,
} from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Button, Card, Field, Modal, Notice, Spinner, Switch, TextButton, inputStyle } from "./ui";
import { TranscriptViewer } from "./TranscriptViewer";

/** 工具平台 id → 会话数据来源。 */
const PLATFORM_SOURCE: Record<string, string> = {
  "vscode-codebuddy": "vscode-ext",
  "codebuddy-cli": "codebuddy-cli",
  "codebuddy-ide": "codebuddy-ide",
};

const SOURCE_HINT: Record<string, string> = {
  "vscode-ext":
    "管理 VS Code 内 CodeBuddy 扩展保存在本机的会话（%LOCALAPPDATA%\\CodeBuddyExtension\\Data\\<账号>\\VSCode\\…）：重命名、置顶、移入回收站、恢复与彻底删除。有目录记录的写入扩展会话目录（codebuddy.db），只存在于旧版历史索引的写入索引与本地状态。",
  "codebuddy-cli":
    "管理 CodeBuddy CLI 保存在本机的会话（~/.codebuddy/projects/…）：重命名会向 .jsonl 追加 custom-title 记录，置顶记在本地状态，移入回收站会把会话文件移到 ~/.nexum/trash/，恢复时移回，彻底删除前先备份。",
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
  const [migrating, setMigrating] = useState<ToolSessionItem | null>(null);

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
    setMigrating(null);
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
          `已彻底删除 ${r.changed} 条会话${r.backup ? "（删除前已自动备份）" : ""}${warn}`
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
              <h2 className="text-[13px] font-semibold">会话管理</h2>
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
            className="flex flex-col items-center gap-1.5 rounded-xl border border-dashed px-4 py-8 text-center"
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
                className="flex items-start gap-2.5 rounded-xl border px-3 py-2 transition-all"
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
                    <span className="min-w-0 break-words text-[13px] font-medium hover:underline">{s.title}</span>
                    {s.pinned ? <Badge tone="accent">置顶</Badge> : null}
                    {s.type ? <Badge tone="neutral">{s.type}</Badge> : null}
                    {s.model ? <Badge tone="neutral">{s.model}</Badge> : null}
                    {s.deletedAt !== null ? <Badge tone="danger">回收站</Badge> : null}
                    {!s.dbBacked && editable ? <Badge tone="neutral">旧版索引</Badge> : null}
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
                          onClick={() => setMigrating(s)}
                          disabled={busy}
                          title="把这条会话迁移到另一个工作目录（真写平台数据）"
                        >
                          迁移
                        </TextButton>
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
            ? "点击会话标题或内容区可查看对话记录（只读）。重命名 / 置顶 / 删除都可以直接操作：有目录记录的扩展会话写入 codebuddy.db（沿用扩展的 revision 与写入方标记），只存在于旧版索引的会话写入历史索引与本地状态，CLI 会话写入 .jsonl 与本地状态；「迁移」会真正改写平台原始数据，把会话搬到新的工作目录（搬迁目录 / 文件 + 更新数据库工作区字段，迁移前自动备份）。会话正文内容不会被修改，彻底删除前会自动备份。"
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

      {/* 迁移工作目录 */}
      {migrating ? (
        <WorkspaceMigrateDialog
          key={migrating.id}
          source={source}
          session={migrating}
          onClose={() => setMigrating(null)}
          onSaved={(msg) => {
            setMigrating(null);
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
            将彻底删除 {confirmCount} 条会话：删除会话目录记录 / 历史索引 / CLI 会话文件（含消息正文与附件），无法恢复。
            删除前会自动备份到 ~/.nexum/backups/tool-sessions/。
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
            这条会话没有扩展目录记录：能确定工作区路径时会按导入格式补建记录，否则写入旧版历史索引与 Nexum 本地状态。
          </p>
        ) : null}
      </div>
    </Modal>
  );
}

/**
 * 迁移单条会话的工作目录：真正改写平台原始数据。
 *
 * - VS Code CodeBuddy 扩展：按扩展的 `md5(normalize(fsPath))` 算出新的历史目录哈希，
 *   把会话目录整体搬到新哈希下，同步 history/index.json，并 UPDATE codebuddy.db 的
 *   workspace / workspace_key / workspace_uri / workspace_authority / workspace_display_name
 *   （沿用扩展的 revision 递增与写入方标记）。
 * - CodeBuddy CLI：把项目目录从按旧 cwd 编码的目录搬到按新 cwd 编码的目录，
 *   逐行改写 .jsonl 里内嵌的 cwd 字段，并搬走回滚与附件目录。
 *
 * 迁移前会自动备份平台数据库 / 会话文件，正文内容不会被修改。
 */
function WorkspaceMigrateDialog({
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
  const current = session.workspace ?? "";
  const [target, setTarget] = useState(current);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [probe, setProbe] = useState<WorkspaceProbeResult | null>(null);
  const [result, setResult] = useState<WorkspaceMigrateResult | null>(null);
  const probeTimer = useRef<number | null>(null);

  const next = target.trim();
  const sameAsCurrent = next !== "" && next.toLowerCase() === current.trim().toLowerCase();
  // 即使目标与当前工作目录相同也允许执行：之前迁移可能只改了记录、正文目录还留在错误的哈希目录里，
  // 后端会检测目录位置并把它搬到正确位置（真没变化时返回「无需迁移」）。
  const canRun = next !== "";

  // 目标路径变化时防抖探测（是否存在 / 是否为目录 / 是否绝对路径）。
  useEffect(() => {
    setProbe(null);
    if (probeTimer.current) window.clearTimeout(probeTimer.current);
    if (!next) return;
    probeTimer.current = window.setTimeout(() => {
      void api
        .toolSessionProbeWorkspace(next)
        .then((p) => setProbe(p))
        .catch(() => setProbe(null));
    }, 320);
    return () => {
      if (probeTimer.current) window.clearTimeout(probeTimer.current);
    };
  }, [next]);

  async function pick() {
    try {
      const picked = await open({ directory: true, multiple: false, title: "选择迁移目标工作目录" });
      if (typeof picked === "string" && picked) setTarget(picked);
    } catch (e) {
      setError(errText(e));
    }
  }

  async function run() {
    setBusy(true);
    setError(null);
    try {
      const r = await api.toolSessionMigrateWorkspace(source, session.id, next);
      setResult(r);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  }

  // 迁移成功后展示结果详情。
  if (result) {
    const title = result.changed ? "迁移完成" : "无需迁移";
    const summary = result.changed
      ? "会话已迁移到新的工作目录，平台原始数据已同步更新。"
      : "这条会话的正文已在目标工作区目录里，本次没有搬迁任何文件（未改写原平台数据）。";
    return (
      <Modal
        open
        onClose={() => onSaved(title)}
        title={title}
        subtitle={result.changed ? "已改写平台原始数据" : "未改动平台数据"}
        width={560}
        footer={
          <Button onClick={() => onSaved(title)}>完成</Button>
        }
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

  return (
    <Modal
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title="迁移工作目录"
      subtitle="真正改写平台原始数据，把会话迁到新的工作目录"
      width={560}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            取消
          </Button>
          <Button onClick={() => void run()} disabled={busy || !canRun}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? "迁移中…" : "开始迁移"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        {error ? <Notice tone="danger">{error}</Notice> : null}

        <Field label="当前工作目录">
          <input
            style={{ ...inputStyle, opacity: 0.85 }}
            value={current || "（无工作目录记录）"}
            readOnly
            aria-label="当前工作目录"
          />
        </Field>

        <Field
          label="迁移到"
          hint="会同步搬迁会话目录、历史索引，并更新平台的会话数据库（codebuddy.db）中记录的工作区字段"
        >
          <div className="flex items-center gap-2">
            <input
              style={{ ...inputStyle, flex: 1 }}
              value={target}
              onChange={(e) => setTarget(e.target.value)}
              placeholder="例如 E:\project\新目录"
              autoFocus
              autoComplete="off"
            />
            <Button variant="soft" onClick={() => void pick()} disabled={busy}>
              选择…
            </Button>
          </div>
        </Field>

        {next ? (
          <div className="text-[11.5px]" style={{ color: "var(--muted)" }}>
            {sameAsCurrent ? (
              "与当前工作目录相同；若之前迁移没生效（正文目录不在正确位置），仍可点「开始迁移」修复"
            ) : probe ? (
              !probe.absolute ? (
                <span style={{ color: "var(--danger, #c44)" }}>请填写绝对路径</span>
              ) : probe.exists ? (
                probe.isDir ? (
                  <span style={{ color: "var(--ok, #2a7)" }}>目标目录已存在，可直接迁入</span>
                ) : (
                  <span style={{ color: "var(--danger, #c44)" }}>该路径是一个文件，不是目录</span>
                )
              ) : (
                <span>目标目录尚不存在，迁移时将自动创建</span>
              )
            ) : (
              "正在检查目标目录…"
            )}
          </div>
        ) : null}

        <Notice tone="warn">
          这是对<strong>原平台数据</strong>的写操作：会搬迁该会话的目录 / 文件，并把平台数据库里记录的工作区路径改成新路径，
          迁移前会自动备份。迁移后原工具再次打开这条会话时，会显示并关联到新的工作目录。
        </Notice>
      </div>
    </Modal>
  );
}

/** 只读查看单条工具会话的对话内容：默认最新消息，向上滚动懒加载更早的消息。 */
function ToolSessionViewer({  source,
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
