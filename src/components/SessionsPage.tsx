import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  type AccountsPayload,
  type DedupPreview,
  type SessionItem,
  type SessionListPayload,
  type SessionSource,
  type Variant,
} from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Badge, Button, Card, Field, Modal, Notice, Spinner, Switch, TextButton, inputStyle } from "./ui";
import { ScopeBar, useAccountScope } from "./AccountScope";
import { SessionViewer } from "./SessionViewer";
import { MergeIcon } from "./icons";

type Tab = "active" | "trash";
type ConfirmKind = "delete" | "purge";

const smallSelect: React.CSSProperties = { ...inputStyle, width: "auto", padding: "6px 9px", fontSize: 12 };

export function SessionsPage({ payload }: { payload: AccountsPayload }) {
  const scope = useAccountScope(payload);
  const [tab, setTab] = useState<Tab>("active");
  const [queryInput, setQueryInput] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [spaceFilter, setSpaceFilter] = useState("all");
  const [groupFilter, setGroupFilter] = useState("all");
  /** 数据源筛选：默认只看本地；本地 0 条且云端有数据时自动切到「全部」。 */
  const [source, setSource] = useState<SessionSource>("local");
  /** 已经为当前账号自动回退过一次（手动选择数据源后不再自动切换）。 */
  const autoFellBack = useRef(false);
  const [data, setData] = useState<SessionListPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [editing, setEditing] = useState<SessionItem | null>(null);
  const [confirm, setConfirm] = useState<{ kind: ConfirmKind; ids: string[] } | null>(null);
  // 去重弹窗：打开时先扫描（只读），确认后把多余副本移入回收站
  const [dedupOpen, setDedupOpen] = useState(false);
  const [dedupLoading, setDedupLoading] = useState(false);
  const [dedupData, setDedupData] = useState<DedupPreview | null>(null);
  const [dedupRunning, setDedupRunning] = useState(false);
  /** 正在查看正文的会话（点击会话行打开只读弹窗）。 */
  const [viewing, setViewing] = useState<SessionItem | null>(null);

  // 搜索防抖
  useEffect(() => {
    const t = setTimeout(() => setDebouncedQuery(queryInput.trim()), 250);
    return () => clearTimeout(t);
  }, [queryInput]);

  // 切换账号 / 筛选变化时重置选择与筛选
  useEffect(() => {
    setSelected(new Set());
    setViewing(null);
  }, [scope.variant, scope.uid, tab]);

  useEffect(() => {
    setSpaceFilter("all");
    setGroupFilter("all");
    setSource("local");
    autoFellBack.current = false;
  }, [scope.variant, scope.uid]);

  const reload = useCallback(async () => {
    if (!scope.uid) {
      setData(null);
      return;
    }
    setLoading(true);
    try {
      const r = await api.sessionsList(scope.variant, scope.uid, {
        query: debouncedQuery || undefined,
        space: spaceFilter === "all" ? undefined : spaceFilter,
        group: groupFilter === "all" ? undefined : groupFilter,
        source,
        includeDeleted: tab === "trash",
        limit: 500,
      });
      // 默认「本地」；如果本地一条会话都没有、云端有数据，则自动显示「全部（本地 + 云端）」
      if (
        source === "local" &&
        !autoFellBack.current &&
        tab === "active" &&
        !debouncedQuery &&
        spaceFilter === "all" &&
        groupFilter === "all" &&
        r.sourceCounts.local === 0 &&
        r.sourceCounts.cloud > 0
      ) {
        autoFellBack.current = true;
        setSource("all");
        setHint(`这个账号没有本地会话，已自动显示全部（含云端 ${r.sourceCounts.cloud} 条）`);
      }
      setData(r);
      setError(null);
    } catch (e) {
      setError(typeof e === "string" ? e : String(e));
      setData(null);
    } finally {
      setLoading(false);
    }
  }, [scope.variant, scope.uid, debouncedQuery, spaceFilter, groupFilter, source, tab]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const rows = useMemo(() => {
    if (!data) return [];
    return tab === "trash" ? data.sessions.filter((s) => s.deleted) : data.sessions.filter((s) => !s.deleted);
  }, [data, tab]);

  const visibleIds = useMemo(() => rows.map((r) => r.id), [rows]);
  const allChecked = visibleIds.length > 0 && visibleIds.every((id) => selected.has(id));

  function ok(text: string) {
    setHint(text);
    setError(null);
  }
  /** 手动切换数据源：之后即使「本地」为空也不再自动回退到「全部」。 */
  function pickSource(next: SessionSource) {
    if (next === source) return;
    autoFellBack.current = true;
    setSource(next);
    setSelected(new Set());
  }
  function fail(e: unknown) {
    setError(typeof e === "string" ? e : String(e));
    setHint(null);
  }
  function toggleAll() {
    setSelected((prev) => {
      if (allChecked) {
        const next = new Set(prev);
        visibleIds.forEach((id) => next.delete(id));
        return next;
      }
      const next = new Set(prev);
      visibleIds.forEach((id) => next.add(id));
      return next;
    });
  }
  function toggleOne(id: string) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  async function quickPin(s: SessionItem) {
    setBusy(true);
    try {
      await api.sessionUpdate(scope.variant, s.id, { pin: !s.pinned });
      ok(s.pinned ? "已取消置顶" : "已置顶");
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
      if (kind === "delete") {
        const r = await api.sessionsDelete(scope.variant, ids, false);
        ok(`已将 ${r.changed} 条会话移入回收站，可在「回收站」中恢复`);
      } else {
        const r = await api.sessionsDelete(scope.variant, ids, true);
        ok(`已彻底删除 ${r.changed} 条会话，操作前已自动备份数据库`);
      }
      setConfirm(null);
      setSelected(new Set());
      await reload();
    } catch (e) {
      fail(e);
      setConfirm(null);
    } finally {
      setBusy(false);
    }
  }

  async function doRestore(ids: string[]) {
    setBusy(true);
    try {
      const r = await api.sessionsRestore(scope.variant, ids);
      ok(`已恢复 ${r.changed} 条会话`);
      setSelected(new Set());
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function batchAssignSpace(value: string) {
    if (!value) return;
    const ids = [...selected];
    if (ids.length === 0) return;
    setBusy(true);
    try {
      const r = await api.sessionsAssignSpace(scope.variant, ids, value === "__none__" ? null : value);
      ok(value === "__none__" ? `已将 ${r.changed} 条会话移出空间` : `已将 ${r.changed} 条会话分配到新空间`);
      setSelected(new Set());
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  async function batchAssignGroup(value: string) {
    if (!value) return;
    const ids = [...selected];
    if (ids.length === 0) return;
    setBusy(true);
    try {
      const r = await api.sessionsAssignGroup(scope.variant, ids, value === "__none__" ? null : value);
      ok(value === "__none__" ? `已将 ${r.changed} 条会话移出任务分组` : `已将 ${r.changed} 条会话加入任务分组`);
      setSelected(new Set());
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }

  /** 打开去重弹窗：按正文指纹扫描重复会话（只读，可能需要几秒）。 */
  async function openDedup() {
    if (!scope.uid || dedupLoading || busy) return;
    setDedupOpen(true);
    setDedupData(null);
    setDedupLoading(true);
    try {
      const r = await api.sessionsDedupPreview(scope.variant, scope.uid);
      setDedupData(r);
    } catch (e) {
      fail(e);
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
      setSelected(new Set());
      setTab("active");
      ok(
        r.hidden > 0
          ? `已将 ${r.hidden} 条重复会话（${r.groups} 组）移入回收站，可在「回收站」中恢复或彻底删除；操作前已自动备份数据库`
          : "没有需要移入回收站的重复会话"
      );
      await reload();
    } catch (e) {
      fail(e);
    } finally {
      setDedupRunning(false);
    }
  }

  const counts = data?.counts;
  const confirmCount = confirm?.ids.length ?? 0;

  return (
    <>
      <Card className="flex flex-col gap-4">
        {/* 标题 */}
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-[14px] font-semibold">会话管理</h2>
              {counts ? (
                <>
                  <Badge tone="neutral">{counts.active} 条会话</Badge>
                  {counts.deleted > 0 ? <Badge tone="neutral">回收站 {counts.deleted}</Badge> : null}
                </>
              ) : null}
            </div>
            <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              按账号管理本机会话：重命名、置顶、调整所属空间与任务分组，删除后可随时从回收站恢复。
            </p>
          </div>
        </div>

        {/* 账号范围 */}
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

        {/* 搜索与筛选 */}
        <div className="flex flex-wrap items-center gap-2">
          <input
            aria-label="搜索会话"
            value={queryInput}
            onChange={(e) => setQueryInput(e.target.value)}
            placeholder="搜索标题或目录…"
            style={{ ...inputStyle, flex: "1 1 180px", minWidth: 160, padding: "7px 10px" }}
          />
          <select
            aria-label="按空间筛选"
            value={spaceFilter}
            onChange={(e) => setSpaceFilter(e.target.value)}
            style={smallSelect}
          >
            <option value="all">全部空间</option>
            <option value="__none__">未归入空间</option>
            {(data?.spaces ?? []).map((s) => (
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
            {(data?.taskGroups ?? []).map((g) => (
              <option key={g.groupId} value={g.groupId}>
                {g.title || "未命名分组"}（{g.count}）
              </option>
            ))}
          </select>
          <div
            className="inline-flex items-center gap-0.5 rounded-xl p-0.5"
            style={{ background: "var(--panel-2)", border: "1px solid var(--border)" }}
            role="group"
            aria-label="按数据源筛选"
          >
            {(
              [
                { key: "all", label: "全部", count: data?.sourceCounts.all },
                { key: "local", label: "本地", count: data?.sourceCounts.local },
                { key: "cloud", label: "云端", count: data?.sourceCounts.cloud },
              ] as { key: SessionSource; label: string; count?: number }[]
            ).map((opt) => {
              const on = source === opt.key;
              return (
                <button
                  key={opt.key}
                  type="button"
                  aria-pressed={on}
                  onClick={() => pickSource(opt.key)}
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

        {/* 批量操作条 */}
        {selected.size > 0 ? (
          <div
            className="flex flex-wrap items-center gap-2 rounded-xl border px-3 py-2"
            style={{ borderColor: "var(--brand-border)", background: "var(--brand-soft)" }}
          >
            <span className="text-[12px] font-medium">已选 {selected.size} 条</span>
            {tab === "active" ? (
              <>
                <select
                  aria-label="批量分配到空间"
                  value=""
                  onChange={(e) => void batchAssignSpace(e.target.value)}
                  disabled={busy}
                  style={smallSelect}
                >
                  <option value="">分配到空间…</option>
                  {(data?.spaces ?? []).map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.name}
                    </option>
                  ))}
                  <option value="__none__">移出空间</option>
                </select>
                <select
                  aria-label="批量加入任务分组"
                  value=""
                  onChange={(e) => void batchAssignGroup(e.target.value)}
                  disabled={busy}
                  style={smallSelect}
                >
                  <option value="">加入任务分组…</option>
                  {(data?.taskGroups ?? []).map((g) => (
                    <option key={g.groupId} value={g.groupId}>
                      {g.title || "未命名分组"}
                    </option>
                  ))}
                  <option value="__none__">移出任务分组</option>
                </select>
                <TextButton
                  tone="danger"
                  disabled={busy}
                  onClick={() => setConfirm({ kind: "delete", ids: [...selected] })}
                >
                  移入回收站
                </TextButton>
              </>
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
        {!scope.uid ? (
          <Notice tone="info">该档位下还没有可管理的账号。请先在「账号管理」中添加或捕获账号。</Notice>
        ) : loading && !data ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={15} />
            正在读取会话…
          </div>
        ) : rows.length === 0 ? (
          <div
            className="flex flex-col items-center gap-1.5 rounded-2xl border border-dashed px-4 py-10 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <p className="text-[13px] font-medium">
              {tab === "trash"
                ? "回收站是空的"
                : debouncedQuery || spaceFilter !== "all" || groupFilter !== "all"
                ? "没有符合条件的会话"
                : source === "local"
                ? "这个账号没有本地会话"
                : source === "cloud"
                ? "这个账号没有云端会话"
                : "这个账号还没有会话"}
            </p>
            <p className="text-[12px]" style={{ color: "var(--muted)" }}>
              {tab === "trash"
                ? "删除的会话会先进入回收站，可在这里恢复或彻底删除"
                : debouncedQuery || spaceFilter !== "all" || groupFilter !== "all"
                ? "试试清空搜索词或切换筛选条件"
                : source === "local"
                ? (data?.sourceCounts.cloud ?? 0) > 0
                  ? `云端还有 ${data?.sourceCounts.cloud} 条会话，可切换到「云端」或「全部」查看`
                  : "在 WorkBuddy 里开始一次对话后，会话会出现在这里"
                : source === "cloud"
                ? "云端会话来自 WorkBuddy 云端模式；也可以切换到「本地」或「全部」查看本机会话"
                : "在 WorkBuddy 里开始一次对话后，会话会出现在这里"}
            </p>
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2 px-1">
              <label className="inline-flex cursor-pointer items-center gap-2 text-[12px]" style={{ color: "var(--muted)" }}>
                <input type="checkbox" checked={allChecked} onChange={toggleAll} aria-label="全选" />
                全选
              </label>
              <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                {data?.truncated
                  ? `共 ${data.total} 条，仅显示前 ${rows.length} 条（可用搜索缩小范围）`
                  : `${rows.length} 条`}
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
                <input
                  type="checkbox"
                  className="mt-1"
                  checked={selected.has(s.id)}
                  onChange={() => toggleOne(s.id)}
                  aria-label={`选择会话 ${s.title}`}
                />
                <button
                  type="button"
                  className="min-w-0 flex-1 cursor-pointer text-left"
                  title="点击查看会话内容"
                  aria-label={`查看会话内容 ${s.title}`}
                  onClick={() => setViewing(s)}
                >
                  <span className="flex flex-wrap items-center gap-1.5">
                    <span className="truncate text-[13.5px] font-medium hover:underline">{s.title}</span>
                    {s.pinned ? <Badge tone="accent">置顶</Badge> : null}
                    {s.cloud ? <Badge tone="neutral">云端</Badge> : null}
                    {!s.cloud && !s.hasBody ? <Badge tone="neutral">无正文</Badge> : null}
                    {s.isPlayground ? <Badge tone="neutral">操练场</Badge> : null}
                    {s.deleted ? <Badge tone="danger">回收站</Badge> : null}
                    {s.spaceMissing ? <Badge tone="warn">空间已删除</Badge> : null}
                  </span>
                  <span
                    className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11.5px]"
                    style={{ color: "var(--muted)" }}
                  >
                    <span>{s.spaceName ? `空间 · ${s.spaceName}` : "未归入空间"}</span>
                    {s.groupTitle ? <span>任务 · {s.groupTitle}</span> : null}
                    {s.cwdLabel ? <span>目录 · {s.cwdLabel}</span> : null}
                    <span>{formatTime(s.lastActivityAt ?? s.updatedAt)}</span>
                  </span>
                </button>
                <div className="flex shrink-0 flex-wrap items-center justify-end gap-0.5">
                  {!s.deleted ? (
                    <>
                      <TextButton onClick={() => void quickPin(s)} disabled={busy} title={s.pinned ? "取消置顶" : "置顶会话"}>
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
              </div>
            ))}
          </div>
        )}

        <p className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
          点击会话标题或内容区可查看对话记录（只读）。修改会直接写入本机数据库；如果 WorkBuddy 正在运行，切换到对应账号或重启后即可看到效果。会话正文内容不会被修改。
        </p>
      </Card>

      {/* 会话去重 */}
      <Modal
        open={dedupOpen}
        onClose={() => {
          if (!dedupRunning) setDedupOpen(false);
        }}
        title="会话去重"
        subtitle="按会话正文内容识别「同一段对话的多份副本」，每组只保留最新活跃的一份，其余移入回收站"
        width={580}
        dismissible={!dedupRunning}
        footer={
          <>
            <Button variant="soft" onClick={() => setDedupOpen(false)} disabled={dedupRunning}>
              取消
            </Button>
            <Button
              onClick={() => void runDedup()}
              disabled={dedupRunning || dedupLoading || !dedupData || dedupData.duplicates === 0}
            >
              {dedupRunning ? <Spinner size={14} /> : <MergeIcon size={14} />}
              {dedupRunning
                ? "正在移入回收站…"
                : dedupData && dedupData.duplicates > 0
                ? `移入回收站 ${dedupData.duplicates} 条重复会话`
                : "无需去重"}
            </Button>
          </>
        }
      >
        {dedupLoading ? (
          <div className="flex flex-col items-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={16} />
            <span>正在扫描会话正文指纹，会话较多时需要几秒钟…</span>
          </div>
        ) : dedupData ? (
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <Badge tone="neutral">扫描 {dedupData.scanned} 条本地会话</Badge>
              <Badge tone={dedupData.groups > 0 ? "warn" : "neutral"}>{dedupData.groups} 组重复</Badge>
              <Badge tone={dedupData.duplicates > 0 ? "warn" : "neutral"}>
                可移入回收站 {dedupData.duplicates} 条
              </Badge>
              {dedupData.missingContent > 0 ? (
                <Badge tone="neutral">{dedupData.missingContent} 条缺正文，按标题保守判断</Badge>
              ) : null}
            </div>

            {dedupData.groups === 0 ? (
              <Notice tone="ok">没有发现重复会话：这个账号下的本地会话都是独立的，无需去重。</Notice>
            ) : (
              <>
                <Notice tone="warn">
                  <div className="flex flex-col gap-1">
                    <span className="font-medium">
                      发现 {dedupData.groups} 组重复会话（同一段对话保存了多份副本）
                    </span>
                    <span>
                      每组只保留最近活跃的一份，其余 {dedupData.duplicates} 条会移入回收站 —— 不删除会话正文文件，
                      之后可在「回收站」逐条恢复，想永久清理可在回收站里「彻底删除」；执行前会自动备份当前数据库。
                      {dedupData.missingContent > 0
                        ? " 缺少正文文件的会话只在「标题与目录完全相同」时才归为一组。"
                        : ""}
                    </span>
                  </div>
                </Notice>
                <div className="flex max-h-[320px] flex-col gap-2 overflow-y-auto pr-0.5">
                  {dedupData.items.map((g) => (
                    <div
                      key={g.keep.id}
                      className="rounded-xl border px-3 py-2.5"
                      style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                    >
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="min-w-0 truncate text-[13px] font-medium">{g.title}</span>
                        <Badge tone="warn">{g.count} 份</Badge>
                        <Badge tone="neutral">{g.reason === "content" ? "正文一致" : "标题一致"}</Badge>
                        {g.cwdLabel ? (
                          <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                            目录 · {g.cwdLabel}
                          </span>
                        ) : null}
                      </div>
                      <div className="mt-1.5 flex flex-col gap-1 text-[11.5px]">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <Badge tone="ok">保留</Badge>
                          <span className="min-w-0 flex-1 truncate">{g.keep.title}</span>
                          <span className="shrink-0" style={{ color: "var(--muted)" }}>
                            {formatTime(g.keep.lastActivityAt ?? g.keep.updatedAt)}
                          </span>
                        </div>
                        {g.hide.map((h) => (
                          <div
                            key={h.id}
                            className="flex min-w-0 items-center gap-1.5"
                            style={{ color: "var(--muted)" }}
                          >
                            <Badge tone="neutral">移入回收站</Badge>
                            <span className="min-w-0 flex-1 truncate">{h.title}</span>
                            <span className="shrink-0">{formatTime(h.lastActivityAt ?? h.updatedAt)}</span>
                          </div>
                        ))}
                      </div>
                    </div>
                  ))}
                </div>
              </>
            )}
          </div>
        ) : null}
      </Modal>

      {/* 查看会话内容 */}
      {viewing ? (
        <SessionViewer
          variant={scope.variant}
          session={viewing}
          onClose={() => setViewing(null)}
        />
      ) : null}

      {/* 编辑会话 */}
      {editing && data ? (
        <SessionEditDialog
          key={editing.id}
          variant={scope.variant}
          session={editing}
          spaces={data.spaces}
          taskGroups={data.taskGroups}
          onClose={() => setEditing(null)}
          onSaved={(msg) => {
            setEditing(null);
            ok(msg);
            void reload();
          }}
          onError={fail}
        />
      ) : null}

      {/* 删除 / 彻底删除确认 */}
      <Modal
        open={!!confirm}
        onClose={() => {
          if (!busy) setConfirm(null);
        }}
        title={confirm?.kind === "purge" ? "彻底删除会话" : "移入回收站"}
        width={420}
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
            将彻底删除 {confirmCount} 条会话，无法恢复（会同时清理用量、模型切换等关联记录）。删除前会自动备份当前数据库。
          </Notice>
        ) : (
          <p className="text-[13px] leading-relaxed">
            将把 {confirmCount} 条会话移入回收站，之后可以在「回收站」里恢复。会话内容不会被删除。
          </p>
        )}
      </Modal>
    </>
  );
}

/** 编辑单个会话：标题 / 所属空间 / 任务分组 / 置顶。 */
function SessionEditDialog({
  variant,
  session,
  spaces,
  taskGroups,
  onClose,
  onSaved,
  onError,
}: {
  variant: Variant;
  session: SessionItem;
  spaces: { id: string; name: string }[];
  taskGroups: { groupId: string; title: string | null; count: number }[];
  onClose: () => void;
  onSaved: (msg: string) => void;
  onError: (e: unknown) => void;
}) {
  const [title, setTitle] = useState(session.customTitle ?? "");
  const [spaceId, setSpaceId] = useState(session.spaceId ?? "");
  const [groupId, setGroupId] = useState(session.groupId ?? "");
  const [pinned, setPinned] = useState(session.pinned);
  const [busy, setBusy] = useState(false);

  const spaceOptions = useMemo(() => {
    const list = [...spaces];
    if (session.spaceId && !list.some((s) => s.id === session.spaceId)) {
      list.unshift({ id: session.spaceId, name: session.spaceName || "已删除的空间" });
    }
    return list;
  }, [spaces, session]);

  const groupOptions = useMemo(() => {
    const list = [...taskGroups];
    if (session.groupId && !list.some((g) => g.groupId === session.groupId)) {
      list.unshift({
        groupId: session.groupId,
        title: session.groupTitle || "未命名分组",
        count: 1,
      });
    }
    return list;
  }, [taskGroups, session]);

  async function save() {
    setBusy(true);
    try {
      const patch: {
        title?: string;
        pin?: boolean;
        spaceId?: string | null;
        groupId?: string | null;
      } = {};
      const nextTitle = title.trim();
      if (nextTitle !== (session.customTitle ?? "")) patch.title = nextTitle;
      if (pinned !== session.pinned) patch.pin = pinned;
      if ((spaceId || null) !== (session.spaceId ?? null)) patch.spaceId = spaceId || null;
      if ((groupId || null) !== (session.groupId ?? null)) patch.groupId = groupId || null;
      if (Object.keys(patch).length === 0) {
        onClose();
        return;
      }
      await api.sessionUpdate(variant, session.id, patch);
      onSaved("会话已更新");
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
      title="编辑会话"
      subtitle="只调整标题、归属与置顶，不会改动会话内容"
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
        <Field label="会话标题" hint={`留空则使用默认标题「${session.rawTitle || "未命名会话"}」`}>
          <input
            style={inputStyle}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={session.rawTitle || "未命名会话"}
            autoFocus
            autoComplete="off"
          />
        </Field>
        <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2">
          <Field label="所属空间">
            <select style={inputStyle} value={spaceId} onChange={(e) => setSpaceId(e.target.value)}>
              <option value="">未归入空间</option>
              {spaceOptions.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          </Field>
          <Field label="任务分组">
            <select style={inputStyle} value={groupId} onChange={(e) => setGroupId(e.target.value)}>
              <option value="">不属于任务分组</option>
              {groupOptions.map((g) => (
                <option key={g.groupId} value={g.groupId}>
                  {g.title || "未命名分组"}
                </option>
              ))}
            </select>
          </Field>
        </div>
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
        {session.groupId === null && groupOptions.length === 0 ? (
          <p className="text-[11.5px]" style={{ color: "var(--muted)" }}>
            还没有任务分组，可以到「任务管理」里先创建一个。
          </p>
        ) : null}
      </div>
    </Modal>
  );
}
