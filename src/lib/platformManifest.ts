/**
 * 前端平台清单 —— 与后端 `providers.rs::all_platforms()` 对齐的单一事实来源。
 *
 * 背景：此前「平台 id」相关的配置散落在 5 处，任何一处漏改都会导致行为不一致
 * （典型：VS Code 插件的平台 id 是 `vscode-codebuddy`，但会话来源常量是 `vscode-ext`，
 * 若把平台 id 直接当来源传给后端，就会出现「会话有数据、空间却是空的」）。
 *
 * 现在所有平台元数据都收敛到这里，其它模块只允许通过本文件导出的访问器取用：
 *   - `toolSourceOf(id)`            平台 id → 会话数据来源
 *   - `isAgentToolPlatform(id)`     是否属于 16 个 AI 工具（agent_sessions 引擎，账号 + 会话 + 空间管理）
 *   - `isToolPlatform(id)`          是否走 tool_sessions 的三个 CodeBuddy 来源
 *   - `TOOL_PLATFORM_IDS`           三个 CodeBuddy 平台 id（账号 + 会话管理）
 *   - `TOOL_PLATFORM_KEYS`          同上的状态缓存键
 *   - `platformMonogram(id)`        侧栏双字母缩写
 *
 * 注意：后端 `providers.rs` 是同一份数据的权威来源（并有单元测试守护），
 * 新增平台时两边都要加一行；若两边不一致，以 `api.platformsList()` 返回的
 * `sessionSource` / `agentTool` 为准。
 */

/** 单个平台的元数据。 */
export interface PlatformMeta {
  /** 平台唯一标识（稳定，前后端约定）。 */
  id: string;
  /** 展示名（会话页在没有后端数据时用作回退）。 */
  name: string;
  /** 会话数据位置提示（给人看，便于排查；agent 工具会话页用）。 */
  dataPath?: string;
  /** 会话数据来源（`tool_sessions` / `agent_sessions` 的 `source`）。 */
  sessionSource: string;
  /** 是否属于 16 个 AI 工具会话资产（走 `agent_sessions` 引擎）。 */
  agentTool: boolean;
  /** 是否支持账号切换（三个 CodeBuddy 平台走专用状态接口，AI 工具平台走账号档案快照）。 */
  accounts: boolean;
  /** 是否走 `tool_sessions` 引擎（VS Code 插件 / CodeBuddy IDE / CodeBuddy CLI）。 */
  toolSessions: boolean;
  /**
   * 会话标题写回方式（16 个 AI 工具平台）：
   * - `native`：工具有可写的标题字段，重命名写回其原始存储（先备份）；
   * - `overlay`：没有标题字段（标题由首条提问 / 目录名派生），只保存在 Nexum 本地覆盖层。
   */
  titleWrite?: "native" | "overlay";
  /** 侧栏双字母缩写：无官方图标资源时的统一回退（`components/brand.tsx::PlatformGlyph`）。 */
  monogram: string;
}

/** 三个走 `tool_sessions` 引擎的 CodeBuddy 平台（账号 + 会话/空间管理）。 */
const CODEBUDDY_PLATFORMS: PlatformMeta[] = [
  { id: "codebuddy-ide", name: "CodeBuddy IDE", sessionSource: "codebuddy-ide", agentTool: false, accounts: true, toolSessions: true, monogram: "CB" },
  { id: "codebuddy-cli", name: "CodeBuddy CLI", sessionSource: "codebuddy-cli", agentTool: false, accounts: true, toolSessions: true, monogram: "CC" },
  { id: "vscode-codebuddy", name: "VS Code CodeBuddy 插件", sessionSource: "vscode-ext", agentTool: false, accounts: true, toolSessions: true, monogram: "VS" },
];

/** 16 个 AI 工具平台（账号档案 + 会话 + 空间管理，走 `agent_sessions` 引擎）。 */
const AGENT_PLATFORMS: PlatformMeta[] = [
  { id: "claude-code", name: "Claude Code", dataPath: "~/.claude/projects/…", sessionSource: "claude-code", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "CL" },
  { id: "codex", name: "Codex", dataPath: "~/.codex/sessions/…", sessionSource: "codex", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "CX" },
  { id: "gemini-cli", name: "Gemini CLI", dataPath: "~/.gemini/tmp/…", sessionSource: "gemini-cli", agentTool: true, accounts: true, toolSessions: false, titleWrite: "overlay", monogram: "GE" },
  { id: "copilot-cli", name: "GitHub Copilot CLI", dataPath: "~/.copilot/session-state/…", sessionSource: "copilot-cli", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "GH" },
  { id: "qoder-cli", name: "Qoder CLI", dataPath: "~/.qoder/projects/…、~/.qoder-cn/projects/…", sessionSource: "qoder-cli", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "QD" },
  { id: "opencode", name: "OpenCode", dataPath: "~/.local/share/opencode/opencode.db、storage/session/…", sessionSource: "opencode", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "OC" },
  { id: "openclaw", name: "OpenClaw", dataPath: "~/.openclaw/agents/<agent>/agent/openclaw-agent.sqlite", sessionSource: "openclaw", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "OW" },
  { id: "hermes", name: "Hermes", dataPath: "%LOCALAPPDATA%\\hermes\\state.db、~/.hermes/sessions/…", sessionSource: "hermes", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "HM" },
  { id: "pi", name: "Pi", dataPath: "~/.pi/agent/sessions/…", sessionSource: "pi", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "PI" },
  { id: "omp", name: "Oh My Pi", dataPath: "~/.omp/agent/sessions/…", sessionSource: "omp", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "OM" },
  { id: "mcode", name: "MiniMax Code", dataPath: "~/.minimax/v2/sqlite/runtime-state.sqlite", sessionSource: "mcode", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "MC" },
  { id: "kimi", name: "Kimi Code", dataPath: "~/.kimi-code/sessions/…", sessionSource: "kimi", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "KM" },
  { id: "dsh", name: "DeepSeek Harness", dataPath: "~/.dsh/sessions/…/session[.vN].jsonl[.zstd]", sessionSource: "dsh", agentTool: true, accounts: true, toolSessions: false, titleWrite: "overlay", monogram: "DS" },
  { id: "agy", name: "Antigravity", dataPath: "~/.gemini/antigravity*/brain/…", sessionSource: "agy", agentTool: true, accounts: true, toolSessions: false, titleWrite: "overlay", monogram: "AG" },
  { id: "grokbuild", name: "Grok Build", dataPath: "~/.grok/sessions/…、~/.grok/archived_sessions/…", sessionSource: "grokbuild", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "GX" },
  { id: "zcode", name: "ZCode", dataPath: "~/.zcode/cli/db/db.sqlite", sessionSource: "zcode", agentTool: true, accounts: true, toolSessions: false, titleWrite: "native", monogram: "ZC" },
];

