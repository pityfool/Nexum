//! 多平台（AI 智能体工具）注册表。
//!
//! 本工具定位是「个人 AI 会话资产管理器 · 多智能体平台账号与会话管理面板」。
//! 每个平台/应用有各自的能力开关：
//! - `accounts`：是否支持在本工具内管理 / 切换账号（WorkBuddy、CodeBuddy IDE / CLI、VS Code 插件，
//!   以及 16 个 AI 工具平台的账号档案管理）；
//! - `sessions`：是否支持在本工具内管理会话（WorkBuddy + 上述工具 + 16 个 AI 工具平台）；
//! - 空间管理：20 个会话来源中的 19 个工具 / agent 平台均支持「空间管理」（按工作目录归属、级联会话），
//!   能力矩阵里逐平台声明；Antigravity（`agy`）会话记录不含工作目录，空间管理不可用、也不能修改工作目录。
//!
//! 尚未接入任何能力的平台保持 `status: "planned"`（例如 Cursor）：侧边栏可切换、可展示能力矩阵，
//! 但操作入口会提示未实现。前端仅依赖本注册表返回的元数据渲染，新增平台/能力时只改这里与对应后端模块。

use serde_json::{json, Value};

/// 平台状态。
const SUPPORTED: &str = "supported";
const PLANNED: &str = "planned";

/// 只有会话以文件 / JSONL / JSON 存放的平台能作为跨平台迁移接收方。
const CROSS_MIGRATE_TARGETS: &[&str] = &[
    "workbuddy",
    "claude-code",
    "qoder-cli",
    "codex",
    "gemini-cli",
    "copilot-cli",
    "pi",
    "omp",
    "kimi",
    "dsh",
    "agy",
    "grokbuild",
];

