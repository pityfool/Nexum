import type { AccountItem, AccountsPayload } from "@/lib/api";
import { workbuddyAccountRow } from "./mappers";
import type { AccountAdapter, AccountListResult } from "./types";

/** WorkBuddy 账号列表视图数据（纯函数，便于单元测试）。 */
export function workbuddyAccountList(payload: AccountsPayload): AccountListResult<AccountItem> {
  const rows = payload.accounts.map(workbuddyAccountRow);
  const uids = new Set(payload.accounts.map((a) => a.uid));
  const currentMissing =
    (!!payload.currentUidCn && !uids.has(payload.currentUidCn)) ||
    (!!payload.currentUidAi && !uids.has(payload.currentUidAi));
  const cnCurrent = payload.accounts.find((a) => a.uid === payload.currentUidCn);
  const aiCurrent = payload.accounts.find((a) => a.uid === payload.currentUidAi);

  return {
    rows,
    primaryAction: { key: "add", label: "添加账号", icon: "plus" },
    secondaryActions: [
      { key: "import", label: "导入" },
      { key: "export", label: "导出" },
    ],
    overview:
      cnCurrent || aiCurrent
        ? [
            { label: "国内版当前登录", value: cnCurrent ? cnCurrent.name : "未在账号库" },
            { label: "国际版当前登录", value: aiCurrent ? aiCurrent.name : "未在账号库" },
          ]
        : undefined,
    notice: currentMissing
      ? {
          tone: "info",
          text: "检测到本机有已登录的 WorkBuddy 账号尚未加入账号库。点击「添加账号 → 捕获当前登录」即可保存，随后可一键切换。",
        }
      : null,
    loadingLabel: "正在读取账号…",
    empty: {
      icon: "plus",
      title: "还没有添加账号",
      description: "扫码登录添加账号，或捕获本机已登录的 WorkBuddy 账号，之后即可一键切换",
      primaryLabel: "添加账号",
      secondaryLabel: "导入账号文件",
    },
  };
}

export function createWorkbuddyAccountAdapter(payload: AccountsPayload): AccountAdapter<AccountItem> {
  return {
    async list() {
      return workbuddyAccountList(payload);
    },
  };
}
