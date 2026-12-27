import { beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import type {
  AccountsPayload,
  AgentAccountsPayload,
  SessionListPayload,
  SpaceListPayload,
  ToolSessionsPayload,
  ToolSpaceItem,
  ToolSpaceListPayload,
} from "@/lib/api";
import { AGENT_CAPTURE_DISABLED_HINT, agentAccountList } from "@/lib/adapters/agentAccountAdapter";
import { createToolSessionAdapter } from "@/lib/adapters/toolSessionAdapter";
import { createToolSpaceAdapter } from "@/lib/adapters/toolSpaceAdapter";
import { workbuddyAccountList } from "@/lib/adapters/workbuddyAccountAdapter";
import { createWorkbuddySessionAdapter } from "@/lib/adapters/workbuddySessionAdapter";
import { createWorkbuddySpaceAdapter } from "@/lib/adapters/workbuddySpaceAdapter";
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
    invokeMock.mockResolvedValue(payload);
    const adapter = createToolSessionAdapter("codebuddy-ide");

    const all = await adapter.list({ query: "", tab: "active", filters: {} });
    expect(invokeMock).toHaveBeenCalledWith("tool_sessions_list", { source: "codebuddy-ide" });
    expect(all.rows.map((r) => r.id)).toEqual(["1", "3"]);
    expect(all.counts).toEqual({ active: 2, deleted: 1 });
    expect(all.canEdit).toBe(true);
    expect((all.meta as { accounts: { uid: string }[] }).accounts.map((a) => a.uid)).toEqual(["u1", "u2"]);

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

  it("按页签筛选、搜索并按「置顶 → 手动优先 → 最近更新」排序", async () => {
    const spaces = [
      toolSpace("manual-old", { updatedAt: 100 }),
      toolSpace("pinned", { pinned: true, updatedAt: 50 }),
      toolSpace("auto", { sourceKind: "auto", updatedAt: 300 }),
      toolSpace("deleted", { deleted: true, active: false }),
      toolSpace("inactive", { active: false }),
    ];
    invokeMock.mockResolvedValue(listPayload(spaces));
    const adapter = createToolSpaceAdapter("codebuddy-ide", "CodeBuddy IDE");

    const active = await adapter.list({ tab: "active", query: "" });
    expect(invokeMock).toHaveBeenCalledWith("tool_spaces_list", { platform: "codebuddy-ide" });
    expect(active.rows.map((r) => r.id)).toEqual(["pinned", "manual-old", "auto"]);
    expect(active.tabCounts).toEqual({ active: 3, deleted: 1 });
    expect(active.headerBadges.map((b) => b.label)).toEqual(["3 个空间", "自动 1", "回收站 1"]);
    expect(active.footerNote).toContain("~/.nexum/tool-spaces.json");

    const trash = await adapter.list({ tab: "trash", query: "" });
    expect(trash.rows.map((r) => r.id)).toEqual(["deleted"]);
    expect(trash.empty.title).toBe("回收站是空的");

    const searched = await adapter.list({ tab: "active", query: "WORK\\AUTO" });
    expect(searched.rows.map((r) => r.id)).toEqual(["auto"]);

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
  });

  it("自动分组的虚拟空间不参与置顶（直接返回空串且不调用后端）", async () => {
    const adapter = createToolSpaceAdapter("codebuddy-ide", "CodeBuddy IDE");
    const row = {
      id: "auto",
      raw: toolSpace("auto", { sourceKind: "auto" }),
      name: "auto",
      pinned: false,
      deleted: false,
      editable: false,
      badges: [],
      folders: null,
      meta: [],
    } satisfies SpaceRow<ToolSpaceItem>;
    await expect(adapter.togglePin?.(row)).resolves.toBe("");
    expect(invokeMock).not.toHaveBeenCalled();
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
    expect(merge.secondary).toContain("回收站里恢复");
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
