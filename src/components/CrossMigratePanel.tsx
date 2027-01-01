import { useCallback, useEffect, useMemo, useState } from "react";
import {
  api,
  type CrossMigratePlatform,
  type CrossMigrateRunResult,
  type CrossMigrateSession,
  type PlatformInfo,
} from "@/lib/api";
import {
  filterMigrateSessions,
  migrateBlockReason,
  migrationSummary,
  migrationTone,
  selectableIds,
} from "@/lib/crossMigrate";
import { errText, formatSessionTime } from "@/lib/format";
import { useSelection } from "@/lib/hooks";
import { FolderIcon, RefreshIcon, SwapIcon } from "./icons";
import { PlatformGlyph } from "./brand";
import {
  ArrowRightIcon,
  Badge,
  Button,
  Card,
  Field,
  Modal,
  Mono,
  Notice,
  Spinner,
  StatTile,
  TextButton,
  inputStyle,
  smallSelect,
} from "./ui";

/**
 * 跨平台迁移：把来源平台的会话迁移到目标平台的原始存储。
 *
 * 口径：
 * - 来源：所有已支持会话管理的平台；目标：12 个文件型存储平台（其余平台会话在数据库里，只允许迁出）；
 * - 迁移语义：写入成功的目标会话为完整会话，来源会话一律移入来源平台回收站（可在来源平台回收站恢复）；
 *   迁移失败的来源会话不会被改动；
 * - 目标支持空间分组（除 Antigravity）时按来源空间名 / 工作目录归入或新建空间（可关闭）；
 * - 已迁移过的会话再次迁移会跳过（按来源 + 目标配对记录），列表中会标出「已迁到某平台」；
 * - 同一平台内的账号合并请到「账号管理 → 切换」。
 */
