import { beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import type {
  AccountItem,
  AccountsPayload,
  AgentAccountsPayload,
  AgentSessionsPayload,
  IdeFlavorStatus,
  SessionListPayload,
  SpaceItem,
  SpaceListPayload,
  ToolSessionsPayload,
  ToolSpaceItem,
  ToolSpaceListPayload,
} from "@/lib/api";
import { api } from "@/lib/api";
import {
  AGENT_TOOL_PLATFORM_IDS,
  OAUTH2_LOGIN_PLATFORM_IDS,
  supportsOAuth2Login,
  TOOL_PLATFORM_IDS,
} from "@/lib/platformManifest";
import { AGENT_CAPTURE_DISABLED_HINT, agentAccountList } from "@/lib/adapters/agentAccountAdapter";
import {
  agentTrashMode,
  createAgentSessionAdapter,
  type AgentSessionMeta,
} from "@/lib/adapters/agentSessionAdapter";
import {
  isCurrentToolAccount,
  toolAccountList,
  toolSwitchDisabledReason,
  type ToolAccountSnapshot,
} from "@/lib/adapters/toolAccountAdapter";
import { createToolSessionAdapter } from "@/lib/adapters/toolSessionAdapter";
import { createToolSpaceAdapter } from "@/lib/adapters/toolSpaceAdapter";
import { workbuddyAccountList } from "@/lib/adapters/workbuddyAccountAdapter";
import { createWorkbuddySessionAdapter } from "@/lib/adapters/workbuddySessionAdapter";
import { createWorkbuddySpaceAdapter, spaceFolderCascadeNote } from "@/lib/adapters/workbuddySpaceAdapter";
import type { SpaceRow } from "@/lib/adapters/types";

function account(uid: string, patch: Partial<AccountsPayload["accounts"][number]> = {}) {
  return {
    uid,
    name: `账号 ${uid}`,
    avatarUrl: null,
    variant: "cn" as const,
    note: "",
    email: `${uid}@example.com`,
    phone: "",
    source: "oauth",
    isCurrent: false,
    shortUid: uid,
    hasToken: true,
    ...patch,
  };
}

function toolSpace(id: string, patch: Partial<ToolSpaceItem> = {}): ToolSpaceItem {
  return {
    id,
    name: id,
    folders: [`E:\\work\\${id}`],
    folderViews: [],
    path: null,
    pinned: false,
    sortOrder: null,
    active: true,
    deleted: false,
    sessionCount: 0,
    folderCount: 1,
    sourceKind: "manual",
    duplicateOf: null,
    createdAt: 1,
    updatedAt: 1,
    ...patch,
  };
}

describe("账号适配器（纯列表构建）", () => {
  it("workbuddyAccountList 汇总当前登录概览与缺失提示", () => {
    const payload: AccountsPayload = {
      accounts: [account("u1", { isCurrent: true }), account("u2", { variant: "ai" })],
      currentUidCn: "u1",
      currentUidAi: "u-missing",
      accountsFile: "accounts.json",
    };
    const result = workbuddyAccountList(payload);
    expect(result.rows.map((r) => r.id)).toEqual(["u1", "u2"]);
    expect(result.primaryAction).toEqual({ key: "add", label: "添加账号", icon: "plus" });
    expect(result.secondaryActions?.map((a) => a.key)).toEqual(["import", "export"]);
    expect(result.overview).toEqual([
      { label: "国内版当前登录", value: "账号 u1" },
      { label: "国际版当前登录", value: "未在账号库" },
    ]);
    expect(result.notice?.text).toContain("尚未加入账号库");
    expect(result.empty.secondaryLabel).toBe("导入账号文件");
  });

  it("workbuddyAccountList 在两个当前登录都缺失时不展示概览但有缺失提示", () => {
    const result = workbuddyAccountList({
      accounts: [],
      currentUidCn: "x",
      currentUidAi: null,
      accountsFile: "",
    });
    expect(result.rows).toEqual([]);
    expect(result.overview).toBeUndefined();
    expect(result.notice?.tone).toBe("info");
  });

  it("agentAccountList 未检测到本机账号文件时禁用捕获", () => {
    const data: AgentAccountsPayload = {
      tool: "claude-code",
      accounts: [],
      currentId: null,
      hasLiveConfig: false,
      entries: [],
      notes: [],
      stateFile: "state.json",
      snapshotRoot: "snap",
      backupRoot: "bak",
    };
    const result = agentAccountList(data);
    expect(result.primaryAction?.disabledReason).toBe(AGENT_CAPTURE_DISABLED_HINT);
    expect(result.overview).toEqual([{ label: "本机当前状态", value: "未检测到账号文件", muted: true }]);
    expect(result.overviewBadge).toBeNull();
    expect(result.overviewExtra).toBeNull();
    expect(result.empty.primaryDisabledReason).toBe(AGENT_CAPTURE_DISABLED_HINT);
    expect(result.empty.description).toContain("还没有检测到本机账号文件");
    expect(result.secondaryActions).toEqual([{ key: "refresh", label: "刷新", icon: "refresh" }]);
  });

  it("agentAccountList 有本机登录但未保存时提示可捕获或更新", () => {
    const data: AgentAccountsPayload = {
      tool: "claude-code",
      accounts: [
        {
          id: "a1",
          name: "公司账号",
          note: "",
          createdAt: 1,
          updatedAt: 2,
          summary: "",
          files: [],
          isCurrent: false,
        },
      ],
      currentId: null,
      hasLiveConfig: true,
      entries: [],
      notes: [],
      stateFile: "state.json",
      snapshotRoot: "snap",
      backupRoot: "bak",
    };
    const result = agentAccountList(data);
    expect(result.primaryAction?.disabledReason).toBeNull();
    expect(result.overview).toEqual([{ label: "本机当前状态", value: "尚未保存为账号", muted: true }]);
    expect(result.overviewExtra).toContain("捕获当前账号");
    expect(result.empty.description).toContain("把本机已登录或配置好的状态捕获为账号档案");
  });

  it("agentAccountList 当前账号一致时展示「当前使用」徽章", () => {
    const data: AgentAccountsPayload = {
      tool: "claude-code",
      accounts: [
        {
          id: "a1",
          name: "公司账号",
          note: "",
          createdAt: 1,
          updatedAt: 2,
          summary: "me@example.com",
          files: [],
          isCurrent: true,
        },
      ],
      currentId: "a1",
      hasLiveConfig: true,
      entries: [],
      notes: [],
      stateFile: "state.json",
      snapshotRoot: "snap",
      backupRoot: "bak",
    };
    const result = agentAccountList(data);
    expect(result.overview).toEqual([{ label: "本机当前状态", value: "公司账号", muted: false }]);
    expect(result.overviewBadge).toEqual({ label: "当前使用", tone: "ok", dot: true });
    expect(result.overviewExtra).toBeNull();
    expect(result.rows[0].canSwitch).toBe(false);
  });

  it("列表行内控件带入联网校验结果（过期掉线 / 校验通过恢复）", () => {
    const expiredCred = {
      state: "expired" as const,
      expiresAt: 1_700_000_000_000,
      refreshExpiresAt: null,
      hasRefresh: false,
    };
    const wbPayload: AccountsPayload = {
      accounts: [account("u1", { plainToken: true, credential: expiredCred })],
      currentUidCn: null,
      currentUidAi: null,
      accountsFile: "accounts.json",
    };
    expect(workbuddyAccountList(wbPayload).rows[0].tokenControl).toMatchObject({
      offline: true,
      canRefresh: true,
    });
    const wbProbed = workbuddyAccountList(wbPayload, {
      u1: { outcome: "valid", httpStatus: 200, message: "联网校验通过", checkedAt: 1 },
    });
    expect(wbProbed.rows[0].tokenControl?.offline).toBe(false);

    const agentData: AgentAccountsPayload = {
      tool: "claude-code",
      accounts: [
        {
          id: "a1",
          name: "公司账号",
          note: "",
          createdAt: 1,
          updatedAt: 2,
          summary: "",
          files: [],
          isCurrent: false,
          credential: expiredCred,
        },
      ],
      currentId: null,
      hasLiveConfig: true,
      probeSupported: true,
      entries: [],
      notes: [],
      stateFile: "state.json",
      snapshotRoot: "snap",
      backupRoot: "bak",
    };
    expect(agentAccountList(agentData).rows[0].tokenControl?.offline).toBe(true);
    const agentProbed = agentAccountList(agentData, {
      probeResults: { a1: { outcome: "valid", httpStatus: 200, message: "联网校验通过", checkedAt: 1 } },
    });
    expect(agentProbed.rows[0].tokenControl?.offline).toBe(false);

    // 不支持联网校验的平台：控件禁用并说明原因，过期时显示掉线
    const unsupported = { ...agentData, probeSupported: false };
    expect(agentAccountList(unsupported).rows[0].tokenControl).toMatchObject({
      offline: true,
      canRefresh: false,
    });
    const validAgent: AgentAccountsPayload = {
      ...unsupported,
      accounts: [
        { ...agentData.accounts[0], credential: { state: "valid", expiresAt: null, refreshExpiresAt: null, hasRefresh: false } },
      ],
    };
    expect(agentAccountList(validAgent).rows[0].tokenControl).toMatchObject({
      offline: false,
      canRefresh: false,
    });
  });
});

describe("工具平台会话适配器", () => {
  beforeEach(() => invokeMock.mockReset());

  it("按账号筛选并同时统计正常 / 回收站数量", async () => {
    const payload: ToolSessionsPayload = {
      source: "codebuddy-ide",
      sourceLabel: "CodeBuddy IDE",
      found: true,
      root: "C:\\Users\\a\\.codebuddy",
      total: 3,
      sessions: [
        {
          id: "1",
          convId: "c1",
          source: "codebuddy-ide",
          uid: "u1",
          accountLabel: "A",
          title: "会话一",
          rawTitle: "会话一",
          customTitle: null,
          workspace: "E:\\p",
          cwdLabel: "p",
          workspaceHash: "abcdef1234567890",
          createdAt: 1,
          lastMessageAt: 2,
          messageCount: 1,
          type: "chat",
          model: null,
          pinned: false,
          pinnedAt: null,
          deletedAt: null,
          archived: false,
          dbBacked: true,
          canEdit: true,
        },
        {
          id: "2",
          convId: "c2",
          source: "codebuddy-ide",
          uid: "u1",
          accountLabel: "A",
          title: "会话二",
          rawTitle: "会话二",
          customTitle: null,
          workspace: null,
          cwdLabel: null,
          workspaceHash: "abcdef1234567890",
          createdAt: 1,
          lastMessageAt: 2,
          messageCount: 0,
          type: "chat",
          model: null,
          pinned: false,
          pinnedAt: null,
          deletedAt: 10,
          archived: false,
          dbBacked: true,
          canEdit: true,
        },
        {
          id: "3",
          convId: "c3",
          source: "codebuddy-ide",
          uid: "u2",
          accountLabel: "B",
          title: "会话三",
          rawTitle: "会话三",
          customTitle: null,
          workspace: null,
          cwdLabel: null,
          workspaceHash: "abcdef1234567890",
          createdAt: 1,
          lastMessageAt: 2,
          messageCount: 0,
          type: "chat",
          model: null,
          pinned: false,
          pinnedAt: null,
          deletedAt: null,
          archived: false,
          dbBacked: true,
          canEdit: false,
        },
      ],
    };
    invokeMock.mockImplementation((cmd: string) =>
      Promise.resolve(
        cmd === "tool_spaces_list"
          ? {
              platformId: "codebuddy-ide",
              spaces: [
                toolSpace("sp1", { name: "项目空间" }),
                toolSpace("sp2", { name: "第二空间" }),
                toolSpace("sp3", { name: "已删除空间", deleted: true, active: false }),
                toolSpace("sp4", { name: "空空间", folders: [] }),
              ],
              totals: { spaces: 4, active: 3, deleted: 1, auto: 0, manual: 3, sessions: 0 },
            }
          : payload
      )
    );
    const adapter = createToolSessionAdapter("codebuddy-ide");

    const all = await adapter.list({ query: "", tab: "active", filters: {} });
    expect(invokeMock).toHaveBeenCalledWith("tool_sessions_list", { source: "codebuddy-ide" });
    expect(invokeMock).toHaveBeenCalledWith("tool_spaces_list", { platform: "codebuddy-ide" });
    expect(all.rows.map((r) => r.id)).toEqual(["1", "3"]);
    expect(all.counts).toEqual({ active: 2, deleted: 1 });
    expect(all.canEdit).toBe(true);
    expect((all.meta as { accounts: { uid: string }[] }).accounts.map((a) => a.uid)).toEqual(["u1", "u2"]);
    // 所属空间与空间管理同源：提供全部活跃空间（含自动登记的目录空间），回收站不参与归属选择
    expect(all.meta).toMatchObject({
      spaces: [
        { id: "sp1", name: "项目空间", folders: ["E:\\work\\sp1"], pinned: false },
        { id: "sp2", name: "第二空间", folders: ["E:\\work\\sp2"], pinned: false },
        { id: "sp4", name: "空空间", folders: [], pinned: false },
      ],
    });

    const scoped = await adapter.list({ query: "", tab: "active", filters: { uid: "u1" } });
    expect(scoped.rows.map((r) => r.id)).toEqual(["1"]);
    expect(scoped.counts).toEqual({ active: 1, deleted: 1 });
    expect(scoped.filtered).toBe(true);

    const trash = await adapter.list({ query: "", tab: "trash", filters: { uid: "u1" } });
    expect(trash.rows.map((r) => r.id)).toEqual(["2"]);
    expect(trash.listHint).toBe("回收站 1 条");

    const searched = await adapter.list({ query: "会话三", tab: "active", filters: {} });
    expect(searched.rows.map((r) => r.id)).toEqual(["3"]);
  });

  it("搜索词透传给后端，账号与页签计数使用后端全量口径", async () => {
    const base = {
      source: "codebuddy-ide",
      sourceLabel: "CodeBuddy IDE",
      found: true,
      root: "C:////Users////a////.codebuddy",
      total: 5,
    } satisfies Partial<ToolSessionsPayload>;
    const row = {
      id: "1",
      convId: "c1",
      source: "codebuddy-ide",
      uid: "u1",
      accountLabel: "A",
      title: "会话一",
      rawTitle: "会话一",
      customTitle: null,
      workspace: "E:////p",
      cwdLabel: "p",
      workspaceHash: "abcdef1234567890",
      createdAt: 1,
      lastMessageAt: 2,
      messageCount: 1,
      type: "chat",
      model: null,
      pinned: false,
      pinnedAt: null,
      deletedAt: null,
      archived: false,
      dbBacked: true,
      canEdit: true,
    };
    const payload: ToolSessionsPayload = {
      ...base,
      accounts: [
        { uid: "u1", label: "A" },
        { uid: "u2", label: "B" },
      ],
      countsByUid: {
        u1: { active: 2, deleted: 1 },
        u2: { active: 2, deleted: 0 },
      },
      sessions: [row],
    };
    invokeMock.mockImplementation((cmd: string) =>
      Promise.resolve(
        cmd === "tool_spaces_list"
          ? { platformId: "codebuddy-ide", spaces: [], totals: { spaces: 0, active: 0, deleted: 0, auto: 0, manual: 0, sessions: 0 } }
          : payload
      )
    );
    const adapter = createToolSessionAdapter("codebuddy-ide");

    const searched = await adapter.list({ query: "  会话一  ", tab: "active", filters: {} });
    expect(invokeMock).toHaveBeenCalledWith("tool_sessions_list", { source: "codebuddy-ide", query: "会话一" });
    expect(searched.rows.map((r) => r.id)).toEqual(["1"]);
    expect(searched.filtered).toBe(true);
    // 搜索时页签计数仍是全量口径（不受 query 影响）
    expect(searched.counts).toEqual({ active: 4, deleted: 1 });
    expect((searched.meta as { accounts: { uid: string }[] }).accounts).toEqual([
      { uid: "u1", label: "A" },
      { uid: "u2", label: "B" },
    ]);

    const scoped = await adapter.list({ query: "", tab: "active", filters: { uid: "u2" } });
    expect(invokeMock).toHaveBeenCalledWith("tool_sessions_list", { source: "codebuddy-ide" });
    expect(scoped.counts).toEqual({ active: 2, deleted: 0 });
    expect(scoped.rows).toEqual([]);
    expect(scoped.filtered).toBe(true);
  });

  it("没有数据时给出扫描目录的空态", async () => {
    invokeMock.mockResolvedValue({
      source: "vscode-ext",
      sourceLabel: "VS Code CodeBuddy 插件",
      found: false,
      root: "C:\\Users\\a\\.vscode\\extensions",
      total: 0,
      sessions: [],
    } satisfies ToolSessionsPayload);
    const adapter = createToolSessionAdapter("vscode-codebuddy");
    const r = await adapter.list({ query: "", tab: "active", filters: {} });
    expect(invokeMock).toHaveBeenCalledWith("tool_sessions_list", { source: "vscode-ext" });
    expect(r.rows).toEqual([]);
    expect(r.empty.title).toBe("本机没有找到这个工具的会话记录");
    expect(r.emptyExtra).toContain("扫描目录：C:\\Users\\a\\.vscode\\extensions");
  });
});

describe("WorkBuddy 会话适配器", () => {
  beforeEach(() => invokeMock.mockReset());

  function sessionPayload(patch: Partial<SessionListPayload> = {}): SessionListPayload {
    return {
      variant: "cn",
      uid: "u1",
      source: "local",
      sessions: [],
      total: 0,
      truncated: false,
      counts: { all: 0, active: 0, deleted: 0 },
      sourceCounts: { local: 0, cloud: 0, all: 0 },
      spaces: [],
      taskGroups: [],
      ...patch,
    };
  }

  it("本地为空且云端有数据时自动回退到全部（仅一次）", async () => {
    invokeMock.mockResolvedValueOnce(
      sessionPayload({ sourceCounts: { local: 0, cloud: 3, all: 3 } })
    );
    const adapter = createWorkbuddySessionAdapter("cn", "u1");
    const first = await adapter.list({
      query: "",
      tab: "active",
      filters: { space: "all", group: "all", source: "local" },
    });
    expect(first.filterOverride).toEqual({ source: "all" });
    expect(first.hint).toContain("含云端 3 条");

    // 回退后的「全部」请求不再触发回退
    invokeMock.mockResolvedValueOnce(
      sessionPayload({ source: "all", sourceCounts: { local: 0, cloud: 3, all: 3 } })
    );
    const second = await adapter.list({
      query: "",
      tab: "active",
      filters: { space: "all", group: "all", source: "all" },
    });
    expect(second.filterOverride).toBeUndefined();
    expect(second.hint).toBeUndefined();

    // 若之后手动切回「本地」，也不会再次自动回退
    invokeMock.mockResolvedValueOnce(
      sessionPayload({ sourceCounts: { local: 0, cloud: 3, all: 3 } })
    );
    const third = await adapter.list({
      query: "",
      tab: "active",
      filters: { space: "all", group: "all", source: "local" },
    });
    expect(third.filterOverride).toBeUndefined();
    expect(third.empty.description).toContain("云端还有 3 条会话");
  });

  it("markManualFilter 之后不再自动回退", async () => {
    invokeMock.mockResolvedValue(
      sessionPayload({ sourceCounts: { local: 0, cloud: 3, all: 3 } })
    );
    const adapter = createWorkbuddySessionAdapter("cn", "u1");
    adapter.markManualFilter();
    const r = await adapter.list({
      query: "",
      tab: "active",
      filters: { space: "all", group: "all", source: "local" },
    });
    expect(r.filterOverride).toBeUndefined();
    expect(invokeMock).toHaveBeenCalledWith(
      "sessions_list",
      expect.objectContaining({
        variant: "cn",
        uid: "u1",
        source: "local",
        includeDeleted: false,
        limit: 500,
      })
    );
  });

  it("truncated 时列表头提示总数与已显示条数", async () => {
    invokeMock.mockResolvedValue(
      sessionPayload({
        sessions: [
          {
            id: "s1",
            title: "会话",
            rawTitle: "会话",
            customTitle: null,
            cwdLabel: "",
            spaceId: null,
            spaceName: null,
            spaceMissing: false,
            groupId: null,
            groupTitle: null,
            model: null,
            createdAt: 1,
            updatedAt: 2,
            lastActivityAt: null,
            deleted: false,
            pinned: false,
            cloud: false,
            isPlayground: false,
            hasBody: true,
          },
        ],
        total: 900,
        truncated: true,
        sourceCounts: { local: 1, cloud: 0, all: 1 },
      })
    );
    const adapter = createWorkbuddySessionAdapter("cn", "u1");
    const r = await adapter.list({
      query: "",
      tab: "active",
      filters: { space: "all", group: "all", source: "all" },
    });
    expect(r.listHint).toBe("共 900 条，仅显示前 1 条（可用搜索缩小范围）");
    expect(r.rows).toHaveLength(1);
  });
});

describe("工具平台空间适配器", () => {
  beforeEach(() => invokeMock.mockReset());

  function listPayload(spaces: ToolSpaceItem[], totals?: Partial<ToolSpaceListPayload["totals"]>): ToolSpaceListPayload {
    return {
      platformId: "codebuddy-ide",
      spaces,
      totals: {
        spaces: spaces.length,
        active: spaces.filter((s) => s.active && !s.deleted).length,
        deleted: spaces.filter((s) => s.deleted).length,
        auto: spaces.filter((s) => s.sourceKind === "auto").length,
        manual: spaces.filter((s) => s.sourceKind === "manual").length,
        sessions: 0,
        ...totals,
      },
    };
  }

  it("按页签筛选、搜索并按「置顶 → 最近更新」排序", async () => {
    const spaces = [
      toolSpace("older", { updatedAt: 100 }),
      toolSpace("pinned", { pinned: true, updatedAt: 50 }),
      toolSpace("newer", { updatedAt: 300 }),
      toolSpace("deleted", { deleted: true, active: false }),
      toolSpace("inactive", { active: false }),
    ];
    invokeMock.mockResolvedValue(listPayload(spaces));
    const adapter = createToolSpaceAdapter("codebuddy-ide", "CodeBuddy IDE");

    const active = await adapter.list({ tab: "active", query: "" });
    expect(invokeMock).toHaveBeenCalledWith("tool_spaces_list", { platform: "codebuddy-ide" });
    expect(active.rows.map((r) => r.id)).toEqual(["pinned", "newer", "older"]);
    expect(active.tabCounts).toEqual({ active: 3, deleted: 1 });
    expect(active.headerBadges.map((b) => b.label)).toEqual(["3 个空间", "回收站 1"]);
    expect(active.duplicateNotice).toBeUndefined();
    expect(active.emptyActionLabel).toBe("新建空间");
    expect(active.footerNote).toContain("~/.nexum/tool-spaces.json");
    // 所有空间行都可编辑（没有只读的自动分组）
    expect(active.rows.every((r) => r.editable)).toBe(true);

    const trash = await adapter.list({ tab: "trash", query: "" });
    expect(trash.rows.map((r) => r.id)).toEqual(["deleted"]);
    expect(trash.empty.title).toBe("回收站是空的");

    const searched = await adapter.list({ tab: "active", query: "WORK\\NEWER" });
    expect(searched.rows.map((r) => r.id)).toEqual(["newer"]);

    const none = await adapter.list({ tab: "active", query: "不存在" });
    expect(none.empty.title).toBe("没有符合条件的空间");
    expect(none.empty.description).toBe("试试清空搜索词");
  });

  it("空列表时给出带平台名的引导文案", async () => {
    invokeMock.mockResolvedValue(listPayload([]));
    const adapter = createToolSpaceAdapter("vscode-codebuddy", "VS Code CodeBuddy 插件");
    const r = await adapter.list({ tab: "active", query: "" });
    expect(r.empty.title).toBe("还没有空间");
    expect(r.empty.description).toBe("新建一个空间并绑定工作目录后，VS Code CodeBuddy 插件 里该目录下的会话会自动归入");
    expect(r.rows).toEqual([]);
    expect(r.emptyActionLabel).toBe("新建空间");
  });

  it("同名且目录有重叠的空间会给出重复提示与重复徽章（与合并口径一致）", async () => {
    const spaces = [
      toolSpace("sp1", { name: "项目空间", folders: ["E:\\work\\a"] }),
      toolSpace("sp2", { name: "项目空间", folders: ["e:/work/a"] }),
      toolSpace("sp3", { name: "项目空间", folders: ["E:\\work\\b"] }),
      toolSpace("sp4", { name: "空壳", folders: [] }),
      toolSpace("sp5", { name: "空壳", folders: [] }),
    ];
    invokeMock.mockResolvedValue(listPayload(spaces, { active: 5, deleted: 0, manual: 5 }));
    const adapter = createToolSpaceAdapter("codebuddy-ide", "CodeBuddy IDE");
    const r = await adapter.list({ tab: "active", query: "" });
    expect(r.duplicates).toBe(3);
    expect(r.headerBadges.map((b) => b.label)).toEqual(["5 个空间", "3 个重复"]);
    expect(r.duplicateNotice?.title).toBe("发现 3 个重复的空间");
    expect(r.duplicateNotice?.actionLabel).toBe("一键合并");
    expect(adapter.confirmMerge(r).body).toContain("3 个重复空间");
  });

  it("绑定同一工作目录但名字不同的空间也计为重复（与后端合并口径一致）", async () => {
    const spaces = [
      toolSpace("sp1", { name: "移动", folders: ["E:\\project\\qinglong\\MyTask\\chinaMobile"] }),
      toolSpace("sp2", { name: "chinaMobile", folders: ["e:/project/qinglong/MyTask/chinaMobile"] }),
      toolSpace("sp3", { name: "移动", folders: ["e:/project/移动"] }),
    ];
    invokeMock.mockResolvedValue(listPayload(spaces, { active: 3, deleted: 0, manual: 3 }));
    const adapter = createToolSpaceAdapter("codebuddy-ide", "CodeBuddy IDE");
    const r = await adapter.list({ tab: "active", query: "" });
    // sp1/sp2 同目录、sp1/sp3 同名，三者属于同一连通分组 → 2 个冗余空间
    expect(r.duplicates).toBe(2);
    expect(r.duplicateNotice?.body).toContain("同一工作目录");
    expect(r.footerNote).toContain("一并迁移到新目录");
  });

  it("置顶切换调用 tool_space_update 并返回提示", async () => {
    const adapter = createToolSpaceAdapter("codebuddy-ide", "CodeBuddy IDE");
    const row = {
      id: "sp1",
      raw: toolSpace("sp1"),
      name: "sp1",
      pinned: false,
      deleted: false,
      editable: true,
      badges: [],
      folders: null,
      meta: [],
    } satisfies SpaceRow<ToolSpaceItem>;
    invokeMock.mockResolvedValueOnce(listPayload([toolSpace("sp1", { pinned: true })]));
    await expect(adapter.togglePin?.(row)).resolves.toBe("已置顶「sp1」");
    expect(invokeMock).toHaveBeenCalledWith("tool_space_update", {
      platform: "codebuddy-ide",
      spaceId: "sp1",
      name: null,
      folders: null,
      pinned: true,
    });

    invokeMock.mockResolvedValueOnce(listPayload([toolSpace("sp1")]));
    await expect(adapter.togglePin?.({ ...row, pinned: true })).resolves.toBe("已取消置顶「sp1」");
    expect(invokeMock).toHaveBeenCalledWith("tool_space_update", {
      platform: "codebuddy-ide",
      spaceId: "sp1",
      name: null,
      folders: null,
      pinned: false,
    });
  });

  it("删除 / 彻底删除 / 恢复的提示附带级联会话数量与失败明细", async () => {
    const adapter = createToolSpaceAdapter("codebuddy-ide", "CodeBuddy IDE");
    const row = {
      id: "sp1",
      raw: toolSpace("sp1"),
      name: "项目空间",
      pinned: false,
      deleted: false,
      editable: true,
      badges: [],
      folders: null,
      meta: [],
    } satisfies SpaceRow<ToolSpaceItem>;

    invokeMock.mockResolvedValueOnce({
      ...listPayload([]),
      cascade: { action: "delete", sessions: 2, failed: [], backup: null },
    });
    await expect(adapter.remove(row)).resolves.toBe("已把空间「项目空间」移入回收站，连带移入 2 条会话");

    invokeMock.mockResolvedValueOnce({
      ...listPayload([]),
      cascade: { action: "delete", sessions: 0, failed: [], backup: null },
    });
    await expect(adapter.remove(row)).resolves.toBe("已把空间「项目空间」移入回收站");

    invokeMock.mockResolvedValueOnce({
      ...listPayload([]),
      cascade: { action: "delete", sessions: 1, failed: ["s1"], backup: null },
    });
    await expect(adapter.restore(row)).resolves.toBe(
      "已恢复空间「项目空间」，连带恢复 1 条会话；仍有会话未能处理，可稍后重试：s1"
    );

    invokeMock.mockResolvedValueOnce({
      ...listPayload([]),
      cascade: { action: "purge", sessions: 2, failed: [], backup: "C:\\bak\\space.json" },
    });
    await expect(adapter.purge(row)).resolves.toContain("及其 2 条会话");

    invokeMock.mockResolvedValueOnce({
      ...listPayload([]),
      cascade: { action: "purge", sessions: 2, failed: ["s1", "s2"], backup: null },
    });
    await expect(adapter.purge(row)).rejects.toContain("仍有 2 条会话未能彻底删除");

    // 软删有会话删不掉时后端保留空间，前端必须报错而不是提示「已移入回收站」
    invokeMock.mockResolvedValueOnce({
      ...listPayload([]),
      cascade: { action: "delete", sessions: 1, failed: ["s2"], backup: null },
    });
    await expect(adapter.remove(row)).rejects.toContain("空间已保留可重试");
  });

  it("确认弹窗文案包含空间名、平台名与级联说明", () => {
    const adapter = createToolSpaceAdapter("codebuddy-ide", "CodeBuddy IDE");
    const row = { name: "项目空间" } as SpaceRow<ToolSpaceItem>;
    const del = adapter.confirmDelete(row);
    expect(del.tone).toBe("plain");
    expect(del.body).toContain("项目空间");
    expect(del.body).toContain("CodeBuddy IDE");
    expect(del.secondary).toContain("一并恢复");

    const purge = adapter.confirmPurge(row);
    expect(purge.tone).toBe("danger");
    expect(purge.body).toContain("彻底删除空间「项目空间」");

    const merge = adapter.confirmMerge(null);
    expect(merge.tone).toBe("plain");
    expect(merge.body).toContain("移除冗余空间");
    expect(merge.secondary).toContain("可从备份恢复");
    expect(merge.secondary).not.toContain("回收站里恢复");
  });
});

describe("WorkBuddy 空间适配器", () => {
  beforeEach(() => invokeMock.mockReset());

  function spaceItem(id: string, patch: Partial<SpaceListPayload["spaces"][number]> = {}) {
    return {
      id,
      name: id,
      folders: [`E:\\work\\${id}`],
      path: null,
      pinned: false,
      sortOrder: null,
      active: true,
      deleted: false,
      sessionCount: 0,
      createdAt: 1,
      updatedAt: 1,
      sourceKind: null,
      duplicateOf: null,
      ...patch,
    };
  }

  function payload(): SpaceListPayload {
    return {
      variant: "cn",
      uid: "u1",
      spaces: [
        spaceItem("sp1", { name: "主空间", sessionCount: 4 }),
        spaceItem("sp2", { name: "主空间", duplicateOf: "sp1" }),
        spaceItem("sp3", { name: "已删", deleted: true, active: false }),
      ],
      duplicateIds: ["sp2"],
      totals: { spaces: 3, active: 2, deleted: 1, duplicates: 1, mergeableGroups: 1, sessions: 4 },
    };
  }

  it("按页签筛选并产出重复提示与头部徽章", async () => {
    invokeMock.mockResolvedValue(payload());
    const adapter = createWorkbuddySpaceAdapter("cn", "u1");
    const active = await adapter.list({ tab: "active", query: "" });
    expect(invokeMock).toHaveBeenCalledWith("spaces_list", { variant: "cn", uid: "u1" });
    expect(active.rows.map((r) => r.id)).toEqual(["sp1", "sp2"]);
    expect(active.tabCounts).toEqual({ active: 2, deleted: 1 });
    expect(active.headerBadges.map((b) => b.label)).toEqual(["2 个空间", "回收站 1", "1 个重复"]);
    expect(active.duplicateNotice?.title).toBe("发现 1 个重复的空间分组");
    expect(active.duplicateNotice?.actionLabel).toBe("一键合并");
    expect(active.duplicates).toBe(1);
    expect(active.emptyActionLabel).toBe("新建空间");
    expect(active.rows[1].note).toContain("主空间");

    const trash = await adapter.list({ tab: "trash", query: "" });
    expect(trash.rows.map((r) => r.id)).toEqual(["sp3"]);
    expect(trash.emptyActionLabel).toBeUndefined();

    // 无重复时不展示提示条
    invokeMock.mockResolvedValue({
      ...payload(),
      spaces: [spaceItem("sp1")],
      duplicateIds: [],
      totals: { spaces: 1, active: 1, deleted: 0, duplicates: 0, mergeableGroups: 0, sessions: 0 },
    });
    const clean = await adapter.list({ tab: "active", query: "" });
    expect(clean.duplicateNotice).toBeUndefined();
    expect(clean.headerBadges.map((b) => b.label)).toEqual(["1 个空间"]);

    // 支持与其它平台一致的空间搜索（按空间名 / 目录，不区分大小写）
    invokeMock.mockResolvedValue(payload());
    const filtered = await adapter.list({ tab: "active", query: "E:\\WORK\\SP1" });
    expect(filtered.rows.map((r) => r.id)).toEqual(["sp1"]);
  });

  it("确认文案按会话数量与重复数量生成", async () => {
    invokeMock.mockResolvedValue(payload());
    const adapter = createWorkbuddySpaceAdapter("cn", "u1");
    const result = await adapter.list({ tab: "active", query: "" });
    const withSessions = result.rows[0];
    const empty = result.rows[1];

    const del1 = adapter.confirmDelete(withSessions);
    expect(del1.body).toContain("其中的 4 条会话会变为「未分组」");
    expect(del1.tone).toBe("plain");

    const del2 = adapter.confirmDelete(empty);
    expect(del2.body).not.toContain("未分组");

    expect(adapter.confirmPurge(withSessions).tone).toBe("danger");
    expect(adapter.confirmMerge(result).body).toContain("1 个重复空间");
    expect(adapter.confirmMerge(null).body).toContain("0 个重复空间");
  });

  it("删除 / 恢复 / 彻底删除读取级联会话数并给出对应提示", async () => {
    const adapter = createWorkbuddySpaceAdapter("cn", "u1");
    const row = { id: "sp1", name: "主空间" } as SpaceRow<SpaceItem>;
    invokeMock.mockResolvedValueOnce({
      ok: true,
      changed: 1,
      cascade: { action: "delete", sessions: 3, failed: [], backup: null },
    });
    await expect(adapter.remove(row)).resolves.toBe("已删除空间「主空间」，3 条会话已变为未分组");

    invokeMock.mockResolvedValueOnce({
      ok: true,
      changed: 1,
      cascade: { action: "delete", sessions: 0, failed: [], backup: null },
    });
    await expect(adapter.remove(row)).resolves.toBe("已删除空间「主空间」");

    invokeMock.mockResolvedValueOnce({
      ok: true,
      changed: 1,
      cascade: { action: "restore", sessions: 2, failed: [], backup: null },
    });
    await expect(adapter.restore(row)).resolves.toBe("已恢复空间「主空间」，2 条会话已回到该空间");

    invokeMock.mockResolvedValueOnce({
      ok: true,
      changed: 1,
      cascade: { action: "restore", sessions: 0, failed: [], backup: null },
    });
    await expect(adapter.restore(row)).resolves.toBe("已恢复空间「主空间」");

    invokeMock.mockResolvedValueOnce({
      ok: true,
      changed: 1,
      cascade: { action: "purge", sessions: 4, failed: [], backup: "C:////bak////db" },
      backup: "C:////bak////db",
    });
    await expect(adapter.purge(row)).resolves.toBe(
      "已彻底删除空间「主空间」及其 4 条会话，操作前已自动备份数据库（C:////bak////db）"
    );

    // 兼容旧后端：没有 cascade 字段时回退 clearedSessions / restoredSessions / deletedSessions
    invokeMock.mockResolvedValueOnce({ ok: true, clearedSessions: 2 });
    await expect(adapter.remove(row)).resolves.toBe("已删除空间「主空间」，2 条会话已变为未分组");
    invokeMock.mockResolvedValueOnce({ ok: true, restoredSessions: 1 });
    await expect(adapter.restore(row)).resolves.toBe("已恢复空间「主空间」，1 条会话已回到该空间");
    invokeMock.mockResolvedValueOnce({ ok: true, deletedSessions: 2, backup: null });
    await expect(adapter.purge(row)).resolves.toBe("已彻底删除空间「主空间」及其 2 条会话，操作前已自动备份数据库");

    // 确认文案：删除承诺会话不删并说明恢复回填；彻底删除说明连带回收站会话
    const del = adapter.confirmDelete({ id: "sp1", name: "主空间", raw: { sessionCount: 3 } } as SpaceRow<SpaceItem>);
    expect(del.secondary).toContain("会话本身不会被删除");
    expect(del.secondary).toContain("自动回到该空间");
    const purge = adapter.confirmPurge({ name: "主空间" } as SpaceRow<SpaceItem>);
    expect(purge.body).toContain("含已在回收站的会话");
  });

  it("合并结果同时给出成功提示与常驻提示条", async () => {
    invokeMock.mockResolvedValue({
      ok: true,
      mergedSpaces: 2,
      mergedGroups: 1,
      movedSessions: 5,
    });
    const adapter = createWorkbuddySpaceAdapter("cn", "u1");
    const r = await adapter.merge();
    expect(r.message).toBe("已合并 2 个重复空间（1 组），迁移 5 条会话引用");
    expect(r.notice).toContain("5 条会话的归属已调整");

    invokeMock.mockResolvedValue({ ok: true, mergedSpaces: 0, mergedGroups: 0, movedSessions: 0 });
    const none = await adapter.merge();
    expect(none.message).toBe("没有需要合并的重复空间");
    expect(none.notice).toBeUndefined();
  });
});

describe("AI 工具应用会话适配器", () => {
  beforeEach(() => invokeMock.mockReset());

  function agentSession(patch: Partial<AgentSessionsPayload["sessions"][number]> = {}) {
    return {
      id: "claude-code|s1",
      tool: "claude-code",
      toolName: "Claude Code",
      sid: "s1",
      title: "会话一",
      rawTitle: "会话一",
      customTitle: null,
      projectDir: "E://work//proj-a",
      projectName: "proj-a",
      createdAt: 1,
      lastActiveAt: 2,
      pinned: false,
      pinnedAt: null,
      deletedAt: null,
      resumeCommand: "claude --resume s1",
      sourcePath: "E://Users//a//.claude//projects//E--work-proj-a//s1.jsonl",
      ...patch,
    };
  }

  it("列表附带活跃空间（与空间管理同源）用于「所属空间」归属，并按工作目录搜索", async () => {
    const payload: AgentSessionsPayload = {
      tools: [{ id: "claude-code", name: "Claude Code", count: 2, trashCount: 1 }],
      sessions: [
        agentSession(),
        agentSession({ id: "claude-code|s2", sid: "s2", title: "回收站会话", deletedAt: 9 }),
      ],
      total: 2,
    };
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "agent_sessions_list"
        ? payload
        : cmd === "tool_spaces_list"
          ? {
              platformId: "claude-code",
              spaces: [
                toolSpace("sp-a", { name: "项目 A", folders: ["E://work//proj-a"] }),
                toolSpace("sp-b", { name: "项目 B", folders: ["E://work//proj-b"] }),
                toolSpace("sp-del", { deleted: true, active: false, name: "已删空间" }),
              ],
              totals: { active: 2, deleted: 1, auto: 0, manual: 2 },
            }
          : null
    );

    const adapter = createAgentSessionAdapter("claude-code");
    const r = await adapter.list({ query: "proj-a", tab: "active" });
    const meta = r.meta as AgentSessionMeta;
    expect(meta.toolName).toBe("Claude Code");
    expect(meta.spaces.map((s) => s.id)).toEqual(["sp-a", "sp-b"]);
    expect(meta.trashMode).toBe("file");
    expect(r.rows.map((row) => row.id)).toEqual(["claude-code|s1"]);
    expect(r.counts).toEqual({ active: 1, deleted: 1 });
    expect(invokeMock).toHaveBeenCalledWith("tool_spaces_list", { platform: "claude-code" });
  });

  it("空间列表读取失败时仍能列出会话（所属空间降级为空）", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "agent_sessions_list") {
        return {
          tools: [{ id: "codex", name: "Codex", count: 1, trashCount: 0 }],
          sessions: [agentSession({ id: "codex|c1", tool: "codex", toolName: "Codex", sid: "c1" })],
          total: 1,
        } satisfies AgentSessionsPayload;
      }
      // 仅对空间列表命令返回失败，模拟空间数据读取异常（其它命令如测试框架清理期的空调用返回 null，避免产生未处理的 rejection）。
      if (cmd === "tool_spaces_list") return Promise.reject(new Error("spaces unavailable"));
      return null;
    });
    const r = await createAgentSessionAdapter("codex").list({ query: "", tab: "active" });
    expect((r.meta as AgentSessionMeta).spaces).toEqual([]);
    expect(r.rows).toHaveLength(1);
  });

  it("按工具区分回收站形态：虚拟 / 混合 / 文件型的确认文案不混淆", () => {
    expect(agentTrashMode("mcode")).toBe("virtual");
    expect(agentTrashMode("zcode")).toBe("virtual");
    expect(agentTrashMode("opencode")).toBe("mixed");
    expect(agentTrashMode("openclaw")).toBe("mixed");
    expect(agentTrashMode("hermes")).toBe("mixed");
    expect(agentTrashMode("claude-code")).toBe("file");
    expect(agentTrashMode("pi")).toBe("file");

    // 纯虚拟回收站（MiniMax Code / ZCode）：不得声称会把会话文件移动到 trash 目录
    const mcode = createAgentSessionAdapter("mcode");
    expect(mcode.confirmDelete(2)).toContain("虚拟回收站");
    expect(mcode.confirmDelete(2)).not.toContain("移动到 ~/.nexum/trash");
    expect(mcode.confirmPurge(2)).toContain("备份数据库");
    expect(mcode.confirmPurge(2)).not.toContain("清理回收站中的会话文件");

    // 混合（OpenCode / OpenClaw / Hermes）：同时说明 SQLite 标记与旧版文件搬移
    const opencode = createAgentSessionAdapter("opencode");
    expect(opencode.confirmDelete(1)).toContain("虚拟回收站");
    expect(opencode.confirmDelete(1)).toContain("~/.nexum/trash/agent-sessions/");
    expect(opencode.confirmPurge(1)).toContain("备份工具数据库");

    // 文件型保持原有搬移文件口径
    const claude = createAgentSessionAdapter("claude-code");
    expect(claude.confirmDelete(1)).toContain("~/.nexum/trash/agent-sessions/");
    expect(claude.confirmDelete(1)).not.toContain("虚拟回收站");
  });
});

