/**
 * WorkBuddy 会话适配器：列表按账号从本机数据库读取（服务端搜索 / 空间 / 任务分组 / 数据源筛选），
 * 并保留「本地为空且云端有数据时自动回退到全部」的行为。
 */
import {
  api,
  type SessionItem,
  type SessionListPayload,
  type SessionSource,
  type Variant,
} from "@/lib/api";
import { workbuddySessionRow } from "./mappers";
import type { SessionAdapter } from "./types";

/** WorkBuddy 会话列表附带的筛选元数据。 */
export interface WorkbuddySessionMeta {
  spaces: SessionListPayload["spaces"];
  taskGroups: SessionListPayload["taskGroups"];
  sourceCounts: SessionListPayload["sourceCounts"];
  truncated: boolean;
}

export interface WorkbuddySessionAdapter extends SessionAdapter<SessionItem> {
  /** 手动切换数据源后调用：之后即使「本地」为空也不再自动回退到「全部」。 */
  markManualFilter(): void;
}

export function createWorkbuddySessionAdapter(variant: Variant, uid: string): WorkbuddySessionAdapter {
  /** 已经为当前账号自动回退过一次。 */
  let autoFellBack = false;

  return {
    markManualFilter() {
      autoFellBack = true;
    },

    async list({ query, tab, filters }) {
      const space = filters.space ?? "all";
      const group = filters.group ?? "all";
      const source = (filters.source ?? "local") as SessionSource;

      const r = await api.sessionsList(variant, uid, {
        query: query || undefined,
        space: space === "all" ? undefined : space,
        group: group === "all" ? undefined : group,
        source,
        includeDeleted: tab === "trash",
        limit: 500,
      });

      // 默认「本地」；如果本地一条会话都没有、云端有数据，则自动显示「全部（本地 + 云端）」
      let hint: string | undefined;
      let filterOverride: Record<string, string> | undefined;
      if (
        source === "local" &&
        !autoFellBack &&
        tab === "active" &&
        !query &&
        space === "all" &&
        group === "all" &&
        r.sourceCounts.local === 0 &&
        r.sourceCounts.cloud > 0
      ) {
        autoFellBack = true;
        filterOverride = { source: "all" };
        hint = `这个账号没有本地会话，已自动显示全部（含云端 ${r.sourceCounts.cloud} 条）`;
      }

      const rows = (tab === "trash" ? r.sessions.filter((s) => s.deleted) : r.sessions.filter((s) => !s.deleted)).map(
        workbuddySessionRow
      );
      const filtered = query !== "" || space !== "all" || group !== "all";
      const empty =
        tab === "trash"
          ? { title: "回收站是空的", description: "删除的会话会先进入回收站，可在这里恢复或彻底删除" }
          : filtered
            ? { title: "没有符合条件的会话", description: "试试清空搜索词或切换筛选条件" }
            : source === "local"
              ? {
                  title: "这个账号没有本地会话",
                  description:
                    r.sourceCounts.cloud > 0
                      ? `云端还有 ${r.sourceCounts.cloud} 条会话，可切换到「云端」或「全部」查看`
                      : "在 WorkBuddy 里开始一次对话后，会话会出现在这里",
                }
              : source === "cloud"
                ? {
                    title: "这个账号没有云端会话",
                    description: "云端会话来自 WorkBuddy 云端模式；也可以切换到「本地」或「全部」查看本机会话",
                  }
                : { title: "这个账号还没有会话", description: "在 WorkBuddy 里开始一次对话后，会话会出现在这里" };
      const meta: WorkbuddySessionMeta = {
        spaces: r.spaces,
        taskGroups: r.taskGroups,
        sourceCounts: r.sourceCounts,
        truncated: r.truncated,
      };

      return {
        rows,
        counts: { active: r.counts.active, deleted: r.counts.deleted },
        total: r.total,
        filtered,
        canEdit: true,
        listHint: r.truncated
          ? `共 ${r.total} 条，仅显示前 ${rows.length} 条（可用搜索缩小范围）`
          : `${rows.length} 条`,
        empty,
        meta,
        hint,
        filterOverride,
      };
    },

    async togglePin(row) {
      await api.sessionUpdate(variant, row.id, { pin: !row.pinned });
      return row.pinned ? "已取消置顶" : "已置顶";
    },

    async remove(ids, hard) {
      if (hard) {
        const r = await api.sessionsDelete(variant, ids, true);
        return `已彻底删除 ${r.changed} 条会话，操作前已自动备份数据库`;
      }
      const r = await api.sessionsDelete(variant, ids, false);
      return `已将 ${r.changed} 条会话移入回收站，可在「回收站」中恢复`;
    },

    async restore(ids) {
      const r = await api.sessionsRestore(variant, ids);
      return `已恢复 ${r.changed} 条会话`;
    },

    confirmDelete: (count) =>
      `将把 ${count} 条会话移入回收站，之后可以在「回收站」里恢复。会话内容不会被删除。`,
    confirmPurge: (count) =>
      `将彻底删除 ${count} 条会话，无法恢复（会同时清理用量、模型切换等关联记录）。删除前会自动备份当前数据库。`,
  };
}