export function CrossMigratePanel({ platforms }: { platforms: PlatformInfo[] }) {
  const sel = useSelection();
  const clearSelection = sel.clear;

  const [sources, setSources] = useState<CrossMigratePlatform[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [sourceId, setSourceId] = useState("");
  const [targetId, setTargetId] = useState("");
  const [sourceVariant, setSourceVariant] = useState("");
  const [targetVariant, setTargetVariant] = useState("");

  const [sessions, setSessions] = useState<CrossMigrateSession[] | null>(null);
  const [loadingSessions, setLoadingSessions] = useState(false);
  const [sessionsError, setSessionsError] = useState<string | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const [query, setQuery] = useState("");

  const [withGroups, setWithGroups] = useState(true);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [running, setRunning] = useState(false);
  const [runError, setRunError] = useState<string | null>(null);
  const [result, setResult] = useState<CrossMigrateRunResult | null>(null);

  const loadTargets = useCallback(async () => {
    setLoadError(null);
    try {
      const r = await api.crossMigrateTargets();
      setSources(r.sources);
      setSourceId((prev) => {
        if (prev && r.sources.some((s) => s.id === prev)) return prev;
        return (r.sources.find((s) => s.id === "workbuddy") ?? r.sources[0])?.id ?? "";
      });
    } catch (e) {
      setSources([]);
      setLoadError(errText(e));
    }
  }, []);

  useEffect(() => {
    void loadTargets();
  }, [loadTargets]);

  // 首次拿到平台清单后，默认选一个与来源不同、且能作为接收方的目标
  useEffect(() => {
    if (!sources || !sourceId) return;
    if (targetId && sources.some((s) => s.id === targetId)) return;
    const pick = sources.find((s) => s.canTarget && s.id !== sourceId);
    setTargetId(pick?.id ?? "");
  }, [sources, sourceId, targetId]);

  // 来源 / 目标 / 版本变化时先清掉旧平台的会话列表与结果，
  // 再重新读取来源会话（已迁移标记按当前目标平台统计）
  useEffect(() => {
    if (!sourceId) return;
    let alive = true;
    setSessions(null);
    setResult(null);
    clearSelection();
    setLoadingSessions(true);
    setSessionsError(null);
    api
      .crossMigrateSessions(sourceId, sourceVariant || null, targetId || null)
      .then((r) => {
        if (!alive) return;
        setSessions(r.sessions);
        clearSelection();
      })
      .catch((e) => {
        if (!alive) return;
        setSessions(null);
        setSessionsError(errText(e));
        clearSelection();
      })
      .finally(() => {
        if (alive) setLoadingSessions(false);
      });
    return () => {
      alive = false;
    };
  }, [sourceId, sourceVariant, targetId, refreshTick, clearSelection]);

  const sourcePlatform = sources?.find((s) => s.id === sourceId) ?? null;
  const targetPlatform = sources?.find((s) => s.id === targetId) ?? null;
  const sourceInfo = platforms.find((p) => p.id === sourceId) ?? null;
  const targetInfo = platforms.find((p) => p.id === targetId) ?? null;
  const targetCanTarget = targetPlatform?.canTarget ?? false;

  const visible = useMemo(() => filterMigrateSessions(sessions ?? [], query), [sessions, query]);
  const selectable = useMemo(() => selectableIds(visible), [visible]);
  const allChecked = selectable.length > 0 && selectable.every((id) => sel.has(id));
  const migratedCount = (sessions ?? []).filter((s) => s.migrated).length;

  const blockReason = migrateBlockReason({
    sourceId,
    targetId,
    targetName: targetPlatform?.name ?? "",
    targetCanTarget,
    selectedCount: sel.selected.size,
    busy: running,
  });

  const outOnlyNames = (sources ?? []).filter((s) => !s.canTarget).map((s) => s.name);
  const targetOptions = (sources ?? []).filter((s) => s.id !== sourceId);

  function changeSource(next: string) {
    if (next === sourceId) return;
    setSourceId(next);
    setSourceVariant("");
    setQuery("");
    clearSelection();
    setResult(null);
    if (next === targetId) {
      const alt = sources?.find((s) => s.id !== next && s.canTarget);
      setTargetId(alt?.id ?? "");
      setTargetVariant("");
    }
  }

  function changeTarget(next: string) {
    if (next === targetId) return;
    setTargetId(next);
    setTargetVariant("");
    clearSelection();
    setResult(null);
  }

  function swap() {
    if (!targetId || !sourcePlatform?.canTarget || targetId === sourceId) return;
    const prevSource = sourceId;
    setSourceId(targetId);
    setSourceVariant("");
    setTargetId(prevSource);
    setTargetVariant("");
    setQuery("");
    clearSelection();
    setResult(null);
  }

  async function confirmRun() {
    if (blockReason) return;
    setRunning(true);
    setRunError(null);
    try {
      const r = await api.crossMigrateRun({
        source: sourceId,
        target: targetId,
        ids: sel.ids,
        sourceVariant: sourceVariant || null,
        targetVariant: targetVariant || null,
        withGroups,
      });
      setResult(r);
      setConfirmOpen(false);
      clearSelection();
      setRefreshTick((t) => t + 1);
    } catch (e) {
      setRunError(errText(e));
    } finally {
      setRunning(false);
    }
  }

  if (loadError) {
    return (
      <Card className="flex flex-col gap-3">
        <h2 className="text-[13px] font-semibold">跨平台迁移</h2>
        <Notice tone="danger">读取可用平台失败：{loadError}</Notice>
        <div>
          <Button variant="soft" onClick={() => void loadTargets()}>
            <RefreshIcon size={14} />
            重新加载
          </Button>
        </div>
      </Card>
    );
  }

  if (!sources) {
    return (
      <Card className="flex flex-col gap-3">
        <h2 className="text-[13px] font-semibold">跨平台迁移</h2>
        <div className="flex items-center gap-2 text-[12px]" style={{ color: "var(--muted)" }}>
          <Spinner size={14} />
          正在读取可用平台…
        </div>
      </Card>
    );
  }

  const selectedVariantLabel =
    sourceVariant && sourcePlatform
      ? sourcePlatform.variants.find((v) => v.id === sourceVariant)?.label ?? sourceVariant
      : "自动（当前登录版本）";
  const targetVariantLabel =
    targetVariant && targetPlatform
      ? targetPlatform.variants.find((v) => v.id === targetVariant)?.label ?? targetVariant
      : "自动（当前登录版本）";

  return (
    <Card className="flex flex-col gap-3">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-[13px] font-semibold">跨平台迁移</h2>
            <Badge tone="ok" dot>
              已上线
            </Badge>
          </div>
          <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
            把一个平台的会话迁移到另一个平台 —— 例如把 WorkBuddy 的会话迁到 Codex，或把 Codex 的记录迁回 WorkBuddy。
            迁移成功后来源会话会移入来源平台的回收站（可在该平台回收站恢复），目标平台得到完整会话。
          </p>
        </div>
      </div>

      <Notice tone="info">
        <div className="flex flex-col gap-1">
          <span className="font-medium">12 个文件型平台之间可以互相迁入迁出</span>
          <span>
            可接收迁移的平台：{outOnlyNames.length > 0 ? (sources ?? []).filter((s) => s.canTarget).map((s) => s.name).join("、") : "—"}。
            其余平台{outOnlyNames.length > 0 ? `（${outOnlyNames.join("、")}）` : ""}的会话保存在数据库里，直接写入有损坏风险，只能作为来源迁出。
          </span>
        </div>
      </Notice>

      {/* 来源 → 目标 */}
      <div className="grid grid-cols-1 items-end gap-3 sm:grid-cols-[1fr_auto_1fr]">
        <Field label="来源平台">
          <div className="flex flex-col gap-2">
            <select
              style={inputStyle}
              value={sourceId}
              onChange={(e) => changeSource(e.target.value)}
              aria-label="来源平台"
            >
              {sources.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
            {sourcePlatform && sourcePlatform.variants.length > 1 ? (
              <select
                style={smallSelect}
                value={sourceVariant}
                onChange={(e) => {
                  setSourceVariant(e.target.value);
                  setResult(null);
                }}
                aria-label="来源版本"
              >
                <option value="">自动（当前登录版本）</option>
                {sourcePlatform.variants.map((v) => (
                  <option key={v.id} value={v.id}>
                    {v.label}
                  </option>
                ))}
              </select>
            ) : null}
          </div>
        </Field>
        <Button
          variant="soft"
          size="sm"
          onClick={swap}
          disabled={!targetId || !sourcePlatform?.canTarget || sourceId === targetId}
          title="交换来源与目标"
          className="mb-1.5"
        >
          <SwapIcon size={15} />
          交换
        </Button>
        <Field label="目标平台">
          <div className="flex flex-col gap-2">
            <select
              style={inputStyle}
              value={targetId}
              onChange={(e) => changeTarget(e.target.value)}
              aria-label="目标平台"
            >
              {targetOptions.length === 0 ? <option value="">没有其它平台</option> : null}
              {targetOptions.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                  {p.canTarget ? "" : "（暂不支持迁入）"}
                </option>
              ))}
            </select>
            {targetPlatform && targetPlatform.variants.length > 1 ? (
              <select
                style={smallSelect}
                value={targetVariant}
                onChange={(e) => setTargetVariant(e.target.value)}
                aria-label="目标版本"
              >
                <option value="">自动（当前登录版本）</option>
                {targetPlatform.variants.map((v) => (
                  <option key={v.id} value={v.id}>
                    {v.label}
                  </option>
                ))}
              </select>
            ) : null}
          </div>
        </Field>
      </div>

      {/* 路线示意 */}
      <div
        className="flex flex-wrap items-center justify-between gap-3 rounded-xl border px-3 py-2.5"
        style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
      >
        <div className="flex min-w-0 items-center gap-3">
          {sourcePlatform ? <PlatformGlyph id={sourcePlatform.id} name={sourcePlatform.name} size={30} active /> : null}
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-[13px] font-medium">{sourcePlatform ? sourcePlatform.name : "未选择"}</span>
              {sourcePlatform ? <Badge tone="ok">可迁出</Badge> : null}
            </div>
            <div className="mt-0.5 truncate text-[11px]" style={{ color: "var(--muted)" }}>
              {sourceInfo ? sourceInfo.tagline : ""}
            </div>
          </div>
        </div>

        <div className="flex items-center gap-1.5 text-[11px]" style={{ color: "var(--muted)" }}>
          <span className="h-px w-6" style={{ background: "var(--border)" }} />
          <ArrowRightIcon size={14} />
          <span>迁移会话</span>
          <span className="h-px w-6" style={{ background: "var(--border)" }} />
        </div>

        <div className="flex min-w-0 items-center gap-3">
          {targetPlatform ? <PlatformGlyph id={targetPlatform.id} name={targetPlatform.name} size={30} active /> : null}
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-[13px] font-medium">{targetPlatform ? targetPlatform.name : "未选择"}</span>
              {targetPlatform ? (
                <Badge tone={targetCanTarget ? "ok" : "warn"}>{targetCanTarget ? "可接收" : "暂不支持迁入"}</Badge>
              ) : null}
            </div>
            <div className="mt-0.5 truncate text-[11px]" style={{ color: "var(--muted)" }}>
              {targetInfo ? targetInfo.tagline : ""}
            </div>
          </div>
        </div>
      </div>

      {targetPlatform && !targetCanTarget ? (
        <Notice tone="warn">
          <span className="font-medium">{targetPlatform.name} 暂不支持作为迁移接收方</span>
          ：它的会话保存在数据库里，直接写入有损坏风险。可以把它选作来源迁出，或换一个目标平台。
        </Notice>
      ) : null}

      {/* 来源会话列表 */}
      <div
        className="rounded-xl border"
        style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
      >
        <div
          className="flex flex-wrap items-center justify-between gap-2 border-b px-3 py-2.5"
          style={{ borderColor: "var(--border)" }}
        >
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[12.5px] font-medium">选择要迁移的会话</span>
            {sessions ? <Badge tone="neutral">{sessions.length} 条</Badge> : null}
            {sel.selected.size > 0 ? <Badge tone="accent">已选 {sel.selected.size}</Badge> : null}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索标题 / 目录…"
              aria-label="搜索会话"
              style={{ ...inputStyle, width: 190, padding: "6px 9px", fontSize: 12 }}
            />
            <TextButton
              onClick={() => setRefreshTick((t) => t + 1)}
              disabled={loadingSessions || !sourceId}
              title="重新读取来源会话与已迁移状态"
            >
              <RefreshIcon size={13} />
              刷新
            </TextButton>
          </div>
        </div>

        {sessionsError ? (
          <div className="flex flex-col gap-2 px-3 py-3">
            <Notice tone="danger">
              读取来源会话失败：{sessionsError}
            </Notice>
            <div>
              <Button variant="soft" size="sm" onClick={() => setRefreshTick((t) => t + 1)}>
                <RefreshIcon size={13} />
                重试
              </Button>
            </div>
          </div>
        ) : loadingSessions && !sessions ? (
          <div className="flex items-center gap-2 px-3 py-6 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={14} />
            正在读取 {sourcePlatform?.name ?? ""} 的会话…
          </div>
        ) : !sessions || sessions.length === 0 ? (
          <div className="px-3 py-6 text-center text-[12px]" style={{ color: "var(--muted)" }}>
            {sourcePlatform?.name ?? "该平台"} 没有可迁移的会话。
          </div>
        ) : (
          <>
            <div className="flex flex-wrap items-center justify-between gap-2 px-3 pt-2.5">
              <label
                className="inline-flex items-center gap-2 text-[12px]"
                style={{ color: "var(--muted)", cursor: selectable.length === 0 ? "not-allowed" : "pointer" }}
              >
                <input
                  type="checkbox"
                  checked={allChecked}
                  onChange={() => sel.toggleAll(selectable)}
                  disabled={selectable.length === 0 || running}
                  aria-label="全选可迁移会话"
                />
                全选可迁移
              </label>
              <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
                {selectable.length} 条可迁移
                {migratedCount > 0 ? ` · ${migratedCount} 条已迁到 ${targetPlatform?.name ?? "当前目标"}` : ""}
              </span>
            </div>
            {visible.length === 0 ? (
              <div className="px-3 py-6 text-center text-[12px]" style={{ color: "var(--muted)" }}>
                没有匹配「{query.trim()}」的会话。
              </div>
            ) : (
              <div className="flex max-h-[380px] flex-col gap-1.5 overflow-y-auto px-3 py-2.5">
                {visible.map((s) => (
                  <div
                    key={s.id}
                    className="flex items-start gap-2.5 rounded-xl border px-3 py-2 transition-all"
                    style={{
                      borderColor: sel.has(s.id) ? "var(--brand-border)" : "var(--border)",
                      background: sel.has(s.id) ? "var(--brand-soft)" : "var(--panel)",
                    }}
                  >
                    <input
                      type="checkbox"
                      className="mt-1"
                      checked={sel.has(s.id)}
                      onChange={() => sel.toggleOne(s.id)}
                      disabled={s.migrated || running}
                      aria-label={`选择会话 ${s.title}`}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="min-w-0 break-words text-[12.5px] font-medium">{s.title}</span>
                        {s.pinned ? <Badge tone="accent">置顶</Badge> : null}
                        {s.migrated ? (
                          <Badge tone="ok">已迁到 {targetPlatform?.name ?? "当前目标"}</Badge>
                        ) : null}
                      </div>
                      <div
                        className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px]"
                        style={{ color: "var(--muted)" }}
                      >
                        {s.spaceName ? (
                          <span className="inline-flex items-center gap-1">
                            <FolderIcon size={11} />
                            {s.spaceName}
                          </span>
                        ) : null}
                        {s.cwd ? <span className="break-all">{s.cwd}</span> : null}
                        <span>{formatSessionTime(s.updatedAt || s.createdAt)}</span>
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </>
        )}
      </div>

      {/* 迁移选项 */}
      <div className="flex flex-col gap-2">
        {targetId && targetId !== "agy" ? (
          <label className="inline-flex cursor-pointer items-start gap-2 text-[12px]">
            <input
              type="checkbox"
              className="mt-0.5"
              checked={withGroups}
              onChange={(e) => setWithGroups(e.target.checked)}
              disabled={running}
            />
            <span>
              <span className="font-medium">按来源空间名归入（或新建）目标平台空间</span>
              <span className="mt-0.5 block text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
                优先归入目录相同的已有空间；没有对应空间时用来源空间名（缺省为目录名）新建一个空间。WorkBuddy 写入其空间表，其它平台写入 Nexum 的空间管理。不勾选时会话仍会写入目标平台，但不归入任何空间。
              </span>
            </span>
          </label>
        ) : null}
      </div>

      {/* 执行 */}
      <div className="flex flex-wrap items-center gap-2">
        <Button
          onClick={() => {
            setRunError(null);
            setConfirmOpen(true);
          }}
          disabled={!!blockReason}
          title={blockReason ?? undefined}
        >
          <ArrowRightIcon size={14} />
          开始迁移{sel.selected.size > 0 ? `（${sel.selected.size} 条）` : ""}
        </Button>
        <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
          {blockReason ?? `会把选中的会话迁移到 ${targetPlatform?.name ?? "目标平台"}，成功的来源会话移入来源平台回收站，迁移前自动备份。`}
        </span>
      </div>

      {/* 结果 */}
      {result ? (
        <div
          className="flex flex-col gap-2.5 rounded-xl border px-3 py-3"
          style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
        >
          <Notice tone={migrationTone(result)}>{migrationSummary(result)}</Notice>
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
            <StatTile label="已迁移" value={result.migrated} />
            <StatTile label="跳过（之前已迁移）" value={result.skipped} />
            <StatTile label="失败" value={result.failed.length} />
            {result.groups > 0 ? <StatTile label="归入 / 新建空间" value={result.groups} /> : null}
            {result.sourceTrashed > 0 || result.trashFailed > 0 ? (
              <StatTile
                label="来源移入回收站"
                value={result.sourceTrashed}
                hint={result.trashFailed > 0 ? `${result.trashFailed} 条失败` : undefined}
              />
            ) : null}
          </div>
          {result.failed.length > 0 ? (
            <div className="flex flex-col gap-1">
              <div className="text-[12px] font-medium" style={{ color: "var(--danger)" }}>
                失败的会话
              </div>
              {result.failed.slice(0, 20).map((f, i) => (
                <div
                  key={i}
                  className="rounded-lg border px-2.5 py-1.5 text-[11.5px]"
                  style={{ borderColor: "var(--border)", background: "var(--panel)" }}
                >
                  <span className="font-medium">{f.title ?? "未命名"}</span>
                  <span style={{ color: "var(--muted)" }}>：{f.error}</span>
                </div>
              ))}
              {result.failed.length > 20 ? (
                <div className="text-[11px]" style={{ color: "var(--muted)" }}>
                  还有 {result.failed.length - 20} 条失败未展开
                </div>
              ) : null}
            </div>
          ) : null}
          {result.trashError ? (
            <Notice tone="warn">来源会话移入回收站失败：{result.trashError}</Notice>
          ) : null}
          {result.backup ? (
            <div className="flex flex-wrap items-center gap-2 text-[11.5px]" style={{ color: "var(--muted)" }}>
              <span>备份目录：</span>
              <Mono>{result.backup}</Mono>
              <TextButton tone="accent" onClick={() => void api.openBackupPath(result.backup ?? "")}>
                打开备份目录
              </TextButton>
            </div>
          ) : null}
        </div>
      ) : null}

      {/* 确认弹窗 */}
      <Modal
        open={confirmOpen}
        onClose={() => {
          if (!running) {
            setConfirmOpen(false);
            setRunError(null);
          }
        }}
        title={`确认迁移到 ${targetPlatform?.name ?? "目标平台"}`}
        subtitle="迁移成功后，来源会话会被移入来源平台回收站（可在来源平台回收站恢复）；迁移前会自动备份会被改写的既有文件（可在设置里关闭）。"
        width={480}
        dismissible={!running}
        footer={
          <>
            <Button
              variant="soft"
              onClick={() => {
                setConfirmOpen(false);
                setRunError(null);
              }}
              disabled={running}
            >
              取消
            </Button>
            <Button onClick={() => void confirmRun()} disabled={running}>
              {running ? <Spinner size={14} /> : <ArrowRightIcon size={14} />}
              {running ? "正在迁移…" : "确认迁移"}
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-2.5 text-[12px]">
          <div className="flex flex-col gap-1 rounded-xl border px-3 py-2.5" style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}>
            <div className="flex flex-wrap items-center gap-2">
              <span style={{ color: "var(--muted)" }}>来源</span>
              <span className="font-medium">{sourcePlatform?.name ?? "—"}</span>
              {sourcePlatform && sourcePlatform.variants.length > 1 ? (
                <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                  {selectedVariantLabel}
                </span>
              ) : null}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <span style={{ color: "var(--muted)" }}>目标</span>
              <span className="font-medium">{targetPlatform?.name ?? "—"}</span>
              {targetPlatform && targetPlatform.variants.length > 1 ? (
                <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                  {targetVariantLabel}
                </span>
              ) : null}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <span style={{ color: "var(--muted)" }}>已选</span>
              <span className="font-medium">{sel.selected.size} 条会话</span>
            </div>
          </div>
          <Notice tone="warn">
            迁移成功后，这批来源会话会被移入 {sourcePlatform?.name ?? "来源平台"} 的回收站，之后可在该平台回收站恢复。迁移失败的会话不会被改动，仍留在来源平台。
          </Notice>
          {targetId && targetId !== "agy" && withGroups ? (
            <Notice tone="info">
              会按来源空间名归入目录相同的已有空间；没有对应空间时用来源空间名新建空间。
            </Notice>
          ) : null}
          {runError ? <Notice tone="danger">迁移失败：{runError}</Notice> : null}
        </div>
      </Modal>
    </Card>
  );
}
