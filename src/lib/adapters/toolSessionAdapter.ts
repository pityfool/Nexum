/**
 * 工具平台（VS Code CodeBuddy 插件 / CodeBuddy IDE / CodeBuddy CLI）会话适配器：
 * 把 `api.toolSessions*` 的数据与操作映射成 `SessionsView` 需要的统一模型。
 */
import { api, type ToolSessionItem } from "@/lib/api";
import { toolSourceOf } from "@/lib/platformManifest";
import { matchesQuery, toolSessionAccounts, toolSessionRow } from "./mappers";
import type { SessionAdapter } from "./types";

/** 工具平台会话可选的所属空间（来自空间管理里仍然活跃的空间，与空间管理页同一份数据）。 */
export interface ToolSessionSpace {
  id: string;
  name: string;
  folders: string[];
  pinned: boolean;
}

/** 工具会话列表附带的筛选 / 归属元数据。 */
export interface ToolSessionMeta {
  accounts: { uid: string; label: string }[];
  spaces: ToolSessionSpace[];
}

export function createToolSessionAdapter(platformId: string): SessionAdapter<ToolSessionItem> {
  const source = toolSourceOf(platformId);

  return {
    async list({ query, tab, filters }) {
      // 空间列表用于「编辑会话 → 所属空间」：归属按工作目录匹配，与空间管理页同源。
      const trimmedQuery = query.trim();
      const [r, spaceRes] = await Promise.all([
        trimmedQuery ? api.toolSessionsList(source, trimmedQuery) : api.toolSessionsList(source),
        Promise.resolve().then(() => api.toolSpacesList(platformId)).catch(() => null),
      ]);
      const spaces: ToolSessionSpace[] = (spaceRes?.spaces ?? [])
        .filter((s) => s.active && !s.deleted)
        .map((s) => ({ id: s.id, name: s.name, folders: s.folders, pinned: s.pinned }));
      const sessions = r.sessions;
      // 账号下拉与页签计数始终用全量口径（后端返回的 accounts / countsByUid），不受搜索词影响；
      // 旧版后端或测试桩没有这些字段时回退到本地按当前返回列表计算。
      const accounts = r.accounts ?? toolSessionAccounts(sessions);
      const uidFilter = filters.uid ?? "all";
      const scoped = sessions.filter((s) => uidFilter === "all" || s.uid === uidFilter);

      let active = 0;
      let deleted = 0;
      if (r.countsByUid) {
        const entries =
          uidFilter === "all" ? Object.values(r.countsByUid) : [r.countsByUid[uidFilter] ?? { active: 0, deleted: 0 }];
        for (const c of entries) {
          active += c.active;
          deleted += c.deleted;
        }
      } else {
        for (const s of scoped) {
          if (s.deletedAt !== null) deleted += 1;
          else active += 1;
        }
      }

      const editable = sessions.some((s) => s.canEdit);
      const rows = scoped
        .filter((s) => (tab === "trash" ? s.deletedAt !== null : s.deletedAt === null))
        .filter((s) =>
          matchesQuery(
            [s.title, s.rawTitle, s.workspace ?? "", s.cwdLabel ?? "", s.convId, s.accountLabel, s.model ?? ""],
            query
          )
        )
        .map((s) => toolSessionRow(s, editable));

      const total = r.total;
      const filtered = query.trim() !== "" || uidFilter !== "all";
      const empty =
        tab === "trash"
          ? { title: "回收站是空的", description: "删除的会话会先进入回收站，可在这里恢复或彻底删除" }
          : total > 0
            ? { title: "没有符合条件的会话", description: "试试清空搜索词或切换账号筛选" }
            : {
                title: "本机没有找到这个工具的会话记录",
                description: "在对应工具里开始一次对话后，会话会出现在这里；也可以确认该工具是否已在本机使用过。",
              };
      const meta: ToolSessionMeta = { accounts, spaces };

      return {
        rows,
        counts: { active, deleted },
        total,
        filtered,
        canEdit: editable,
        listHint: tab === "active" ? `共 ${rows.length} 条，置顶优先、按最近消息时间排序` : `回收站 ${rows.length} 条`,
        empty,
        emptyExtra: total === 0 && r.root ? `扫描目录：${r.root}` : null,
        meta,
      };
    },

    async togglePin(row) {
      await api.toolSessionUpdate(source, row.id, { pin: !row.pinned });
      return row.pinned ? "已取消置顶" : "已置顶会话";
    },

    async remove(ids, hard) {
      const r = await api.toolSessionsDelete(source, ids, hard);
      if (hard) {
        const warn = r.warnings && r.warnings.length > 0 ? `；${r.warnings.join("；")}` : "";
        return `已彻底删除 ${r.changed} 条会话${r.backup ? "（删除前已自动备份）" : ""}${warn}`;
      }
      return `已把 ${r.changed} 条会话移入回收站，可在「回收站」里恢复`;
    },

    async restore(ids) {
      const r = await api.toolSessionsRestore(source, ids);
      return `已从回收站恢复 ${r.changed} 条会话`;
    },

    confirmDelete: (count) =>
      `将把 ${count} 条会话移入回收站，之后可以在「回收站」里恢复。会话正文不会被删除。`,
    confirmPurge: (count) =>
      `将彻底删除 ${count} 条会话：删除会话目录记录 / 历史索引 / CLI 会话文件（含消息正文与附件），无法恢复。删除前会自动备份到 ~/.nexum/backups/tool-sessions/。`,
  };
}
