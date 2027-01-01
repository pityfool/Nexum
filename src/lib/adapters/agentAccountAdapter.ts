import type { AgentAccountItem, AgentAccountsPayload, ProbeResult } from "@/lib/api";
import { agentAccountRow } from "./mappers";
import type { AccountAdapter, AccountListResult } from "./types";

/** 未检测到本机账号文件时，禁用「捕获当前账号」的悬停原因。 */
export const AGENT_CAPTURE_DISABLED_HINT = "未检测到本机账号文件，请先登录或配置该工具";

export interface AgentAccountListOptions {
  /** 该平台是否已支持 OAuth 2.0 登录（`platformManifest.ts::supportsOAuth2Login`）。 */
  oauth2?: boolean;
  /** 最近一次联网校验结果（按账号 id）。 */
  probeResults?: Record<string, ProbeResult>;
}

/** AI 工具应用账号列表视图数据（纯函数，便于单元测试）。 */
export function agentAccountList(
  data: AgentAccountsPayload,
  opts: AgentAccountListOptions = {}
): AccountListResult<AgentAccountItem> {
  const rows = data.accounts.map((a) =>
    agentAccountRow(a, {
      canRefresh: !!data.probeSupported,
      probe: opts.probeResults?.[a.id],
    })
  );
  const current = data.accounts.find((a) => a.isCurrent) ?? null;
  const canCapture = !!data.hasLiveConfig;
  const reason = canCapture ? null : AGENT_CAPTURE_DISABLED_HINT;
  const oauth2 = !!opts.oauth2;

  // 支持 OAuth 2.0 登录的平台与 WorkBuddy 一致：主入口是「添加账号」，点开后再选方式
  // （OAuth 2.0 登录 / 捕获当前账号），因此不再因本机未登录而整体禁用。
  const primaryAction: NonNullable<AccountListResult<AgentAccountItem>["primaryAction"]> = oauth2
    ? { key: "add", label: "添加账号", icon: "plus", disabledReason: null }
    : { key: "capture", label: "捕获当前账号", icon: "plus", disabledReason: reason };

  return {
    rows,
    primaryAction,
    secondaryActions: [{ key: "refresh", label: "刷新", icon: "refresh" }],
    overview: [
      {
        label: "本机当前状态",
        value: current ? current.name : data.hasLiveConfig ? "尚未保存为账号" : "未检测到账号文件",
        muted: !current,
      },
    ],
    overviewBadge: current ? { label: "当前使用", tone: "ok", dot: true } : null,
    overviewExtra:
      data.hasLiveConfig && !current
        ? oauth2
          ? "· 可点「添加账号」通过 OAuth 2.0 登录或捕获当前账号另存，或在账号详情里用「用当前状态更新」"
          : "· 可点「捕获当前账号」另存，或在账号详情里用「用当前状态更新」"
        : null,
    notice: null,
    loadingLabel: "正在读取账号信息…",
    empty: {
      icon: "capture",
      title: "还没有保存这个工具的账号",
      description: oauth2
        ? "点「添加账号」选择 OAuth 2.0 登录授权，或把本机已登录或配置好的状态捕获为账号档案；之后即可一键切换，切换前会自动备份当前配置。"
        : canCapture
          ? "把本机已登录或配置好的状态捕获为账号档案，之后即可一键切换；切换前会自动备份当前配置。"
          : "还没有检测到本机账号文件。请先在本机登录或配置该工具，再回来点「捕获当前账号」。",
      primaryLabel: oauth2 ? "添加账号" : "捕获当前账号",
      primaryIcon: "plus",
      primaryDisabledReason: oauth2 ? null : reason,
    },
  };
}

export function createAgentAccountAdapter(
  data: AgentAccountsPayload | null,
  opts: AgentAccountListOptions = {}
): AccountAdapter<AgentAccountItem> {
  return {
    async list() {
      return data ? agentAccountList(data, opts) : null;
    },
  };
}