describe("工具平台账号适配器（复用 AccountsView）", () => {
  function account(uid: string, patch: Partial<AccountItem> = {}): AccountItem {
    return {
      uid,
      name: `账号 ${uid}`,
      avatarUrl: null,
      variant: "cn",
      note: "",
      email: `${uid}@example.com`,
      phone: "",
      source: "oauth",
      isCurrent: false,
      shortUid: uid,
      hasToken: true,
      plainToken: true,
      ...patch,
    };
  }

  function flavor(variant: "cn" | "ai", patch: Partial<IdeFlavorStatus> = {}): IdeFlavorStatus {
    return {
      variant,
      label: variant === "cn" ? "CodeBuddy CN" : "CodeBuddy",
      product: variant === "cn" ? "CodeBuddy CN" : "CodeBuddy",
      installed: true,
      running: false,
      loggedIn: false,
      dataDir: null,
      dbPath: null,
      dbExists: false,
      appPath: null,
      activeAccountId: null,
      activeAccountName: null,
      ...patch,
    };
  }

  it("当前账号判定按平台与变体隔离", () => {
    const u1 = account("u1");
    const u2 = account("u2", { variant: "ai" });
    const snap = {
      ide: { cn: flavor("cn", { activeAccountId: "u1" }), ai: flavor("ai", { activeAccountId: "u2" }) },
      cli: { activeAccountId: "u2" } as ToolAccountSnapshot["cli"],
      vscode: { activeAccountId: "u1" } as ToolAccountSnapshot["vscode"],
    };
    expect(isCurrentToolAccount("codebuddy-ide", u1, snap)).toBe(true);
    expect(isCurrentToolAccount("codebuddy-ide", u2, snap)).toBe(true);
    expect(isCurrentToolAccount("codebuddy-ide", account("u9"), snap)).toBe(false);
    expect(isCurrentToolAccount("codebuddy-cli", u2, snap)).toBe(true);
    expect(isCurrentToolAccount("codebuddy-cli", u1, snap)).toBe(false);
    expect(isCurrentToolAccount("vscode-codebuddy", u1, snap)).toBe(true);
    expect(isCurrentToolAccount("other", u1, snap)).toBe(false);
  });

  it("切换禁用原因：加密凭据 / 未安装客户端 / 未检测到 VS Code 数据目录", () => {
    const plain = account("u1");
    const encrypted = account("u2", { plainToken: false });
    const noInstall = {
      ide: { cn: flavor("cn", { installed: false }), ai: flavor("ai") },
      cli: null,
      vscode: { installed: false } as ToolAccountSnapshot["vscode"],
    };
    expect(toolSwitchDisabledReason("codebuddy-ide", encrypted, noInstall)).toContain("$wbEncrypted");
    expect(toolSwitchDisabledReason("codebuddy-ide", plain, noInstall)).toBe("未检测到 CodeBuddy CN 安装");
    expect(toolSwitchDisabledReason("codebuddy-ide", { ...plain, variant: "ai" }, noInstall)).toBeNull();
    expect(toolSwitchDisabledReason("vscode-codebuddy", plain, noInstall)).toBe("未检测到 VS Code 用户数据目录");
    expect(toolSwitchDisabledReason("codebuddy-cli", plain, noInstall)).toBeNull();
  });

  it("toolAccountList 映射为 AccountsView 统一模型与空态文案", async () => {
    const lists = toolAccountList("codebuddy-ide", {
      payload: null,
      ide: null,
      cli: null,
      vscode: null,
    });
    expect(lists).toBeNull();

    const u1 = account("u1", { variant: "cn" });
    const u2 = account("u2", { variant: "ai", plainToken: false, email: "" });
    const snap: ToolAccountSnapshot = {
      payload: { accounts: [u1, u2], currentUidCn: "u1", currentUidAi: null, accountsFile: "accounts.json" },
      ide: { cn: flavor("cn", { activeAccountId: "u1" }), ai: flavor("ai") },
      cli: null,
      vscode: null,
    };
    const result = toolAccountList("codebuddy-ide", snap)!;
    expect(result.rows.map((r) => r.id)).toEqual(["u1", "u2"]);
    expect(result.rows[0].isCurrent).toBe(true);
    expect(result.rows[0].canSwitch).toBe(false);
    expect(result.rows[0].badges.map((b) => b.label)).toEqual(["国内版", "当前"]);
    expect(result.rows[0].meta).toEqual(["目标 CodeBuddy CN"]);
    expect(result.rows[0].switchDisabledReason).toBeNull();
    expect(result.rows[1].badges.map((b) => b.label)).toEqual(["国际版", "加密凭据"]);
    expect(result.rows[1].meta).toEqual(["目标 CodeBuddy"]);
    expect(result.rows[1].subtitle).toBe("本机账号");
    expect(result.rows[1].subtitle).not.toContain("u2");
    expect(result.rows[1].switchDisabledReason).toContain("$wbEncrypted");
    expect(result.primaryAction).toEqual({ key: "detect", label: "检测当前登录" });
    expect(result.secondaryActions?.map((a) => a.key)).toEqual(["refresh"]);
    expect(result.empty.title).toBe("账号库为空");
    expect(result.empty.description).toContain("WorkBuddy");
    expect(result.loadingLabel).toContain("账号");
  });

  it("toolAccountList 带入联网校验结果刷新行内控件", () => {
    const snap: ToolAccountSnapshot = {
      payload: {
        accounts: [
          account("u1", {
            plainToken: true,
            credential: { state: "expired", expiresAt: 1, refreshExpiresAt: null, hasRefresh: false },
          }),
        ],
        currentUidCn: null,
        currentUidAi: null,
        accountsFile: "accounts.json",
      },
      ide: null,
      cli: null,
      vscode: null,
    };
    expect(toolAccountList("codebuddy-cli", snap)!.rows[0].tokenControl?.offline).toBe(true);
    const probed = toolAccountList("codebuddy-cli", snap, {
      u1: { outcome: "valid", httpStatus: 200, message: "联网校验通过", checkedAt: 1 },
    });
    expect(probed!.rows[0].tokenControl?.offline).toBe(false);
  });
});

