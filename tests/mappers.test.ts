import { describe, expect, it } from "vitest";
import type {
  AccountItem,
  AgentAccountItem,
  AgentSessionItem,
  SessionItem,
  SpaceItem,
  ToolSessionItem,
  ToolSpaceItem,
} from "@/lib/api";
import {
  agentAccountRow,
  agentSessionRow,
  cascadeHint,
  matchesQuery,
  matchSpaceByWorkspace,
  toolAccountRow,
  toolSessionAccounts,
  toolSessionRow,
  toolSpaceRow,
  workbuddyAccountRow,
  workbuddySessionRow,
  workbuddySpaceRow,
} from "@/lib/adapters/mappers";

function toolSession(patch: Partial<ToolSessionItem> = {}): ToolSessionItem {
  return {
    id: "codebuddy-ide|u1|default|ws1|c1",
    convId: "c1",
    source: "codebuddy-ide",
    uid: "u1",
    accountLabel: "主账号",
    title: "修复登录问题",
    rawTitle: "修复登录问题",
    customTitle: null,
    workspace: "E:\\work\\proj",
    cwdLabel: "proj",
    workspaceHash: "abcdef1234567890",
    createdAt: 1_700_000_000_000,
    lastMessageAt: 1_700_000_100_000,
    messageCount: 12,
    type: "chat",
    model: "claude",
    pinned: false,
    pinnedAt: null,
    deletedAt: null,
    archived: false,
    dbBacked: true,
    canEdit: true,
    ...patch,
  };
}

function agentSession(patch: Partial<AgentSessionItem> = {}): AgentSessionItem {
  return {
    id: "claude-code|sid-123",
    tool: "claude-code",
    toolName: "Claude Code",
    sid: "sid-1234567890",
    title: "重构模块",
    rawTitle: "重构模块",
    customTitle: null,
    projectDir: "/home/a/proj",
    projectName: "proj",
    createdAt: 1_700_000_000_000,
    lastActiveAt: 1_700_000_100_000,
    pinned: false,
    pinnedAt: null,
    deletedAt: null,
    resumeCommand: "claude --resume sid-1234567890",
    sourcePath: "/home/a/.claude/projects/x.jsonl",
    ...patch,
  };
}

function wbSession(patch: Partial<SessionItem> = {}): SessionItem {
  return {
    id: "s1",
    title: "写周报",
    rawTitle: "写周报",
    customTitle: null,
    cwdLabel: "E:\\work\\proj",
    spaceId: "sp1",
    spaceName: "项目空间",
    spaceMissing: false,
    groupId: "g1",
    groupTitle: "本周",
    model: null,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_100_000,
    lastActivityAt: 1_700_000_200_000,
    deleted: false,
    pinned: false,
    cloud: false,
    isPlayground: false,
    hasBody: true,
    ...patch,
  };
}

function toolSpace(patch: Partial<ToolSpaceItem> = {}): ToolSpaceItem {
  return {
    id: "sp1",
    name: "项目空间",
    folders: ["E:\\work\\proj"],
    folderViews: [],
    path: null,
    pinned: false,
    sortOrder: null,
    active: true,
    deleted: false,
    sessionCount: 3,
    folderCount: 1,
    sourceKind: "manual",
    duplicateOf: null,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_100_000,
    ...patch,
  };
}

function wbSpace(patch: Partial<SpaceItem> = {}): SpaceItem {
  return {
    id: "sp1",
    name: "项目空间",
    folders: ["E:\\work\\proj"],
    path: null,
    pinned: false,
    sortOrder: null,
    active: true,
    deleted: false,
    sessionCount: 2,
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_100_000,
    sourceKind: null,
    duplicateOf: null,
    ...patch,
  };
}

function wbAccount(patch: Partial<AccountItem> = {}): AccountItem {
  return {
    uid: "u1",
    name: "主账号",
    avatarUrl: null,
    variant: "cn",
    note: "",
    email: "a@example.com",
    phone: "",
    source: "oauth",
    isCurrent: false,
    shortUid: "u1",
    hasToken: true,
    ...patch,
  };
}

