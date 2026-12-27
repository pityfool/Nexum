import { beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import { api } from "@/lib/api";

const preview = {
  scanned: 12,
  withContent: 10,
  missingContent: 2,
  groups: 1,
  duplicates: 2,
  items: [
    {
      reason: "content",
      title: "同一段对话",
      cwdLabel: "chinaMobile",
      count: 3,
      keep: { id: "k", title: "同一段对话", updatedAt: 3, lastActivityAt: 3, createdAt: 1, hasContent: true },
      hide: [
        { id: "h1", title: "副本一", updatedAt: 2, lastActivityAt: 2, createdAt: 1, hasContent: true },
        { id: "h2", title: "副本二", updatedAt: 1, lastActivityAt: 1, createdAt: 1, hasContent: true },
      ],
    },
  ],
};

describe("会话去重 API", () => {
  beforeEach(() => invokeMock.mockReset());

  it("工具平台去重预览/执行透传来源与账号范围", async () => {
    invokeMock.mockResolvedValueOnce(preview);
    await expect(api.toolSessionsDedupPreview("vscode-ext", "u1")).resolves.toEqual(preview);
    expect(invokeMock).toHaveBeenLastCalledWith("tool_sessions_dedup_preview", {
      source: "vscode-ext",
      uid: "u1",
    });

    const report = { ok: true, scanned: 12, groups: 1, hidden: 2, failed: [], backup: "bak.json" };
    invokeMock.mockResolvedValueOnce(report);
    await expect(api.toolSessionsDedupRun("vscode-ext")).resolves.toEqual(report);
    expect(invokeMock).toHaveBeenLastCalledWith("tool_sessions_dedup_run", {
      source: "vscode-ext",
      uid: null,
    });
  });

  it("Agent 平台去重预览/执行按工具过滤", async () => {
    invokeMock.mockResolvedValueOnce(preview);
    await expect(api.agentSessionsDedupPreview("claude-code")).resolves.toEqual(preview);
    expect(invokeMock).toHaveBeenLastCalledWith("agent_sessions_dedup_preview", {
      tool: "claude-code",
    });

    const report = { ok: true, scanned: 8, groups: 0, hidden: 0, failed: [], backup: null };
    invokeMock.mockResolvedValueOnce(report);
    await expect(api.agentSessionsDedupRun("claude-code")).resolves.toEqual(report);
    expect(invokeMock).toHaveBeenLastCalledWith("agent_sessions_dedup_run", {
      tool: "claude-code",
    });
  });
});