describe("插件 5.1 迁移 API", () => {
  beforeEach(() => invokeMock.mockReset());

  it("透传 source 并返回迁移与 provider 修复统计", async () => {
    const result = {
      ok: true,
      source: "vscode-ext",
      migrated: 20,
      cleanedOnly: 1,
      jsonlWritten: 17,
      rowsInserted: 14,
      runtimeRepaired: 17,
      legacyCleaned: 21,
      skipped: [],
      failed: [],
      backup: "C:/backup",
    };
    invokeMock.mockResolvedValue(result);
    await expect(api.toolSessionsMigrateToV51("vscode-ext")).resolves.toEqual(result);
    expect(invokeMock).toHaveBeenCalledWith("tool_sessions_migrate_to_v51", {
      source: "vscode-ext",
    });
  });
});

describe("设置 API", () => {
  beforeEach(() => invokeMock.mockReset());

  it("可开关操作前自动备份", async () => {
    const result = {
      theme: "system",
      checkUpdatesOnStart: true,
      backupBeforeWrite: false,
      onlyShowDetectedApps: false,
      proxy: "",
      appVersion: "0.4.1",
      repoUrl: "https://github.com/pityfool/Nexum",
      license: "MIT",
      dataDir: "C:/data",
      accountsFile: "C:/data/accounts.json",
      backupsDir: "C:/data/backups",
      backupCount: 1,
      backupBytes: 100,
    };
    invokeMock.mockResolvedValue(result);
    await expect(api.updateSettings({ backupBeforeWrite: false })).resolves.toEqual(result);
    expect(invokeMock).toHaveBeenCalledWith("update_settings", {
      patch: { backupBeforeWrite: false },
    });
  });

  it("可开关「只显示有数据的应用」", async () => {
    const result = {
      theme: "system",
      checkUpdatesOnStart: true,
      backupBeforeWrite: true,
      onlyShowDetectedApps: true,
      proxy: "",
      appVersion: "0.4.1",
      repoUrl: "https://github.com/pityfool/Nexum",
      license: "MIT",
      dataDir: "C:/data",
      accountsFile: "C:/data/accounts.json",
      backupsDir: "C:/data/backups",
      backupCount: 0,
      backupBytes: 0,
    };
    invokeMock.mockResolvedValue(result);
    await expect(api.updateSettings({ onlyShowDetectedApps: true })).resolves.toEqual(result);
    expect(invokeMock).toHaveBeenCalledWith("update_settings", {
      patch: { onlyShowDetectedApps: true },
    });
  });
});