function agentAccount(patch: Partial<AgentAccountItem> = {}): AgentAccountItem {
  return {
    id: "a1",
    name: "公司账号",
    note: "",
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_100_000,
    summary: "a@example.com · Key 末四位 1234",
    files: [],
    isCurrent: false,
    ...patch,
  };
}

describe("matchesQuery", () => {
  it("空关键字恒为 true", () => {
    expect(matchesQuery(["a"], "")).toBe(true);
    expect(matchesQuery(["a"], "   ")).toBe(true);
  });

  it("忽略大小写与首尾空白，忽略空值", () => {
    expect(matchesQuery(["Hello", null, undefined], "  world ")).toBe(false);
    expect(matchesQuery(["Hello", "World"], "  world ")).toBe(true);
    expect(matchesQuery([null, "Path/To/Project"], "project")).toBe(true);
  });
});

describe("toolSessionAccounts", () => {
  it("按 uid 去重并保持首次出现的顺序", () => {
    const list = [
      toolSession({ uid: "b", accountLabel: "B 账号" }),
      toolSession({ uid: "a", accountLabel: "A 账号" }),
      toolSession({ uid: "b", accountLabel: "B 账号（重复）" }),
    ];
    expect(toolSessionAccounts(list)).toEqual([
      { uid: "b", label: "B 账号" },
      { uid: "a", label: "A 账号" },
    ]);
  });
});

describe("toolSessionRow", () => {
  it("映射标题 / 编辑权限 / 徽章 / 元信息", () => {
    const row = toolSessionRow(toolSession(), true);
    expect(row.id).toBe("codebuddy-ide|u1|default|ws1|c1");
    expect(row.title).toBe("修复登录问题");
    expect(row.editable).toBe(true);
    expect(row.deleted).toBe(false);
    expect(row.badges.map((b) => b.label)).toEqual(["claude"]);
    expect(row.meta[0]).toBe("主账号");
    expect(row.meta[1]).toBe("工作区 · proj");
    expect(row.meta[2]).toBe("12 条消息");
    // 展示层不得出现内部类型 / 复合键 / 工作区哈希
    expect(row.meta.join(" ")).not.toContain("chat");
    expect(row.meta.join(" ")).not.toContain("abcdef12");
  });

  it("回收站与旧版索引徽章", () => {
    const row = toolSessionRow(toolSession({ deletedAt: 123, dbBacked: false }), true);
    expect(row.deleted).toBe(true);
    expect(row.badges.map((b) => b.label)).toEqual(["claude", "回收站", "旧版索引"]);
    expect(row.badges.find((b) => b.label === "回收站")?.tone).toBe("danger");
  });

  it("没有可编辑会话时不显示旧版索引徽章，且缺少目录时不暴露工作区哈希", () => {
    const row = toolSessionRow(
      toolSession({ dbBacked: false, cwdLabel: null, workspaceHash: "abcdef1234567890", messageCount: 0 }),
      false
    );
    expect(row.badges.map((b) => b.label)).toEqual(["claude"]);
    expect(row.meta[1]).toBe("未识别工作区");
    expect(row.meta.join(" ")).not.toContain("abcdef12");
    expect(row.meta[2]).toBe("暂无消息");
  });
});

describe("agentSessionRow", () => {
  it("映射工具名徽章与项目元信息，不暴露原始 sid", () => {
    const row = agentSessionRow(agentSession());
    expect(row.badges).toEqual([{ label: "Claude Code", tone: "neutral" }]);
    expect(row.meta[0]).toBe("项目 · proj");
    expect(row.meta.join(" ")).not.toContain("sid-1234");
    expect(row.editable).toBe(true);
  });

  it("会话行时间保留原始时分秒", () => {
    const row = agentSessionRow(
      agentSession({ lastActiveAt: new Date(2020, 5, 7, 13, 45, 9).getTime() })
    );
    expect(row.meta[1]).toBe("2020-06-07 13:45:09");
  });

  it("回收站会话带回收站徽章并显示移入时间", () => {
    const row = agentSessionRow(agentSession({ deletedAt: 1_700_000_300_000, projectName: null }));
    expect(row.deleted).toBe(true);
    expect(row.badges.map((b) => b.label)).toEqual(["回收站", "Claude Code"]);
    expect(row.meta[0]).toBe("未识别项目目录");
    expect(row.meta[2]).toContain("移入回收站");
    expect(row.meta.join(" ")).not.toContain("sid-1234");
  });
});

