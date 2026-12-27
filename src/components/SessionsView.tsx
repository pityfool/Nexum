import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import type { SessionAdapter, SessionListResult, SessionRow, SessionTab } from "@/lib/adapters/types";
import { errText } from "@/lib/format";
import { useFeedback, useSelection } from "@/lib/hooks";
import { ConfirmDialog } from "./ConfirmDialog";
import { Badge, BadgeList, Button, Card, Notice, Spinner, TabButtons, TextButton, inputStyle } from "./ui";

/** 传给页面插槽的通用操作句柄。 */
export interface SessionsViewHelpers {
  busy: boolean;
  reload: () => Promise<void>;
  ok: (text: string) => void;
  fail: (e: unknown) => void;
  clearSelection: () => void;
}

export interface SessionsViewProps<T> {
  adapter: SessionAdapter<T>;
  title: string | ((result: SessionListResult<T> | null) => string);
  description: ReactNode | ((result: SessionListResult<T> | null) => ReactNode);
  searchPlaceholder: string;
  loadingLabel: string;
  footerNote: (result: SessionListResult<T> | null) => ReactNode;
  /** 额外筛选条件（页面维护状态；内容变化会触发重新加载）。 */
  filters?: Record<string, string>;
  /** 搜索框后面的额外筛选控件。 */
  renderFilters?: (result: SessionListResult<T> | null) => ReactNode;
  /** 搜索 / 筛选后的「清空」按钮（`active` 由页面按自己的筛选项判断）。 */
  clear?: { label: string; active?: boolean; onClear?: () => void };
  searchDebounceMs?: number;
  searchFlex?: string;
  /** 受控页签（不传时由视图内部维护）。 */
  tab?: SessionTab;
  onTabChange?: (tab: SessionTab) => void;
  /** 值变化时触发重新加载（页面在外部操作后使用）。 */
  reloadKey?: number;
  /** 非空时列表区只显示该提示且不调用适配器（如账号档位下没有账号）。 */
  blockedNotice?: string | null;
  /** 头部下方的范围条（如 WorkBuddy 的账号档位栏）。 */
  renderScopeBar?: (h: SessionsViewHelpers & { loading: boolean }) => ReactNode;
  showRefresh?: boolean;
  confirmWidth?: number;
  onFilterOverride?: (override: Record<string, string>) => void;
  /** 页面需要在自己的事件处理里显示提示时，可传入自己的 feedback 状态。 */
  feedback?: ReturnType<typeof useFeedback>;
  renderEdit?: (
    row: SessionRow<T>,
    close: () => void,
    saved: (msg: string) => void,
    result: SessionListResult<T> | null
  ) => ReactNode;
  renderViewer?: (row: SessionRow<T>, onClose: () => void) => ReactNode;
  renderRowActionsBefore?: (row: SessionRow<T>, h: SessionsViewHelpers) => ReactNode;
  renderRowActionsAfter?: (row: SessionRow<T>, h: SessionsViewHelpers) => ReactNode;
  renderBatchExtra?: (
    h: SessionsViewHelpers & { tab: SessionTab; selectedIds: string[]; result: SessionListResult<T> | null }
  ) => ReactNode;
  renderExtra?: (h: SessionsViewHelpers) => ReactNode;
}

const TAB_OPTIONS: { value: SessionTab; label: string }[] = [
  { value: "active", label: "正常" },
  { value: "trash", label: "回收站" },
];

/**
 * 会话管理公共视图：三个平台（工具平台 / AI 工具应用 / WorkBuddy）共用同一套布局与交互，
 * 数据加载、行模型、文案与增删改查调用全部由 `adapter` 提供。
 */
