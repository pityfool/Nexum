import { useCallback, useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  type AgentSessionItem,
  type ToolSessionItem,
  type ToolSpaceCascade,
  type ToolSpaceItem,
  type ToolSpaceListPayload,
} from "@/lib/api";
import { formatTime } from "@/lib/format";
import { folderKey, isAgentToolPlatform, toolSourceOf } from "@/lib/platformManifest";
import { Badge, Button, Card, Field, Modal, Notice, Spinner, TextButton, inputStyle } from "./ui";
import { TranscriptViewer } from "./TranscriptViewer";
import { FolderIcon, MergeIcon, PinIcon, PlusIcon } from "./icons";

function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

type Tab = "active" | "trash";
type Confirm =
  | { kind: "delete"; space: ToolSpaceItem }
  | { kind: "purge"; space: ToolSpaceItem }
  | { kind: "merge" };

/**
 * 工具 / AI Agent 平台的空间管理（工作空间 = 一组工作目录）。
 *
 * 与 WorkBuddy 的真实数据库空间不同，这里的空间由 Nexum 依据会话的工作目录维护：
 * - 手动空间：用户新建 / 重命名 / 绑定多个目录 / 置顶 / 回收站；
 * - 自动分组：没绑定到任何空间的目录会实时聚合为只读分组展示（不可编辑、不可置顶）。
 * - 空间级 CRUD 作用于该空间下的全部归属会话（约定见 docs/SPACE_CRUD.md）：
 *   软删空间连带把目录下的活跃会话移入各平台回收站；恢复空间只恢复这批被连带移入的会话；
 *   彻底删除空间先备份，再彻底删除其目录下全部归属会话（含回收站），全部成功才移除空间定义。
 *   会话本身的单条增删改仍走各平台的「会话管理」。
 */