describe("OAuth 2.0 API", () => {
  beforeEach(() => invokeMock.mockReset());

  it("发起授权并轮询回调结果", async () => {
    const start = {
      loginId: "nx2_abc",
      platform: "gemini-cli",
      authorizationUri: "https://accounts.google.com/o/oauth2/v2/auth?state=s",
      redirectUri: "http://127.0.0.1:5000/oauth2callback",
      expiresIn: 600,
    };
    invokeMock.mockResolvedValueOnce(start).mockResolvedValueOnce({ done: false });
    await expect(api.oauth2Start("gemini-cli")).resolves.toEqual(start);
    expect(invokeMock).toHaveBeenCalledWith("oauth2_start", { platform: "gemini-cli" });
    await expect(api.oauth2Poll("nx2_abc")).resolves.toEqual({ done: false });
    expect(invokeMock).toHaveBeenCalledWith("oauth2_poll", { loginId: "nx2_abc" });
  });

  it("更新与恢复平台 OAuth 2.0 配置", async () => {
    invokeMock.mockResolvedValueOnce({ platforms: [], configFile: "C:/data/oauth2-config.json" });
    await expect(api.updateOAuth2Config("claude-code", { clientId: "cid" })).resolves.toEqual({
      platforms: [],
      configFile: "C:/data/oauth2-config.json",
    });
    expect(invokeMock).toHaveBeenCalledWith("oauth2_update_config", {
      platform: "claude-code",
      patch: { clientId: "cid" },
    });
    invokeMock.mockResolvedValueOnce({ platforms: [], configFile: "C:/data/oauth2-config.json" });
    await expect(api.resetOAuth2Config("claude-code")).resolves.toEqual({
      platforms: [],
      configFile: "C:/data/oauth2-config.json",
    });
    expect(invokeMock).toHaveBeenCalledWith("oauth2_reset_config", { platform: "claude-code" });
  });
});