describe("workbuddySessionRow", () => {
  it("映射云端 / 回收站 / 空间已删除徽章与元信息", () => {
    const row = workbuddySessionRow(
      wbSession({ cloud: true, hasBody: false, isPlayground: true, deleted: true, spaceMissing: true })
    );
    expect(row.badges.map((b) => b.label)).toEqual(["云端", "操练场", "回收站", "空间已删除"]);
    expect(row.meta[0]).toBe("空间 · 项目空间");
    expect(row.meta[1]).toBe("任务 · 本周");
    expect(row.meta[2]).toBe("目录 · E:\\work\\proj");
  });

  it("本地会话缺少正文文件时才标记「无正文」（云端会话不标）", () => {
    const local = workbuddySessionRow(wbSession({ cloud: false, hasBody: false }));
    expect(local.badges.map((b) => b.label)).toEqual(["无正文"]);
    const cloud = workbuddySessionRow(wbSession({ cloud: true, hasBody: false }));
    expect(cloud.badges.map((b) => b.label)).toEqual(["云端"]);
  });

  it("缺失空间 / 任务分组时给出占位说明", () => {
    const row = workbuddySessionRow(wbSession({ spaceName: null, groupTitle: null, cwdLabel: "" }));
    expect(row.meta[0]).toBe("未归入空间");
    expect(row.meta).not.toContain("任务 · null");
    expect(row.meta).not.toContain("目录 · ");
  });
});

describe("toolSpaceRow", () => {
  it("所有空间行都可编辑（没有只读的自动分组）", () => {
    const manual = toolSpaceRow(toolSpace());
    expect(manual.editable).toBe(true);
    expect(manual.folders).toBeNull();
    expect(manual.meta[0]).toBe("1 个目录 · 3 条会话");
    expect(manual.meta[1]).toBe("E:\\work\\proj");
    // 未置顶 / 未删除时不带多余徽章（与 WorkBuddy 空间行结构一致）
    expect(manual.badges).toEqual([]);

    // 即使旧数据里带 sourceKind: "auto"，也按普通空间对待：可编辑且不显示只读「自动」徽章
    const legacy = toolSpaceRow(toolSpace({ sourceKind: "auto" }));
    expect(legacy.editable).toBe(true);
    expect(legacy.badges.map((b) => b.label)).not.toContain("自动");
  });

  it("置顶 / 回收站徽章", () => {
    const row = toolSpaceRow(toolSpace({ pinned: true, deleted: true }));
    const pin = row.badges.find((b) => b.label === "置顶");
    expect(pin?.icon).toBe("pin");
    expect(pin?.tone).toBe("accent");
    expect(row.badges.find((b) => b.label === "回收站")?.tone).toBe("danger");
    expect(row.deleted).toBe(true);
  });
});

describe("workbuddySpaceRow", () => {
  it("重复空间高亮并提示合并去向", () => {
    const row = workbuddySpaceRow(wbSpace({ name: "旧空间", duplicateOf: "sp-main" }), "主空间");
    expect(row.highlight).toBe("warn");
    expect(row.note).toContain("主空间");
    expect(row.badges.find((b) => b.label === "重复")?.tone).toBe("warn");
  });

  it("非重复空间不高亮，缺少规范名时用兜底文案", () => {
    const normal = workbuddySpaceRow(wbSpace({ name: "正常空间" }), null);
    expect(normal.highlight).toBeNull();
    expect(normal.note).toBeNull();

    const dup = workbuddySpaceRow(wbSpace({ duplicateOf: "missing" }), null);
    expect(dup.note).toContain("同名分组");
  });
});

