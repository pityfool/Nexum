import type { CrossMigrateRunResult, CrossMigrateSession } from "./api";

type SummaryInput = Pick<
  CrossMigrateRunResult,
  "migrated" | "skipped" | "failed" | "groups" | "sourceTrashed" | "trashFailed" | "targetName"
>;

/**
 * 迁移结果的一句话中文说明（供结果提示条与单测共用）：
 * 迁移语义——写入目标平台后来源会话移入来源平台回收站，并汇报跳过 / 失败 / 空间归组情况。
 */
export function migrationSummary(r: SummaryInput): string {
  const parts: string[] = [];
  if (r.migrated > 0) {
    parts.push(`已迁移 ${r.migrated} 条会话到 ${r.targetName}`);
    if (r.skipped > 0) parts.push(`跳过 ${r.skipped} 条之前已迁移过的会话`);
  } else if (r.skipped > 0 && r.failed.length === 0) {
    parts.push("选中的会话都已迁移过，无需再次迁移");
  } else {
    parts.push("没有迁移任何会话");
  }
  if (r.failed.length > 0) parts.push(`${r.failed.length} 条失败`);
  if (r.groups > 0) parts.push(`按目录归入或新建了 ${r.groups} 个空间`);
  if (r.sourceTrashed > 0) {
    parts.push(`来源 ${r.sourceTrashed} 条会话已移入回收站（可在来源平台回收站恢复）`);
  }
  if (r.trashFailed > 0) parts.push(`另有 ${r.trashFailed} 条来源会话移入回收站失败`);
  return `${parts.join("，")}。`;
}

/** 结果提示条的语义色：全失败 → 危险；部分失败或来源回收站失败 → 警告；其余 → 成功。 */
export function migrationTone(r: SummaryInput): "ok" | "warn" | "danger" {
  if (r.migrated === 0 && r.failed.length > 0) return "danger";
  if (r.failed.length > 0 || r.trashFailed > 0) return "warn";
  return "ok";
}

/** 按标题 / 工作目录 / 分组名过滤来源会话（忽略大小写与首尾空格）。 */
export function filterMigrateSessions(
  sessions: CrossMigrateSession[],
  query: string
): CrossMigrateSession[] {
  const q = query.trim().toLowerCase();
  if (!q) return sessions;
  return sessions.filter((s) =>
    `${s.title}\n${s.cwd ?? ""}\n${s.spaceName ?? ""}`.toLowerCase().includes(q)
  );
}

/** 当前列表里还能勾选的会话 id（已迁移到当前目标平台的不再提供勾选）。 */
export function selectableIds(sessions: CrossMigrateSession[]): string[] {
  return sessions.filter((s) => !s.migrated).map((s) => s.id);
}

export interface MigrateGate {
  sourceId: string;
  targetId: string;
  targetName: string;
  targetCanTarget: boolean;
  selectedCount: number;
  busy?: boolean;
}

/** 判断当前选择是否允许开始迁移；返回 null 表示可以迁移，否则返回面向用户的原因。 */
export function migrateBlockReason(g: MigrateGate): string | null {
  if (!g.sourceId) return "请先选择来源平台";
  if (!g.targetId) return "请先选择目标平台";
  if (g.sourceId === g.targetId) return "来源平台与目标平台不能是同一个平台";
  if (!g.targetCanTarget) {
    return `${g.targetName || "该平台"} 暂不支持作为迁移接收方（其会话保存在数据库里，直接写入有损坏风险），请换一个目标平台`;
  }
  if (g.busy) return "正在迁移，请稍候";
  if (g.selectedCount === 0) return "请先勾选要迁移的会话";
  return null;
}