/// 一个平台（或平台的一个档位/变体）的描述。
struct PlatformDef {
    /// 平台唯一标识（稳定，用于前后端约定）。
    id: &'static str,
    /// 展示名。
    name: &'static str,
    /// 一句话定位。
    tagline: &'static str,
    /// 状态：supported / planned。
    status: &'static str,
    /// 是否支持在本工具内切换 / 管理登录账号。
    accounts: bool,
    /// 是否支持在本工具内管理会话（对应应用页下的「会话管理」）。
    sessions: bool,
    /// 会话数据来源标识（`tool_sessions` / `agent_sessions` 的 `source`）。
    /// 平台 id 与来源通常同名；少数不同名（如 `vscode-codebuddy` → `vscode-ext`）。
    /// 这是「平台 id → 会话来源」的**唯一**映射来源，替代散落在各处的常量。
    session_source: &'static str,
    /// 是否属于 16 个 AI 工具会话资产（走 `agent_sessions` 引擎）。
    agent_tool: bool,
    /// 该平台内的档位/变体（如 WorkBuddy 的国内版/国际版）。
    variants: Vec<(&'static str, &'static str)>,
    /// 能力矩阵：(能力名, 是否已实现)。
    capabilities: Vec<(&'static str, bool)>,
    /// 数据/配置位置提示（给人看，便于排查）。
    locations: Vec<(&'static str, &'static str)>,
}

fn all_platforms() -> Vec<PlatformDef> {
    vec![
        PlatformDef {
            id: "workbuddy",
            name: "WorkBuddy",
            tagline: "CodeBuddy 桌面客户端 · 单库多账号",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "workbuddy",
            agent_tool: false,
            variants: vec![("cn", "国内版"), ("ai", "国际版")],
            capabilities: vec![
                ("账号库（含凭据）", true),
                ("一键切换登录", true),
                ("数据归属迁移", true),
                ("按组去重", true),
                ("模型管理（自定义模型 / 上游中转站）", true),
                ("会话 / 空间 / 任务管理", true),
            ],
            locations: vec![
                ("国内版数据根", "~/.workbuddy"),
                ("国际版数据根", "~/.workbuddy-ai"),
                ("登录态文件", "~/.workbuddy/auth/workbuddy-desktop.info"),
            ],
        },
        PlatformDef {
            id: "codebuddy-ide",
            name: "CodeBuddy IDE",
            tagline: "CodeBuddy 桌面 IDE · 一键切换登录",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "codebuddy-ide",
            agent_tool: false,
            variants: vec![("cn", "国内版"), ("ai", "国际版")],
            capabilities: vec![
                ("检测安装与运行状态", true),
                ("读取当前登录账号", true),
                ("一键切换账号", true),
                ("关闭并重启客户端", true),
                ("会话管理（重命名 / 置顶 / 回收站）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
            ],
            locations: vec![
                ("国内版数据目录", "%APPDATA%\\CodeBuddy CN"),
                ("国际版数据目录", "%APPDATA%\\CodeBuddy"),
                ("状态数据库", "User\\globalStorage\\state.vscdb"),
            ],
        },
        PlatformDef {
            id: "codebuddy-cli",
            name: "CodeBuddy CLI",
            tagline: "CodeBuddy 命令行智能体 · 一键切换默认账号",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "codebuddy-cli",
            agent_tool: false,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("检测配置与运行状态", true),
                ("读取当前登录账号", true),
                ("一键切换默认账号", true),
                ("自动同步档位缓存", true),
                ("会话管理（重命名 / 置顶 / 回收站）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
            ],
            locations: vec![
                ("配置文件", "~/.codebuddy/settings.json"),
                ("状态记录", "~/.codebuddy-rotate/state.json"),
                ("运行时缓存", "~/.codebuddy/local_storage"),
                ("会话目录", "~/.codebuddy/projects"),
            ],
        },
        PlatformDef {
            id: "vscode-codebuddy",
            name: "VS Code CodeBuddy 插件",
            tagline: "VS Code 内的 CodeBuddy 扩展 · 一键切换登录",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "vscode-ext",
            agent_tool: false,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("检测插件与运行状态", true),
                ("读取当前登录账号", true),
                ("一键切换账号", true),
                ("关闭并重启 VS Code", true),
                ("模型管理（自定义模型 / 上游中转站）", true),
                ("会话管理（重命名 / 置顶 / 回收站）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
            ],
            locations: vec![
                ("数据目录", "%APPDATA%\\Code"),
                ("状态数据库", "User\\globalStorage\\state.vscdb"),
                ("扩展目录", "User\\globalStorage\\tencent-cloud.coding-copilot"),
            ],
        },
        PlatformDef {
            id: "claude-code",
            name: "Claude Code",
            tagline: "Anthropic 官方 CLI 智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "claude-code",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站）", true),
                ("复制恢复命令（claude --resume）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("配置目录", "~/.claude"),
                ("会话目录", "~/.claude/projects"),
            ],
        },
        PlatformDef {
            id: "codex",
            name: "Codex",
            tagline: "OpenAI 官方 CLI 智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "codex",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站）", true),
                ("复制恢复命令（codex resume）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("配置目录", "~/.codex"),
                ("会话目录", "~/.codex/sessions"),
                ("归档会话", "~/.codex/archived_sessions"),
            ],
        },
        PlatformDef {
            id: "gemini-cli",
            name: "Gemini CLI",
            tagline: "Google 官方 CLI 智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "gemini-cli",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站）", true),
                ("复制恢复命令（gemini --resume）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("配置目录", "~/.gemini"),
                ("会话目录", "~/.gemini/tmp"),
            ],
        },
        PlatformDef {
            id: "copilot-cli",
            name: "GitHub Copilot CLI",
            tagline: "GitHub 官方 CLI 智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "copilot-cli",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站）", true),
                ("复制恢复命令（copilot --resume=）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("配置目录", "~/.copilot"),
                ("会话目录", "~/.copilot/session-state"),
            ],
        },
        PlatformDef {
            id: "qoder-cli",
            name: "Qoder CLI",
            tagline: "Qoder 命令行智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "qoder-cli",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站）", true),
                ("复制恢复命令（qodercli / qoderclicn --resume）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("国际版会话目录", "~/.qoder/projects"),
                ("国内版会话目录", "~/.qoder-cn/projects"),
            ],
        },
        PlatformDef {
            id: "opencode",
            name: "OpenCode",
            tagline: "开源终端编程智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "opencode",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（opencode -s <id>）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("会话目录（JSON）", "~/.local/share/opencode/storage"),
                ("会话数据库（SQLite）", "~/.local/share/opencode/opencode.db"),
            ],
        },
        PlatformDef {
            id: "openclaw",
            name: "OpenClaw",
            tagline: "OpenClaw 智能体网关 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "openclaw",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（工具未提供恢复命令）", false),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("数据目录", "~/.openclaw"),
                ("会话存储", "~/.openclaw/agents/<agent>/agent/openclaw-agent.sqlite"),
            ],
        },
        PlatformDef {
            id: "hermes",
            name: "Hermes",
            tagline: "Hermes 智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "hermes",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（工具未提供恢复命令）", false),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("数据目录（Windows）", "%LOCALAPPDATA%\\hermes"),
                ("数据目录（macOS / Linux）", "~/.hermes"),
            ],
        },
        PlatformDef {
            id: "pi",
            name: "Pi",
            tagline: "Pi 终端编程智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "pi",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（pi --session <path>）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("会话目录", "~/.pi/agent/sessions"),
                ("恢复命令", "pi --session <path>"),
            ],
        },
        PlatformDef {
            id: "omp",
            name: "Oh My Pi",
            tagline: "Pi 的分支智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "omp",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（omp --resume <path>）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("会话目录", "~/.omp/agent/sessions"),
                ("恢复命令", "omp --resume <path>"),
            ],
        },
        PlatformDef {
            id: "mcode",
            name: "MiniMax Code",
            tagline: "MiniMax Code TUI / 桌面端 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "mcode",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（mcode --session <id>）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("数据目录", "~/.minimax"),
                ("会话数据库", "~/.minimax/v2/sqlite/runtime-state.sqlite"),
            ],
        },
        PlatformDef {
            id: "kimi",
            name: "Kimi Code",
            tagline: "Kimi Code 命令行智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "kimi",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（kimi --session <id>）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("数据目录", "~/.kimi-code"),
                ("会话目录", "~/.kimi-code/sessions/<workspace>/<sid>"),
            ],
        },
        PlatformDef {
            id: "dsh",
            name: "DeepSeek Harness",
            tagline: "DeepSeek Harness 编程智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "dsh",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（工具未提供恢复命令）", false),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("数据目录", "~/.dsh"),
                ("会话目录", "~/.dsh/sessions/<project>/<sid>/session.jsonl[.zstd]、session.vN.jsonl[.zstd]"),
            ],
        },
        PlatformDef {
            id: "agy",
            name: "Antigravity",
            tagline: "Google Antigravity 智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "agy",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（agy --conversation=<id>）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（会话记录不含工作目录）", false),
                ("配置迁移", false),
            ],
            locations: vec![
                ("CLI 会话目录", "~/.gemini/antigravity-cli/brain"),
                ("桌面端会话目录", "~/.gemini/antigravity/brain"),
            ],
        },
        PlatformDef {
            id: "grokbuild",
            name: "Grok Build",
            tagline: "Grok Build 命令行智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "grokbuild",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（grok --resume <id>）", true),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("会话目录", "~/.grok/sessions"),
                ("归档目录", "~/.grok/archived_sessions"),
            ],
        },
        PlatformDef {
            id: "zcode",
            name: "ZCode",
            tagline: "ZCode 编程智能体 · 账号与会话管理",
            status: SUPPORTED,
            accounts: true,
            sessions: true,
            session_source: "zcode",
            agent_tool: true,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("会话管理（查看 / 重命名 / 置顶 / 回收站 / 彻底删除）", true),
                ("复制恢复命令（工具未提供恢复命令）", false),
                ("账号管理（捕获当前 / 一键切换 / 备份）", true),
                ("空间管理（工作目录归属 / 级联会话）", true),
                ("修改工作目录（改写原始会话存储）", true),
                ("配置迁移", false),
            ],
            locations: vec![
                ("数据目录", "~/.zcode"),
                ("会话数据库", "~/.zcode/cli/db/db.sqlite"),
            ],
        },
        PlatformDef {
            id: "cursor",
            name: "Cursor",
            tagline: "AI 代码编辑器",
            status: PLANNED,
            accounts: false,
            sessions: false,
            session_source: "cursor",
            agent_tool: false,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("账号/凭据管理", false),
                ("会话历史管理", false),
                ("配置迁移", false),
            ],
            locations: vec![("配置目录", "~/AppData/Roaming/Cursor")],
        },
    ]
    .into_iter()
    .map(|mut p| {
        // 所有已适配平台统一开放模型管理：直接读写各自原生配置并支持多选批量操作。
        if p.status == SUPPORTED && !p.capabilities.iter().any(|(name, _)| name.contains("模型管理")) {
            p.capabilities
                .push(("模型管理（原生配置 / 批量操作）", true));
        }
        // 跨平台迁移：只有会话以文件 / JSONL / JSON 存放的平台能作为接收方（其余平台的会话在
        // 第三方 SQLite / 扩展数据库里，直接写入有损坏风险），但仍可作为迁出来源。
        if p.sessions {
            let can_target = supports_cross_migrate_target(p.id);
            p.capabilities.push((
                if can_target {
                    "跨平台迁移（可迁入 / 可迁出）"
                } else {
                    "跨平台迁移（仅可迁出）"
                },
                true,
            ));
        }
        p
    })
    .collect()
}