describe("cascadeHint", () => {
  it("无级联失败时原样返回基础文案", () => {
    expect(cascadeHint("已删除", undefined)).toBe("已删除");
    expect(cascadeHint("已删除", { failed: [] } as never)).toBe("已删除");
  });

  it("有失败会话时附带最多 3 条友文明细与总数", () => {
    const cascade = { failed: ["未找到会话文件", "正文搬移失败", "恢复失败", "备份失败", "目录不可写"] } as never;
    const text = cascadeHint("已删除", cascade);
    expect(text).toBe("已删除；仍有会话未能处理，可稍后重试：未找到会话文件；正文搬移失败；恢复失败 等 5 条");
  });
});

describe("workbuddyAccountRow", () => {
  it("映射版本徽章、当前登录与来源副标题", () => {
    const row = workbuddyAccountRow(wbAccount({ isCurrent: true, note: "公司订阅" }));
    expect(row.id).toBe("u1");
    expect(row.canSwitch).toBe(true);
    expect(row.subtitle).toBe("a@example.com");
    expect(row.meta).toEqual(["公司订阅"]);
    expect(row.badges.map((b) => b.label)).toEqual(["国内版", "当前登录"]);
    expect(row.badges.find((b) => b.label === "当前登录")?.dot).toBe(true);
  });

  it("无凭据账号标记「仅迁移」且不可切换", () => {
    const row = workbuddyAccountRow(
      wbAccount({ variant: "ai", hasToken: false, source: "migrate", email: "", phone: "", name: "迁移目标" })
    );
    expect(row.canSwitch).toBe(false);
    expect(row.subtitle).toBe("仅作迁移目标");
    expect(row.badges.map((b) => b.label)).toEqual(["国际版", "仅迁移"]);
  });

  it("手机号与名称相同时回退到来源文案", () => {
    const row = workbuddyAccountRow(
      wbAccount({ name: "138****8000", phone: "138****8000", email: "", source: "capture" })
    );
    expect(row.subtitle).toBe("已保存登录凭据");
  });

  it("凭据异常时追加有效期徽章，正常 / 无法判断时不加", () => {
    const expired = workbuddyAccountRow(
      wbAccount({
        credential: { state: "expired", expiresAt: 1_700_000_000_000, refreshExpiresAt: null, hasRefresh: false },
      })
    );
    expect(expired.badges.map((b) => b.label)).toEqual(["国内版", "登录已过期"]);
    expect(expired.badges.find((b) => b.label === "登录已过期")?.tone).toBe("danger");

    const refreshable = workbuddyAccountRow(
      wbAccount({ credential: { state: "refreshable", expiresAt: 1, refreshExpiresAt: null, hasRefresh: true } })
    );
    expect(refreshable.badges.map((b) => b.label)).toEqual(["国内版", "已到期 · 可续期"]);

    const valid = workbuddyAccountRow(wbAccount({ credential: { state: "valid", hasRefresh: false } }));
    expect(valid.badges.map((b) => b.label)).toEqual(["国内版"]);

    const unknown = workbuddyAccountRow(wbAccount({ credential: { state: "unknown", hasRefresh: false } }));
    expect(unknown.badges.map((b) => b.label)).toEqual(["国内版"]);
  });

  it("行内「刷新 Token」控件：过期显示掉线，联网校验通过后恢复", () => {
    const expired = workbuddyAccountRow(
      wbAccount({
        plainToken: true,
        credential: { state: "expired", expiresAt: 1_700_000_000_000, refreshExpiresAt: null, hasRefresh: false },
      })
    );
    expect(expired.tokenControl).toMatchObject({ offline: true, canRefresh: true });

    const refreshed = workbuddyAccountRow(
      wbAccount({
        plainToken: true,
        credential: { state: "expired", expiresAt: 1_700_000_000_000, refreshExpiresAt: null, hasRefresh: false },
      }),
      { outcome: "valid", httpStatus: 200, message: "联网校验通过：平台确认该凭据有效", checkedAt: 1 }
    );
    expect(refreshed.tokenControl?.offline).toBe(false);
    expect(refreshed.tokenControl?.hint).toContain("联网校验通过");

    // 加密凭据无法联网刷新：控件禁用并给出原因（本地过期时显示掉线）
    const encryptedValid = workbuddyAccountRow(
      wbAccount({ plainToken: false, credential: { state: "valid", hasRefresh: false } })
    );
    expect(encryptedValid.tokenControl).toMatchObject({ offline: false, canRefresh: false });
    expect(encryptedValid.tokenControl?.disabledReason).toContain("加密");
    const encryptedExpired = workbuddyAccountRow(
      wbAccount({ plainToken: false, credential: { state: "expired", hasRefresh: false } })
    );
    expect(encryptedExpired.tokenControl).toMatchObject({ offline: true, canRefresh: false });
    expect(encryptedExpired.tokenControl?.disabledReason).toContain("加密");
  });
});