export function SessionsView<T>({
  adapter,
  title,
  description,
  searchPlaceholder,
  loadingLabel,
  footerNote,
  filters,
  renderFilters,
  clear,
  searchDebounceMs = 0,
  searchFlex = "1 1 200px",
  tab: controlledTab,
  onTabChange,
  reloadKey,
  blockedNotice,
  renderScopeBar,
  showRefresh = true,
  confirmWidth = 440,
  onFilterOverride,
  feedback,
  renderEdit,
  renderViewer,
  renderRowActionsBefore,
  renderRowActionsAfter,
  renderBatchExtra,
  renderExtra,
}: SessionsViewProps<T>) {
  const internalFb = useFeedback();
  const { ok, fail, setError } = feedback ?? internalFb;
  const { selected, ids: selectedIds, toggleOne, toggleAll, clear: clearSelection } = useSelection();

  const [result, setResult] = useState<SessionListResult<T> | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [queryInput, setQueryInput] = useState("");
  const [debounced, setDebounced] = useState("");
  const [innerTab, setInnerTab] = useState<SessionTab>("active");
  const [editing, setEditing] = useState<SessionRow<T> | null>(null);
  const [confirm, setConfirm] = useState<{ kind: "delete" | "purge"; ids: string[] } | null>(null);
  const [viewing, setViewing] = useState<SessionRow<T> | null>(null);

  const seq = useRef(0);
  const filtersRef = useRef(filters ?? {});
  filtersRef.current = filters ?? {};
  const filtersKey = JSON.stringify(filters ?? {});
  const overrideRef = useRef(onFilterOverride);
  overrideRef.current = onFilterOverride;

  const tab = controlledTab ?? innerTab;
  const query = searchDebounceMs > 0 ? debounced : queryInput.trim();
  const blocked = blockedNotice ?? null;

  // 服务端搜索防抖
  useEffect(() => {
    if (searchDebounceMs <= 0) return;
    const t = setTimeout(() => setDebounced(queryInput.trim()), searchDebounceMs);
    return () => clearTimeout(t);
  }, [queryInput, searchDebounceMs]);

  // 切换平台（适配器变化）时重置查询 / 页签 / 弹窗与旧数据
  useEffect(() => {
    setResult(null);
    setQueryInput("");
    setDebounced("");
    if (controlledTab === undefined) setInnerTab("active");
    setEditing(null);
    setConfirm(null);
    setViewing(null);
    clearSelection();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [adapter]);

  // 页签 / 搜索 / 筛选变化时清空选择与查看弹窗
  useEffect(() => {
    clearSelection();
    setViewing(null);
  }, [tab, queryInput, filtersKey, adapter, clearSelection]);

  // 页面在外部操作（批量分配、去重等）后递增 reloadKey，同时清空选择
  useEffect(() => {
    clearSelection();
  }, [reloadKey, clearSelection]);

  const reload = useCallback(async () => {
    if (blocked) {
      seq.current += 1;
      setResult(null);
      setLoading(false);
      return;
    }
    const my = ++seq.current;
    setLoading(true);
    try {
      const r = await adapter.list({ query, tab, filters: filtersRef.current });
      if (my !== seq.current) return;
      setResult(r);
      setError(null);
      if (r.hint) ok(r.hint);
      if (r.filterOverride) overrideRef.current?.(r.filterOverride);
    } catch (e) {
      if (my !== seq.current) return;
      setError(errText(e));
      setResult(null);
    } finally {
      if (my === seq.current) setLoading(false);
    }
  }, [adapter, query, tab, filtersKey, blocked, reloadKey, ok, setError]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const rows = result?.rows ?? [];
  const canEdit = result?.canEdit ?? false;
  const visibleIds = rows.filter((r) => r.editable).map((r) => r.id);
  const allChecked = visibleIds.length > 0 && visibleIds.every((id) => selected.has(id));
  const showClear = clear ? (clear.active ?? false) || queryInput.trim() !== "" : false;

  async function quickPin(row: SessionRow<T>) {
    setBusy(true);
    try {
      ok(await adapter.togglePin(row));
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doDelete(kind: "delete" | "purge", ids: string[]) {
    setBusy(true);
    try {
      ok(await adapter.remove(ids, kind === "purge"));
      setConfirm(null);
      clearSelection();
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
      ok(await adapter.restore(ids));
      clearSelection();
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  const helpers: SessionsViewHelpers = { busy, reload, ok, fail, clearSelection };
  const empty = result?.empty ?? { title: "", description: "" };
  const titleText = typeof title === "function" ? title(result) : title;
  const descriptionNode = typeof description === "function" ? description(result) : description;

  return (
    <>
      <Card className="flex flex-col gap-4">
        {/* 标题 */}
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[13px] font-semibold">{titleText}</h2>
              {result ? (
                <>
                  <Badge tone="neutral">{result.counts.active} 条会话</Badge>
                  {result.counts.deleted > 0 ? <Badge tone="neutral">回收站 {result.counts.deleted}</Badge> : null}
                </>
              ) : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {descriptionNode}
            </p>
          </div>
          {showRefresh ? (
            <Button
              variant="soft"
              onClick={() => void reload()}
              disabled={loading || busy}
              title="重新扫描本机会话"
            >
              {loading ? (
                <>
                  <Spinner size={13} />
                  刷新中…
                </>
              ) : (
                "刷新"
              )}
            </Button>
          ) : null}
        </div>

        {renderScopeBar?.({ ...helpers, loading })}

        {/* 搜索与筛选 */}
        <div className="flex flex-wrap items-center gap-2">
          <input
            aria-label="搜索会话"
            value={queryInput}
            onChange={(e) => setQueryInput(e.target.value)}
            placeholder={searchPlaceholder}
            style={{ ...inputStyle, flex: searchFlex, minWidth: 160, padding: "7px 10px" }}
          />
          {renderFilters?.(result)}
          <TabButtons value={tab} onChange={(next) => {
            if (controlledTab === undefined) setInnerTab(next);
            onTabChange?.(next);
          }} options={TAB_OPTIONS} ariaLabel="按会话状态筛选" />
          {showClear && clear ? (
            <TextButton
              onClick={() => {
                setQueryInput("");
                setDebounced("");
                clear.onClear?.();
              }}
            >
              {clear.label}
            </TextButton>
          ) : null}
        </div>

        {(feedback ?? internalFb).error ? <Notice tone="danger">{(feedback ?? internalFb).error}</Notice> : null}
        {(feedback ?? internalFb).hint ? <Notice tone="ok">{(feedback ?? internalFb).hint}</Notice> : null}

        {/* 批量操作条 */}
        {canEdit && selectedIds.length > 0 ? (
          <div
            className="flex flex-wrap items-center gap-2 rounded-xl border px-3 py-2"
            style={{ borderColor: "var(--brand-border)", background: "var(--brand-soft)" }}
          >
            <span className="text-[12px] font-medium">已选 {selectedIds.length} 条</span>
            {tab === "active" ? (
              <>
                {renderBatchExtra?.({ ...helpers, tab, selectedIds, result })}
                <TextButton
                  tone="danger"
                  disabled={busy}
                  onClick={() => setConfirm({ kind: "delete", ids: selectedIds })}
                >
                  移入回收站
                </TextButton>
              </>
            ) : (
              <>
                <Button size="sm" variant="soft" onClick={() => void doRestore(selectedIds)} disabled={busy}>
                  恢复所选
                </Button>
                <TextButton
                  tone="danger"
                  disabled={busy}
                  onClick={() => setConfirm({ kind: "purge", ids: selectedIds })}
                >
                  彻底删除
                </TextButton>
              </>
            )}
            <TextButton onClick={clearSelection}>取消选择</TextButton>
          </div>
        ) : null}

        {/* 列表 */}
        {blocked ? (
          <Notice tone="info">{blocked}</Notice>
        ) : loading && !result ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={15} />
            {loadingLabel}
          </div>
        ) : rows.length === 0 && result ? (
          <div
            className="flex flex-col items-center gap-1.5 rounded-xl border border-dashed px-4 py-8 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <p className="text-[13px] font-medium">{empty.title}</p>
            <p className="text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {empty.description}
            </p>
            {result.emptyExtra ? (
              <p className="mt-1 max-w-full break-all text-[11px]" style={{ color: "var(--muted)" }}>
                {result.emptyExtra}
              </p>
            ) : null}
          </div>
        ) : rows.length === 0 ? null : (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2 px-1">
              {canEdit ? (
                <label
                  className="inline-flex cursor-pointer items-center gap-2 text-[12px]"
                  style={{ color: "var(--muted)" }}
                >
                  <input
                    type="checkbox"
                    checked={allChecked}
                    onChange={() => toggleAll(visibleIds)}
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
                {result?.listHint ?? ""}
              </span>
            </div>
            {rows.map((row) => (
              <div
                key={row.id}
                className="flex items-start gap-2.5 rounded-xl border px-3 py-2 transition-all"
                style={{
                  borderColor: selected.has(row.id) ? "var(--brand-border)" : "var(--border)",
                  background: selected.has(row.id) ? "var(--brand-soft)" : "var(--panel-2)",
                }}
              >
                {canEdit ? (
                  <input
                    type="checkbox"
                    className="mt-1"
                    checked={selected.has(row.id)}
                    onChange={() => toggleOne(row.id)}
                    disabled={!row.editable || busy}
                    aria-label={`选择会话 ${row.title}`}
                  />
                ) : null}
                <button
                  type="button"
                  className="min-w-0 flex-1 cursor-pointer text-left"
                  title="点击查看会话内容"
                  aria-label={`查看会话内容 ${row.title}`}
                  onClick={() => setViewing(row)}
                >
                  <span className="flex flex-wrap items-center gap-1.5">
                    <span className="min-w-0 break-words text-[13px] font-medium hover:underline">{row.title}</span>
                    {row.pinned ? <Badge tone="accent">置顶</Badge> : null}
                    <BadgeList badges={row.badges} />
                  </span>
                  <span
                    className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11.5px]"
                    style={{ color: "var(--muted)" }}
                  >
                    {row.meta.map((m, i) => (
                      <span key={i}>{m}</span>
                    ))}
                  </span>
                </button>
                {row.editable ? (
                  <div className="flex shrink-0 flex-wrap items-center justify-end gap-0.5">
                    {!row.deleted ? (
                      <>
                        {renderRowActionsBefore?.(row, helpers)}
                        <TextButton
                          onClick={() => void quickPin(row)}
                          disabled={busy}
                          title={row.pinned ? "取消置顶" : "置顶会话"}
                        >
                          {row.pinned ? "取消置顶" : "置顶"}
                        </TextButton>
                        <Button size="sm" variant="soft" onClick={() => setEditing(row)} disabled={busy}>
                          编辑
                        </Button>
                        {renderRowActionsAfter?.(row, helpers)}
                        <TextButton
                          tone="danger"
                          disabled={busy}
                          onClick={() => setConfirm({ kind: "delete", ids: [row.id] })}
                        >
                          删除
                        </TextButton>
                      </>
                    ) : (
                      <>
                        <Button size="sm" variant="soft" onClick={() => void doRestore([row.id])} disabled={busy}>
                          恢复
                        </Button>
                        <TextButton
                          tone="danger"
                          disabled={busy}
                          onClick={() => setConfirm({ kind: "purge", ids: [row.id] })}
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
          {footerNote(result)}
        </p>
      </Card>

      {viewing && renderViewer ? renderViewer(viewing, () => setViewing(null)) : null}

      {editing && renderEdit
        ? renderEdit(
            editing,
            () => setEditing(null),
            (msg) => {
              setEditing(null);
              ok(msg);
              void reload();
            },
            result
          )
        : null}

      <ConfirmDialog
        open={!!confirm}
        title={confirm?.kind === "purge" ? "彻底删除会话" : "移入回收站"}
        busy={busy}
        width={confirmWidth}
        confirmLabel={confirm?.kind === "purge" ? "确认彻底删除" : "确认移入回收站"}
        onCancel={() => setConfirm(null)}
        onConfirm={() => confirm && void doDelete(confirm.kind, confirm.ids)}
      >
        {confirm?.kind === "purge" ? (
          <Notice tone="danger">{adapter.confirmPurge(confirm.ids.length)}</Notice>
        ) : (
          <p className="text-[13px] leading-relaxed">{adapter.confirmDelete(confirm?.ids.length ?? 0)}</p>
        )}
      </ConfirmDialog>

      {renderExtra?.(helpers)}
    </>
  );
}
