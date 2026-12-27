/**
 * WorkBuddy 空间适配器：空间是 WorkBuddy 真实数据库里的项目分组（按账号隔离），
 * 级联语义由后端处理（删除空间后会话变为未分组）。
 */
import { api, type SpaceItem, type Variant } from "@/lib/api";
import { workbuddySpaceRow } from "./mappers";
import type { BadgeSpec, SpaceAdapter, SpaceListResult } from "./types";

export function createWorkbuddySpaceAdapter(variant: Variant, uid: string): SpaceAdapter<SpaceItem> {
  return {
    async list({ tab }) {
      const data = await api.spacesList(variant, uid);
      const canonicalName = (id: string | null) =>
        id ? data.spaces.find((s) => s.id === id)?.name ?? null : null;
      const rows = (tab === "trash" ? data.spaces.filter((s) => s.deleted) : data.spaces.filter((s) => s.active)).map(
        (s) => workbuddySpaceRow(s, s.duplicateOf ? canonicalName(s.duplicateOf) : null)
      );

      const totals = data.totals;
      const headerBadges: BadgeSpec[] = [{ label: `${totals.active} 个空间`, tone: "neutral" }];
      if (totals.deleted > 0) headerBadges.push({ label: `回收站 ${totals.deleted}`, tone: "neutral" });
      if (totals.duplicates > 0) headerBadges.push({ label: `${totals.duplicates} 个重复`, tone: "warn" });

      const result: SpaceListResult<SpaceItem> = {
        rows,
        headerBadges,
        duplicateNotice:
          totals.duplicates > 0
            ? {
                title: `发现 ${totals.duplicates} 个重复的空间分组`,
                body: "同名且目录相同（或一方没填目录）的空间会让侧栏出现同名分组，其中一个是空壳。合并后会话会归到同一个分组，多余的空壳会移入回收站。",
                actionLabel: "一键合并",
              }
            : undefined,
        empty:
          tab === "trash"
            ? { title: "回收站是空的", description: "删除的空间会先进入回收站，可在这里恢复或彻底删除" }
            : {
                title: "这个账号还没有空间分组",
                description: "新建一个空间并填上项目目录，之后对应目录下的会话就会自动归入该分组",
              },
        emptyActionLabel: tab === "active" ? "新建空间" : undefined,
        footerNote:
          "点击空间可查看其中的会话与目录，点击会话可查看对话内容。删除空间只会把它移入回收站，里面的会话会变成「未分组」，不会删除会话；彻底删除空间前会自动备份数据库。",
        duplicates: totals.duplicates,
      };
      return result;
    },

    async remove(row) {
      const r = await api.spaceDelete(variant, row.id);
      return `已删除空间「${row.name}」` + (r.clearedSessions > 0 ? `，${r.clearedSessions} 条会话已变为未分组` : "");
    },

    async purge(row) {
      await api.spacePurge(variant, row.id);
      return `已彻底删除空间「${row.name}」，操作前已自动备份数据库`;
    },

    async restore(row) {
      await api.spaceRestore(variant, row.id);
      return `已恢复空间「${row.name}」`;
    },

    async merge() {
      const r = await api.spacesMergeDuplicates(variant, uid);
      return {
        message:
          r.mergedSpaces > 0
            ? `已合并 ${r.mergedSpaces} 个重复空间（${r.mergedGroups} 组），迁移 ${r.movedSessions} 条会话引用`
            : "没有需要合并的重复空间",
        notice:
          r.mergedSpaces > 0
            ? `已合并 ${r.mergedSpaces} 个重复空间（${r.mergedGroups} 组），${r.movedSessions} 条会话的归属已调整。原数据库已备份，可在设置页打开备份目录查看。`
            : undefined,
      };
    },

    confirmDelete: (row) => ({
      body: `将把空间「${row.name}」移入回收站${
        row.raw.sessionCount > 0 ? `，其中的 ${row.raw.sessionCount} 条会话会变为「未分组」` : ""
      }。`,
      secondary: "会话本身不会被删除，之后可以在回收站恢复这个空间。",
      tone: "plain",
    }),

    confirmPurge: (row) => ({
      body: `将彻底删除空间「${row.name}」，无法恢复：空间记录与目录设置会被永久移除，其下会话变为未分组。删除前会自动备份当前数据库。`,
      tone: "danger",
    }),

    confirmMerge: (result) => ({
      body: `将合并当前账号下的 ${result?.duplicates ?? 0} 个重复空间（同名且目录相同，或一方未填目录）：会话引用会归到保留的那个分组，多余的空壳分组移入回收站。`,
      secondary: "执行前会自动备份当前数据库；被合并的空壳可以在回收站里恢复。",
      tone: "plain",
    }),
  };
}
