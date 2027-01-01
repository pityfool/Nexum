import { describe, expect, it } from "vitest";
import {
  filterMigrateSessions,
  migrateBlockReason,
  migrationSummary,
  migrationTone,
  selectableIds,
} from "@/lib/crossMigrate";
import type { CrossMigrateRunResult, CrossMigrateSession } from "@/lib/api";

type SummaryInput = Pick<
  CrossMigrateRunResult,
  "migrated" | "skipped" | "failed" | "groups" | "sourceTrashed" | "trashFailed" | "targetName"
>;

function summary(over: Partial<SummaryInput> = {}): SummaryInput {
  return {
    migrated: 0,
    skipped: 0,
    failed: [],
    groups: 0,
    sourceTrashed: 0,
    trashFailed: 0,
    targetName: "Codex",
    ...over,
  };
}

function session(over: Partial<CrossMigrateSession> = {}): CrossMigrateSession {
  return {
    id: "s1",
    title: "修复登录问题",
    cwd: "E:/work/demo",
    spaceName: "demo",
    createdAt: 1,
    updatedAt: 2,
    pinned: false,
    migrated: false,
    ...over,
  };
}

describe("crossMigrate 结果文案", () => {
  it("全部成功时汇报迁移数量与目标平台", () => {
    expect(migrationSummary(summary({ migrated: 3 }))).toBe("已迁移 3 条会话到 Codex。");
    expect(migrationTone(summary({ migrated: 3 }))).toBe("ok");
  });

  it("跳过已迁移会话与空间归组一起汇报", () => {
    const s = summary({ migrated: 2, skipped: 1, groups: 1, targetName: "WorkBuddy" });
    expect(migrationSummary(s)).toBe(
      "已迁移 2 条会话到 WorkBuddy，跳过 1 条之前已迁移过的会话，按目录归入或新建了 1 个空间。"
    );
    expect(migrationTone(s)).toBe("ok");
  });

  it("选中的会话全都迁移过时不报错误", () => {
    const s = summary({ skipped: 2 });
    expect(migrationSummary(s)).toBe("选中的会话都已迁移过，无需再次迁移。");
    expect(migrationTone(s)).toBe("ok");
  });

  it("来源移入回收站与失败都如实汇报", () => {
    const s = summary({
      migrated: 2,
      sourceTrashed: 2,
      trashFailed: 1,
      failed: [{ title: "坏的", error: "读不到正文" }],
    });
    expect(migrationSummary(s)).toBe(
      "已迁移 2 条会话到 Codex，1 条失败，来源 2 条会话已移入回收站（可在来源平台回收站恢复），另有 1 条来源会话移入回收站失败。"
    );
    expect(migrationTone(s)).toBe("warn");
  });

  it("一条都没迁移且全失败时判危险", () => {
    const s = summary({ failed: [{ error: "x" }, { error: "y" }] });
    expect(migrationSummary(s)).toBe("没有迁移任何会话，2 条失败。");
    expect(migrationTone(s)).toBe("danger");
  });

  it("一条都没迁移且有条目失败时仍判危险（即使有跳过的）", () => {
    const s = summary({ skipped: 1, failed: [{ error: "x" }] });
    expect(migrationSummary(s)).toBe("没有迁移任何会话，1 条失败。");
    expect(migrationTone(s)).toBe("danger");
  });
});

describe("crossMigrate 会话筛选与勾选", () => {
  const list = [
    session({ id: "a", title: "重构菜单", cwd: "E:/work/Nexum", spaceName: "Nexum" }),
    session({ id: "b", title: "修复登录", cwd: "D:/tmp/demo", spaceName: "demo", migrated: true }),
    session({ id: "c", title: "写文档", cwd: "E:/work/demo", spaceName: null }),
  ];

  it("空查询返回全部，查询匹配标题 / 目录 / 分组名且忽略大小写", () => {
    expect(filterMigrateSessions(list, "  ")).toHaveLength(3);
    expect(filterMigrateSessions(list, "nexum").map((s) => s.id)).toEqual(["a"]);
    expect(filterMigrateSessions(list, "写文档").map((s) => s.id)).toEqual(["c"]);
    expect(filterMigrateSessions(list, "d:/tmp").map((s) => s.id)).toEqual(["b"]);
  });

  it("已迁移的会话不再提供勾选", () => {
    expect(selectableIds(list)).toEqual(["a", "c"]);
  });
});

describe("crossMigrate 迁移前置校验", () => {
  const base = {
    sourceId: "claude-code",
    targetId: "codex",
    targetName: "Codex",
    targetCanTarget: true,
    selectedCount: 2,
    busy: false,
  };

  it("条件满足时放行", () => {
    expect(migrateBlockReason(base)).toBeNull();
  });

  it("目标平台不支持迁入时给出原因", () => {
    const reason = migrateBlockReason({ ...base, targetId: "opencode", targetName: "OpenCode", targetCanTarget: false });
    expect(reason).toBe("OpenCode 暂不支持作为迁移接收方（其会话保存在数据库里，直接写入有损坏风险），请换一个目标平台");
  });

  it("同一平台 / 未勾选 / 正在迁移都拦截", () => {
    expect(migrateBlockReason({ ...base, targetId: "claude-code" })).toBe("来源平台与目标平台不能是同一个平台");
    expect(migrateBlockReason({ ...base, selectedCount: 0 })).toBe("请先勾选要迁移的会话");
    expect(migrateBlockReason({ ...base, busy: true })).toBe("正在迁移，请稍候");
    expect(migrateBlockReason({ ...base, sourceId: "" })).toBe("请先选择来源平台");
    expect(migrateBlockReason({ ...base, targetId: "" })).toBe("请先选择目标平台");
  });

  it("不支持迁入的检查优先于未勾选", () => {
    const reason = migrateBlockReason({
      ...base,
      targetId: "opencode",
      targetName: "OpenCode",
      targetCanTarget: false,
      selectedCount: 0,
    });
    expect(reason).toContain("暂不支持作为迁移接收方");
  });
});