describe("agentAccountRow", () => {
  it("映射当前使用徽章、摘要与文件元信息", () => {
    const row = agentAccountRow(
      agentAccount({ isCurrent: true, updatedAt: 0, files: [{ key: "auth", path: "x", size: 1, hash: "h" }], note: "备用" })
    );
    expect(row.canSwitch).toBe(false);
    expect(row.badges).toEqual([{ label: "当前使用", tone: "ok", dot: true }]);
    expect(row.subtitle).toBe("a@example.com · Key 末四位 1234");
    expect(row.meta).toEqual(["备用", "1 个文件"]);
  });

  it("缺少摘要时回退到配置文件数量", () => {
    const row = agentAccountRow(agentAccount({ summary: "", files: [] }));
    expect(row.subtitle).toBe("0 个配置文件");
    expect(row.canSwitch).toBe(true);
  });

  it("凭据即将过期时追加提醒徽章", () => {
    const row = agentAccountRow(
      agentAccount({
        credential: { state: "expiring", expiresAt: 1_800_000_000_000, refreshExpiresAt: null, hasRefresh: true },
      })
    );
    expect(row.badges.map((b) => b.label)).toEqual(["凭据即将过期"]);
    expect(row.badges[0].tone).toBe("warn");
  });

  it("行内「刷新 Token」控件依据平台是否支持联网校验决定", () => {
    const expired = agentAccount({
      credential: { state: "expired", expiresAt: 1_700_000_000_000, refreshExpiresAt: null, hasRefresh: false },
    });
    const supported = agentAccountRow(expired, { canRefresh: true });
    expect(supported.tokenControl).toMatchObject({ offline: true, canRefresh: true });

    // 联网校验判定失效 → 掉线；平台确认有效 → 恢复
    expect(
      agentAccountRow(agentAccount({ credential: { state: "valid", hasRefresh: false } }), {
        canRefresh: true,
        probe: { outcome: "invalid", httpStatus: 401, message: "平台判定该凭据已失效", checkedAt: 1 },
      }).tokenControl?.offline
    ).toBe(true);
    expect(
      agentAccountRow(expired, {
        canRefresh: true,
        probe: { outcome: "valid", httpStatus: 200, message: "联网校验通过", checkedAt: 1 },
      }).tokenControl?.offline
    ).toBe(false);

    // 不支持的平台：保留禁用控件并说明原因；过期时显示掉线
    expect(
      agentAccountRow(agentAccount({ credential: { state: "valid", hasRefresh: false } }), {
        canRefresh: false,
      }).tokenControl
    ).toMatchObject({ offline: false, canRefresh: false });
    const unsupportedExpired = agentAccountRow(expired, { canRefresh: false });
    expect(unsupportedExpired.tokenControl).toMatchObject({ offline: true, canRefresh: false });
    expect(unsupportedExpired.tokenControl?.disabledReason).toContain("不支持");
  });
});

