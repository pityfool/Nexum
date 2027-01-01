/**
 * 工具平台（CodeBuddy IDE / CodeBuddy CLI / VS Code CodeBuddy 插件）账号适配器：
 * 账号库是共享的（由 WorkBuddy 账号页维护），这里把账号行映射成 `AccountsView` 的统一模型，
 * 并提供「当前账号判定 / 切换禁用原因」的纯函数，便于单测。
 */
import type {
  AccountItem,
  AccountsPayload,
  CodebuddyCliStatus,
  CodebuddyIdeStatus,
  ProbeResult,
  VscodeExtStatus,
} from "@/lib/api";
import { toolAccountRow } from "./mappers";
import type { AccountAdapter, AccountListResult } from "./types";

/** 工具平台账号页所需的状态快照（账号库 + 当前工具状态）。 */
export interface ToolAccountSnapshot {
  payload: AccountsPayload | null;
  ide: CodebuddyIdeStatus | null;
  cli: CodebuddyCliStatus | null;
  vscode: VscodeExtStatus | null;
}

/** 该平台上是否正在使用这个账号（用于「当前」徽章与禁用切换）。 */
export function isCurrentToolAccount(
  platformId: string,
  acc: AccountItem,
  snap: Pick<ToolAccountSnapshot, "ide" | "cli" | "vscode">
): boolean {
  if (platformId === "codebuddy-ide") {
    const flavor = acc.variant === "cn" ? snap.ide?.cn : snap.ide?.ai;
    return flavor?.activeAccountId === acc.uid;
  }
  if (platformId === "codebuddy-cli") return snap.cli?.activeAccountId === acc.uid;
  if (platformId === "vscode-codebuddy") return snap.vscode?.activeAccountId === acc.uid;
  return false;
}

/** 切换不可用原因（加密凭据 / 未安装客户端 / 未检测到 VS Code 数据目录）。 */
export function toolSwitchDisabledReason(
  platformId: string,
  acc: AccountItem,
  snap: Pick<ToolAccountSnapshot, "ide" | "cli" | "vscode">
): string | null {
  if (!acc.plainToken) return "该账号保存的是加密凭据（$wbEncrypted），无法注入此工具";
  if (platformId === "codebuddy-ide") {
    const flavor = acc.variant === "cn" ? snap.ide?.cn : snap.ide?.ai;
    if (flavor && !flavor.installed) return `未检测到 ${flavor.product} 安装`;
  }
  if (platformId === "vscode-codebuddy" && snap.vscode && !snap.vscode.installed) {
    return "未检测到 VS Code 用户数据目录";
  }
  return null;
}

/** 工具平台账号列表视图数据（纯函数，便于单元测试）。 */
export function toolAccountList(
  platformId: string,
  snap: ToolAccountSnapshot,
  probeResults: Record<string, ProbeResult> = {}
): AccountListResult<AccountItem> | null {
  const payload = snap.payload;
  if (!payload) return null;
  const rows = payload.accounts.map((a) =>
    toolAccountRow(a, {
      current: isCurrentToolAccount(platformId, a, snap),
      targetLabel:
        platformId === "codebuddy-ide" ? (a.variant === "cn" ? "CodeBuddy CN" : "CodeBuddy") : null,
      disabledReason: toolSwitchDisabledReason(platformId, a, snap),
      probe: probeResults[a.uid],
    })
  );
  return {
    rows,
    primaryAction: { key: "detect", label: "检测当前登录" },
    secondaryActions: [{ key: "refresh", label: "刷新状态", icon: "refresh" }],
    overview: undefined,
    notice: null,
    loadingLabel: "正在读取账号与工具状态…",
    empty: {
      icon: "capture",
      title: "账号库为空",
      description:
        "请先切到 WorkBuddy 的「账号管理」添加账号（扫码登录或从本机捕获），之后回到这里即可一键切换。",
    },
  };
}

export function createToolAccountAdapter(
  platformId: string,
  snap: ToolAccountSnapshot,
  probeResults: Record<string, ProbeResult> = {}
): AccountAdapter<AccountItem> {
  return {
    async list() {
      return toolAccountList(platformId, snap, probeResults);
    },
  };
}
