import type { AgentAccountItem, AgentAccountsPayload } from "@/lib/api";
import { agentAccountRow } from "./mappers";
import type { AccountAdapter, AccountListResult } from "./types";

/** 未检测到本机账号文件时，禁用「捕获当前账号」的悬停原因。 */
export const AGENT_CAPTURE_DISABLED_HINT = "未检测到本机账号文件，请先登录或配置该工具";

/** AI 工具应用账号列表视图数据（纯函数，便于单元测试）。 */
export function agentAccountList(data: AgentAccountsPayload): AccountListResult<AgentAccountItem> {
  const rows = data.accounts.map(agentAccountRow);
  const current = data.accounts.find((a) => a.isCurrent) ?? null;
  const canCapture = !!data.hasLiveConfig;
  const reason = canCapture ? null : AGENT_CAPTURE_DISABLED_HINT;

  return {
    rows,
    primaryAction: { key: "capture", label: "捕获当前账号", icon: "plus", disabledReason: reason },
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
        ? "· 可点「捕获当前账号」另存，或在账号详情里用「用当前状态更新」"
        : null,
    notice: null,
    loadingLabel: "正在读取账号信息…",
    empty: {
      icon: "capture",
      title: "还没有保存这个工具的账号",
      description: canCapture
        ? "把本机已登录或配置好的状态捕获为账号档案，之后即可一键切换；切换前会自动备份当前配置。"
        : "还没有检测到本机账号文件。请先在本机登录或配置该工具，再回来点「捕获当前账号」。",
      primaryLabel: "捕获当前账号",
      primaryIcon: "plus",
      primaryDisabledReason: reason,
    },
  };
}

export function createAgentAccountAdapter(data: AgentAccountsPayload | null): AccountAdapter<AgentAccountItem> {
  return {
    async list() {
      return data ? agentAccountList(data) : null;
    },
  };
}
