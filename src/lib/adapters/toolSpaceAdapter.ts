/**
 * 工具 / AI Agent 平台空间适配器：空间定义保存在 Nexum 自己的状态文件，
 * CRUD 作用于空间下的全部归属会话（级联语义见 docs/SPACE_CRUD.md）。
 */
import { api, type ToolSpaceItem } from "@/lib/api";
import { cascadeHint, toolSpaceRow } from "./mappers";
import type { BadgeSpec, SpaceAdapter, SpaceListResult } from "./types";

export function createToolSpaceAdapter(platformId: string, platformName: string): SpaceAdapter<ToolSpaceItem> {
  return {
    async list({ tab, query }) {
      const data = await api.toolSpacesList(platformId);
      const q = query.trim().toLowerCase();
      const rows = data.spaces
        .filter((s) => (tab === "trash" ? s.deleted : s.active && !s.deleted))
        .filter((s) => !q || [s.name, ...s.folders].some((v) => v.toLowerCase().includes(q)))
        .sort((a, b) => {
          if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
          if (a.sourceKind !== b.sourceKind) return a.sourceKind === "manual" ? -1 : 1;
          return b.updatedAt - a.updatedAt;
        })
        .map(toolSpaceRow);

      const t = data.totals;
      const headerBadges: BadgeSpec[] = [{ label: `${t.active} 个空间`, tone: "neutral" }];
      if (t.auto > 0) headerBadges.push({ label: `自动 ${t.auto}`, tone: "neutral" });
      if (t.deleted > 0) headerBadges.push({ label: `回收站 ${t.deleted}`, tone: "neutral" });

      const empty =
        tab === "trash"
          ? { title: "回收站是空的", description: "删除的空间会先进回收站，可在这里恢复或彻底删除" }
          : q
            ? { title: "没有符合条件的空间", description: "试试清空搜索词" }
            : {
                title: "还没有空间",
                description: `新建一个空间并绑定工作目录后，${platformName} 里该目录下的会话会自动归入`,
              };

      const result: SpaceListResult<ToolSpaceItem> = {
        rows,
        headerBadges,
        tabCounts: { active: t.active, deleted: t.deleted },
        empty,
        footerNote: `空间定义保存在 ~/.nexum/tool-spaces.json；「自动」分组是还没绑定到任何空间的目录，按会话所在目录实时聚合、只读。删除空间会连带把其目录下的活跃会话移入 ${platformName} 的回收站，恢复空间时一并恢复；彻底删除空间会先备份空间状态文件与 ${platformName} 的会话原始数据，再彻底删除该目录下的全部归属会话（含回收站）。`,
      };
      return result;
    },

    async togglePin(row) {
      if (row.raw.sourceKind === "auto") return "";
      await api.toolSpaceUpdate(platformId, row.id, { pinned: !row.pinned });
      return row.pinned ? `已取消置顶「${row.name}」` : `已置顶「${row.name}」`;
    },

    async remove(row) {
      const r = await api.toolSpaceDelete(platformId, row.id, false);
      const n = r.cascade?.sessions ?? 0;
      return cascadeHint(
        n > 0
          ? `已把空间「${row.name}」移入回收站，连带移入 ${n} 条会话`
          : `已把空间「${row.name}」移入回收站`,
        r.cascade
      );
    },

    async purge(row) {
      const r = await api.toolSpacePurge(platformId, row.id);
      const c = r.cascade;
      const n = c?.sessions ?? 0;
      if (c && c.failed.length > 0) {
        // 有会话没删干净时后端会保留空间定义，便于重试。
        throw `空间「${row.name}」仍有 ${c.failed.length} 条会话未能彻底删除，空间已保留可重试：${c.failed
          .slice(0, 3)
          .join("；")}`;
      }
      return `已彻底删除空间「${row.name}」${n > 0 ? `及其 ${n} 条会话` : ""}，删除前已备份空间状态文件${
        c?.backup ? `（${c.backup}）` : ""
      }`;
    },

    async restore(row) {
      const r = await api.toolSpaceDelete(platformId, row.id, true);
      const n = r.cascade?.sessions ?? 0;
      return cascadeHint(
        n > 0 ? `已恢复空间「${row.name}」，连带恢复 ${n} 条会话` : `已恢复空间「${row.name}」`,
        r.cascade
      );
    },

    async merge() {
      const r = await api.toolSpacesMergeDuplicates(platformId);
      return {
        message:
          r.mergedGroups > 0
            ? `已合并 ${r.mergedSpaces} 个重复空间（${r.mergedGroups} 组）${
                r.movedSessions > 0 ? `，${r.movedSessions} 条会话随目录自动归入保留空间` : ""
              }`
            : "没有需要合并的重复空间",
      };
    },

    confirmDelete: (row) => ({
      body: `将把空间「${row.name}」移入回收站，并把它目录下的活跃会话一并移入 ${platformName} 的回收站。`,
      secondary: "之后在回收站恢复这个空间时，这批被连带移入的会话也会一并恢复；删除空间前就已单独删掉的会话不会被恢复。",
      tone: "plain",
    }),

    confirmPurge: (row) => ({
      body: `将彻底删除空间「${row.name}」，无法恢复：空间记录、目录设置以及该目录下的全部归属会话（含已在回收站里的会话）都会被永久删除。删除前会先备份空间状态文件（~/.nexum/backups/tool-spaces/），会话原始数据由各会话模块各自备份；若有会话未能删掉，空间定义会保留以便重试。`,
      tone: "danger",
    }),

    confirmMerge: () => ({
      body: "将合并同名（忽略大小写）且目录有重叠的空间：把它们的目录并入保留的那个空间，冗余空间移入回收站。",
      secondary:
        "冗余空间目录下的会话会因目录并入自动归入保留空间（不改写会话数据）。执行前会自动备份空间状态文件；被合并的空间可以在回收站里恢复。",
      tone: "plain",
    }),
  };
}
