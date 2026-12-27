/**
 * 工具 / AI Agent 平台空间适配器：空间定义保存在 Nexum 自己的状态文件，
 * CRUD 作用于空间下的全部归属会话（级联语义见 docs/SPACE_CRUD.md）。
 */
import { api, type ToolSpaceItem } from "@/lib/api";
import { folderKey } from "@/lib/platformManifest";
import { cascadeHint, toolSpaceRow } from "./mappers";
import type { BadgeSpec, SpaceAdapter, SpaceListResult } from "./types";

/**
 * 统计会被「合并重复空间」处理的冗余空间数量（与后端 merge_duplicates 口径一致）：
 * 同名（忽略大小写）或绑定了同一归一目录的活跃空间按连通分量聚类，每组除保留项外的数量。
 */
function countDuplicateSpaces(spaces: ToolSpaceItem[]): number {
  const active = spaces.filter((s) => s.active && !s.deleted);
  const parent = new Map<string, string>();
  for (const s of active) parent.set(s.id, s.id);
  const find = (id: string): string => {
    const p = parent.get(id) ?? id;
    if (p === id) return id;
    const root = find(p);
    parent.set(id, root);
    return root;
  };
  const union = (a: string, b: string) => {
    const ra = find(a);
    const rb = find(b);
    if (ra !== rb) parent.set(rb, ra);
  };
  const byName = new Map<string, string[]>();
  const byDir = new Map<string, string[]>();
  for (const s of active) {
    const key = s.name.trim().toLowerCase();
    if (key) {
      const list = byName.get(key) ?? [];
      list.push(s.id);
      byName.set(key, list);
    }
    const seen = new Set<string>();
    for (const f of s.folders) {
      const k = folderKey(f);
      if (k && !seen.has(k)) {
        seen.add(k);
        const list = byDir.get(k) ?? [];
        list.push(s.id);
        byDir.set(k, list);
      }
    }
  }
  for (const list of [...byName.values(), ...byDir.values()]) {
    for (const id of list.slice(1)) union(list[0], id);
  }
  const groups = new Map<string, number>();
  for (const s of active) {
    const root = find(s.id);
    groups.set(root, (groups.get(root) ?? 0) + 1);
  }
  let duplicates = 0;
  for (const size of groups.values()) {
    if (size > 1) duplicates += size - 1;
  }
  return duplicates;
}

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
          return b.updatedAt - a.updatedAt;
        })
        .map(toolSpaceRow);

      const t = data.totals;
      const duplicates = countDuplicateSpaces(data.spaces);
      const headerBadges: BadgeSpec[] = [{ label: `${t.active} 个空间`, tone: "neutral" }];
      if (t.deleted > 0) headerBadges.push({ label: `回收站 ${t.deleted}`, tone: "neutral" });
      if (duplicates > 0) headerBadges.push({ label: `${duplicates} 个重复`, tone: "warn" });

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
        duplicateNotice:
          duplicates > 0
            ? {
                title: `发现 ${duplicates} 个重复的空间`,
                body: "同名或绑定了同一工作目录的空间会重复出现。合并后目录与会话自动归到保留的空间，多余的冗余空间会被移除（执行前自动备份空间状态文件，可从备份回滚）。",
                actionLabel: "一键合并",
              }
            : undefined,
        empty,
        emptyActionLabel: tab === "active" ? "新建空间" : undefined,
        duplicates,
        footerNote: `空间定义保存在 ~/.nexum/tool-spaces.json；还没归属任何空间的会话目录会自动登记成一个空间（与手动新建的空间一样可编辑、置顶、删除与恢复），每个空间行都能直接操作。编辑空间目录时，原目录下归属会话会一并迁移到新目录（真正写回平台原始存储，改写前自动备份）；删除空间会连带把其目录下的活跃会话移入 ${platformName} 的回收站，恢复空间时一并恢复；彻底删除空间会先备份空间状态文件与 ${platformName} 的会话原始数据，再彻底删除该目录下的全部归属会话（含回收站）。`,
      };
      return result;
    },

    async togglePin(row) {
      await api.toolSpaceUpdate(platformId, row.id, { pinned: !row.pinned });
      return row.pinned ? `已取消置顶「${row.name}」` : `已置顶「${row.name}」`;
    },

    async remove(row) {
      const r = await api.toolSpaceDelete(platformId, row.id, false);
      const c = r.cascade;
      if (c && c.failed.length > 0) {
        // 有会话删不掉时后端保留空间，不能提示「已移入回收站」。
        throw `空间「${row.name}」仍有 ${c.failed.length} 条会话未能移入回收站，空间已保留可重试：${c.failed
          .slice(0, 3)
          .join("；")}`;
      }
      const n = c?.sessions ?? 0;
      return cascadeHint(
        n > 0
          ? `已把空间「${row.name}」移入回收站，连带移入 ${n} 条会话`
          : `已把空间「${row.name}」移入回收站`,
        c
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
      return `已彻底删除空间「${row.name}」${
        n > 0 ? `及其 ${n} 条会话` : "（未删除任何会话）"
      }，删除前已备份空间状态文件${c?.backup ? `（${c.backup}）` : ""}`;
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
      secondary:
        "之后在回收站恢复这个空间时，这批被连带移入的会话也会一并恢复；删除空间前就已单独删掉的会话不会被恢复。若有会话未能移入回收站，空间会保留便于重试。",
      tone: "plain",
    }),

    confirmPurge: (row) => ({
      body: row.deleted
        ? `将彻底删除回收站里的空间「${row.name}」，无法恢复：若它的目录仍被活跃空间绑定且本空间没有级联会话，只移除这条冗余空间定义、不删除任何会话；否则会永久删除该空间及其级联会话。删除前会先备份空间状态文件（~/.nexum/backups/tool-spaces/）。`
        : `将彻底删除空间「${row.name}」，无法恢复：空间记录、目录设置以及该目录下的全部归属会话（含已在回收站里的会话）都会被永久删除。删除前会先备份空间状态文件（~/.nexum/backups/tool-spaces/），会话原始数据由各会话模块各自备份；若有会话未能删掉，空间定义会保留以便重试。`,
      tone: "danger",
    }),

    confirmMerge: (result) => ({
      body: `将合并当前平台下的 ${result?.duplicates ?? 0} 个重复空间（同名或绑定同一工作目录）：把它们的目录并入保留的空间，移除冗余空间。`,
      secondary:
        "冗余空间目录下的会话会因目录并入自动归入保留空间（不改写会话数据）。执行前会自动备份空间状态文件，需要回退时可从备份恢复；冗余空间不会留在回收站里被误恢复成重复空间。",
      tone: "plain",
    }),
  };
}
