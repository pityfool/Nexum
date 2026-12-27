import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import type { SessionTab, SpaceAdapter, SpaceListResult, SpaceRow } from "@/lib/adapters/types";
import { errText } from "@/lib/format";
import { useFeedback } from "@/lib/hooks";
import { ConfirmDialog } from "./ConfirmDialog";
import { BadgeList, Button, Card, Notice, Spinner, TabButtons, TextButton, inputStyle } from "./ui";
import { FolderIcon, MergeIcon, PlusIcon } from "./icons";

/** 传给页面插槽的通用操作句柄。 */
export interface SpacesViewHelpers {
  busy: boolean;
  loading: boolean;
  reload: () => Promise<void>;
  ok: (text: string) => void;
  fail: (e: unknown) => void;
  /** 打开「新建空间」弹窗。 */
  openCreate: () => void;
  /** 打开「合并重复空间」确认弹窗。 */
  askMerge: () => void;
}

export interface SpacesViewProps<T> {
  adapter: SpaceAdapter<T>;
  title: string;
  description: ReactNode;
  /** 列表底部的约定说明；不传时使用适配器返回的说明。 */
  footerNote?: ReactNode;
  loadingLabel: string;
  /** 搜索框占位符；不传则不显示搜索框（如 WorkBuddy 空间管理）。 */
  searchPlaceholder?: string | null;
  /** 非空时列表区只显示该提示且不调用适配器（如账号档位下没有账号）。 */
  blockedNotice?: string | null;
  confirmWidth?: number;
  /** 空间图标样式：`soft` = 品牌色浅底方块（工具平台），`outline` = 描边方块（WorkBuddy）。 */
  iconVariant?: "soft" | "outline";
  /** 空态顶部是否显示文件夹图标。 */
  emptyIcon?: boolean;
  /** 是否提供置顶 / 取消置顶操作（WorkBuddy 空间没有置顶操作）。 */
  pinAction?: boolean;
  /** 点击空间行按钮的提示文案。 */
  detailTitle?: string;
  /** 头部右侧操作按钮（如「合并重复」「新建空间」）。 */
  headerRight?: (h: SpacesViewHelpers) => ReactNode;
  /** 头部下方的范围条（WorkBuddy 的账号档位栏）。 */
  renderScopeBar?: (h: SpacesViewHelpers) => ReactNode;
  feedback?: ReturnType<typeof useFeedback>;
  renderEdit?: (
    row: SpaceRow<T> | null,
    close: () => void,
    saved: (msg: string) => void,
    h: SpacesViewHelpers
  ) => ReactNode;
  renderDetail?: (row: SpaceRow<T>, onClose: () => void, h: SpacesViewHelpers) => ReactNode;
}

type Confirm =
  | { kind: "delete"; row: SpaceRow<unknown> }
  | { kind: "purge"; row: SpaceRow<unknown> }
  | { kind: "merge" };

/**
 * 空间管理公共视图：工具平台与 WorkBuddy 共用同一套布局与交互，
 * 空间数据、级联操作与确认文案由 `adapter` 提供。
 */
