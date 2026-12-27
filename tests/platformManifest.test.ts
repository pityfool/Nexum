import { describe, expect, it } from "vitest";
import {
  AGENT_TOOL_PLATFORM_IDS,
  PLATFORMS,
  TOOL_PLATFORM_IDS,
  agentTitleWriteMode,
  folderKey,
  isAgentToolPlatform,
  isToolPlatform,
  platformMeta,
  platformMonogram,
  toolSourceOf,
} from "@/lib/platformManifest";

describe("platformManifest.ts", () => {
  it("folderKey 统一分隔符、去掉结尾分隔符并转小写", () => {
    expect(folderKey("E:/Work/Project/")).toBe("e:\\work\\project");
    expect(folderKey("e:\\work\\project")).toBe("e:\\work\\project");
    expect(folderKey("  E:/Work/Project  ")).toBe("e:\\work\\project");
  });

  it("folderKey 保留根目录盘符", () => {
    expect(folderKey("C:\\")).toBe("c:");
  });

  it("toolSourceOf 把 VS Code 插件 id 映射为 vscode-ext，未知平台原样返回", () => {
    expect(toolSourceOf("vscode-codebuddy")).toBe("vscode-ext");
    expect(toolSourceOf("codebuddy-ide")).toBe("codebuddy-ide");
    expect(toolSourceOf("codebuddy-cli")).toBe("codebuddy-cli");
    expect(toolSourceOf("unknown-platform")).toBe("unknown-platform");
  });

  it("isToolPlatform 仅对三个 CodeBuddy 平台返回 true", () => {
    expect(TOOL_PLATFORM_IDS).toEqual(["codebuddy-ide", "codebuddy-cli", "vscode-codebuddy"]);
    for (const id of TOOL_PLATFORM_IDS) {
      expect(isToolPlatform(id)).toBe(true);
      expect(isAgentToolPlatform(id)).toBe(false);
    }
    expect(isToolPlatform("claude-code")).toBe(false);
    expect(isToolPlatform("workbuddy")).toBe(false);
    expect(isToolPlatform("nope")).toBe(false);
  });

  it("AI 工具平台共 16 个且全部标记为 agent 会话来源", () => {
    expect(AGENT_TOOL_PLATFORM_IDS).toHaveLength(16);
    for (const id of AGENT_TOOL_PLATFORM_IDS) {
      expect(isAgentToolPlatform(id)).toBe(true);
      expect(isToolPlatform(id)).toBe(false);
    }
  });

  it("平台 id 在清单中唯一", () => {
    const ids = PLATFORMS.map((p) => p.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("platformMeta 返回平台元数据，未知平台返回 undefined", () => {
    expect(platformMeta("workbuddy")?.accounts).toBe(true);
    expect(platformMeta("cursor")?.accounts).toBe(false);
    expect(platformMeta("not-a-platform")).toBeUndefined();
  });

  it("platformMonogram 使用清单缩写，未收录时回退到名称首字母", () => {
    expect(platformMonogram("claude-code")).toBe("CL");
    expect(platformMonogram("vscode-codebuddy")).toBe("VS");
    expect(platformMonogram("not-a-platform", "zed")).toBe("Z");
    expect(platformMonogram("not-a-platform")).toBe("");
  });

  it("agentTitleWriteMode 与后端能力契约对齐：13 个原生写回，3 个本地覆盖层", () => {
    const overlay = ["gemini-cli", "dsh", "agy"];
    for (const id of AGENT_TOOL_PLATFORM_IDS) {
      expect(platformMeta(id)?.titleWrite).toBe(overlay.includes(id) ? "overlay" : "native");
      expect(agentTitleWriteMode(id)).toBe(overlay.includes(id) ? "overlay" : "native");
    }
    // 非 AI 工具平台不声明 titleWrite，查询回退为 overlay
    expect(platformMeta("workbuddy")?.titleWrite).toBeUndefined();
    expect(agentTitleWriteMode("workbuddy")).toBe("overlay");
    expect(agentTitleWriteMode("not-a-platform")).toBe("overlay");
  });

  it("未收录官方图标的平台也都有双字母缩写回退", () => {
    // pi / omp / kimi / grokbuild 暂无官方素材，统一走 PlatformGlyph 的双字母回退（不在仓库里伪造 logo）
    for (const id of ["pi", "omp", "kimi", "grokbuild"]) {
      const mono = platformMonogram(id);
      expect(mono).toHaveLength(2);
      expect(mono).toBe(platformMeta(id)?.monogram);
    }
    for (const p of PLATFORMS) {
      expect(p.monogram.trim().length).toBeGreaterThan(0);
      expect(platformMonogram(p.id)).toBe(p.monogram.toUpperCase());
    }
  });
});