/// 全部平台 ID（含 planned，供 OAuth 2.0 配置等按平台维度展开）。
pub fn all_platform_ids() -> Vec<&'static str> {
    all_platforms().into_iter().map(|p| p.id).collect()
}

/// 静态平台元数据；本机探测与业务聚合由应用层完成。
pub(crate) fn metadata_payload() -> Value {
    let platforms: Vec<Value> = all_platforms()
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "tagline": p.tagline,
                "status": p.status,
                "supported": p.status == SUPPORTED,
                "accounts": p.accounts,
                "sessions": p.sessions,
                "sessionSource": p.session_source,
                "agentTool": p.agent_tool,
                // 会话标题写回方式：native = 写回工具原始存储；overlay = 仅保存在 Nexum 本地覆盖层。
                "titleWrite": if p.agent_tool {
                    json!(title_write_mode(p.id))
                } else {
                    Value::Null
                },
                "variants": p.variants.iter().map(|(id, label)| json!({
                    "id": id, "label": label,
                })).collect::<Vec<Value>>(),
                "capabilities": p.capabilities.iter().map(|(name, done)| json!({
                    "name": name, "done": done,
                })).collect::<Vec<Value>>(),
                "locations": p.locations.iter().map(|(label, path)| json!({
                    "label": label, "path": path,
                })).collect::<Vec<Value>>(),
            })
        })
        .collect();
    json!({ "platforms": platforms })
}