/** 其余平台（WorkBuddy 主库、Cursor 规划中），仅用于侧栏缩写回退。 */
const OTHER_PLATFORMS: PlatformMeta[] = [
  { id: "workbuddy", name: "WorkBuddy", sessionSource: "workbuddy", agentTool: false, accounts: true, toolSessions: false, monogram: "W" },
  { id: "cursor", name: "Cursor", sessionSource: "cursor", agentTool: false, accounts: false, toolSessions: false, monogram: "CU" },
];

/** 全部平台元数据（顺序不影响查表）。 */
export const PLATFORMS: readonly PlatformMeta[] = [
  ...CODEBUDDY_PLATFORMS,
  ...AGENT_PLATFORMS,
  ...OTHER_PLATFORMS,
];

const BY_ID: Record<string, PlatformMeta> = Object.fromEntries(
  PLATFORMS.map((p) => [p.id, p]),
);

/** 按平台 id 取元数据（未知平台返回 undefined）。 */
export function platformMeta(id: string): PlatformMeta | undefined {
  return BY_ID[id];
}

/** 把工具平台 id 解析为会话数据来源（未知平台原样返回，保证向后兼容）。 */
export function toolSourceOf(platformId: string): string {
  return BY_ID[platformId]?.sessionSource ?? platformId;
}

/** 判断某个平台 id 是否属于 AI 工具会话来源（agent_sessions 那 16 个）。 */
export function isAgentToolPlatform(id: string): boolean {
  return BY_ID[id]?.agentTool ?? false;
}

/** 判断某个平台 id 是否走 tool_sessions 引擎（三个 CodeBuddy 平台）。 */
export function isToolPlatform(id: string): boolean {
  return BY_ID[id]?.toolSessions ?? false;
}

/** 三个 CodeBuddy 平台 id（账号切换 + 会话 / 空间管理）。 */
export const TOOL_PLATFORM_IDS: readonly string[] = CODEBUDDY_PLATFORMS.map((p) => p.id);

/** 三个 CodeBuddy 平台 id（供状态缓存按同一组键预取 / 刷新）。 */
export const TOOL_PLATFORM_KEYS: readonly string[] = TOOL_PLATFORM_IDS;

/**
 * 账号页展示「OAuth 2.0 登录」入口的平台（白名单，单一事实来源）。
 *
 * 只有后端 `oauth2.rs` 已内置端点 / 作用域 / 原生凭据写回格式、点开即可真正完成授权的平台
 * 才能进这个列表（当前仅 Gemini CLI）；客户端 Client ID / Secret 不进源码，由设置页
 * （`~/.nexum/oauth2-config.json`）或环境变量提供，未填写时弹窗会引导去设置页。
 * WorkBuddy 用「添加账号」里的官方扫码 / 网页登录；其余平台 OAuth 2.0 尚未完成，
 * 不要在账号页放入口（点了只会提示“尚未配置”）。新增平台先在 `oauth2.rs` 补齐
 * 内置端点与凭据写回 + 单测，再登记到这里。
 */
export const OAUTH2_LOGIN_PLATFORM_IDS: readonly string[] = ["gemini-cli"];

/** 该平台账号页是否展示「OAuth 2.0 登录」入口。 */
export function supportsOAuth2Login(platformId: string): boolean {
  return OAUTH2_LOGIN_PLATFORM_IDS.includes(platformId);
}

/** 该 AI 工具平台的会话标题写回方式（非 AI 工具平台 / 未知平台返回 overlay）。 */
export function agentTitleWriteMode(platformId: string): "native" | "overlay" {
  return BY_ID[platformId]?.titleWrite ?? "overlay";
}

/** 16 个 AI 工具平台 id。 */
export const AGENT_TOOL_PLATFORM_IDS: readonly string[] = AGENT_PLATFORMS.map((p) => p.id);

/** 侧栏双字母缩写（未收录时取首字母）。 */
export function platformMonogram(id: string, name = ""): string {
  const mono = BY_ID[id]?.monogram || name.trim().charAt(0);
  return mono.toUpperCase();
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