export function ToolSpacesPage({ platformId, platformName }: { platformId: string; platformName: string }) {
  const [data, setData] = useState<ToolSpaceListPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>("active");
  const [query, setQuery] = useState("");

  const [dialog, setDialog] = useState<{ space: ToolSpaceItem | null } | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [detail, setDetail] = useState<ToolSpaceItem | null>(null);

  const reload = useCallback(async () => {
    setLoading(true);
    try {
      const r = await api.toolSpacesList(platformId);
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
    setTab("active");
    setDialog(null);
    setDetail(null);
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

  const rows = useMemo(() => {
    if (!data) return [];
    const q = query.trim().toLowerCase();
    return data.spaces
      .filter((s) => (tab === "trash" ? s.deleted : s.active && !s.deleted))
      .filter((s) => {
        if (!q) return true;
        return [s.name, ...s.folders].some((v) => v.toLowerCase().includes(q));
      })
      .sort((a, b) => {
        if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
        if (a.sourceKind !== b.sourceKind) return a.sourceKind === "manual" ? -1 : 1;
        return b.updatedAt - a.updatedAt;
      });
  }, [data, tab, query]);

  const totals = data?.totals;

  /** 组合级联结果提示：成功文案 + 未处理干净的会话明细（有则附在后面）。 */
  function cascadeHint(base: string, cascade: ToolSpaceCascade | undefined): string {
    if (!cascade || cascade.failed.length === 0) return base;
    const sample = cascade.failed.slice(0, 3).join("；");
    const more = cascade.failed.length > 3 ? ` 等 ${cascade.failed.length} 条` : "";
    return `${base}；仍有会话未能处理，可稍后重试：${sample}${more}`;
  }

  async function runConfirm() {
    if (!confirm) return;
    setBusy(true);
    try {
      if (confirm.kind === "delete") {
        const r = await api.toolSpaceDelete(platformId, confirm.space.id, false);
        setData(r);
        const n = r.cascade?.sessions ?? 0;
        ok(
          cascadeHint(
            n > 0
              ? `已把空间「${confirm.space.name}」移入回收站，连带移入 ${n} 条会话`
              : `已把空间「${confirm.space.name}」移入回收站`,
            r.cascade
          )
        );
      } else if (confirm.kind === "purge") {
        const r = await api.toolSpacePurge(platformId, confirm.space.id);
        setData(r);
        const c = r.cascade;
        const n = c?.sessions ?? 0;
        if (c && c.failed.length > 0) {
          // 有会话没删干净时后端会保留空间定义，便于重试。
          fail(
            `空间「${confirm.space.name}」仍有 ${c.failed.length} 条会话未能彻底删除，空间已保留可重试：${c.failed
              .slice(0, 3)
              .join("；")}`
          );
        } else {
          ok(
            `已彻底删除空间「${confirm.space.name}」${n > 0 ? `及其 ${n} 条会话` : ""}，删除前已备份空间状态文件${
              c?.backup ? `（${c.backup}）` : ""
            }`
          );
        }
      } else {
        const r = await api.toolSpacesMergeDuplicates(platformId);
        ok(
          r.mergedGroups > 0
            ? `已合并 ${r.mergedSpaces} 个重复空间（${r.mergedGroups} 组）${
                r.movedSessions > 0 ? `，${r.movedSessions} 条会话随目录自动归入保留空间` : ""
              }`
            : "没有需要合并的重复空间"
        );
        await reload();
      }
      setConfirm(null);
    } catch (e) {
      fail(e);
      setConfirm(null);
    } finally {
      setBusy(false);
    }
  }

  async function restoreSpace(s: ToolSpaceItem) {
    setBusy(true);
    try {
      const r = await api.toolSpaceDelete(platformId, s.id, true);
      setData(r);
      const n = r.cascade?.sessions ?? 0;
      ok(
        cascadeHint(
          n > 0 ? `已恢复空间「${s.name}」，连带恢复 ${n} 条会话` : `已恢复空间「${s.name}」`,
          r.cascade
        )
      );
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function togglePin(s: ToolSpaceItem) {
    if (s.sourceKind === "auto") return;
    setBusy(true);
    try {
      const r = await api.toolSpaceUpdate(platformId, s.id, { pinned: !s.pinned });
      setData(r);
      ok(s.pinned ? `已取消置顶「${s.name}」` : `已置顶「${s.name}」`);
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <Card className="flex flex-col gap-3">
        {/* 标题 */}
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[13px] font-semibold">空间管理</h2>
              {totals ? (
                <>
                  <Badge tone="neutral">{totals.active} 个空间</Badge>
                  {totals.auto > 0 ? <Badge tone="neutral">自动 {totals.auto}</Badge> : null}
                  {totals.deleted > 0 ? <Badge tone="neutral">回收站 {totals.deleted}</Badge> : null}
                </>
              ) : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              按会话所在的工作目录把 {platformName} 的会话归到一起：新建空间、绑定目录、置顶、合并同名、回收站。
              删除 / 恢复 / 彻底删除空间会作用于空间下的全部归属会话；单条会话的增删改请到「会话管理」。
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button
              variant="soft"
              size="sm"
              title="扫描同名且目录重叠的空间并合并"
              onClick={() => setConfirm({ kind: "merge" })}
              disabled={busy || loading}
            >
              <MergeIcon size={15} />
              合并重复
            </Button>
            <Button size="sm" onClick={() => setDialog({ space: null })} disabled={busy || loading}>
              <PlusIcon size={15} />
              新建空间
            </Button>
          </div>
        </div>

        {/* 搜索 + 标签 */}
        <div className="flex flex-wrap items-center gap-2">
          <input
            aria-label="搜索空间"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索空间名 / 目录…"
            style={{ ...inputStyle, flex: "1 1 180px", minWidth: 160, padding: "7px 10px" }}
          />
          <div
            className="inline-flex items-center gap-0.5 rounded-xl p-0.5"
            style={{ background: "var(--panel-2)", border: "1px solid var(--border)" }}
            role="group"
            aria-label="空间状态筛选"
          >
            {(
              [
                { key: "active" as Tab, label: "正常", count: totals?.active },
                { key: "trash" as Tab, label: "回收站", count: totals?.deleted },
              ]
            ).map((opt) => {
              const on = tab === opt.key;
              return (
                <button
                  key={opt.key}
                  type="button"
                  aria-pressed={on}
                  onClick={() => setTab(opt.key)}
                  className="rounded-lg px-2.5 py-1 text-[12px] font-medium transition-all"
                  style={
                    on
                      ? { background: "var(--panel)", color: "var(--text)", boxShadow: "var(--shadow-sm)" }
                      : { color: "var(--muted)" }
                  }
                >
                  {opt.label}
                  {typeof opt.count === "number" ? (
                    <span className="ml-1 text-[11px] font-normal" style={{ opacity: 0.7 }}>
                      {opt.count}
                    </span>
                  ) : null}
                </button>
              );
            })}
          </div>
        </div>

        {hint ? <Notice tone="ok">{hint}</Notice> : null}
        {error ? <Notice tone="danger">{error}</Notice> : null}

        {/* 列表 */}
        {loading && !data ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={15} />
            正在读取空间…
          </div>
        ) : rows.length === 0 ? (
          <div
            className="flex flex-col items-center gap-1.5 rounded-xl border border-dashed px-4 py-8 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <FolderIcon size={22} />
            <p className="text-[13px] font-medium">
              {tab === "trash"
                ? "回收站是空的"
                : query.trim()
                ? "没有符合条件的空间"
                : "还没有空间"}
            </p>
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              {tab === "trash"
                ? "删除的空间会先进回收站，可在这里恢复或彻底删除"
                : query.trim()
                ? "试试清空搜索词"
                : `新建一个空间并绑定工作目录后，${platformName} 里该目录下的会话会自动归入`}
            </p>
          </div>
        ) : (
          <div className="flex flex-col gap-1.5">
            {rows.map((s) => (
              <div
                key={s.id}
                className="flex items-start gap-2.5 rounded-xl border px-3 py-2 transition-all"
                style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
              >
                <span
                  className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-lg"
                  style={{ background: "var(--brand-soft)", color: "var(--accent)" }}
                >
                  <FolderIcon size={15} />
                </span>
                <button
                  type="button"
                  className="min-w-0 flex-1 cursor-pointer text-left"
                  title="点击查看空间内的会话"
                  onClick={() => setDetail(s)}
                >
                  <span className="flex flex-wrap items-center gap-1.5">
                    <span className="truncate text-[13px] font-medium hover:underline">{s.name}</span>
                    {s.pinned ? (
                      <Badge tone="accent">
                        <PinIcon size={11} />
                        置顶
                      </Badge>
                    ) : null}
                    {s.sourceKind === "auto" ? <Badge tone="neutral">自动</Badge> : null}
                    {s.deleted ? <Badge tone="danger">回收站</Badge> : null}
                  </span>
                  <span
                    className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px]"
                    style={{ color: "var(--muted)" }}
                  >
                    <span>
                      {s.folderCount} 个目录 · {s.sessionCount} 条会话
                    </span>
                    {s.folders[0] ? <span className="truncate">{s.folders[0]}</span> : null}
                    {s.updatedAt > 0 ? <span>{formatTime(s.updatedAt)}</span> : null}
                  </span>
                </button>
                <div className="flex shrink-0 flex-wrap items-center justify-end gap-0.5">
                  {s.deleted ? (
                    <>
                      <Button size="sm" variant="soft" onClick={() => void restoreSpace(s)} disabled={busy}>
                        恢复
                      </Button>
                      <TextButton
                        tone="danger"
                        disabled={busy}
                        onClick={() => setConfirm({ kind: "purge", space: s })}
                      >
                        彻底删除
                      </TextButton>
                    </>
                  ) : s.sourceKind === "auto" ? null : (
                    <>
                      <TextButton
                        onClick={() => void togglePin(s)}
                        disabled={busy}
                        title={s.pinned ? "取消置顶" : "置顶空间"}
                      >
                        {s.pinned ? "取消置顶" : "置顶"}
                      </TextButton>
                      <Button size="sm" variant="soft" onClick={() => setDialog({ space: s })} disabled={busy}>
                        编辑
                      </Button>
                      <TextButton
                        tone="danger"
                        disabled={busy}
                        onClick={() => setConfirm({ kind: "delete", space: s })}
                      >
                        删除
                      </TextButton>
                    </>
                  )}
                </div>
              </div>
            ))}
          </div>
        )}

        <p className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
          空间定义保存在 ~/.nexum/tool-spaces.json；「自动」分组是还没绑定到任何空间的目录，按会话所在目录实时聚合、只读。
          删除空间会连带把其目录下的活跃会话移入 {platformName} 的回收站，恢复空间时一并恢复；彻底删除空间会先备份空间状态文件与
          {platformName} 的会话原始数据，再彻底删除该目录下的全部归属会话（含回收站）。
        </p>
      </Card>

      {/* 新建 / 编辑空间 */}
      {dialog ? (
        <SpaceEditDialog
          platformId={platformId}
          initial={dialog.space}
          onClose={() => setDialog(null)}
          onSaved={(d) => {
            setData(d);
            setDialog(null);
            ok(dialog.space ? "空间已更新" : "空间已创建");
          }}
          onError={fail}
        />
      ) : null}

      {/* 空间详情：列出空间内会话 */}
      {detail ? (
        <SpaceDetailDialog platformId={platformId} space={detail} onClose={() => setDetail(null)} />
      ) : null}

      {/* 确认框 */}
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
              将把空间「{confirm.space.name}」移入回收站，并把它目录下的活跃会话一并移入 {platformName} 的回收站。
            </p>
            <p style={{ color: "var(--muted)" }}>
              之后在回收站恢复这个空间时，这批被连带移入的会话也会一并恢复；删除空间前就已单独删掉的会话不会被恢复。
            </p>
          </div>
        ) : confirm?.kind === "purge" ? (
          <Notice tone="danger">
            将彻底删除空间「{confirm.space.name}」，无法恢复：空间记录、目录设置以及该目录下的全部归属会话（含已在回收站里的会话）都会被永久删除。
            删除前会先备份空间状态文件（~/.nexum/backups/tool-spaces/），会话原始数据由各会话模块各自备份；若有会话未能删掉，空间定义会保留以便重试。
          </Notice>
        ) : confirm?.kind === "merge" ? (
          <div className="flex flex-col gap-2 text-[13px] leading-relaxed">
            <p>将合并同名（忽略大小写）且目录有重叠的空间：把它们的目录并入保留的那个空间，冗余空间移入回收站。</p>
            <p style={{ color: "var(--muted)" }}>
              冗余空间目录下的会话会因目录并入自动归入保留空间（不改写会话数据）。执行前会自动备份空间状态文件；被合并的空间可以在回收站里恢复。
            </p>
          </div>
        ) : null}
      </Modal>
    </>
  );
}

/** 新建 / 编辑空间：名称 + 目录列表（可从文件管理器挑选）。 */
function SpaceEditDialog({
  platformId,
  initial,
  onClose,
  onSaved,
  onError,
}: {
  platformId: string;
  initial: ToolSpaceItem | null;
  onClose: () => void;
  onSaved: (d: ToolSpaceListPayload) => void;
  onError: (e: unknown) => void;
}) {
  const [name, setName] = useState(initial?.name ?? "");
  const [folders, setFolders] = useState<string[]>(initial?.folders ?? []);
  const [busy, setBusy] = useState(false);
  const [picking, setPicking] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);

  async function pickFolders() {
    if (busy || picking) return;
    setPicking(true);
    setLocalError(null);
    try {
      const picked = await open({ directory: true, multiple: true, title: "选择工作目录" });
      const list = (Array.isArray(picked) ? picked : picked ? [picked] : [])
        .map((p) => String(p).trim())
        .filter(Boolean);
      if (list.length === 0) return;
      const seen = new Set(folders.map(folderKey));
      const next = [...folders];
      for (const p of list) {
        const k = folderKey(p);
        if (seen.has(k)) continue;
        seen.add(k);
        next.push(p);
      }
      setFolders(next);
      // 目录名自动填到空名称里，省得手输
      if (!name.trim() && next.length === 1) {
        const seg = next[0].split(/[/\\]/).filter(Boolean).pop() ?? "";
        if (seg) setName(seg);
      }
    } catch (e) {
      setLocalError(`打开目录选择器失败：${errText(e)}`);
    } finally {
      setPicking(false);
    }
  }

  function removeFolder(path: string) {
    setFolders((prev) => prev.filter((f) => folderKey(f) !== folderKey(path)));
  }

  async function save() {
    const n = name.trim();
    if (!n) {
      setLocalError("空间名称不能为空");
      return;
    }
    setBusy(true);
    setLocalError(null);
    try {
      let d: ToolSpaceListPayload;
      if (initial) {
        d = await api.toolSpaceUpdate(platformId, initial.id, { name: n, folders });
      } else {
        d = await api.toolSpaceCreate(platformId, n, folders);
      }
      onSaved(d);
    } catch (e) {
      onError(e);
      setLocalError(errText(e));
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
      title={initial ? "编辑空间" : "新建空间"}
      subtitle="空间 = 一组工作目录；目录下已有的会话会自动归入这个空间"
      width={520}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            取消
          </Button>
          <Button onClick={() => void save()} disabled={busy || picking}>
            {busy ? <Spinner size={14} /> : null}
            {initial ? "保存" : "创建"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <Field label="空间名称">
          <input
            style={inputStyle}
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="例如：Nexum 前端"
            maxLength={80}
            autoFocus
          />
        </Field>

        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between">
            <span className="text-[12.5px] font-medium">工作目录（{folders.length}）</span>
            <Button size="sm" variant="soft" onClick={() => void pickFolders()} disabled={busy || picking}>
              {picking ? <Spinner size={13} /> : <FolderIcon size={14} />}
              添加目录
            </Button>
          </div>
          {folders.length === 0 ? (
            <div
              className="rounded-xl border border-dashed px-3 py-4 text-center text-[12px]"
              style={{ borderColor: "var(--border)", color: "var(--muted)" }}
            >
              还没有目录。可以先建一个空空间，之后再添加目录。
            </div>
          ) : (
            <div className="flex flex-col gap-1">
              {folders.map((f) => (
                <div
                  key={folderKey(f)}
                  className="flex items-center gap-2 rounded-lg border px-2.5 py-1.5 text-[12px]"
                  style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                >
                  <FolderIcon size={14} />
                  <span className="min-w-0 flex-1 break-all">{f}</span>
                  <TextButton tone="danger" onClick={() => removeFolder(f)} disabled={busy}>
                    移除
                  </TextButton>
                </div>
              ))}
            </div>
          )}
        </div>

        {localError ? <Notice tone="danger">{localError}</Notice> : null}
      </div>
    </Modal>
  );
}

/** 空间详情：列出该空间内（活跃）会话，点击查看正文。 */
function SpaceDetailDialog({
  platformId,
  space,
  onClose,
}: {
  platformId: string;
  space: ToolSpaceItem;
  onClose: () => void;
}) {
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [items, setItems] = useState<{ id: string; title: string; sub: string; kind: "tool" | "agent"; raw: ToolSessionItem | AgentSessionItem }[]>([]);
  const [viewing, setViewing] = useState<{ kind: "tool" | "agent"; raw: ToolSessionItem | AgentSessionItem } | null>(null);

  const folderKeys = useMemo(() => new Set(space.folders.map(folderKey)), [space.folders]);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    (async () => {
      try {
        // 复用会话列表接口，按目录过滤出本空间的会话
        const isAgent = isAgentToolPlatform(platformId);
        if (isAgent) {
          const r = await api.agentSessionsList(platformId);
          if (!alive) return;
          const list = r.sessions
            .filter((s) => s.deletedAt === null && s.projectDir && folderKeys.has(folderKey(s.projectDir)))
            .map((s) => ({
              id: s.id,
              title: s.title,
              sub: `${s.projectName ?? "项目"} · ${formatTime(s.lastActiveAt || s.createdAt)}`,
              kind: "agent" as const,
              raw: s,
            }));
          setItems(list);
        } else {
          const r = await api.toolSessionsList(toolSourceOf(platformId));
          if (!alive) return;
          const list = r.sessions
            .filter((s) => s.deletedAt === null && s.workspace && folderKeys.has(folderKey(s.workspace)))
            .map((s) => ({
              id: s.id,
              title: s.title,
              sub: `${s.cwdLabel ?? "工作区"} · ${formatTime(s.lastMessageAt || s.createdAt)}`,
              kind: "tool" as const,
              raw: s,
            }));
          setItems(list);
        }
      } catch (e) {
        if (alive) setError(errText(e));
      } finally {
        if (alive) setLoading(false);
      }
    })();
    return () => {
      alive = false;
    };
  }, [platformId, folderKeys]);

  return (
    <>
      <Modal
        open
        onClose={onClose}
        title={
          <span className="flex flex-wrap items-center gap-2">
            <span className="min-w-0 break-words">{space.name}</span>
            <Badge tone="neutral">{items.length} 条会话</Badge>
          </span>
        }
        subtitle={`${space.folderCount} 个目录 · ${space.folders.join("，")}`}
        width={720}
        footer={
          <Button variant="soft" onClick={onClose}>
            关闭
          </Button>
        }
      >
        {loading ? (
          <div className="flex items-center justify-center gap-2 py-8 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={15} />
            正在读取该空间的会话…
          </div>
        ) : error ? (
          <Notice tone="danger">{error}</Notice>
        ) : items.length === 0 ? (
          <Notice tone="info">这个空间的目录下暂时没有活跃会话。可以到「会话管理」查看该平台的全部会话。</Notice>
        ) : (
          <div className="flex flex-col gap-1">
            {items.map((it) => (
              <button
                key={it.id}
                type="button"
                onClick={() => setViewing({ kind: it.kind, raw: it.raw })}
                className="flex items-center gap-2 rounded-lg border px-3 py-1.5 text-left transition-all hover:shadow-sm"
                style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
              >
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[13px] font-medium">{it.title}</span>
                  <span className="block truncate text-[11px]" style={{ color: "var(--muted)" }}>
                    {it.sub}
                  </span>
                </span>
              </button>
            ))}
          </div>
        )}
      </Modal>

      {viewing ? (
        <SessionModal platformId={platformId} kind={viewing.kind} raw={viewing.raw} onClose={() => setViewing(null)} />
      ) : null}
    </>
  );
}

/** 会话正文只读查看（区分 tool / agent 两种数据源）。 */
function SessionModal({
  platformId,
  kind,
  raw,
  onClose,
}: {
  platformId: string;
  kind: "tool" | "agent";
  raw: ToolSessionItem | AgentSessionItem;
  onClose: () => void;
}) {
  if (kind === "agent") {
    const s = raw as AgentSessionItem;
    return (
      <Modal
        open
        onClose={onClose}
        title={<span className="min-w-0 break-words">{s.title}</span>}
        subtitle={`${s.toolName} · ${s.projectName ?? "项目"} · ${formatTime(s.lastActiveAt || s.createdAt)}`}
        width={760}
        footer={
          <Button variant="soft" onClick={onClose}>
            关闭
          </Button>
        }
      >
        <TranscriptViewer
          resetKey={`${s.tool}:${s.sid}`}
          load={(before) => api.agentSessionTranscript(s.tool, s.sid, before)}
          notFound={<Notice tone="info">本机没有找到这条会话的正文文件，可能已被清理或移动。</Notice>}
          empty={<Notice tone="info">这个会话里没有可显示的用户 / 助手消息。</Notice>}
        />
      </Modal>
    );
  }
  const s = raw as ToolSessionItem;
  // 工具平台 id 与会话数据来源可能不同名（如 vscode-codebuddy → vscode-ext）。
  const source = toolSourceOf(platformId);
  return (
    <Modal
      open
      onClose={onClose}
      title={<span className="min-w-0 break-words">{s.title}</span>}
      subtitle={`${s.workspace ?? "工作区"} · ${formatTime(s.lastMessageAt || s.createdAt)}`}
      width={760}
      footer={
        <Button variant="soft" onClick={onClose}>
          关闭
        </Button>
      }
    >
      <TranscriptViewer
        resetKey={`${source}:${s.id}`}
        load={(before) => api.toolSessionTranscript(source, s.id, before)}
        notFound={<Notice tone="info">本机没有找到这条会话的正文文件，可能已被清理。</Notice>}
        empty={<Notice tone="info">这个会话里没有可显示的用户 / 助手消息。</Notice>}
      />
    </Modal>
  );
}