/// 该平台是否支持作为跨平台迁移接收方。
pub fn supports_cross_migrate_target(platform: &str) -> bool {
    CROSS_MIGRATE_TARGETS.contains(&platform)
}

/// 该工具的原始会话存储是否有可写的标题字段。
pub fn title_write_mode(tool: &str) -> &'static str {
    match tool {
        "claude-code" | "qoder-cli" | "codex" | "copilot-cli" | "opencode" | "openclaw"
        | "hermes" | "pi" | "omp" | "mcode" | "kimi" | "grokbuild" | "zcode" => "native",
        _ => "overlay",
    }
}

// ---------------------------------------------------------------------------
// 平台清单访问器（供会话 / 空间模块查询映射，避免各处硬编码）
// ---------------------------------------------------------------------------

/// 平台 id → 会话数据来源（未知平台原样返回，保证向后兼容）。
pub fn session_source_of(platform_id: &str) -> String {
    all_platforms()
        .into_iter()
        .find(|p| p.id == platform_id)
        .map(|p| p.session_source.to_string())
        .unwrap_or_else(|| platform_id.to_string())
}

/// 该平台是否属于 16 个 AI 工具会话资产（走 `agent_sessions` 引擎）。
pub fn is_agent_tool_platform(platform_id: &str) -> bool {
    all_platforms()
        .into_iter()
        .any(|p| p.id == platform_id && p.agent_tool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms_declare_account_and_session_capabilities() {
        let payload = metadata_payload();
        let list = payload["platforms"].as_array().unwrap();
        let find = |id: &str| list.iter().find(|p| p["id"] == id).unwrap_or_else(|| panic!("缺少平台 {id}"));

        // 账号切换 + 会话管理都具备的平台（WorkBuddy 与 CodeBuddy 系列）
        for id in ["workbuddy", "codebuddy-ide", "codebuddy-cli", "vscode-codebuddy"] {
            let p = find(id);
            assert_eq!(p["supported"], true, "{id} 应为 supported");
            assert_eq!(p["accounts"], true, "{id} 应支持账号");
            assert_eq!(p["sessions"], true, "{id} 应支持会话管理");
        }
        // 账号管理 + 会话管理都具备的 AI 工具平台（16 个会话来源）
        for id in [
            "claude-code", "codex", "gemini-cli", "copilot-cli", "qoder-cli",
            "opencode", "openclaw", "hermes", "pi", "omp", "mcode", "kimi", "dsh", "agy",
            "grokbuild", "zcode",
        ] {
            let p = find(id);
            assert_eq!(p["supported"], true, "{id} 应为 supported");
            assert_eq!(p["accounts"], true, "{id} 应支持账号管理");
            assert_eq!(p["sessions"], true, "{id} 应支持会话管理");
        }
        // 仅支持会话管理的工具应用不存在（保留能力声明的完整性检查）
        let tool_platforms = list
            .iter()
            .filter(|p| p["id"] != "workbuddy" && p["sessions"] == true)
            .count();
        assert_eq!(tool_platforms, 19, "16 个 AI 工具 + CodeBuddy IDE / CLI / VS Code 插件");
        // 尚未接入的平台仍为规划中
        let cursor = find("cursor");
        assert_eq!(cursor["supported"], false);
        assert_eq!(cursor["sessions"], false);
    }

    #[test]
    fn capability_matrix_matches_space_workspace_and_resume_reality() {
        let payload = metadata_payload();
        let list = payload["platforms"].as_array().unwrap();
        let caps = |id: &str| -> Vec<(String, bool)> {
            list.iter()
                .find(|p| p["id"] == id)
                .unwrap_or_else(|| panic!("缺少平台 {id}"))["capabilities"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    (
                        c["name"].as_str().unwrap_or("").to_string(),
                        c["done"].as_bool().unwrap_or(false),
                    )
                })
                .collect()
        };
        let has = |id: &str, needle: &str, done: bool| {
            caps(id)
                .iter()
                .any(|(name, d)| name.contains(needle) && *d == done)
        };

        // 所有已适配平台均开放模型管理（按各自原生配置文件读写）
        for p in list.iter().filter(|p| p["supported"].as_bool() == Some(true)) {
            let id = p["id"].as_str().unwrap_or("");
            assert!(has(id, "模型管理", true), "{id} 应声明模型管理能力");
        }
        assert!(!has("cursor", "模型管理", true), "未适配平台不应声明模型管理");
        // 19 个非 WorkBuddy 平台都有空间管理入口（按工作目录归属、级联会话）
        for id in [
            "codebuddy-ide", "codebuddy-cli", "vscode-codebuddy",
            "claude-code", "codex", "gemini-cli", "copilot-cli", "qoder-cli",
            "opencode", "openclaw", "hermes", "pi", "omp", "mcode", "kimi", "dsh",
            "agy", "grokbuild", "zcode",
        ] {
            assert!(has(id, "空间管理", true), "{id} 应声明空间管理能力");
        }
        // 15 个 agent 工具支持改写原始存储的工作目录；Antigravity 明确标为不支持
        for id in [
            "claude-code", "codex", "gemini-cli", "copilot-cli", "qoder-cli",
            "opencode", "openclaw", "hermes", "pi", "omp", "mcode", "kimi", "dsh",
            "grokbuild", "zcode",
        ] {
            assert!(has(id, "修改工作目录", true), "{id} 应声明修改工作目录能力");
        }
        assert!(has("agy", "修改工作目录", false));
        // 无恢复命令的工具不得声明已支持复制恢复命令；有恢复命令的保持已支持
        for id in ["openclaw", "hermes", "dsh", "zcode"] {
            assert!(
                !has(id, "复制恢复命令", true),
                "{id} 扫描结果没有恢复命令，不能声明已支持复制恢复命令"
            );
        }
        for id in ["claude-code", "codex", "gemini-cli", "copilot-cli", "qoder-cli", "opencode", "pi", "omp", "mcode", "kimi", "agy", "grokbuild"] {
            assert!(has(id, "复制恢复命令", true), "{id} 应声明复制恢复命令能力");
        }
        // 跨平台迁移：12 个文件型平台可作接收方；数据库型平台仅可迁出
        for id in [
            "workbuddy", "claude-code", "qoder-cli", "codex", "gemini-cli", "copilot-cli",
            "pi", "omp", "kimi", "dsh", "agy", "grokbuild",
        ] {
            assert!(has(id, "跨平台迁移（可迁入", true), "{id} 应声明可接收迁移");
        }
        for id in [
            "codebuddy-ide", "codebuddy-cli", "vscode-codebuddy",
            "opencode", "openclaw", "hermes", "mcode", "zcode",
        ] {
            assert!(has(id, "跨平台迁移（仅可迁出", true), "{id} 只应声明可迁出");
            assert!(!has(id, "跨平台迁移（可迁入", true), "{id} 不应声明可迁入");
        }
        assert!(!has("cursor", "跨平台迁移", true), "未适配平台不应声明跨平台迁移");
    }

    #[test]
    fn platform_manifest_maps_session_source_and_agent_tool() {
        // 平台 id 与会话来源不同名的少数情况：vscode-codebuddy → vscode-ext
        assert_eq!(session_source_of("vscode-codebuddy"), "vscode-ext");
        assert_eq!(session_source_of("codebuddy-cli"), "codebuddy-cli");
        assert_eq!(session_source_of("unknown-x"), "unknown-x");

        // agent_tool 标记：16 个 AI 工具为 true，CodeBuddy 系列与 WorkBuddy 为 false
        assert!(is_agent_tool_platform("claude-code"));
        assert!(is_agent_tool_platform("zcode"));
        assert!(!is_agent_tool_platform("vscode-codebuddy"));
        assert!(!is_agent_tool_platform("workbuddy"));
        assert!(!is_agent_tool_platform("cursor"));

        // 与 agent_sessions 的 16 个来源完全对齐
        let ids: Vec<&str> = all_platforms()
            .into_iter()
            .filter(|p| p.agent_tool)
            .map(|p| p.id)
            .collect();
        assert_eq!(ids.len(), 16);
        for expected in crate::application::sessions::agent_service::TOOLS.iter().map(|t| t.id) {
            assert!(ids.contains(&expected), "清单缺少 AI 工具 {expected}");
        }
    }

    #[test]
    fn agent_tools_declare_title_write_mode() {
        let payload = metadata_payload();
        let list = payload["platforms"].as_array().unwrap();
        let title_write = |id: &str| -> Value {
            list.iter()
                .find(|p| p["id"] == id)
                .unwrap_or_else(|| panic!("缺少平台 {id}"))["titleWrite"]
                .clone()
        };
        // 13 个工具有可写的原生标题字段
        for id in [
            "claude-code", "qoder-cli", "codex", "copilot-cli", "opencode", "openclaw",
            "hermes", "pi", "omp", "mcode", "kimi", "grokbuild", "zcode",
        ] {
            assert_eq!(title_write(id), "native", "{id} 的标题应写回原始存储");
        }
        // Gemini CLI（标题来自首条提问）/ DSH（会话头不存标题）/ Antigravity（无标题字段）走本地覆盖层
        for id in ["gemini-cli", "dsh", "agy"] {
            assert_eq!(title_write(id), "overlay", "{id} 只能保存在本地覆盖层");
        }
        // 非 agent 平台不带 titleWrite
        for id in ["workbuddy", "codebuddy-ide", "vscode-codebuddy", "cursor"] {
            assert!(title_write(id).is_null(), "{id} 不应声明 titleWrite");
        }
    }
}
