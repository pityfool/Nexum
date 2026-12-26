/**
 * 平台 id 与会话数据来源之间的映射。
 *
 * 背景：Nexum 的平台注册 id 与「会话来源」常量并非总是一致——
 * 例如 VS Code CodeBuddy 插件的平台 id 是 `vscode-codebuddy`，
 * 而会话数据来源（后端 `tool_sessions::SOURCE_VSCODE_EXT`）是 `vscode-ext`。
 * 任何把平台 id 直接塞给会话接口的地方都必须先经过这里，否则后端会返回
 * `不支持的会话来源: vscode-codebuddy`，表现为「会话有数据、空间却是空的」。
 *
 * 与后端 `tool_spaces::tool_source_of` 保持一致。
 */

/** 工具平台 id → 会话数据来源。未列出的平台 id 与来源同名。 */
const TOOL_SOURCE_MAP: Record<string, string> = {
  "vscode-codebuddy": "vscode-ext",
  "codebuddy-cli": "codebuddy-cli",
  "codebuddy-ide": "codebuddy-ide",
};

/** 把工具平台 id 解析为会话数据来源（未知平台原样返回）。 */
export function toolSourceOf(platformId: string): string {
  return TOOL_SOURCE_MAP[platformId] ?? platformId;
}

/** 仅提供「会话管理」的 AI 工具应用（与 cc-switch 已支持平台对齐的 16 个会话来源）。 */
export const AGENT_TOOL_PLATFORM_IDS = [
  "claude-code",
  "codex",
  "gemini-cli",
  "copilot-cli",
  "qoder-cli",
  "opencode",
  "openclaw",
  "hermes",
  "pi",
  "omp",
  "mcode",
  "kimi",
  "dsh",
  "agy",
  "grokbuild",
  "zcode",
] as const;

/** 判断某个平台 id 是否属于 AI 工具会话来源（agent_sessions 那 16 个）。 */
export function isAgentToolPlatform(id: string): boolean {
  return (AGENT_TOOL_PLATFORM_IDS as readonly string[]).includes(id);
}

/**
 * 目录键：与后端 `tool_spaces::norm_dir` 对齐。
 * 统一分隔符为 `\`、去掉结尾分隔符、转小写，避免 `e:/a/b` 与 `e:\a\b` 被当成两个目录。
 */
export function folderKey(p: string): string {
  let s = p.trim().replace(/\//g, "\\");
  while (s.length > 1 && s.endsWith("\\")) s = s.slice(0, -1);
  return s.toLowerCase();
}
