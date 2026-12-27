import { useEffect, useMemo, useState } from "react";
import {
  api,
  type AccountsPayload,
  type DedupPreview,
  type SessionSource,
} from "@/lib/api";
import type { SessionTab } from "@/lib/adapters/types";
import {
  createWorkbuddySessionAdapter,
  type WorkbuddySessionMeta,
} from "@/lib/adapters/workbuddySessionAdapter";
import { useFeedback } from "@/lib/hooks";
import { Button, Field, TabButtons, inputStyle, smallSelect } from "./ui";
import { ScopeBar, useAccountScope } from "./AccountScope";
import { SessionDedupDialog } from "./SessionDedupDialog";
import { SessionEditDialog } from "./SessionEditDialog";
import { SessionViewer } from "./SessionViewer";
import { SessionsView } from "./SessionsView";
import { MergeIcon } from "./icons";

interface AssignHelpers {
  ok: (text: string) => void;
  fail: (e: unknown) => void;
  clearSelection: () => void;
}

export function SessionsPage({ payload }: { payload: AccountsPayload }) {
  const scope = useAccountScope(payload);
  const fb = useFeedback();
  const adapter = useMemo(
    () => createWorkbuddySessionAdapter(scope.variant, scope.uid ?? ""),
    [scope.variant, scope.uid]
  );

  const [tab, setTab] = useState<SessionTab>("active");
  const [spaceFilter, setSpaceFilter] = useState("all");
  const [groupFilter, setGroupFilter] = useState("all");
  /** 数据源筛选：默认只看本地；本地 0 条且云端有数据时自动切到「全部」。 */
  const [source, setSource] = useState<SessionSource>("local");
  const [reloadKey, setReloadKey] = useState(0);
  const [assigning, setAssigning] = useState(false);
  // 去重弹窗：打开时先扫描（只读），确认后把多余副本移入回收站
  const [dedupOpen, setDedupOpen] = useState(false);
  const [dedupLoading, setDedupLoading] = useState(false);
  const [dedupData, setDedupData] = useState<DedupPreview | null>(null);
  const [dedupRunning, setDedupRunning] = useState(false);

  // 切换账号时重置筛选（视图内部会清空搜索与选择）
  useEffect(() => {
    setSpaceFilter("all");
    setGroupFilter("all");
    setSource("local");
    setDedupOpen(false);
    setDedupData(null);
  }, [scope.variant, scope.uid]);

  const filters = useMemo(
    () => ({ space: spaceFilter, group: groupFilter, source }),
    [spaceFilter, groupFilter, source]
  );

  /** 手动切换数据源：之后即使「本地」为空也不再自动回退到「全部」。 */
  function pickSource(next: SessionSource) {
    if (next === source) return;
    adapter.markManualFilter();
    setSource(next);
  }

  async function batchAssignSpace(value: string, ids: string[], h: AssignHelpers) {
    if (!value || ids.length === 0) return;
    setAssigning(true);
    try {
      const r = await api.sessionsAssignSpace(scope.variant, ids, value === "__none__" ? null : value);
      h.ok(value === "__none__" ? `已将 ${r.changed} 条会话移出空间` : `已将 ${r.changed} 条会话分配到新空间`);
      h.clearSelection();
      setReloadKey((k) => k + 1);
    } catch (e) {
      h.fail(e);
    } finally {
      setAssigning(false);
    }
  }

  async function batchAssignGroup(value: string, ids: string[], h: AssignHelpers) {
    if (!value || ids.length === 0) return;
    setAssigning(true);
    try {
      const r = await api.sessionsAssignGroup(scope.variant, ids, value === "__none__" ? null : value);
      h.ok(value === "__none__" ? `已将 ${r.changed} 条会话移出任务分组` : `已将 ${r.changed} 条会话加入任务分组`);
      h.clearSelection();
      setReloadKey((k) => k + 1);
    } catch (e) {
      h.fail(e);
    } finally {
      setAssigning(false);
    }
  }

  /** 打开去重弹窗：按正文指纹扫描重复会话（只读，可能需要几秒）。 */
  async function openDedup() {
    if (!scope.uid || dedupLoading) return;
    setDedupOpen(true);
    setDedupData(null);
    setDedupLoading(true);
    try {
      const r = await api.sessionsDedupPreview(scope.variant, scope.uid);
      setDedupData(r);
    } catch (e) {
      fb.fail(e);
      setDedupOpen(false);
    } finally {
      setDedupLoading(false);
    }
  }

  /** 执行去重：每组保留最新活跃的一份，其余移入回收站（可恢复），执行前自动备份。 */
  async function runDedup() {
    if (!scope.uid || !dedupData || dedupData.duplicates === 0 || dedupRunning) return;
    setDedupRunning(true);
    try {
      const r = await api.sessionsDedupRun(scope.variant, scope.uid);
      setDedupOpen(false);
      setTab("active");
      fb.ok(
        r.hidden > 0
          ? `已将 ${r.hidden} 条重复会话（${r.groups} 组）移入回收站，可在「回收站」中恢复或彻底删除；操作前已自动备份数据库`
          : "没有需要移入回收站的重复会话"
      );
      setReloadKey((k) => k + 1);
    } catch (e) {
      fb.fail(e);
    } finally {
      setDedupRunning(false);
    }
  }

  return (
    <>
      <SessionsView
        adapter={adapter}
        title="会话管理"
        description="按账号管理本机会话：重命名、置顶、调整所属空间与任务分组，删除后可随时从回收站恢复。"
        searchPlaceholder="搜索标题或目录…"
        loadingLabel="正在读取会话…"
        searchDebounceMs={250}
        feedback={fb}
        tab={tab}
        onTabChange={setTab}
        reloadKey={reloadKey}
        blockedNotice={scope.uid ? null : "该档位下还没有可管理的账号。请先在「账号管理」中添加或捕获账号。"}
        filters={filters}
        onFilterOverride={(o) => {
          if (o.space !== undefined) setSpaceFilter(o.space);
          if (o.group !== undefined) setGroupFilter(o.group);
          if (o.source !== undefined) setSource(o.source as SessionSource);
        }}
        renderScopeBar={({ reload, loading, busy }) => (
          <ScopeBar
            scope={scope}
            busy={loading || busy}
            onRefresh={() => void reload()}
            right={
              <Button
                variant="soft"
                title="扫描重复会话（同一段对话的多份副本），把多余副本移入回收站"
                onClick={() => void openDedup()}
                disabled={!scope.uid || busy || dedupLoading}
              >
                <MergeIcon size={15} />
                去重
              </Button>
            }
          />
        )}
        renderFilters={(result) => {
          const meta = result?.meta as WorkbuddySessionMeta | undefined;
          const counts = meta?.sourceCounts;
          const sourceOptions = (
            [
              { key: "all", label: "全部", count: counts?.all },
              { key: "local", label: "本地", count: counts?.local },
              { key: "cloud", label: "云端", count: counts?.cloud },
            ] as { key: SessionSource; label: string; count?: number }[]
          ).map((opt) => ({
            value: opt.key,
            label: (
              <>
                {opt.label}
                {typeof opt.count === "number" ? (
                  <span className="ml-1 text-[11px] font-normal" style={{ opacity: 0.7 }}>
                    {opt.count}
                  </span>
                ) : null}
              </>
            ),
          }));
          return (
            <>
              <select
                aria-label="按空间筛选"
                value={spaceFilter}
                onChange={(e) => setSpaceFilter(e.target.value)}
                style={smallSelect}
              >
                <option value="all">全部空间</option>
                <option value="__none__">未归入空间</option>
                {(meta?.spaces ?? []).map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
              </select>
              <select
                aria-label="按任务分组筛选"
                value={groupFilter}
                onChange={(e) => setGroupFilter(e.target.value)}
                style={smallSelect}
              >
                <option value="all">全部任务</option>
                <option value="__none__">未归入任务分组</option>
                {(meta?.taskGroups ?? []).map((g) => (
                  <option key={g.groupId} value={g.groupId}>
                    {g.title || "未命名分组"}（{g.count}）
                  </option>
                ))}
              </select>
              <TabButtons<SessionSource>
                value={source}
                onChange={pickSource}
                options={sourceOptions}
                ariaLabel="按数据源筛选"
              />
            </>
          );
        }}
        renderBatchExtra={({ result, selectedIds, busy, ok, fail, clearSelection }) => {
          const meta = result?.meta as WorkbuddySessionMeta | undefined;
          const h: AssignHelpers = { ok, fail, clearSelection };
          const disabled = busy || assigning;
          return (
            <>
              <select
                aria-label="批量分配到空间"
                value=""
                onChange={(e) => void batchAssignSpace(e.target.value, selectedIds, h)}
                disabled={disabled}
                style={smallSelect}
              >
                <option value="">分配到空间…</option>
                {(meta?.spaces ?? []).map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
                <option value="__none__">移出空间</option>
              </select>
              <select
                aria-label="批量加入任务分组"
                value=""
                onChange={(e) => void batchAssignGroup(e.target.value, selectedIds, h)}
                disabled={disabled}
                style={smallSelect}
              >
                <option value="">加入任务分组…</option>
                {(meta?.taskGroups ?? []).map((g) => (
                  <option key={g.groupId} value={g.groupId}>
                    {g.title || "未命名分组"}
                  </option>
                ))}
                <option value="__none__">移出任务分组</option>
              </select>
            </>
          );
        }}
        renderEdit={(row, close, saved, result) => {
          const s = row.raw;
          const meta = result?.meta as WorkbuddySessionMeta | undefined;
          const spaceOptions = [...(meta?.spaces ?? [])];
          if (s.spaceId && !spaceOptions.some((x) => x.id === s.spaceId)) {
            spaceOptions.unshift({ id: s.spaceId, name: s.spaceName || "已删除的空间" });
          }
          const groupOptions = [...(meta?.taskGroups ?? [])];
          if (s.groupId && !groupOptions.some((g) => g.groupId === s.groupId)) {
            groupOptions.unshift({
              groupId: s.groupId,
              title: s.groupTitle || "未命名分组",
              count: 1,
            });
          }
          type Extra = { spaceId: string; groupId: string };
          const initial: Extra = { spaceId: s.spaceId ?? "", groupId: s.groupId ?? "" };
          return (
            <SessionEditDialog<Extra>
              key={row.id}
              rawTitle={s.rawTitle ?? ""}
              customTitle={s.customTitle}
              pinned={s.pinned}
              subtitle="只调整标题、归属与置顶，不会改动会话内容"
              initialExtra={initial}
              isExtraChanged={(e) =>
                (e.spaceId || null) !== (s.spaceId ?? null) || (e.groupId || null) !== (s.groupId ?? null)
              }
              renderExtra={({ extra, setExtra, disabled }) => (
                <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2">
                  <Field label="所属空间">
                    <select
                      style={inputStyle}
                      value={extra.spaceId}
                      onChange={(e) => setExtra({ ...extra, spaceId: e.target.value })}
                      disabled={disabled}
                    >
                      <option value="">未归入空间</option>
                      {spaceOptions.map((x) => (
                        <option key={x.id} value={x.id}>
                          {x.name}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <Field label="任务分组">
                    <select
                      style={inputStyle}
                      value={extra.groupId}
                      onChange={(e) => setExtra({ ...extra, groupId: e.target.value })}
                      disabled={disabled}
                    >
                      <option value="">不属于任务分组</option>
                      {groupOptions.map((g) => (
                        <option key={g.groupId} value={g.groupId}>
                          {g.title || "未命名分组"}
                        </option>
                      ))}
                    </select>
                  </Field>
                </div>
              )}
              note={
                s.groupId === null && groupOptions.length === 0 ? (
                  <p className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                    还没有任务分组，可以到「任务管理」里先创建一个。
                  </p>
                ) : null
              }
              onSave={async ({ title, pin, extra, titleChanged, pinChanged }) => {
                const patch: {
                  title?: string;
                  pin?: boolean;
                  spaceId?: string | null;
                  groupId?: string | null;
                } = {};
                if (titleChanged) patch.title = title;
                if (pinChanged) patch.pin = pin;
                if ((extra.spaceId || null) !== (s.spaceId ?? null)) patch.spaceId = extra.spaceId || null;
                if ((extra.groupId || null) !== (s.groupId ?? null)) patch.groupId = extra.groupId || null;
                await api.sessionUpdate(scope.variant, s.id, patch);
              }}
              onClose={close}
              onSaved={saved}
            />
          );
        }}
        renderViewer={(row, onClose) => (
          <SessionViewer variant={scope.variant} session={row.raw} onClose={onClose} />
        )}
        footerNote={() =>
          "点击会话标题或内容区可查看对话记录（只读）。修改会直接写入本机数据库；如果 WorkBuddy 正在运行，切换到对应账号或重启后即可看到效果。会话正文内容不会被修改。"
        }
        renderExtra={() => (
          <SessionDedupDialog
            open={dedupOpen}
            loading={dedupLoading}
            data={dedupData}
            running={dedupRunning}
            scopeLabel="这个账号下"
            backupHint="执行前会自动备份当前数据库"
            onClose={() => setDedupOpen(false)}
            onRun={() => void runDedup()}
          />
        )}
      />
    </>
  );
}
