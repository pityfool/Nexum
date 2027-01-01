/**
 * 账号凭据有效期展示辅助：后端按本机时间判定 `credential.state`，前端只负责文案与徽章。
 * 纯函数，便于单测。
 */
import type { CredentialInfo, ProbeResult } from "@/lib/api";
import type { BadgeSpec, TokenControl } from "@/lib/adapters/types";

/** 到期时间展示：`YYYY-MM-DD HH:mm`（本机时区）。 */
export function formatCredentialTime(ms?: number | null): string {
  if (!ms || ms <= 0) return "";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/**
 * 列表徽章：只在需要提醒时展示（已过期 / 即将过期 / 已到期但可续期）。
 * 有效、无法判断（API Key / 加密凭据）与无凭据不额外加徽章。
 */
export function credentialBadge(info?: CredentialInfo | null): BadgeSpec | null {
  switch (info?.state) {
    case "expired":
      return { label: "登录已过期", tone: "danger" };
    case "expiring":
      return { label: "凭据即将过期", tone: "warn" };
    case "refreshable":
      return { label: "已到期 · 可续期", tone: "warn" };
    default:
      return null;
  }
}

/**
 * 列表行内「刷新 Token / 掉线」控件状态：
 * - 未保存凭据（`missing` / 无记录）返回 `null`，该行不显示控件；
 * - 联网校验判定失效，或本机时间判定已过期（含可续期的过期访问令牌）→ 显示「掉线」；
 * - 联网校验通过时以平台结论为准（覆盖本机时间判定的「已过期」）；
 * - 不支持联网刷新（加密凭据 / 无内置校验端点）时控件禁用，由 `disabledReason` 说明原因。
 */
export function tokenControlOf(
  credential: CredentialInfo | null | undefined,
  probe: ProbeResult | null | undefined,
  opts: { canRefresh: boolean; disabledReason?: string | null }
): TokenControl | null {
  if (!credential || credential.state === "missing") return null;
  const locallyExpired = credential.state === "expired" || credential.state === "refreshable";
  const offline = probe?.outcome === "invalid" || (probe?.outcome !== "valid" && locallyExpired);
  const hint = [credentialStatusText(credential), probe ? probeLine(probe) : null]
    .filter(Boolean)
    .join("；");
  return {
    offline,
    canRefresh: opts.canRefresh,
    disabledReason: opts.disabledReason ?? null,
    hint,
  };
}

/** 详情页「凭据状态」行文案。 */
export function credentialStatusText(info?: CredentialInfo | null): string {
  if (!info) return "未知";
  const exp = formatCredentialTime(info.expiresAt);
  const refreshExp = formatCredentialTime(info.refreshExpiresAt);
  switch (info.state) {
    case "valid":
      return exp ? `有效（至 ${exp}）` : "有效";
    case "expiring":
      return exp ? `即将过期（${exp} 到期）` : "即将过期";
    case "refreshable":
      return refreshExp
        ? `访问令牌已过期，可用刷新令牌续期（刷新令牌至 ${refreshExp}）`
        : "访问令牌已过期，可用刷新令牌续期";
    case "expired":
      return exp ? `已过期（${exp} 到期）` : "已过期";
    case "unknown":
      return "未记录有效期（API Key 或加密凭据）";
    case "missing":
      return "未保存登录凭据";
    default:
      return "未知";
  }
}

/**
 * 联网校验结论对应的提示条色调：
 * 有效 → ok；判定失效 → danger；无法判断 → warn；不支持 / 其它 → info。
 */
export function probeTone(result?: ProbeResult | null): "ok" | "danger" | "warn" | "info" {
  switch (result?.outcome) {
    case "valid":
      return "ok";
    case "invalid":
      return "danger";
    case "indeterminate":
      return "warn";
    default:
      return "info";
  }
}

/** 联网校验结果文案（附检测时间；文案由后端给出，不含凭据或响应正文）。 */
export function probeLine(result: ProbeResult): string {
  const t = formatCredentialTime(result.checkedAt);
  return t ? `${result.message}（检测于 ${t}）` : result.message;
}

/**
 * 详情页的提醒条：仅过期 / 即将过期 / 可续期时给出可操作建议。
 * 返回 `null` 表示无需提示。
 */
export function credentialNotice(
  info?: CredentialInfo | null
): { tone: "warn" | "info"; text: string } | null {
  switch (info?.state) {
    case "expired": {
      const exp = formatCredentialTime(info.expiresAt);
      return {
        tone: "warn",
        text: exp
          ? `保存的登录凭据已于 ${exp} 过期，请在本机重新登录该账号以刷新凭据。`
          : "保存的登录凭据已过期，请在本机重新登录该账号以刷新凭据。",
      };
    }
    case "expiring": {
      const exp = formatCredentialTime(info.expiresAt);
      return {
        tone: "warn",
        text: exp
          ? `保存的登录凭据将于 ${exp} 过期，建议尽快重新登录以刷新凭据。`
          : "保存的登录凭据即将过期，建议尽快重新登录以刷新凭据。",
      };
    }
    case "refreshable":
      return {
        tone: "info",
        text: "访问令牌已过期，但保存有刷新令牌，通常可由工具自动续期；如无法续期请在本机重新登录。",
      };
    default:
      return null;
  }
}