describe("自定义模型 API（WorkBuddy / VS Code CodeBuddy 插件）", () => {
  beforeEach(() => invokeMock.mockReset());

  it("原生模型管理透传平台与批量删除参数", async () => {
    invokeMock.mockResolvedValueOnce({ message: "已删除 2 个模型", backup: null, payload: { models: [] } });
    await expect(api.nativePlatformModelsBatchDelete("codex", ["custom/a", "custom/b"])).resolves.toMatchObject({
      message: "已删除 2 个模型",
    });
    expect(invokeMock).toHaveBeenCalledWith("native_platform_models_batch_delete", {
      platform: "codex",
      ids: ["custom/a", "custom/b"],
    });
  });

  it("批量删除模型透传目标与所选 ID", async () => {
    invokeMock.mockResolvedValueOnce({ message: "已删除 2 个模型", backup: null, payload: {} });
    await expect(api.platformModelsBatchDelete("vscode-codebuddy", ["a", "b"])).resolves.toMatchObject({
      message: "已删除 2 个模型",
    });
    expect(invokeMock).toHaveBeenCalledWith("platform_models_batch_delete", {
      target: "vscode-codebuddy",
      ids: ["a", "b"],
    });
  });

  it("保存模型时透传 previousId，便于编辑改 ID", async () => {
    const payload = {
      variant: "cn",
      file: "C:/Users/x/.workbuddy/models.json",
      exists: true,
      count: 1,
      customCount: 1,
      localCount: 0,
      shape: "array",
      models: [],
    };
    invokeMock.mockResolvedValueOnce({ message: "已保存模型「m1」", backup: null, payload });
    await expect(
      api.platformModelsSave("workbuddy-cn", { id: "m1", url: "https://relay.example/v1" }, "old-id")
    ).resolves.toMatchObject({ message: "已保存模型「m1」" });
    expect(invokeMock).toHaveBeenCalledWith("platform_models_save", {
      target: "workbuddy-cn",
      model: { id: "m1", url: "https://relay.example/v1" },
      previousId: "old-id",
    });
    invokeMock.mockResolvedValueOnce({ message: "已保存模型「m2」", backup: null, payload });
    await api.platformModelsSave("workbuddy-ai", { id: "m2", url: "https://relay.example/v1" });
    expect(invokeMock).toHaveBeenLastCalledWith("platform_models_save", {
      target: "workbuddy-ai",
      model: { id: "m2", url: "https://relay.example/v1" },
      previousId: null,
    });
    invokeMock.mockResolvedValueOnce({ message: "已保存模型「m3」", backup: null, payload });
    await api.platformModelsSave("vscode-codebuddy", { id: "m3", url: "https://relay.example/v1" });
    expect(invokeMock).toHaveBeenLastCalledWith("platform_models_save", {
      target: "vscode-codebuddy",
      model: { id: "m3", url: "https://relay.example/v1" },
      previousId: null,
    });
  });

  it("从上游拉取 / 测试连接按约定传参", async () => {
    invokeMock.mockResolvedValueOnce({
      modelsUrl: "https://relay.example/v1/models",
      latencyMs: 88,
      count: 1,
      models: [{ id: "deepseek-v4.1-flash", ownedBy: "custom" }],
    });
    await expect(
      api.platformModelsFetchUpstream("workbuddy-cn", "https://relay.example/v1/chat/completions", null, "m-old")
    ).resolves.toMatchObject({ count: 1 });
    expect(invokeMock).toHaveBeenCalledWith("platform_models_fetch_upstream", {
      target: "workbuddy-cn",
      url: "https://relay.example/v1/chat/completions",
      apiKey: null,
      apiKeyFrom: "m-old",
    });

    invokeMock.mockResolvedValueOnce({
      ok: true,
      mode: "chat",
      endpoint: "https://relay.example/v1/chat/completions",
      model: "deepseek-v4.1-flash",
      status: 200,
      latencyMs: 321,
      reply: "pong",
      note: "",
    });
    const r = await api.platformModelsTest(
      "workbuddy-cn",
      "https://relay.example/v1",
      "deepseek-v4.1-flash",
      false,
      "",
      null,
      "deepseek-v4.1-flash"
    );
    expect(r.ok).toBe(true);
    expect(invokeMock).toHaveBeenLastCalledWith("platform_models_test", {
      target: "workbuddy-cn",
      url: "https://relay.example/v1",
      modelId: "deepseek-v4.1-flash",
      useCustomProtocol: false,
      api: "",
      apiKey: null,
      apiKeyFrom: "deepseek-v4.1-flash",
    });
  });

  it("批量添加与删除模型透传参数", async () => {
    const payload = {
      variant: "vscode-codebuddy",
      file: "C:/Users/x/.codebuddy/models.json",
      exists: true,
      count: 2,
      customCount: 2,
      localCount: 0,
      shape: "array",
      models: [],
    };
    invokeMock.mockResolvedValueOnce({
      message: "已添加 2 个模型",
      backup: "C:/backups/20260101-000000",
      payload,
      added: 2,
      skipped: 0,
    });
    await expect(
      api.platformModelsBatchAdd(
        "vscode-codebuddy",
        [{ id: "a" }, { id: "b" }],
        { url: "https://relay.example/v1", supportsToolCall: true },
        "old"
      )
    ).resolves.toMatchObject({ added: 2, skipped: 0 });
    expect(invokeMock).toHaveBeenCalledWith("platform_models_batch_add", {
      target: "vscode-codebuddy",
      entries: [{ id: "a" }, { id: "b" }],
      template: { url: "https://relay.example/v1", supportsToolCall: true },
      apiKeyFrom: "old",
    });

    invokeMock.mockResolvedValueOnce({
      message: "已删除模型「a」",
      backup: null,
      payload,
    });
    await api.platformModelsDelete("vscode-codebuddy", "a");
    expect(invokeMock).toHaveBeenLastCalledWith("platform_models_delete", {
      target: "vscode-codebuddy",
      id: "a",
    });
  });
});

