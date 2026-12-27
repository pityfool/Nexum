import { useMemo, useState } from "react";
import type { AccountsPayload, Variant } from "@/lib/api";
import { inputStyle } from "./ui";
import { RefreshIcon } from "./icons";

export interface ScopeCandidate {
  uid: string;
  name: string;
  isCurrent: boolean;
}

/**
 * 某档位下可管理的账号：账号库中同档位的账号 +（若在登录但未入库）当前登录账号。
 */
export function scopeCandidates(payload: AccountsPayload, variant: Variant): ScopeCandidate[] {
  const currentUid = variant === "cn" ? payload.currentUidCn : payload.currentUidAi;
  const list: ScopeCandidate[] = payload.accounts
    .filter((a) => a.variant === variant)
    .map((a) => ({ uid: a.uid, name: a.name, isCurrent: a.uid === currentUid }));
  if (currentUid && !list.some((a) => a.uid === currentUid)) {
    list.unshift({ uid: currentUid, name: "当前登录账号", isCurrent: true });
  }
  return list;
}

function defaultVariant(payload: AccountsPayload): Variant {
  return payload.currentUidCn || !payload.currentUidAi ? "cn" : "ai";
}

function defaultUid(payload: AccountsPayload, variant: Variant): string {
  const c = scopeCandidates(payload, variant);
  return c.find((x) => x.isCurrent)?.uid ?? c[0]?.uid ?? "";
}

export interface AccountScopeState {
  variant: Variant;
  uid: string;
  candidates: ScopeCandidate[];
  setVariant: (v: Variant) => void;
  setUid: (uid: string) => void;
}

/** 页面顶部的「档位 + 账号」选择状态（默认定位到当前登录账号）。 */
export function useAccountScope(payload: AccountsPayload): AccountScopeState {
  const [variant, setVariantState] = useState<Variant>(() => defaultVariant(payload));
  const [uid, setUidState] = useState<string>(() => defaultUid(payload, defaultVariant(payload)));

  const candidates = useMemo(() => scopeCandidates(payload, variant), [payload, variant]);

  // 账号库或档位变化后，保证选中的 uid 仍然有效
  let effectiveUid = uid;
  if (candidates.length > 0 && !candidates.some((c) => c.uid === uid)) {
    effectiveUid = candidates.find((c) => c.isCurrent)?.uid ?? candidates[0].uid;
  }

  function setVariant(v: Variant) {
    setVariantState(v);
    setUidState(defaultUid(payload, v));
  }

  return { variant, uid: effectiveUid, candidates, setVariant, setUid: setUidState };
}

/** 账号切换条：档位切换 + 账号下拉 + 刷新 + 右侧操作区。 */
export function ScopeBar({
  scope,
  busy,
  onRefresh,
  right,
}: {
  scope: AccountScopeState;
  busy?: boolean;
  onRefresh?: () => void;
  right?: React.ReactNode;
}) {
  return (
    <ScopeBarShell
      busy={busy}
      onRefresh={onRefresh}
      right={right}
      left={
        <>
          <div
            className="inline-flex items-center gap-0.5 rounded-xl p-0.5"
            style={{ background: "var(--panel-2)", border: "1px solid var(--border)" }}
          >
            {(["cn", "ai"] as Variant[]).map((v) => {
              const on = scope.variant === v;
              return (
                <button
                  key={v}
                  type="button"
                  onClick={() => scope.setVariant(v)}
                  className="rounded-lg px-2.5 py-1 text-[12px] font-medium transition-all"
                  style={
                    on
                      ? { background: "var(--panel)", color: "var(--text)", boxShadow: "var(--shadow-sm)" }
                      : { color: "var(--muted)" }
                  }
                >
                  {v === "cn" ? "国内版" : "国际版"}
                </button>
              );
            })}
          </div>

          <select
            aria-label="选择账号"
            value={scope.uid}
            onChange={(e) => scope.setUid(e.target.value)}
            style={{ ...inputStyle, width: 210, padding: "7px 10px" }}
            disabled={scope.candidates.length === 0}
          >
            {scope.candidates.length === 0 ? <option value="">该档位暂无账号</option> : null}
            {scope.candidates.map((c) => (
              <option key={c.uid} value={c.uid}>
                {c.name}
                {c.isCurrent ? "（当前登录）" : ""}
              </option>
            ))}
          </select>
        </>
      }
    />
  );
}

/**
 * 通用范围条（所有平台的「会话管理 / 空间管理 / 任务管理」统一采用同一行布局）：
 * 左侧可放平台自己的范围选择（账号 / 档位），随后是刷新图标按钮，右侧放主操作。
 */
export function ScopeBarShell({
  left,
  busy,
  onRefresh,
  right,
}: {
  left?: React.ReactNode;
  busy?: boolean;
  onRefresh?: () => void;
  right?: React.ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-center gap-2">
      {left}
      {onRefresh ? (
        <button
          type="button"
          onClick={onRefresh}
          disabled={busy}
          title="刷新列表"
          aria-label="刷新列表"
          className="inline-flex h-8 w-8 items-center justify-center rounded-lg border transition-colors disabled:opacity-40"
          style={{ borderColor: "var(--border)", color: "var(--muted)", background: "var(--panel-2)" }}
        >
          <RefreshIcon size={15} className={busy ? "animate-spin" : undefined} />
        </button>
      ) : null}
      {right ? <div className="ml-auto flex flex-wrap items-center gap-2">{right}</div> : null}
    </div>
  );
}