describe("matchSpaceByWorkspace", () => {
  const spaces = [
    { id: "sp1", name: "项目 A", folders: ["E:\\work\\a", "e:/work/a-2"] },
    { id: "sp2", name: "项目 B", folders: ["E:\\work\\b\\"] },
  ];

  it("按工作目录匹配所属空间（忽略大小写与分隔符差异）", () => {
    expect(matchSpaceByWorkspace(spaces, "e:/WORK/A")?.id).toBe("sp1");
    expect(matchSpaceByWorkspace(spaces, "E:\\work\\a-2\\")?.id).toBe("sp1");
    expect(matchSpaceByWorkspace(spaces, "E:\\work\\b")?.id).toBe("sp2");
  });

  it("空目录 / 文件目录 / 未绑定空间时返回 null", () => {
    expect(matchSpaceByWorkspace(spaces, "")).toBeNull();
    expect(matchSpaceByWorkspace(spaces, null)).toBeNull();
    expect(matchSpaceByWorkspace(spaces, "E:\\work\\c")).toBeNull();
    expect(matchSpaceByWorkspace(spaces, "E:\\work\\a\\子目录")).toBeNull();
  });
});

describe("工具平台账号行", () => {
  function account(patch: Partial<AccountItem> = {}): AccountItem {
    return {
      uid: "u1",
      name: "账号一",
      avatarUrl: null,
      variant: "cn",
      note: "",
      email: "a@example.com",
      phone: "",
      source: "oauth",
      isCurrent: false,
      shortUid: "u1",
      hasToken: true,
      plainToken: true,
      ...patch,
    };
  }

  it("toolAccountRow 产出徽章、目标标签与切换禁用原因", () => {
    const row = toolAccountRow(account(), {
      current: true,
      targetLabel: "CodeBuddy CN",
      disabledReason: "未检测到 CodeBuddy CN 安装",
    });
    expect(row.id).toBe("u1");
    expect(row.badges.map((b) => b.label)).toEqual(["国内版", "当前"]);
    expect(row.subtitle).toBe("a@example.com");
    expect(row.meta).toEqual(["目标 CodeBuddy CN"]);
    expect(row.canSwitch).toBe(false);
    expect(row.switchDisabledReason).toBe("未检测到 CodeBuddy CN 安装");

    const enc = toolAccountRow(account({ variant: "ai", plainToken: false, email: "" }), { current: false });
    expect(enc.badges.map((b) => b.label)).toEqual(["国际版", "加密凭据"]);
    expect(enc.subtitle).toBe("本机账号");
    expect(enc.subtitle).not.toContain("u1");
    expect(enc.meta).toEqual([]);
    expect(enc.canSwitch).toBe(true);
    expect(enc.switchDisabledReason).toBeNull();
  });

  it("toolAccountRow 对过期凭据追加徽章", () => {
    const row = toolAccountRow(
      account({
        credential: { state: "expired", expiresAt: 1_700_000_000_000, refreshExpiresAt: null, hasRefresh: false },
      }),
      { current: false }
    );
    expect(row.badges.map((b) => b.label)).toEqual(["国内版", "登录已过期"]);
    expect(row.badges.find((b) => b.label === "登录已过期")?.tone).toBe("danger");
    expect(row.tokenControl?.offline).toBe(true);
  });

  it("toolAccountRow 支持带入联网校验结果刷新控件状态", () => {
    const row = toolAccountRow(
      account({
        plainToken: true,
        credential: { state: "expired", expiresAt: 1_700_000_000_000, refreshExpiresAt: null, hasRefresh: false },
      }),
      {
        current: false,
        probe: { outcome: "valid", httpStatus: 200, message: "联网校验通过：平台确认该凭据有效", checkedAt: 1 },
      }
    );
    expect(row.tokenControl).toMatchObject({ offline: false, canRefresh: true });
  });
});