export function SpacesView<T>({
  adapter,
  title,
  description,
  footerNote,
  loadingLabel,
  searchPlaceholder,
  blockedNotice,
  confirmWidth = 430,
  iconVariant = "soft",
  emptyIcon = false,
  pinAction = true,
  detailTitle = "点击查看空间详情与其中的会话",
  headerRight,
  renderScopeBar,
  feedback,
  renderEdit,
  renderDetail,
}: SpacesViewProps<T>) {
  const internalFb = useFeedback();
  const { ok, fail, setError } = feedback ?? internalFb;

  const [result, setResult] = useState<SpaceListResult<T> | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [query, setQuery] = useState("");
  const [tab, setTab] = useState<SessionTab>("active");
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const [editing, setEditing] = useState<{ row: SpaceRow<T> | null } | null>(null);
  const [detail, setDetail] = useState<SpaceRow<T> | null>(null);
  const [mergeNotice, setMergeNotice] = useState<string | null>(null);

  const seq = useRef(0);
  const blocked = blockedNotice ?? null;

  // 切换平台 / 账号（适配器变化）时重置查询、页签与弹窗
  useEffect(() => {
    setQuery("");
    setTab("active");
    setConfirm(null);
    setEditing(null);
    setDetail(null);
    setMergeNotice(null);
  }, [adapter]);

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
      const r = await adapter.list({ tab, query });
      if (my !== seq.current) return;
      setResult(r);
      setError(null);
    } catch (e) {
      if (my !== seq.current) return;
      setError(errText(e));
      setResult(null);
    } finally {
      if (my === seq.current) setLoading(false);
    }
  }, [adapter, tab, query, blocked, setError]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const rows = result?.rows ?? [];
  const empty = result?.empty ?? { title: "", description: "" };

  const helpers: SpacesViewHelpers = {
    busy,
    loading,
    reload,
    ok,
    fail,
    openCreate: () => setEditing({ row: null }),
    askMerge: () => setConfirm({ kind: "merge" as const }),
  };

  async function doConfirm() {
    if (!confirm) return;
    setBusy(true);
    try {
      if (confirm.kind === "delete") {
        ok(await adapter.remove(confirm.row as SpaceRow<T>));
      } else if (confirm.kind === "purge") {
        ok(await adapter.purge(confirm.row as SpaceRow<T>));
      } else {
        const r = await adapter.merge();
        ok(r.message);
        if (r.notice) setMergeNotice(r.notice);
      }
      setConfirm(null);
      await reload();
    } catch (e) {
      const msg = errText(e);
      setConfirm(null);
      await reload();
      fail(msg);
    } finally {
      setBusy(false);
    }
  }

  async function doRestore(row: SpaceRow<T>) {
    setBusy(true);
    try {
      ok(await adapter.restore(row));
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function doPin(row: SpaceRow<T>) {
    if (!adapter.togglePin) return;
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

  const count = (n?: number) =>
    typeof n === "number" ? (
      <span className="ml-1 text-[11px] font-normal" style={{ opacity: 0.7 }}>
        {n}
      </span>
    ) : null;

  const tabOptions = [
    { value: "active" as SessionTab, label: <>正常{count(result?.tabCounts?.active)}</> },
    { value: "trash" as SessionTab, label: <>回收站{count(result?.tabCounts?.deleted)}</> },
  ];

  const copy =
    confirm?.kind === "delete"
      ? adapter.confirmDelete(confirm.row as SpaceRow<T>)
      : confirm?.kind === "purge"
        ? adapter.confirmPurge(confirm.row as SpaceRow<T>)
        : confirm?.kind === "merge"
          ? adapter.confirmMerge(result)
          : null;

  return (
    <>
      <Card className="flex flex-col gap-4">
        {/* 标题 */}
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[13px] font-semibold">{title}</h2>
              {result ? <BadgeList badges={result.headerBadges} /> : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {description}
            </p>
          </div>
          {headerRight?.(helpers)}
        </div>

        {renderScopeBar?.(helpers)}

        {/* 重复空间提示 */}
        {result?.duplicateNotice ? (
          <Notice tone="warn">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0 flex-1">
                <div className="font-medium">{result.duplicateNotice.title}</div>
                <div className="mt-0.5">{result.duplicateNotice.body}</div>
              </div>
              <Button size="sm" variant="soft" onClick={helpers.askMerge} disabled={busy}>
                <MergeIcon size={14} />
                {result.duplicateNotice.actionLabel}
              </Button>
            </div>
          </Notice>
        ) : null}

        {mergeNotice ? <Notice tone="ok">{mergeNotice}</Notice> : null}

        {/* 搜索 + 页签 */}
        <div className="flex flex-wrap items-center gap-2">
          {searchPlaceholder ? (
            <input
              aria-label="搜索空间"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={searchPlaceholder}
              style={{ ...inputStyle, flex: "1 1 180px", minWidth: 160, padding: "7px 10px" }}
            />
          ) : null}
          <TabButtons value={tab} onChange={setTab} options={tabOptions} ariaLabel="空间状态筛选" />
        </div>

        {errorNotice()}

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
            {emptyIcon ? <FolderIcon size={22} /> : null}
            <p className="text-[13px] font-medium">{empty.title}</p>
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              {empty.description}
            </p>
            {result.emptyActionLabel && tab === "active" ? (
              <Button size="sm" className="mt-2" onClick={helpers.openCreate} disabled={busy}>
                <PlusIcon size={14} />
                {result.emptyActionLabel}
              </Button>
            ) : null}
          </div>
        ) : rows.length === 0 ? null : (
          <div className="flex flex-col gap-2">
            {rows.map((row) => (
              <div
                key={row.id}
                className="flex items-start gap-2.5 rounded-xl border px-3 py-2 transition-all"
                style={{
                  borderColor: row.highlight === "warn" ? "var(--warn)" : "var(--border)",
                  background: "var(--panel-2)",
                }}
              >
                {iconVariant === "outline" ? (
                  <div
                    className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl"
                    style={{
                      background: "var(--panel)",
                      border: "1px solid var(--border)",
                      color: row.highlight === "warn" ? "var(--warn)" : "var(--accent)",
                    }}
                  >
                    <FolderIcon size={17} />
                  </div>
                ) : (
                  <span
                    className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-lg"
                    style={{ background: "var(--brand-soft)", color: "var(--accent)" }}
                  >
                    <FolderIcon size={15} />
                  </span>
                )}
                <button
                  type="button"
                  className="min-w-0 flex-1 cursor-pointer text-left"
                  title={detailTitle}
                  aria-label={`查看空间 ${row.name}`}
                  onClick={() => setDetail(row)}
                >
                  <span className="flex flex-wrap items-center gap-1.5">
                    <span className="min-w-0 truncate text-[13px] font-medium hover:underline">{row.name}</span>
                    <BadgeList badges={row.badges} />
                  </span>
                  {row.folders ? (
                    <span className="mt-1.5 flex flex-wrap gap-1">
                      {row.folders.length > 0 ? (
                        row.folders.map((f) => (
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
                  ) : null}
                  {row.meta.length > 0 ? (
                    <span
                      className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px]"
                      style={{ color: "var(--muted)" }}
                    >
                      {row.meta.map((m, i) => (
                        <span key={i}>{m}</span>
                      ))}
                    </span>
                  ) : null}
                  {row.note ? (
                    <span className="mt-1.5 block text-[11.5px]" style={{ color: "var(--warn)" }}>
                      {row.note}
                    </span>
                  ) : null}
                </button>
                <div className="flex shrink-0 flex-wrap items-center justify-end gap-0.5">
                  {row.deleted ? (
                    <>
                      <Button size="sm" variant="soft" onClick={() => void doRestore(row)} disabled={busy || loading}>
                        恢复
                      </Button>
                      <TextButton
                        tone="danger"
                        disabled={busy || loading}
                        onClick={() => setConfirm({ kind: "purge", row })}
                      >
                        彻底删除
                      </TextButton>
                    </>
                  ) : row.editable ? (
                    <>
                      {pinAction ? (
                        <TextButton
                          onClick={() => void doPin(row)}
                          disabled={busy || loading}
                          title={row.pinned ? "取消置顶" : "置顶空间"}
                        >
                          {row.pinned ? "取消置顶" : "置顶"}
                        </TextButton>
                      ) : null}
                      <Button
                        size="sm"
                        variant="soft"
                        onClick={() => setEditing({ row })}
                        disabled={busy || loading}
                      >
                        编辑
                      </Button>
                      <TextButton
                        tone="danger"
                        disabled={busy || loading}
                        onClick={() => setConfirm({ kind: "delete", row })}
                      >
                        删除
                      </TextButton>
                    </>
                  ) : null}
                </div>
              </div>
            ))}
          </div>
        )}

        <p className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
          {footerNote ?? result?.footerNote}
        </p>
      </Card>

      {editing && renderEdit
        ? renderEdit(
            editing.row,
            () => setEditing(null),
            (msg) => {
              setEditing(null);
              ok(msg);
              void reload();
            },
            helpers
          )
        : null}

      {detail && renderDetail ? renderDetail(detail, () => setDetail(null), helpers) : null}

      <ConfirmDialog
        open={!!confirm}
        title={confirm?.kind === "purge" ? "彻底删除空间" : confirm?.kind === "merge" ? "合并重复空间" : "删除空间"}
        busy={busy}
        width={confirmWidth}
        variant={confirm?.kind === "delete" ? "primary" : "danger"}
        confirmLabel={
          confirm?.kind === "purge" ? "确认彻底删除" : confirm?.kind === "merge" ? "确认合并" : "确认删除"
        }
        onCancel={() => setConfirm(null)}
        onConfirm={() => void doConfirm()}
      >
        {copy ? (
          copy.tone === "danger" ? (
            <Notice tone="danger">{copy.body}</Notice>
          ) : (
            <div className="flex flex-col gap-2 text-[13px] leading-relaxed">
              <p>{copy.body}</p>
              {copy.secondary ? <p style={{ color: "var(--muted)" }}>{copy.secondary}</p> : null}
            </div>
          )
        ) : null}
      </ConfirmDialog>
    </>
  );

  function errorNotice() {
    const fb = feedback ?? internalFb;
    return (
      <>
        {fb.hint ? <Notice tone="ok">{fb.hint}</Notice> : null}
        {fb.error ? <Notice tone="danger">{fb.error}</Notice> : null}
      </>
    );
  }
}
