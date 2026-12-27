import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import type { AccountAdapter, AccountListResult, AccountRow } from "@/lib/adapters/types";
import { useFeedback } from "@/lib/hooks";
import { CaptureIcon, MoreIcon, PlusIcon, RefreshIcon } from "./icons";
import { Avatar, Badge, BadgeList, Button, Card, IconButton, Notice, Spinner } from "./ui";

/** 传给页面插槽的通用操作句柄。 */
export interface AccountsViewHelpers {
  busy: boolean;
  loading: boolean;
  reload: () => Promise<void>;
  ok: (text: string) => void;
  fail: (e: unknown) => void;
  clear: () => void;
}

export interface AccountsViewProps<T> {
  adapter: AccountAdapter<T>;
  /** 外部忙碌状态（页面正在执行导入 / 切换 / 捕获等）。 */
  busy?: boolean;
  /** 外部加载状态（页面正在拉取账号列表）。 */
  loading?: boolean;
  /** 页面需要在自己的事件处理里显示提示时，可传入自己的 feedback 状态。 */
  feedback?: ReturnType<typeof useFeedback>;
  /** 头部主操作（添加账号 / 捕获当前账号）。 */
  onPrimaryAction?: (h: AccountsViewHelpers) => void;
  /** 头部次级操作（按 `key` 分派：import / export / refresh）。 */
  onSecondaryAction?: (key: string, h: AccountsViewHelpers) => void;
  /** 点击行内「切换」。 */
  onSwitch?: (row: AccountRow<T>, h: AccountsViewHelpers) => void;
  /** 点击账号行 / 详情按钮。 */
  onOpenDetail?: (row: AccountRow<T>, h: AccountsViewHelpers) => void;
  /** 成功提示里附带的附加操作（如「打开备份目录」）。 */
  hintAction?: ReactNode;
  /** 列表与提示之间的附加反馈（如切换报告）。 */
  renderFeedback?: (h: AccountsViewHelpers & { result: AccountListResult<T> | null }) => ReactNode;
  /** 主卡片之后追加的内容（如「本机账号文件」卡片）。 */
  renderAfter?: (h: AccountsViewHelpers & { result: AccountListResult<T> | null }) => ReactNode;
  /** 弹窗区。 */
  renderExtra?: (h: AccountsViewHelpers & { result: AccountListResult<T> | null }) => ReactNode;
}

/**
 * 账号管理公共视图：WorkBuddy 与各 AI 工具应用的账号页共用同一套卡片布局、
 * 账号行、空态与提示区；数据映射与各项业务操作由页面 / 适配器提供。
 */
