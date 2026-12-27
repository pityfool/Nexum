/**
 * AI 工具应用（Claude Code / Codex / Gemini CLI / Copilot CLI 等 16 个工具）会话适配器。
 */
import { api, type AgentSessionItem } from "@/lib/api";
import { platformMeta } from "@/lib/platformManifest";
import { agentSessionRow, matchesQuery } from "./mappers";
import type { SessionAdapter } from "./types";

/** 工具应用会话列表附带的元数据（展示名）。 */
export interface AgentSessionMeta {
  toolName: string;
}

/** 各应用的展示名与数据位置统一由 @/lib/platformManifest 提供（与后端注册表对齐）。 */
export function createAgentSessionAdapter(platformId: string): SessionAdapter<AgentSessionItem> {
  const meta = platformMeta(platformId);
  const fallbackName = meta?.name ?? platformId;

  return {
    async list({ query, tab }) {
      const r = await api.agentSessionsList(platformId);
      const toolName = r.tools.find((t) => t.id === platformId)?.name ?? fallbackName;
      const sessions = r.sessions;

      let active = 0;
      let deleted = 0;
      for (const s of sessions) {
        if (s.deletedAt !== null) deleted += 1;
        else active += 1;
      }

      const rows = sessions
        .filter((s) => (tab === "trash" ? s.deletedAt !== null : s.deletedAt === null))
        .filter((s) =>
          matchesQuery(
            [s.title, s.rawTitle, s.projectDir ?? "", s.projectName ?? "", s.sid, s.toolName, s.resumeCommand ?? ""],
            query
          )
        )
        .map(agentSessionRow);

      const total = r.total;
      const filtered = query.trim() !== "";
      const empty =
        tab === "trash"
          ? { title: "回收站是空的", description: "删除的会话会先进入回收站，可在这里恢复或彻底删除" }
          : total > 0
            ? { title: "没有符合条件的会话", description: "试试清空搜索词" }
            : {
                title: `本机还没有 ${toolName} 的会话`,
                description: `在 ${toolName} 里开始一次对话后，会话会自动出现在这里。`,
              };
      const listMeta: AgentSessionMeta = { toolName };

      return {
        rows,
        counts: { active, deleted },
        total,
        filtered,
        canEdit: true,
        listHint: tab === "active" ? `共 ${rows.length} 条，置顶优先、按最近活跃时间排序` : `回收站 ${rows.length} 条`,
        empty,
        meta: listMeta,
      };
    },

    async togglePin(row) {
      const s = row.raw;
      await api.agentSessionUpdate(s.tool, s.sid, { pin: !row.pinned });
      return row.pinned ? "已取消置顶" : "已置顶会话";
    },

    async remove(ids, hard) {
      const r = await api.agentSessionsDelete(ids, hard);
      const warn = r.failed.length > 0 ? `；${r.failed.join("；")}` : "";
      if (hard) {
        return `已彻底删除 ${r.changed} 条会话${r.backup ? "（删除前已自动备份到 ~/.nexum/backups/agent-sessions/）" : ""}${warn}`;
      }
      return `已把 ${r.changed} 条会话移入回收站，可在「回收站」里恢复${warn}`;
    },

    async restore(ids) {
      const r = await api.agentSessionsRestore(ids);
      const warn = r.failed.length > 0 ? `；${r.failed.join("；")}` : "";
      return `已从回收站恢复 ${r.changed} 条会话${warn}`;
    },

    confirmDelete: (count) =>
      `将把 ${count} 条会话移入回收站（~/.nexum/trash/agent-sessions/），之后可以在「回收站」里恢复。会话正文不会被删除。`,
    confirmPurge: (count) =>
      `将彻底删除 ${count} 条会话：清理回收站中的会话文件（含消息正文与附件），无法恢复。删除前会自动备份到 ~/.nexum/backups/agent-sessions/。`,
  };
}
