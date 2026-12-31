import { useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  type AccountsPayload,
  type FolderProbe,
  type SessionItem,
  type SpaceItem,
  type Variant,
} from "@/lib/api";
import { createWorkbuddySpaceAdapter, spaceFolderCascadeNote } from "@/lib/adapters/workbuddySpaceAdapter";
import { errText, formatSessionTime } from "@/lib/format";
import { useFeedback } from "@/lib/hooks";
import { folderKey } from "@/lib/platformManifest";
import { Badge, Button, Field, Modal, Notice, Spinner, Switch, TextButton, inputStyle } from "./ui";
import { ScopeBar, useAccountScope } from "./AccountScope";
import { SessionViewer } from "./SessionViewer";
import { SpacesView } from "./SpacesView";
import { CloseIcon, FolderIcon, PlusIcon } from "./icons";

export function SpacesPage({ payload }: { payload: AccountsPayload }) {
  const scope = useAccountScope(payload);
  const fb = useFeedback();
  const adapter = useMemo(
    () => createWorkbuddySpaceAdapter(scope.variant, scope.uid ?? ""),
    [scope.variant, scope.uid]
  );
  /** 在空间详情里点开查看正文的会话。 */
  const [viewingSession, setViewingSession] = useState<SessionItem | null>(null);

  useEffect(() => {
    setViewingSession(null);
  }, [scope.variant, scope.uid]);

  return (
    <>
      <SpacesView
        adapter={adapter}
        title="空间管理"
        description="空间就是侧栏里的项目分组：按目录把会话归到同一组。点击空间可查看其中的目录与会话；可以新建、改名、调整目录，也可以合并重复的分组。"
        loadingLabel="正在读取空间…"
        searchPlaceholder="搜索空间名 / 目录…"
        blockedNotice={scope.uid ? null : "该档位下还没有可管理的账号。请先在「账号管理」中添加或捕获账号。"}
        feedback={fb}
        detailTitle="点击查看空间详情与其中的会话"
        renderScopeBar={({ busy, loading, reload, openCreate }) => (
          <ScopeBar
            scope={scope}
            busy={loading || busy}
            onRefresh={() => void reload()}
            right={
              <Button onClick={openCreate} disabled={!scope.uid || busy}>
                <PlusIcon size={15} />
                新建空间
              </Button>
            }
          />
        )}
        renderEdit={(row, close, saved, h) => (
          <SpaceEditDialog
            key={row?.id ?? "new"}
            variant={scope.variant}
            uid={scope.uid ?? ""}
            space={row?.raw ?? null}
            onClose={close}
            onSaved={saved}
            onChanged={() => void h.reload()}
          />
        )}
        renderDetail={(row, onClose) => (
          <SpaceDetailDialog
            variant={scope.variant}
            uid={scope.uid ?? ""}
            space={row.raw}
            onClose={onClose}
            onOpenSession={(s) => setViewingSession(s)}
            viewerOpen={!!viewingSession}
          />
        )}
      />

      {viewingSession ? (
        <SessionViewer
          variant={scope.variant}
          session={viewingSession}
          onClose={() => setViewingSession(null)}
        />
      ) : null}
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
                  style={{
                    background: "var(--panel-2)",
                    border: "1px solid var(--border)",
                    color: "var(--muted)",
                  }}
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
            <div
              className="flex items-center justify-center gap-2 py-8 text-[12px]"
              style={{ color: "var(--muted)" }}
            >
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
                      <span>{formatSessionTime(ses.lastActivityAt ?? ses.updatedAt)}</span>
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
  const [pinned, setPinned] = useState(space?.pinned ?? false);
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
        `${deleteDir ? `已移除并删除空目录「${path}」` : `已移除「${path}」`}${spaceFolderCascadeNote(r.cascade)}，已保存；该空间还剩 ${r.remaining.length} 个目录`
      );
      onChanged?.();
    } catch (e) {
      setError(`移除「${path}」失败：${errText(e)}${localMsg ? `（${localMsg}）` : ""}`);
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
        const r = await api.spaceUpdate(variant, space.id, { name: trimmed, folders, pinned });
        onSaved(`已更新空间「${trimmed}」${spaceFolderCascadeNote(r.cascade)}`);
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
        <Field label="项目目录" hint="目录用于归组会话；修改或移除目录时，该空间下的会话目录会同步到新的目录（不会移动或复制项目文件）">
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
                    <span className="min-w-0 flex-1 truncate font-mono text-[11.5px]" title={f}>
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

        <div
          className="flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5"
          style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
        >
          <div>
            <div className="text-[12.5px] font-medium">置顶空间</div>
            <div className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              置顶后会排在空间列表最前面
            </div>
          </div>
          <Switch checked={pinned} onChange={setPinned} disabled={busy} />
        </div>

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
