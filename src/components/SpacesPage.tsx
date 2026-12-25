import { useCallback, useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  type AccountsPayload,
  type FolderProbe,
  type MergeReport,
  type SessionItem,
  type SpaceItem,
  type SpaceListPayload,
  type Variant,
} from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Button, Card, Field, Modal, Notice, Spinner, TextButton, inputStyle } from "./ui";
import { ScopeBar, useAccountScope } from "./AccountScope";
import { SessionViewer } from "./SessionViewer";
import { CloseIcon, FolderIcon, MergeIcon, PlusIcon } from "./icons";

type Tab = "active" | "trash";
type Confirm =
  | { kind: "delete"; space: SpaceItem }
  | { kind: "purge"; space: SpaceItem }
  | { kind: "merge" };

export function SpacesPage({ payload }: { payload: AccountsPayload }) {
  const scope = useAccountScope(payload);
  const [tab, setTab] = useState<Tab>("active");
  const [data, setData] = useState<SpaceListPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [dialog, setDialog] = useState<{ space: SpaceItem | null } | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [mergeResult, setMergeResult] = useState<MergeReport | null>(null);
  /** 正在查看详情的空间（点击空间行打开，列出其目录与会话）。 */
  const [detail, setDetail] = useState<SpaceItem | null>(null);
  /** 在空间详情里点开查看正文的会话。 */
  const [viewingSession, setViewingSession] = useState<SessionItem | null>(null);

  useEffect(() => {
    setTab("active");
    setMergeResult(null);
    setDetail(null);
    setViewingSession(null);
  }, [scope.variant, scope.uid]);

  const reload = useCallback(async () => {
    if (!scope.uid) {
      setData(null);
      return;
    }
    setLoading(true);
    try {
      const r = await api.spacesList(scope.variant, scope.uid);
      setData(r);
      setError(null);
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
      setData(null);
    } finally {
      setLoading(false);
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
    setError(typeof e === "string" ? e : String(e));
    setHint(null);
  }

  const rows = useMemo(() => {
    if (!data) return [];
    return tab === "trash" ? data.spaces.filter((s) => s.deleted) : data.spaces.filter((s) => s.active);
  }, [data, tab]);

  const canonicalName = useCallback(
    (id: string | null) => (id ? data?.spaces.find((s) => s.id === id)?.name ?? null : null),
    [data]
  );

  async function runConfirm() {
    if (!confirm) return;
    setBusy(true);
    try {
      if (confirm.kind === "delete") {
        const r = await api.spaceDelete(scope.variant, confirm.space.id);
        ok(
          `已删除空间「${confirm.space.name}」` +
            (r.clearedSessions > 0 ? `，${r.clearedSessions} 条会话已变为未分组` : "")
        );
      } else if (confirm.kind === "purge") {
        await api.spacePurge(scope.variant, confirm.space.id);
        ok(`已彻底删除空间「${confirm.space.name}」，操作前已自动备份数据库`);
      } else {
        const r = await api.spacesMergeDuplicates(scope.variant, scope.uid);
        setMergeResult(r);
        ok(
          r.mergedSpaces > 0
            ? `已合并 ${r.mergedSpaces} 个重复空间（${r.mergedGroups} 组），迁移 ${r.movedSessions} 条会话引用`
            : "没有需要合并的重复空间"
        );
      }
      setConfirm(null);
      await reload();
    } catch (e) {
      fail(e);
      setConfirm(null);
    } finally {
      setBusy(false);
    }
  }

  async function restoreSpace(s: SpaceItem) {
    setBusy(true);
    try {
      await api.spaceRestore(scope.variant, s.id);
      ok(`已恢复空间「${s.name}」`);
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  const totals = data?.totals;

  return (
    <>
      <Card className="flex flex-col gap-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[14px] font-semibold">空间管理</h2>
              {totals ? (
                <>
                  <Badge tone="neutral">{totals.active} 个空间</Badge>
                  {totals.deleted > 0 ? <Badge tone="neutral">回收站 {totals.deleted}</Badge> : null}
                  {totals.duplicates > 0 ? <Badge tone="warn">{totals.duplicates} 个重复</Badge> : null}
                </>
              ) : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              空间就是侧栏里的项目分组：按目录把会话归到同一组。点击空间可查看其中的目录与会话；可以新建、改名、调整目录，也可以合并重复的分组。
            </p>
          </div>
        </div>

        <ScopeBar
          scope={scope}
          busy={loading || busy}
          onRefresh={() => void reload()}
          right={
            <Button onClick={() => setDialog({ space: null })} disabled={!scope.uid || busy}>
              <PlusIcon size={15} />
              新建空间
            </Button>
          }
        />

        {/* 重复空间提示 */}
        {totals && totals.duplicates > 0 ? (
          <Notice tone="warn">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0 flex-1">
                <div className="font-medium">发现 {totals.duplicates} 个重复的空间分组</div>
                <div className="mt-0.5">
                  同名且目录相同（或一方没填目录）的空间会让侧栏出现同名分组，其中一个是空壳。
                  合并后会话会归到同一个分组，多余的空壳会移入回收站。
                </div>
              </div>
              <Button size="sm" variant="soft" onClick={() => setConfirm({ kind: "merge" })} disabled={busy}>
                <MergeIcon size={14} />
                一键合并
              </Button>
            </div>
          </Notice>
        ) : null}

        {mergeResult && mergeResult.mergedSpaces > 0 ? (
          <Notice tone="ok">
            已合并 {mergeResult.mergedSpaces} 个重复空间（{mergeResult.mergedGroups} 组），{mergeResult.movedSessions}{" "}
            条会话的归属已调整。原数据库已备份，可在设置页打开备份目录查看。
          </Notice>
        ) : null}

        {/* 页签 */}
        <div className="flex items-center gap-2">
          <div
            className="inline-flex items-center gap-0.5 rounded-xl p-0.5"
            style={{ background: "var(--panel-2)", border: "1px solid var(--border)" }}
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
        </div>

        {error ? <Notice tone="danger">{error}</Notice> : null}
        {hint ? <Notice tone="ok">{hint}</Notice> : null}

        {!scope.uid ? (
          <Notice tone="info">该档位下还没有可管理的账号。请先在「账号管理」中添加或捕获账号。</Notice>
        ) : loading && !data ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={15} />
            正在读取空间…
          </div>
        ) : rows.length === 0 ? (
          <div
            className="flex flex-col items-center gap-1.5 rounded-2xl border border-dashed px-4 py-10 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <p className="text-[13px] font-medium">
              {tab === "trash" ? "回收站是空的" : "这个账号还没有空间分组"}
            </p>
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              {tab === "trash"
                ? "删除的空间会先进入回收站，可在这里恢复或彻底删除"
                : "新建一个空间并填上项目目录，之后对应目录下的会话就会自动归入该分组"}
            </p>
            {tab === "active" ? (
              <Button size="sm" className="mt-2" onClick={() => setDialog({ space: null })} disabled={busy}>
                <PlusIcon size={14} />
                新建空间
              </Button>
            ) : null}
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            {rows.map((s) => {
              const canon = s.duplicateOf ? canonicalName(s.duplicateOf) : null;
              return (
                <div
                  key={s.id}
                  className="flex items-start gap-3 rounded-2xl border px-3.5 py-3 transition-all"
                  style={{
                    borderColor: s.duplicateOf ? "var(--warn)" : "var(--border)",
                    background: "var(--panel-2)",
                  }}
                >
                  <div
                    className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl"
                    style={{
                      background: "var(--panel)",
                      border: "1px solid var(--border)",
                      color: s.duplicateOf ? "var(--warn)" : "var(--accent)",
                    }}
                  >
                    <FolderIcon size={17} />
                  </div>
                  <button
                    type="button"
                    className="min-w-0 flex-1 cursor-pointer text-left"
                    title="点击查看空间详情与其中的会话"
                    aria-label={`查看空间 ${s.name}`}
                    onClick={() => {
                      setViewingSession(null);
                      setDetail(s);
                    }}
                  >
                    <span className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[13.5px] font-medium hover:underline">{s.name}</span>
                      <Badge tone="neutral">{s.sessionCount} 条会话</Badge>
                      {s.duplicateOf ? <Badge tone="warn">重复</Badge> : null}
                      {s.deleted ? <Badge tone="danger">回收站</Badge> : null}
                      {s.pinned ? <Badge tone="accent">已固定</Badge> : null}
                    </span>
                    <span className="mt-1.5 flex flex-wrap gap-1">
                      {s.folders.length > 0 ? (
                        s.folders.map((f) => (
                          <span
                            key={f}
                            className="max-w-full truncate rounded-md px-1.5 py-0.5 font-mono text-[10.5px]"
                            style={{
                              background: "var(--panel)",
                              border: "1px solid var(--border)",
                              color: "var(--muted)",
                            }}
                            title={f}
                          >
                            {f}
                          </span>
                        ))
                      ) : (
                        <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                          未设置目录
                        </span>
                      )}
                    </span>
                    {s.duplicateOf ? (
                      <span className="mt-1.5 block text-[11.5px]" style={{ color: "var(--warn)" }}>
                        合并时会并入同名空间「{canon ?? "同名分组"}」，会话自动归到该分组
                      </span>
                    ) : null}
                  </button>
                  <div className="flex shrink-0 flex-wrap items-center justify-end gap-0.5">
                    {!s.deleted ? (
                      <>
                        <Button size="sm" variant="soft" onClick={() => setDialog({ space: s })} disabled={busy || loading}>
                          编辑
                        </Button>
                        <TextButton
                          tone="danger"
                          disabled={busy || loading}
                          onClick={() => setConfirm({ kind: "delete", space: s })}
                        >
                          删除
                        </TextButton>
                      </>
                    ) : (
                      <>
                        <Button size="sm" variant="soft" onClick={() => void restoreSpace(s)} disabled={busy || loading}>
                          恢复
                        </Button>
                        <TextButton
                          tone="danger"
                          disabled={busy || loading}
                          onClick={() => setConfirm({ kind: "purge", space: s })}
                        >
                          彻底删除
                        </TextButton>
                      </>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        <p className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
          点击空间可查看其中的会话与目录，点击会话可查看对话内容。删除空间只会把它移入回收站，里面的会话会变成「未分组」，不会删除会话；彻底删除空间前会自动备份数据库。
        </p>
      </Card>

      {dialog ? (
        <SpaceEditDialog
          key={dialog.space?.id ?? "new"}
          variant={scope.variant}
          uid={scope.uid}
          space={dialog.space}
          onClose={() => setDialog(null)}
          onSaved={(msg) => {
            setDialog(null);
            ok(msg);
            void reload();
          }}
          onChanged={() => void reload()}
        />
      ) : null}

      {detail ? (
        <SpaceDetailDialog
          variant={scope.variant}
          uid={scope.uid ?? ""}
          space={detail}
          onClose={() => {
            setViewingSession(null);
            setDetail(null);
          }}
          onOpenSession={(s) => setViewingSession(s)}
          viewerOpen={!!viewingSession}
        />
      ) : null}

      {viewingSession ? (
        <SessionViewer
          variant={scope.variant}
          session={viewingSession}
          onClose={() => setViewingSession(null)}
        />
      ) : null}

      <Modal
        open={!!confirm}
        onClose={() => {
          if (!busy) setConfirm(null);
        }}
        title={
          confirm?.kind === "purge"
            ? "彻底删除空间"
            : confirm?.kind === "merge"
            ? "合并重复空间"
            : "删除空间"
        }
        width={430}
        dismissible={!busy}
        footer={
          <>
            <Button variant="soft" onClick={() => setConfirm(null)} disabled={busy}>
              取消
            </Button>
            <Button
              variant={confirm?.kind === "delete" ? "primary" : "danger"}
              onClick={() => void runConfirm()}
              disabled={busy}
            >
              {busy ? <Spinner size={14} /> : null}
              {busy
                ? "处理中…"
                : confirm?.kind === "purge"
                ? "确认彻底删除"
                : confirm?.kind === "merge"
                ? "确认合并"
                : "确认删除"}
            </Button>
          </>
        }
      >
        {confirm?.kind === "delete" ? (
          <div className="flex flex-col gap-2 text-[13px] leading-relaxed">
            <p>
              将把空间「{confirm.space.name}」移入回收站
              {confirm.space.sessionCount > 0
                ? `，其中的 ${confirm.space.sessionCount} 条会话会变为「未分组」`
                : ""}
              。
            </p>
            <p style={{ color: "var(--muted)" }}>会话本身不会被删除，之后可以在回收站恢复这个空间。</p>
          </div>
        ) : confirm?.kind === "purge" ? (
          <Notice tone="danger">
            将彻底删除空间「{confirm.space.name}」，无法恢复：空间记录与目录设置会被永久移除，其下会话变为未分组。删除前会自动备份当前数据库。
          </Notice>
        ) : confirm?.kind === "merge" ? (
          <div className="flex flex-col gap-2 text-[13px] leading-relaxed">
            <p>
              将合并当前账号下的 {totals?.duplicates ?? 0} 个重复空间（同名且目录相同，或一方未填目录）：
              会话引用会归到保留的那个分组，多余的空壳分组移入回收站。
            </p>
            <p style={{ color: "var(--muted)" }}>执行前会自动备份当前数据库；被合并的空壳可以在回收站里恢复。</p>
          </div>
        ) : null}
      </Modal>
    </>
  );
}

/** 空间详情：展示目录与该空间下的正常会话，点击会话可查看对话内容。 */
function SpaceDetailDialog({
  variant,
  uid,
  space,
  onClose,
  onOpenSession,
  viewerOpen,
}: {
  variant: Variant;
  uid: string;
  space: SpaceItem;
  onClose: () => void;
  onOpenSession: (s: SessionItem) => void;
  /** 上层是否已打开会话查看弹窗（打开时禁用本弹窗的 Esc / 遮罩关闭，避免一起关掉）。 */
  viewerOpen: boolean;
}) {
  const [loading, setLoading] = useState(true);
  const [sessions, setSessions] = useState<SessionItem[]>([]);
  const [total, setTotal] = useState(0);
  const [truncated, setTruncated] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    if (!uid) {
      setSessions([]);
      setTotal(0);
      setTruncated(false);
      setLoading(false);
      return;
    }
    api
      .sessionsList(variant, uid, { space: space.id, limit: 300 })
      .then((r) => {
        if (!alive) return;
        const active = r.sessions.filter((s) => !s.deleted);
        setSessions(active);
        setTotal(r.total);
        setTruncated(r.truncated);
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
  }, [variant, uid, space.id]);

  return (
    <Modal
      open
      onClose={onClose}
      title={
        <span className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 break-words">{space.name}</span>
          {space.deleted ? <Badge tone="danger">回收站</Badge> : null}
          {space.pinned ? <Badge tone="accent">已固定</Badge> : null}
        </span>
      }
      subtitle={`${space.folders.length} 个目录 · ${space.sessionCount} 条会话`}
      width={620}
      dismissible={!viewerOpen}
      footer={
        <>
          <span className="mr-auto text-[11px]" style={{ color: "var(--muted)" }}>
            点击会话可查看对话内容
          </span>
          <Button variant="soft" onClick={onClose}>
            关闭
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <div className="flex flex-col gap-1.5">
          <div className="text-[11px]" style={{ color: "var(--muted)" }}>
            项目目录
          </div>
          {space.folders.length > 0 ? (
            <div className="flex flex-wrap gap-1">
              {space.folders.map((f) => (
                <span
                  key={f}
                  className="max-w-full truncate rounded-md px-1.5 py-0.5 font-mono text-[10.5px]"
                  style={{ background: "var(--panel-2)", border: "1px solid var(--border)", color: "var(--muted)" }}
                  title={f}
                >
                  {f}
                </span>
              ))}
            </div>
          ) : (
            <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              未设置目录
            </span>
          )}
        </div>

        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px]" style={{ color: "var(--muted)" }}>
              空间内的会话（正常状态）
            </span>
            {!loading && !error ? (
              <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                {truncated ? `共 ${total} 条，显示前 ${sessions.length} 条` : `${sessions.length} 条`}
              </span>
            ) : null}
          </div>
          {loading ? (
            <div className="flex items-center justify-center gap-2 py-8 text-[12px]" style={{ color: "var(--muted)" }}>
              <Spinner size={15} />
              正在读取空间内的会话…
            </div>
          ) : error ? (
            <Notice tone="danger">读取会话失败：{error}</Notice>
          ) : sessions.length === 0 ? (
            <Notice tone="info">这个空间下还没有正常状态的会话。</Notice>
          ) : (
            <div className="flex max-h-[340px] flex-col gap-1.5 overflow-y-auto pr-0.5">
              {sessions.map((ses) => (
                <button
                  key={ses.id}
                  type="button"
                  onClick={() => onOpenSession(ses)}
                  title="点击查看对话内容"
                  aria-label={`查看会话内容 ${ses.title}`}
                  className="flex w-full items-start gap-3 rounded-xl border px-3 py-2.5 text-left transition-all hover:shadow-sm"
                  style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                >
                  <span className="min-w-0 flex-1">
                    <span className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[13px] font-medium">{ses.title}</span>
                      {ses.pinned ? <Badge tone="accent">置顶</Badge> : null}
                      {ses.cloud ? <Badge tone="neutral">云端</Badge> : null}
                      {!ses.cloud && !ses.hasBody ? <Badge tone="neutral">无正文</Badge> : null}
                      {ses.isPlayground ? <Badge tone="neutral">操练场</Badge> : null}
                    </span>
                    <span
                      className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11.5px]"
                      style={{ color: "var(--muted)" }}
                    >
                      {ses.groupTitle ? <span>任务 · {ses.groupTitle}</span> : null}
                      {ses.cwdLabel ? <span>目录 · {ses.cwdLabel}</span> : null}
                      <span>{formatTime(ses.lastActivityAt ?? ses.updatedAt)}</span>
                    </span>
                  </span>
                </button>
              ))}
            </div>
          )}
        </div>
      </div>
    </Modal>
  );
}

/** 目录比较键：统一斜杠、去尾部斜杠、忽略大小写（仅用于前端去重/按钮匹配）。 */
function folderKey(p: string) {
  return p.trim().replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
}

function errText(e: unknown) {
  return typeof e === "string" ? e : String(e);
}

/** 新建 / 编辑空间。 */
function SpaceEditDialog({
  variant,
  uid,
  space,
  onClose,
  onSaved,
  onChanged,
}: {
  variant: Variant;
  uid: string;
  space: SpaceItem | null;
  onClose: () => void;
  onSaved: (msg: string) => void;
  /** 目录增删已落库后通知列表刷新（弹窗保持打开）。 */
  onChanged?: () => void;
}) {
  const [name, setName] = useState(space?.name ?? "");
  const [folders, setFolders] = useState<string[]>(space?.folders ?? []);
  const [busy, setBusy] = useState(false);
  const [picking, setPicking] = useState(false);
  /** 正在探测 / 移除目录（防止重复点击）。 */
  const [acting, setActing] = useState(false);
  /** 正在询问是否删除的空目录路径（移除空目录时出现）。 */
  const [removeAsk, setRemoveAsk] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  /** 仅新建空间（尚未落库）时的本地移除：按完整路径精确剔除，绝不动其它目录。 */
  function removeFromList(path: string) {
    const t = path.trim();
    setFolders((prev) => prev.filter((f) => f.trim() !== t));
    setRemoveAsk((cur) => (cur && cur.trim() === t ? null : cur));
  }

  /**
   * 移除单个目录：已存在的空间调用后端按 `space_id + path` 精确删除这一条关联
   * （可选同时删除空目录），并用后端返回的剩余目录同步本地列表 —— 不会清空其它目录。
   */
  async function finishRemove(path: string, deleteDir: boolean, localMsg?: string) {
    setError(null);
    setNotice(null);
    if (!space) {
      removeFromList(path);
      setNotice(localMsg ?? `已移除「${path}」`);
      return;
    }
    setActing(true);
    try {
      const r = await api.spaceFolderRemove(variant, space.id, path, deleteDir);
      setFolders(r.remaining);
      setNotice(
        `${deleteDir ? `已移除并删除空目录「${path}」` : `已移除「${path}」`}，已保存；该空间还剩 ${r.remaining.length} 个目录`
      );
      onChanged?.();
    } catch (e) {
      setError(
        `移除「${path}」失败：${errText(e)}${
          localMsg ? `（${localMsg}）` : ""
        }`
      );
    } finally {
      setActing(false);
    }
  }

  /** 从文件管理器选择目录（可多选）；自动忽略已加入空间的目录。 */
  async function pickFolders() {
    if (busy || picking || acting) return;
    setError(null);
    setNotice(null);
    setPicking(true);
    try {
      const picked = await open({ directory: true, multiple: true, title: "选择项目目录" });
      const list = (Array.isArray(picked) ? picked : picked ? [picked] : [])
        .map((p) => String(p).trim())
        .filter(Boolean);
      if (list.length === 0) return;
      const seen = new Set(folders.map(folderKey));
      const next = [...folders];
      let skipped = 0;
      for (const p of list) {
        const k = folderKey(p);
        if (seen.has(k)) {
          skipped += 1;
          continue;
        }
        seen.add(k);
        next.push(p);
      }
      setFolders(next);
      if (skipped > 0) setNotice(`已忽略 ${skipped} 个重复目录`);
    } catch (e) {
      setError(`打开目录选择器失败：${errText(e)}`);
    } finally {
      setPicking(false);
    }
  }

  /** 点击移除：先探测目录；空目录询问是否一并从磁盘删除，非空目录只从空间移除。 */
  async function askRemove(path: string) {
    if (busy || picking || acting) return;
    setError(null);
    setNotice(null);
    setActing(true);
    let probe: FolderProbe | null = null;
    try {
      probe = await api.spaceFolderProbe(path);
    } catch {
      probe = null;
    } finally {
      setActing(false);
    }
    if (probe && probe.exists && probe.isDir && !probe.symlink && probe.isEmpty) {
      setRemoveAsk(path);
      return;
    }
    if (!probe) {
      await finishRemove(path, false);
    } else if (!probe.exists) {
      await finishRemove(path, false, `该目录在本机已不存在，只移除空间关联`);
    } else if (!probe.isDir) {
      await finishRemove(path, false, `该路径不是文件夹，未做删除`);
    } else if (probe.symlink) {
      await finishRemove(path, false, `这是符号链接目录，未做删除`);
    } else if (!probe.isEmpty) {
      await finishRemove(path, false, `目录非空，只移除空间关联，磁盘文件未改动`);
    } else {
      await finishRemove(path, false);
    }
  }

  /** 处理空目录询问：只从空间移除，或同时删除空目录。 */
  async function resolveEmptyFolder(deleteDir: boolean) {
    const path = removeAsk;
    if (!path) return;
    setRemoveAsk(null);
    await finishRemove(
      path,
      deleteDir,
      deleteDir ? `已从空间移除「${path}」并删除空目录` : `已从空间移除「${path}」，空目录保留在磁盘`
    );
  }

  async function save() {
    const trimmed = name.trim();
    if (!trimmed) {
      setError("请填写空间名称");
      return;
    }
    setError(null);
    setBusy(true);
    try {
      if (space) {
        await api.spaceUpdate(variant, space.id, { name: trimmed, folders });
        onSaved(`已更新空间「${trimmed}」`);
      } else {
        await api.spaceCreate(variant, uid, trimmed, folders);
        onSaved(`已创建空间「${trimmed}」`);
      }
    } catch (e) {
      setError(errText(e));
      setBusy(false);
    }
  }

  const locked = busy || picking || acting;

  return (
    <Modal
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title={space ? "编辑空间" : "新建空间"}
      subtitle="空间按账号隔离；目录用于把对应目录下的会话自动归入该空间"
      width={520}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            取消
          </Button>
          <Button onClick={() => void save()} disabled={locked}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? "保存中…" : space ? "保存" : "创建空间"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        <Field label="空间名称">
          <input
            style={inputStyle}
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="例如：我的项目"
            autoFocus
            autoComplete="off"
          />
        </Field>
        <Field
          label="项目目录"
          hint="目录只用于归组会话，不会移动或复制文件"
        >
          <div className="flex flex-col gap-2">
            {folders.length === 0 ? (
              <div
                className="rounded-xl border border-dashed px-3 py-3 text-[11.5px]"
                style={{ borderColor: "var(--border)", color: "var(--muted)" }}
              >
                还没有项目目录，点击下方按钮从文件管理器中选择
              </div>
            ) : (
              <div className="flex flex-col gap-1.5">
                {folders.map((f) => (
                  <div
                    key={folderKey(f)}
                    className="flex items-center gap-2 rounded-xl border px-2.5 py-1.5"
                    style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                  >
                    <span className="shrink-0" style={{ color: "var(--accent)" }}>
                      <FolderIcon size={15} />
                    </span>
                    <span
                      className="min-w-0 flex-1 truncate font-mono text-[11.5px]"
                      title={f}
                    >
                      {f}
                    </span>
                    <button
                      type="button"
                      aria-label={`移除目录 ${f}`}
                      title="移除目录"
                      disabled={locked}
                      onClick={() => void askRemove(f)}
                      className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md transition-colors hover:bg-[var(--panel)] disabled:cursor-not-allowed disabled:opacity-40"
                      style={{ color: "var(--muted)" }}
                    >
                      <CloseIcon size={14} />
                    </button>
                  </div>
                ))}
              </div>
            )}

            <div className="flex flex-wrap items-center gap-2">
              <Button size="sm" variant="soft" onClick={() => void pickFolders()} disabled={locked}>
                {picking ? <Spinner size={13} /> : <PlusIcon size={14} />}
                {picking ? "选择中…" : "从文件管理器选择目录"}
              </Button>
              <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                可多选；移除目录会立即保存（只影响点中的这一个），空目录会询问是否从磁盘删除
              </span>
            </div>

            {removeAsk ? (
              <Notice tone="warn">
                <div className="flex flex-col gap-2">
                  <span>
                    目录「<span className="break-all font-mono">{removeAsk}</span>」是空目录，是否同时从磁盘删除它？
                    <span className="mt-1 block" style={{ color: "var(--muted)" }}>
                      只会移除并删除这一个目录，空间里其它目录保持不变。
                    </span>
                  </span>
                  <div className="flex flex-wrap items-center gap-2">
                    <Button
                      size="sm"
                      variant="soft"
                      onClick={() => void resolveEmptyFolder(false)}
                      disabled={locked}
                    >
                      仅从空间移除
                    </Button>
                    <Button
                      size="sm"
                      variant="danger"
                      onClick={() => void resolveEmptyFolder(true)}
                      disabled={locked}
                    >
                      删除空目录
                    </Button>
                    <TextButton disabled={locked} onClick={() => setRemoveAsk(null)}>
                      取消
                    </TextButton>
                  </div>
                </div>
              </Notice>
            ) : null}
          </div>
        </Field>

        {folderHint(notice)}
        {error ? <Notice tone="danger">{error}</Notice> : null}
      </div>
    </Modal>
  );
}

function folderHint(text: string | null) {
  if (!text) return null;
  return (
    <p className="break-all text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
      {text}
    </p>
  );
}
