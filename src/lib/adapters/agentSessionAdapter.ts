/**
 * AI 工具应用（Claude Code / Codex / Gemini CLI / Copilot CLI 等 16 个工具）会话适配器。
 */
import { api, type AgentSessionItem } from "@/lib/api";
import { platformMeta } from "@/lib/platformManifest";
import { agentSessionRow, matchesQuery } from "./mappers";
import type { SessionAdapter } from "./types";
import type { ToolSessionSpace } from "./toolSessionAdapter";

/**
 * 回收站形态（与后端扫描出的 `move_paths` 是否为空一致）：
 * - `file`：文件型，软删把会话文件 / 目录移动到 `~/.nexum/trash/agent-sessions/`；
 * - `virtual`：SQLite 型，软删只在 `~/.nexum/agent-sessions-state.json` 中标记，不改动工具数据库；
 * - `mixed`：同时支持 SQLite（虚拟）与旧版文件型（搬移）会话。
 */
export type AgentTrashMode = "file" | "virtual" | "mixed";

const VIRTUAL_TRASH_TOOLS = new Set(["mcode", "zcode"]);
const MIXED_TRASH_TOOLS = new Set(["opencode", "openclaw", "hermes"]);

/** 按工具返回回收站形态，供确认弹窗 / 底部说明准确描述是否搬移文件。 */
export function agentTrashMode(tool: string): AgentTrashMode {
  if (VIRTUAL_TRASH_TOOLS.has(tool)) return "virtual";
  if (MIXED_TRASH_TOOLS.has(tool)) return "mixed";
  return "file";
}

/** 工具应用会话列表附带的元数据（展示名 + 可选所属空间 + 回收站形态）。 */
export interface AgentSessionMeta {
  toolName: string;
  spaces: ToolSessionSpace[];
  trashMode: AgentTrashMode;
}

/** 各应用的展示名与数据位置统一由 @/lib/platformManifest 提供（与后端注册表对齐）。 */
export function createAgentSessionAdapter(platformId: string): SessionAdapter<AgentSessionItem> {
  const meta = platformMeta(platformId);
  const fallbackName = meta?.name ?? platformId;
  const trashMode = agentTrashMode(platformId);

  return {
    async list({ query, tab }) {
      // 空间列表用于「编辑会话 → 所属空间」：归属按会话的工作目录（projectDir）匹配，与空间管理页同源。
      const [r, spaceRes] = await Promise.all([
        api.agentSessionsList(platformId),
        Promise.resolve().then(() => api.toolSpacesList(platformId)).catch(() => null),
      ]);
      const spaces: ToolSessionSpace[] = (spaceRes?.spaces ?? [])
        .filter((s) => s.active && !s.deleted)
        .map((s) => ({ id: s.id, name: s.name, folders: s.folders, pinned: s.pinned }));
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
      const listMeta: AgentSessionMeta = { toolName, spaces, trashMode };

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
        const how = trashMode === "file" ? "" : "（清理库内会话记录并保留隐藏标记）";
        return `已彻底删除 ${r.changed} 条会话${how}${r.backup ? "（删除前已自动备份到 ~/.nexum/backups/agent-sessions/）" : ""}${warn}`;
      }
      if (trashMode === "virtual") {
        return `已把 ${r.changed} 条会话移入虚拟回收站（仅在 Nexum 状态中标记），可在「回收站」里恢复${warn}`;
      }
      return `已把 ${r.changed} 条会话移入回收站，可在「回收站」里恢复${warn}`;
    },

    async restore(ids) {
      const r = await api.agentSessionsRestore(ids);
      const warn = r.failed.length > 0 ? `；${r.failed.join("；")}` : "";
      return `已从回收站恢复 ${r.changed} 条会话${warn}`;
    },

    confirmDelete: (count) => {
      if (trashMode === "virtual") {
        return `将把 ${count} 条会话移入虚拟回收站：只在 ~/.nexum/agent-sessions-state.json 中标记删除，不改动工具数据库文件；之后可在「回收站」里恢复，会话正文不会被删除。`;
      }
      if (trashMode === "mixed") {
        return `将把 ${count} 条会话移入回收站：SQLite 型会话只在 ~/.nexum/agent-sessions-state.json 中标记（虚拟回收站，不改动数据库），旧版文件型会话会移动到 ~/.nexum/trash/agent-sessions/；之后可在「回收站」里恢复。`;
      }
      return `将把 ${count} 条会话移入回收站（~/.nexum/trash/agent-sessions/），之后可以在「回收站」里恢复。会话正文不会被删除。`;
    },
    confirmPurge: (count) => {
      if (trashMode === "virtual") {
        return `将彻底删除 ${count} 条会话：清理工具数据库中的会话记录并保留隐藏标记（不会被重新扫描出来），无法恢复。删除前会自动备份数据库到 ~/.nexum/backups/agent-sessions/。`;
      }
      if (trashMode === "mixed") {
        return `将彻底删除 ${count} 条会话：先备份工具数据库与回收站会话文件到 ~/.nexum/backups/agent-sessions/，再清理库内记录 / 删除文件，无法恢复。`;
      }
      return `将彻底删除 ${count} 条会话：清理回收站中的会话文件（含消息正文与附件），无法恢复。删除前会自动备份到 ~/.nexum/backups/agent-sessions/。`;
    },
  };
}
