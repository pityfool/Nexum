//! 多平台（AI 智能体工具）注册表。
//!
//! 本工具定位是「多智能体平台 · 账号与会话数据管理面板」。目前只完整实现 **WorkBuddy**
//! （国内版 / 国际版）；Codex、Claude Code、Gemini CLI、Cursor 等作为**计划中**平台预留：
//! 侧边栏可切换、可展示能力矩阵，但操作入口会提示未实现。
//!
//! 扩展一个新平台时，理想的做法是为该平台提供一套与 `accounts / auth_file / migrate /
//! switch` 同形的实现，并在这里把 `status` 从 `planned` 改为 `supported`。
//! 前端仅依赖本注册表返回的元数据渲染，无需为每个平台写死 UI。

use serde_json::{json, Value};

/// 平台状态。
const SUPPORTED: &str = "supported";
const PLANNED: &str = "planned";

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
            variants: vec![("cn", "国内版"), ("ai", "国际版")],
            capabilities: vec![
                ("账号库（含凭据）", true),
                ("一键切换登录", true),
                ("数据归属迁移", true),
                ("按组去重", true),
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
            variants: vec![("cn", "国内版"), ("ai", "国际版")],
            capabilities: vec![
                ("检测安装与运行状态", true),
                ("读取当前登录账号", true),
                ("一键切换账号", true),
                ("关闭并重启客户端", true),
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
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("检测配置与运行状态", true),
                ("读取当前登录账号", true),
                ("一键切换默认账号", true),
                ("自动同步档位缓存", true),
            ],
            locations: vec![
                ("配置文件", "~/.codebuddy/settings.json"),
                ("状态记录", "~/.codebuddy-rotate/state.json"),
                ("运行时缓存", "~/.codebuddy/local_storage"),
            ],
        },
        PlatformDef {
            id: "vscode-codebuddy",
            name: "VS Code CodeBuddy 插件",
            tagline: "VS Code 内的 CodeBuddy 扩展 · 一键切换登录",
            status: SUPPORTED,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("检测插件与运行状态", true),
                ("读取当前登录账号", true),
                ("一键切换账号", true),
                ("关闭并重启 VS Code", true),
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
            tagline: "Anthropic 官方 CLI 智能体",
            status: PLANNED,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("账号/凭据管理", false),
                ("会话历史管理", false),
                ("配置迁移", false),
            ],
            locations: vec![("配置目录", "~/.claude")],
        },
        PlatformDef {
            id: "codex",
            name: "Codex CLI",
            tagline: "OpenAI 官方 CLI 智能体",
            status: PLANNED,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("账号/凭据管理", false),
                ("会话历史管理", false),
                ("配置迁移", false),
            ],
            locations: vec![("配置目录", "~/.codex")],
        },
        PlatformDef {
            id: "gemini-cli",
            name: "Gemini CLI",
            tagline: "Google 官方 CLI 智能体",
            status: PLANNED,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("账号/凭据管理", false),
                ("会话历史管理", false),
                ("配置迁移", false),
            ],
            locations: vec![("配置目录", "~/.gemini")],
        },
        PlatformDef {
            id: "cursor",
            name: "Cursor",
            tagline: "AI 代码编辑器",
            status: PLANNED,
            variants: vec![("default", "默认")],
            capabilities: vec![
                ("账号/凭据管理", false),
                ("会话历史管理", false),
                ("配置迁移", false),
            ],
            locations: vec![("配置目录", "~/AppData/Roaming/Cursor")],
        },
    ]
}

/// 平台列表（供前端渲染侧边栏与占位页）。
pub fn platforms_payload() -> Value {
    let platforms: Vec<Value> = all_platforms()
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "tagline": p.tagline,
                "status": p.status,
                "supported": p.status == SUPPORTED,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workbuddy_and_tool_platforms_supported_others_planned() {
        let payload = platforms_payload();
        let list = payload["platforms"].as_array().unwrap();
        let supported = ["workbuddy", "codebuddy-ide", "codebuddy-cli", "vscode-codebuddy"];
        for id in supported {
            let p = list.iter().find(|p| p["id"] == id).unwrap();
            assert_eq!(p["supported"], true, "{id} 应为 supported");
        }
        for p in list {
            let id = p["id"].as_str().unwrap_or("");
            if !supported.contains(&id) {
                assert_eq!(p["supported"], false, "{id} 应为 planned");
            }
        }
    }
}
