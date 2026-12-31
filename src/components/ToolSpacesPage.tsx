import { useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  type AgentSessionItem,
  type ToolSessionItem,
  type ToolSpaceItem,
} from "@/lib/api";
import { createToolSpaceAdapter } from "@/lib/adapters/toolSpaceAdapter";
import { errText, formatSessionTime } from "@/lib/format";
import { folderKey, isAgentToolPlatform, toolSourceOf } from "@/lib/platformManifest";
import { Badge, Button, Field, Modal, Notice, Spinner, Switch, TextButton, inputStyle } from "./ui";
import { ScopeBarShell } from "./AccountScope";
import { SpacesView } from "./SpacesView";
import { TranscriptViewer } from "./TranscriptViewer";
import { FolderIcon, PlusIcon } from "./icons";

/**
 * 工具 / AI Agent 平台的空间管理（工作空间 = 一组工作目录）。
 *
 * 用户看到的模型与 WorkBuddy 一致：列表里的每一个空间都能编辑 / 置顶 / 删除 / 恢复。
 * - 空间定义由 Nexum 持久化（~/.nexum/tool-spaces.json），按会话工作目录归属；
 * - 还没归属任何空间的会话目录，后端会自动登记成一个真实空间（名称取目录名），
 *   与用户新建的空间完全同权，也会出现在「编辑会话 → 所属空间」的下拉里；
 * - 空间级 CRUD 作用于该空间下的全部归属会话（约定见 docs/SPACE_CRUD.md）：
 *   软删空间连带把目录下的活跃会话移入各平台回收站；恢复空间只恢复这批被连带移入的会话；
 *   彻底删除空间先备份，再彻底删除其目录下全部归属会话（含回收站），全部成功才移除空间定义。
 *   会话本身的单条增删改仍走各平台的「会话管理」。
 */
export function ToolSpacesPage({ platformId, platformName }: { platformId: string; platformName: string }) {
  const adapter = useMemo(() => createToolSpaceAdapter(platformId, platformName), [platformId, platformName]);
  const noWorkspace = platformId === "agy";

  return (
    <SpacesView
      adapter={adapter}
      title="空间管理"
      description={
        noWorkspace
          ? `${platformName} 的会话记录不保存工作目录，无法按目录把会话归入空间。`
          : `按会话所在的工作目录把 ${platformName} 的会话归到一起：新建空间、绑定目录、置顶、合并重复、回收站。未归属任何空间的会话目录会自动登记成一个空间，可像其它空间一样编辑 / 删除；编辑空间目录会把空间下的归属会话一起迁到新目录，删除 / 恢复 / 彻底删除空间也会作用于空间下的全部归属会话。单条会话的增删改请到「会话管理」。`
      }
      loadingLabel="正在读取空间…"
      searchPlaceholder="搜索空间名 / 目录…"
      detailTitle="点击查看空间详情与其中的会话"
      blockedNotice={
        noWorkspace
          ? "Antigravity 的会话记录不保存工作目录，无法按目录归属会话，因此空间管理不可用；「会话管理」中仍可查看会话、改标题与置顶。"
          : null
      }
      renderScopeBar={({ busy, loading, reload, openCreate }) => (
        <ScopeBarShell
          busy={loading || busy}
          onRefresh={() => void reload()}
          right={
            noWorkspace ? undefined : (
              <Button onClick={openCreate} disabled={busy || loading}>
                <PlusIcon size={15} />
                新建空间
              </Button>
            )
          }
        />
      )}
      renderEdit={(row, close, saved, h) => (
          <SpaceEditDialog
            key={row?.id ?? "new"}
            platformId={platformId}
            initial={row?.raw ?? null}
            onClose={close}
            onSaved={(msg) => saved(msg ?? (row ? "空间已更新" : "空间已创建"))}
            onError={h.fail}
          />
        )}
      renderDetail={(row, onClose) => (
        <SpaceDetailDialog platformId={platformId} space={row.raw} onClose={onClose} />
      )}
    />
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
  onSaved: (msg?: string) => void;
  onError: (e: unknown) => void;
}) {
  const [name, setName] = useState(initial?.name ?? "");
  const [folders, setFolders] = useState<string[]>(initial?.folders ?? []);
  const [pinned, setPinned] = useState(initial?.pinned ?? false);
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
      if (initial) {
        const r = await api.toolSpaceUpdate(platformId, initial.id, { name: n, folders, pinned });
        const moved = r.cascade?.sessions ?? 0;
        onSaved(moved > 0 ? `空间已更新，${moved} 条会话已同步迁移到新目录` : "空间已更新");
      } else {
        await api.toolSpaceCreate(platformId, n, folders);
        onSaved();
      }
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
      subtitle="空间 = 一组工作目录；修改目录后，原目录下归属会话会一起迁移到新目录（改写前自动备份）"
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
  const [items, setItems] = useState<
    { id: string; title: string; sub: string; kind: "tool" | "agent"; raw: ToolSessionItem | AgentSessionItem }[]
  >([]);
  const [viewing, setViewing] = useState<{ kind: "tool" | "agent"; raw: ToolSessionItem | AgentSessionItem } | null>(
    null
  );

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    (async () => {
      try {
        // 复用会话列表接口，按目录过滤出本空间的会话
        const isAgent = isAgentToolPlatform(platformId);
        const folders = space.folders;
        if (isAgent) {
          const r = await api.agentSessionsList(platformId, folders);
          if (!alive) return;
          const list = r.sessions
            .filter((s) => s.deletedAt === null)
            .map((s) => ({
              id: s.id,
              title: s.title,
              sub: `${s.projectName ?? "项目"} · ${formatSessionTime(s.lastActiveAt || s.createdAt)}`,
              kind: "agent" as const,
              raw: s,
            }));
          setItems(list);
        } else {
          const r = await api.toolSessionsList(toolSourceOf(platformId), undefined, undefined, undefined, folders);
          if (!alive) return;
          const list = r.sessions
            .filter((s) => s.deletedAt === null)
            .map((s) => ({
              id: s.id,
              title: s.title,
              sub: `${s.cwdLabel ?? "工作区"} · ${formatSessionTime(s.lastMessageAt || s.createdAt)}`,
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
  }, [platformId, space.folders]);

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
        subtitle={`${s.toolName} · ${s.projectName ?? "项目"} · ${formatSessionTime(s.lastActiveAt || s.createdAt)}`}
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
      subtitle={`${s.workspace ?? "工作区"} · ${formatSessionTime(s.lastMessageAt || s.createdAt)}`}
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