describe("OAuth 2.0 登录入口白名单", () => {
  it("只有已完成的 Gemini CLI 展示「OAuth 2.0 登录」入口", () => {
    expect([...OAUTH2_LOGIN_PLATFORM_IDS]).toEqual(["gemini-cli"]);
    expect(supportsOAuth2Login("gemini-cli")).toBe(true);
    const notReady = [
      "workbuddy",
      ...TOOL_PLATFORM_IDS,
      ...AGENT_TOOL_PLATFORM_IDS.filter((id) => id !== "gemini-cli"),
    ];
    for (const id of notReady) {
      expect(supportsOAuth2Login(id), `${id} 不应展示 OAuth 2.0 登录入口`).toBe(false);
    }
  });
});

describe("AI 工具账号页「添加账号」入口", () => {
  it("支持 OAuth 2.0 登录时主入口改为「添加账号」，不因未登录本机而禁用", () => {
    const data: AgentAccountsPayload = {
      tool: "gemini-cli",
      accounts: [],
      currentId: null,
      hasLiveConfig: false,
      entries: [],
      notes: [],
      stateFile: "state.json",
      snapshotRoot: "snap",
      backupRoot: "bak",
    };
    const result = agentAccountList(data, { oauth2: true });
    expect(result.primaryAction).toEqual({
      key: "add",
      label: "添加账号",
      icon: "plus",
      disabledReason: null,
    });
    expect(result.empty.primaryLabel).toBe("添加账号");
    expect(result.empty.primaryDisabledReason).toBeNull();
    expect(result.empty.description).toContain("OAuth 2.0 登录");
    // 不支持 OAuth 2.0 的平台保持原有「捕获当前账号」入口
    expect(agentAccountList(data).primaryAction?.label).toBe("捕获当前账号");
  });
});

describe("WorkBuddy 空间目录变更级联提示", () => {
  it("有会话跟随空间目录时提示迁移数量与目标目录", () => {
    expect(
      spaceFolderCascadeNote({ sessions: 4, target: "E:\\project\\Nexum", warnings: [], backup: null })
    ).toBe("，4 条会话的目录已同步为「E:\\project\\Nexum」");
    expect(
      spaceFolderCascadeNote({
        sessions: 1,
        target: "E:\\new",
        warnings: ["正文搬移失败"],
        backup: "C:\\bak",
      })
    ).toBe("，1 条会话的目录已同步为「E:\\new」（正文搬移失败；备份：C:\\bak）");
  });

  it("没有会话需要迁移时返回空串", () => {
    expect(spaceFolderCascadeNote(undefined)).toBe("");
    expect(spaceFolderCascadeNote({ sessions: 0, target: null, warnings: [], backup: null })).toBe("");
  });
});