export function AccountsView<T>({
  adapter,
  busy: extBusy = false,
  loading: extLoading = false,
  feedback,
  onPrimaryAction,
  onSecondaryAction,
  onSwitch,
  onOpenDetail,
  hintAction,
  renderFeedback,
  renderAfter,
  renderExtra,
}: AccountsViewProps<T>) {
  const internalFb = useFeedback();
  const fb = feedback ?? internalFb;
  const fbFail = fb.fail;
  const fbOk = fb.ok;
  const fbClear = fb.clear;

  const [result, setResult] = useState<AccountListResult<T> | null>(null);
  const [ownLoading, setOwnLoading] = useState(false);
  const seq = useRef(0);

  const reload = useCallback(async () => {
    const my = ++seq.current;
    setOwnLoading(true);
    try {
      const r = await adapter.list();
      if (my !== seq.current) return;
      setResult(r);
    } catch (e) {
      if (my !== seq.current) return;
      fbFail(e);
      setResult(null);
    } finally {
      if (my === seq.current) setOwnLoading(false);
    }
  }, [adapter, fbFail]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const loading = extLoading || ownLoading;
  const busy = extBusy || loading;
  const helpers: AccountsViewHelpers = {
    busy,
    loading,
    reload,
    ok: fbOk,
    fail: fbFail,
    clear: fbClear,
  };

  const rows = result?.rows ?? [];
  const primary = result?.primaryAction ?? null;
  const secondaryActions = result?.secondaryActions ?? [];
  const empty = result?.empty;

  return (
    <>
      <Card className="flex flex-col gap-4">
        {/* 标题 + 操作 */}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <h2 className="text-[13px] font-semibold">我的账号</h2>
            <Badge tone="neutral">{rows.length} 个</Badge>
            <span className="hidden text-[11.5px] sm:inline" style={{ color: "var(--muted)" }}>
              · 凭据仅保存在本机，不会上传
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {primary ? (
              <Button
                onClick={() => onPrimaryAction?.(helpers)}
                disabled={busy || !!primary.disabledReason}
                title={primary.disabledReason ?? undefined}
              >
                {primary.icon === "plus" ? <PlusIcon size={15} /> : null}
                {primary.label}
              </Button>
            ) : null}
            {secondaryActions.map((a) => (
              <Button
                key={a.key}
                variant="soft"
                size="sm"
                onClick={() => onSecondaryAction?.(a.key, helpers)}
                disabled={busy || !!a.disabledReason}
                title={a.disabledReason ?? a.label}
              >
                {a.icon === "refresh" ? (
                  <RefreshIcon size={15} className={loading ? "animate-spin" : undefined} />
                ) : (
                  a.label
                )}
              </Button>
            ))}
          </div>
        </div>

        {/* 顶部概览行（当前登录 / 当前状态） */}
        {result?.overview && result.overview.length > 0 ? (
          <div
            className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11.5px]"
            style={{ color: "var(--muted)" }}
          >
            {result.overview.map((o) => (
              <span key={o.label} className="inline-flex items-center gap-1.5">
                {o.label}：
                <span style={{ color: o.muted ? "var(--muted)" : "var(--text)" }}>{o.value}</span>
              </span>
            ))}
            {result.overviewBadge ? (
              <Badge tone={result.overviewBadge.tone ?? "neutral"} dot={result.overviewBadge.dot}>
                {result.overviewBadge.label}
              </Badge>
            ) : null}
            {result.overviewExtra ? <span>{result.overviewExtra}</span> : null}
          </div>
        ) : null}

        {result?.notice ? <Notice tone={result.notice.tone}>{result.notice.text}</Notice> : null}

        {/* 加载中（尚未拿到任何数据） */}
        {loading && !result ? (
          <div
            className="flex items-center justify-center gap-2 py-10 text-[12px]"
            style={{ color: "var(--muted)" }}
          >
            <Spinner size={16} />
            正在读取账号信息…
          </div>
        ) : null}

        {/* 还没有账号 */}
        {result && empty && rows.length === 0 && !loading ? (
          <div
            className="flex flex-col items-center gap-2 rounded-2xl border border-dashed px-4 py-9 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <div
              className="flex h-12 w-12 items-center justify-center rounded-2xl text-white"
              style={{ background: "var(--brand-grad)", opacity: 0.9 }}
            >
              {empty.icon === "capture" ? <CaptureIcon size={22} /> : <PlusIcon size={22} />}
            </div>
            <p className="mt-1 text-[13px] font-medium">{empty.title}</p>
            <p className="max-w-[440px] text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {empty.description}
            </p>
            {empty.primaryLabel || empty.secondaryLabel ? (
              <div className="mt-2 flex gap-2">
                {empty.primaryLabel ? (
                  <Button
                    size="sm"
                    onClick={() => onPrimaryAction?.(helpers)}
                    disabled={busy || !!empty.primaryDisabledReason}
                    title={empty.primaryDisabledReason ?? undefined}
                  >
                    {empty.primaryIcon === "plus" ? <PlusIcon size={14} /> : null}
                    {empty.primaryLabel}
                  </Button>
                ) : null}
                {empty.secondaryLabel ? (
                  <Button
                    size="sm"
                    variant="soft"
                    onClick={() => onSecondaryAction?.("import", helpers)}
                    disabled={busy}
                  >
                    {empty.secondaryLabel}
                  </Button>
                ) : null}
              </div>
            ) : null}
          </div>
        ) : null}

        {/* 账号列表 */}
        {rows.length > 0 ? (
          <div className="flex flex-col gap-2">
            {rows.map((row) => (
              <div
                key={row.id}
                className="flex items-center gap-2.5 rounded-xl border px-3 py-2 transition-all"
                style={{
                  borderColor: row.isCurrent ? "var(--brand-border)" : "var(--border)",
                  background: row.isCurrent ? "var(--brand-soft)" : "var(--panel-2)",
                }}
              >
                <button
                  type="button"
                  className="flex min-w-0 flex-1 items-center gap-2.5 text-left"
                  onClick={() => onOpenDetail?.(row, helpers)}
                  title="查看账号详情"
                >
                  <Avatar label={row.name} src={row.avatarUrl} size={34} active={row.isCurrent} />
                  <span className="min-w-0 flex-1">
                    <span className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[13px] font-medium">{row.name}</span>
                      <BadgeList badges={row.badges} />
                    </span>
                    <span
                      className="mt-0.5 flex flex-wrap items-center gap-x-1.5 truncate text-[11px]"
                      style={{ color: "var(--muted)" }}
                    >
                      <span className="truncate">{row.subtitle}</span>
                      {row.meta.map((m, i) => (
                        <span key={i} className="shrink-0">
                          · {m}
                        </span>
                      ))}
                    </span>
                  </span>
                </button>

                <div className="flex shrink-0 items-center gap-1">
                  {!row.isCurrent && row.canSwitch ? (
                    <Button
                      size="sm"
                      variant="soft"
                      onClick={() => onSwitch?.(row, helpers)}
                      disabled={busy || !!row.switchDisabledReason}
                      title={row.switchDisabledReason ?? undefined}
                    >
                      切换
                    </Button>
                  ) : null}
                  <IconButton title="账号详情" onClick={() => onOpenDetail?.(row, helpers)}>
                    <MoreIcon size={17} />
                  </IconButton>
                </div>
              </div>
            ))}
          </div>
        ) : null}

        {/* 附加反馈（如切换报告） */}
        {renderFeedback?.({ ...helpers, result })}

        {/* 操作结果 */}
        {fb.error ? <Notice tone="danger">{fb.error}</Notice> : null}
        {fb.hint ? (
          <Notice tone="ok">
            {hintAction ? (
              <div className="flex flex-wrap items-center gap-2">
                <span className="min-w-0 flex-1">{fb.hint}</span>
                <span className="shrink-0">{hintAction}</span>
              </div>
            ) : (
              fb.hint
            )}
          </Notice>
        ) : null}
      </Card>

      {renderAfter?.({ ...helpers, result })}
      {renderExtra?.({ ...helpers, result })}
    </>
  );
}
