import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  type AccountsPayload,
  type SessionItem,
  type TaskGroupItem,
  type TaskGroupListPayload,
  type TaskGroupMember,
  type Variant,
} from "@/lib/api";
import { errText, formatSessionTime, formatTime } from "@/lib/format";
import { Badge, Button, Card, Field, Modal, Notice, Spinner, TextButton, inputStyle } from "./ui";
import { ScopeBar, useAccountScope } from "./AccountScope";
import { ChecklistIcon, PlusIcon } from "./icons";

export function TasksPage({ payload }: { payload: AccountsPayload }) {
  const scope = useAccountScope(payload);
  const [data, setData] = useState<TaskGroupListPayload | null>(null);
  const [sessions, setSessions] = useState<SessionItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<TaskGroupItem | null>(null);

  useEffect(() => {
    setEditingId(null);
    setCreateOpen(false);
  }, [scope.variant, scope.uid]);

  const seq = useRef(0);

  const reload = useCallback(async () => {
    const my = ++seq.current;
    if (!scope.uid) {
      setData(null);
      setSessions([]);
      setLoading(false);
      return;
    }
    setLoading(true);
    setData(null);
    setSessions([]);
    try {
      const [groups, list] = await Promise.all([
        api.taskGroupsList(scope.variant, scope.uid),
        api.sessionsList(scope.variant, scope.uid, { limit: 500 }),
      ]);
      if (my !== seq.current) return;
      setData(groups);
      setSessions(list.sessions.filter((s) => !s.deleted));
      setError(null);
    } catch (e) {
      if (my !== seq.current) return;
      setError(errText(e));
      setData(null);
    } finally {
      if (my === seq.current) setLoading(false);
    }
  }, [scope.variant, scope.uid]);

  useEffect(() => {
    void reload();
  }, [reload]);

  function ok(text: string) {
    setHint(text);
    setError(null);
  }
  function fail(e: unknown) {
    setError(errText(e));
    setHint(null);
  }

  const groups = data?.groups ?? [];
  const editing = useMemo(
    () => (editingId ? groups.find((g) => g.groupId === editingId) ?? null : null),
    [groups, editingId]
  );
  // 分组成员被全部移出后，分组会消失：自动关闭管理弹窗
  useEffect(() => {
    if (editingId && data && !groups.some((g) => g.groupId === editingId)) {
      setEditingId(null);
    }
  }, [editingId, data, groups]);

  async function doDelete(g: TaskGroupItem) {
    setBusy(true);
    try {
      const r = await api.taskGroupDelete(scope.variant, g.groupId);
      ok(`已删除任务分组「${g.title ?? "未命名分组"}」，${r.updated} 条会话已解除分组（会话本身保留）`);
      setConfirmDelete(null);
      await reload();
    } catch (e) {
      fail(e);
      setConfirmDelete(null);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <Card className="flex flex-col gap-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[13px] font-semibold">任务管理</h2>
              {data ? (
                <>
                  <Badge tone="neutral">{data.totals.groups} 个任务分组</Badge>
                  <Badge tone="neutral">{data.totals.sessions} 条会话已分组</Badge>
                </>
              ) : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              任务分组把同一件事的多条会话归在一起（例如排查一个问题的几轮对话），方便在侧栏里折叠查看。
            </p>
          </div>
        </div>

        <ScopeBar
          scope={scope}
          busy={loading || busy}
          onRefresh={() => void reload()}
          right={
            <Button onClick={() => setCreateOpen(true)} disabled={!scope.uid || busy}>
              <PlusIcon size={15} />
              新建任务分组
            </Button>
          }
        />

        {error ? <Notice tone="danger">{error}</Notice> : null}
        {hint ? <Notice tone="ok">{hint}</Notice> : null}

        {!scope.uid ? (
          <Notice tone="info">该档位下还没有可管理的账号。请先在「账号管理」中添加或捕获账号。</Notice>
        ) : loading && !data ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={15} />
            正在读取任务分组…
          </div>
        ) : groups.length === 0 ? (
          <div
            className="flex flex-col items-center gap-1.5 rounded-xl border border-dashed px-4 py-8 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <div
              className="flex h-12 w-12 items-center justify-center rounded-2xl text-white"
              style={{ background: "var(--brand-grad)", opacity: 0.9 }}
            >
              <ChecklistIcon size={22} />
            </div>
            <p className="mt-1 text-[13px] font-medium">还没有任务分组</p>
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              {sessions.length === 0
                ? "这个账号还没有可用于分组的会话，先在 WorkBuddy 里创建会话后再来分组"
                : "新建一个任务分组并挑选会话，就能把同一件事的多条对话归到一组"}
            </p>
            {sessions.length > 0 ? (
              <Button size="sm" className="mt-2" onClick={() => setCreateOpen(true)} disabled={busy}>
                <PlusIcon size={14} />
                新建任务分组
              </Button>
            ) : null}
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            {groups.map((g) => (
              <div
                key={g.groupId}
                className="rounded-xl border px-3 py-2 transition-all"
                style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
              >
                <div className="flex items-start gap-3">
                  <div
                    className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl"
                    style={{
                      background: "var(--panel)",
                      border: "1px solid var(--border)",
                      color: "var(--accent)",
                    }}
                  >
                    <ChecklistIcon size={17} />
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[13px] font-medium">{g.title ?? "未命名分组"}</span>
                      <Badge tone="neutral">{g.sessionCount} 条会话</Badge>
                      <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                        更新于 {formatTime(g.updatedAt)}
                      </span>
                    </div>
                    <div className="mt-2 flex flex-col gap-1">
                      {g.members.map((m) => (
                        <div key={m.id} className="flex items-center gap-2 text-[12px]">
                          <span className="min-w-0 truncate">{m.title}</span>
                          {m.spaceName ? (
                            <span className="shrink-0 text-[11px]" style={{ color: "var(--muted)" }}>
                              · {m.spaceName}
                            </span>
                          ) : null}
                          <span className="ml-auto shrink-0 text-[11px]" style={{ color: "var(--muted)" }}>
                            {formatTime(m.updatedAt)}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-0.5">
                    <Button size="sm" variant="soft" onClick={() => setEditingId(g.groupId)} disabled={busy}>
                      管理
                    </Button>
                    <TextButton tone="danger" onClick={() => setConfirmDelete(g)} disabled={busy}>
                      删除
                    </TextButton>
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}

        <p className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
          任务分组由组内会话的标记聚合而成：新建时至少选择一条会话；删除分组只会解除成员关系，不会删除会话。
        </p>
      </Card>

      {createOpen ? (
        <CreateTaskGroupDialog
          variant={scope.variant}
          uid={scope.uid}
          sessions={sessions}
          onClose={() => setCreateOpen(false)}
          onCreated={(msg) => {
            setCreateOpen(false);
            ok(msg);
            void reload();
          }}
          onError={fail}
        />
      ) : null}

      {editing ? (
        <TaskGroupManageDialog
          key={editing.groupId}
          variant={scope.variant}
          group={editing}
          sessions={sessions}
          onClose={() => setEditingId(null)}
          onChanged={(msg, close) => {
            ok(msg);
            if (close) setEditingId(null);
            void reload();
          }}
          onError={fail}
        />
      ) : null}

      <Modal
        open={!!confirmDelete}
        onClose={() => {
          if (!busy) setConfirmDelete(null);
        }}
        title="删除任务分组"
        width={420}
        dismissible={!busy}
        footer={
          <>
            <Button variant="soft" onClick={() => setConfirmDelete(null)} disabled={busy}>
              取消
            </Button>
            <Button
              variant="danger"
              onClick={() => confirmDelete && void doDelete(confirmDelete)}
              disabled={busy}
            >
              {busy ? <Spinner size={14} /> : null}
              {busy ? "处理中…" : "确认删除"}
            </Button>
          </>
        }
      >
        {confirmDelete ? (
          <p className="text-[13px] leading-relaxed">
            将删除任务分组「{confirmDelete.title ?? "未命名分组"}」，组内 {confirmDelete.sessionCount}{" "}
            条会话会解除分组关系。会话本身不会被删除，之后仍可在会话管理里重新分组。
          </p>
        ) : null}
      </Modal>
    </>
  );
}

/** 新建任务分组：名称 + 勾选会话（至少一条）。 */
function CreateTaskGroupDialog({
  variant,
  uid,
  sessions,
  onClose,
  onCreated,
  onError,
}: {
  variant: Variant;
  uid: string;
  sessions: SessionItem[];
  onClose: () => void;
  onCreated: (msg: string) => void;
  onError: (e: unknown) => void;
}) {
  const [title, setTitle] = useState("");
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState("");
  const [busy, setBusy] = useState(false);

  const visible = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return sessions;
    return sessions.filter(
      (s) =>
        s.title.toLowerCase().includes(q) ||
        (s.spaceName ?? "").toLowerCase().includes(q) ||
        s.cwdLabel.toLowerCase().includes(q)
    );
  }, [sessions, filter]);

  const canSubmit = title.trim().length > 0 && picked.size > 0 && !busy;

  function toggle(id: string) {
    setPicked((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  async function submit() {
    if (!canSubmit) return;
    setBusy(true);
    try {
      const r = await api.taskGroupCreate(variant, uid, title.trim(), [...picked]);
      onCreated(`已创建任务分组「${r.title}」，包含 ${r.updated} 条会话`);
    } catch (e) {
      onError(e);
      setBusy(false);
    }
  }

  return (
    <Modal
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title="新建任务分组"
      subtitle="选中的会话会归入同一个任务分组；至少选择一条会话"
      width={480}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            取消
          </Button>
          <Button onClick={() => void submit()} disabled={!canSubmit}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? "创建中…" : "创建分组"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        <Field label="分组名称">
          <input
            style={inputStyle}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder="例如：自动化任务排查"
            autoFocus
            autoComplete="off"
          />
        </Field>
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[12.5px] font-medium">选择会话（已选 {picked.size} 条）</span>
            <input
              aria-label="筛选会话"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder="筛选会话…"
              style={{ ...inputStyle, width: 150, padding: "5px 9px", fontSize: 12 }}
            />
          </div>
          <div
            className="max-h-[240px] overflow-y-auto rounded-xl border p-1"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            {sessions.length === 0 ? (
              <p className="py-6 text-center text-[12px]" style={{ color: "var(--muted)" }}>
                这个账号还没有可用会话
              </p>
            ) : visible.length === 0 ? (
              <p className="py-6 text-center text-[12px]" style={{ color: "var(--muted)" }}>
                没有匹配的会话
              </p>
            ) : (
              visible.map((s) => (
                <label
                  key={s.id}
                  className="flex cursor-pointer items-start gap-2 rounded-lg px-2 py-2 text-[12.5px] transition-colors hover:bg-[var(--panel)]"
                >
                  <input
                    type="checkbox"
                    className="mt-0.5"
                    checked={picked.has(s.id)}
                    onChange={() => toggle(s.id)}
                  />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate">{s.title}</span>
                    <span className="mt-0.5 flex flex-wrap gap-x-2 text-[11px]" style={{ color: "var(--muted)" }}>
                      <span>{s.spaceName ? `空间 · ${s.spaceName}` : "未归入空间"}</span>
                      {s.groupTitle ? <span>已在「{s.groupTitle}」</span> : null}
                      <span>{formatSessionTime(s.lastActivityAt ?? s.updatedAt)}</span>
                    </span>
                  </span>
                </label>
              ))
            )}
          </div>
        </div>
      </div>
    </Modal>
  );
}

/** 管理任务分组：重命名 / 移出成员 / 添加成员。 */
function TaskGroupManageDialog({
  variant,
  group,
  sessions,
  onClose,
  onChanged,
  onError,
}: {
  variant: Variant;
  group: TaskGroupItem;
  sessions: SessionItem[];
  onClose: () => void;
  onChanged: (msg: string, close?: boolean) => void;
  onError: (e: unknown) => void;
}) {
  const [title, setTitle] = useState(group.title ?? "");
  const [busy, setBusy] = useState(false);

  const memberIds = useMemo(() => new Set(group.members.map((m) => m.id)), [group]);
  const candidates = useMemo(
    () => sessions.filter((s) => !memberIds.has(s.id)),
    [sessions, memberIds]
  );

  async function saveTitle() {
    const trimmed = title.trim();
    if (!trimmed) {
      onError("分组名称不能为空");
      return;
    }
    if (trimmed === (group.title ?? "")) {
      onClose();
      return;
    }
    setBusy(true);
    try {
      await api.taskGroupUpdate(variant, group.groupId, { title: trimmed });
      onChanged(`已重命名为「${trimmed}」`, true);
    } catch (e) {
      onError(e);
      setBusy(false);
    }
  }

  async function addMember(id: string) {
    if (!id) return;
    setBusy(true);
    try {
      const s = sessions.find((x) => x.id === id);
      await api.taskGroupUpdate(variant, group.groupId, { addIds: [id] });
      onChanged(`已把「${s?.title ?? "会话"}」加入分组`);
    } catch (e) {
      onError(e);
    } finally {
      setBusy(false);
    }
  }

  async function removeMember(m: TaskGroupMember) {
    setBusy(true);
    try {
      await api.taskGroupUpdate(variant, group.groupId, { removeIds: [m.id] });
      onChanged(`已将「${m.title}」移出分组`);
    } catch (e) {
      onError(e);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Modal
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title="管理任务分组"
      subtitle="重命名会同步到组内所有会话；成员变动会立即保存"
      width={480}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            关闭
          </Button>
          <Button onClick={() => void saveTitle()} disabled={busy}>
            {busy ? <Spinner size={14} /> : null}
            保存名称
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        <Field label="分组名称">
          <input
            style={inputStyle}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder="分组名称"
            autoComplete="off"
          />
        </Field>

        <div className="flex flex-col gap-1.5">
          <span className="text-[12.5px] font-medium">组内会话（{group.members.length} 条）</span>
          {group.members.length === 0 ? (
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              组内暂无会话
            </p>
          ) : (
            <div
              className="flex flex-col gap-1 rounded-xl border p-1.5"
              style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
            >
              {group.members.map((m) => (
                <div key={m.id} className="flex items-center gap-2 rounded-lg px-1.5 py-1.5 text-[12.5px]">
                  <span className="min-w-0 flex-1 truncate">{m.title}</span>
                  {m.spaceName ? (
                    <span className="shrink-0 text-[11px]" style={{ color: "var(--muted)" }}>
                      {m.spaceName}
                    </span>
                  ) : null}
                  <TextButton tone="danger" onClick={() => void removeMember(m)} disabled={busy}>
                    移出
                  </TextButton>
                </div>
              ))}
            </div>
          )}
        </div>

        <Field label="添加会话" hint={candidates.length === 0 ? "该账号的会话都已经在这个分组里了" : "选择一条会话即可立即加入分组"}>
          <select
            aria-label="添加会话到分组"
            value=""
            onChange={(e) => void addMember(e.target.value)}
            disabled={busy || candidates.length === 0}
            style={inputStyle}
          >
            <option value="">选择要加入的会话…</option>
            {candidates.map((s) => (
              <option key={s.id} value={s.id}>
                {s.title}
                {s.spaceName ? `（${s.spaceName}）` : ""}
              </option>
            ))}
          </select>
        </Field>
      </div>
    </Modal>
  );
}
