//! 应用栏「只显示有数据的应用」本机数据探测。
//!
//! 纯只读判断：按平台用户数据目录 / 关键文件是否存在决定是否认为该平台有本机数据，
//! 不改动任何平台原始数据，也不读取凭据内容。供 `providers::platforms_payload` 输出
//! `hasData` 字段，前端据此按设置开关过滤侧边栏应用列表。

use std::path::{Path, PathBuf};

use crate::agent_sessions::AgentEnv;
use crate::paths;
use crate::safe_storage;

/// 探测时使用的用户目录集合（生产取真实用户目录，测试指向临时 home）。
struct Env {
    home: PathBuf,
    agent: AgentEnv,
    workbuddy_roots: Vec<PathBuf>,
    codebuddy_ide_roots: Vec<PathBuf>,
    codebuddy_cli_root: PathBuf,
    vscode_ext_dir: Option<PathBuf>,
    cursor_root: Option<PathBuf>,
}

impl Env {
    fn real() -> Self {
        let home = paths::home_dir();
        let app_data = dirs::data_dir();
        Self {
            home: home.clone(),
            agent: AgentEnv::real(),
            workbuddy_roots: vec![
                paths::Variant::Cn.data_root(),
                paths::Variant::Ai.data_root(),
            ],
            codebuddy_ide_roots: [
                safe_storage::codebuddy_cn_data_dir(),
                safe_storage::codebuddy_intl_data_dir(),
            ]
            .into_iter()
            .flatten()
            .collect(),
            codebuddy_cli_root: home.join(".codebuddy"),
            vscode_ext_dir: app_data
                .as_ref()
                .map(|d| d.join("Code").join("User").join("globalStorage").join("tencent-cloud.coding-copilot")),
            cursor_root: app_data.as_ref().map(|d| d.join("Cursor")),
        }
    }

    #[cfg(test)]
    fn from_home(home: &Path) -> Self {
        let app_data = home.join("AppData").join("Roaming");
        Self {
            home: home.to_path_buf(),
            agent: AgentEnv::from_home(home),
            workbuddy_roots: vec![home.join(".workbuddy"), home.join(".workbuddy-ai")],
            codebuddy_ide_roots: vec![app_data.join("CodeBuddy CN"), app_data.join("CodeBuddy")],
            codebuddy_cli_root: home.join(".codebuddy"),
            vscode_ext_dir: Some(
                app_data.join("Code").join("User").join("globalStorage").join("tencent-cloud.coding-copilot"),
            ),
            cursor_root: Some(app_data.join("Cursor")),
        }
    }
}

/// 目录内（含有限层级子目录）存在实际文件才视为“有数据”，避免安装器创建的空目录误报。
fn dir_has_files(p: &Path, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    let Ok(read) = std::fs::read_dir(p) else {
        return false;
    };
    for entry in read.flatten().take(256) {
        let path = entry.path();
        if path.is_file() {
            return true;
        }
        if path.is_dir() && dir_has_files(&path, depth + 1) {
            return true;
        }
    }
    false
}

fn has_files(p: &Path) -> bool {
    dir_has_files(p, 0)
}

fn any_dir_has_files(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| has_files(p))
}

fn any_file_exists(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| p.is_file())
}

/// 非空文件才算有效数据（排除安装器或清理工具留下的 0 字节占位文件）。
fn non_empty_file(p: &Path) -> bool {
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

/// 递归查找会话 jsonl 正文（Claude Code / Codex 的会话与索引格式均为 jsonl）。
fn has_jsonl_files(p: &Path, depth: usize) -> bool {
    if depth > 6 {
        return false;
    }
    let Ok(read) = std::fs::read_dir(p) else {
        return false;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_file() {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.ends_with(".jsonl") || name.ends_with(".jsonl.zst") || name.ends_with(".jsonl.zstd") {
                return true;
            }
        } else if path.is_dir() && has_jsonl_files(&path, depth + 1) {
            return true;
        }
    }
    false
}

fn any_has_jsonl(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| has_jsonl_files(p, 0))
}

/// 判断平台 `id` 在本机是否存在用户数据（只读、快速路径检查）。
pub fn platform_has_data(id: &str) -> bool {
    has_data_in(id, &Env::real())
}

/// 纯逻辑探测入口，便于用临时目录注入单测。
fn has_data_in(id: &str, env: &Env) -> bool {
    let a = &env.agent;
    match id {
        // WorkBuddy：国内 / 国际版数据库或登录态文件
        "workbuddy" => {
            let mut markers: Vec<PathBuf> = Vec::new();
            for root in &env.workbuddy_roots {
                markers.push(root.join("workbuddy.db"));
                markers.push(root.join("auth").join("workbuddy-desktop.info"));
                markers.push(root.join("auth").join("workbuddy-desktop-ai.info"));
                markers.push(root.join("workbuddy-desktop.info"));
                markers.push(root.join("workbuddy-desktop-ai.info"));
            }
            any_file_exists(&markers)
        }
        // CodeBuddy IDE：任一档位的用户数据目录
        "codebuddy-ide" => any_dir_has_files(&env.codebuddy_ide_roots),
        // CodeBuddy CLI：配置 / 会话 / 档位状态目录
        "codebuddy-cli" => {
            any_file_exists(&[
                env.codebuddy_cli_root.join("settings.json"),
                env.home.join(".codebuddy-rotate").join("state.json"),
            ]) || has_files(&env.codebuddy_cli_root.join("projects"))
        }
        // VS Code CodeBuddy 插件：扩展数据目录存在即视为已安装
        "vscode-codebuddy" => env
            .vscode_ext_dir
            .as_deref()
            .map(|p| has_files(p))
            .unwrap_or(false),
        // Claude Code：会话正文（projects/**/*.jsonl、sessions/）与会话历史索引
        // （history.jsonl、旧版 ~/.claude.json）。只装了 settings.json 不含会话数据，不算「用过」。
        "claude-code" => {
            any_has_jsonl(&[a.claude.join("projects"), a.claude.join("sessions")])
                || non_empty_file(&a.claude.join("history.jsonl"))
                || non_empty_file(&env.home.join(".claude.json"))
        }
        // Codex：会话 rollout（sessions/、archived_sessions/）与 session_index.jsonl / history.jsonl
        "codex" => {
            any_has_jsonl(&[
                a.codex.join("sessions"),
                a.codex.join("archived_sessions"),
            ]) || non_empty_file(&a.codex.join("session_index.jsonl"))
                || non_empty_file(&a.codex.join("history.jsonl"))
        }
        // 其余 14 个 AI 工具：各自的用户数据根（与 agent_sessions 的扫描目录一致）
        "gemini-cli" => {
            // ~/.gemini 也被 Antigravity 共用，因此只认 Gemini CLI 自己的子路径
            has_files(&a.gemini.join("tmp"))
                || a.gemini.join("oauth_creds.json").is_file()
                || a.gemini.join("settings.json").is_file()
        }
        "copilot-cli" => has_files(&a.copilot),
        "qoder-cli" => has_files(&a.qoder) || has_files(&a.qoder_cn),
        "opencode" => has_files(&a.opencode) || has_files(&a.opencode_config),
        "openclaw" => has_files(&a.openclaw),
        "hermes" => has_files(&a.hermes),
        "pi" => has_files(&a.pi),
        "omp" => has_files(&a.omp),
        "mcode" => has_files(&a.mcode),
        "kimi" => has_files(&a.kimi),
        "dsh" => has_files(&a.dsh),
        "agy" => any_dir_has_files(&a.agy_roots),
        "grokbuild" => has_files(&a.grok),
        "zcode" => has_files(&a.zcode),
        // 规划中平台没有接入能力，不因安装目录存在而出现在「只显示有数据」模式
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn detects_only_platforms_with_real_user_data() {
        let root = std::env::temp_dir().join(format!("nexum-app-detect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = Env::from_home(&root);

        // 空目录 / 无数据平台全部不显示
        for id in [
            "workbuddy", "codebuddy-ide", "codebuddy-cli", "vscode-codebuddy",
            "claude-code", "codex", "gemini-cli", "agy", "cursor",
        ] {
            assert!(!has_data_in(id, &env), "{id} 不应有误报");
        }

        // WorkBuddy：只有 workbuddy.db 才算有数据
        fs::create_dir_all(root.join(".workbuddy/auth")).unwrap();
        assert!(!has_data_in("workbuddy", &env));
        fs::write(root.join(".workbuddy/workbuddy.db"), b"db").unwrap();
        assert!(has_data_in("workbuddy", &env));

        // Gemini CLI 与 Antigravity 共用 ~/.gemini：只建 antigravity/brain 不应点亮 Gemini CLI
        fs::create_dir_all(root.join(".gemini/antigravity/brain")).unwrap();
        fs::write(root.join(".gemini/antigravity/brain/s1"), b"x").unwrap();
        assert!(!has_data_in("gemini-cli", &env));
        assert!(has_data_in("agy", &env));
        fs::create_dir_all(root.join(".gemini/tmp")).unwrap();
        fs::write(root.join(".gemini/tmp/session"), b"x").unwrap();
        assert!(has_data_in("gemini-cli", &env));

        // Claude Code：只有配置/空目录不算，会话正文或历史索引才算有数据
        fs::create_dir_all(root.join(".claude/projects")).unwrap();
        fs::write(root.join(".claude/settings.json"), b"{}").unwrap();
        assert!(!has_data_in("claude-code", &env));
        fs::write(root.join(".claude/history.jsonl"), b"").unwrap();
        assert!(!has_data_in("claude-code", &env));
        fs::write(root.join(".claude/history.jsonl"), b"{\"display\":\"hi\"}\n").unwrap();
        assert!(has_data_in("claude-code", &env));
        fs::remove_file(root.join(".claude/history.jsonl")).unwrap();
        fs::write(root.join(".claude.json"), b"{\"projects\":{}}").unwrap();
        assert!(has_data_in("claude-code", &env));
        fs::remove_file(root.join(".claude.json")).unwrap();
        fs::create_dir_all(root.join(".claude/projects/p")).unwrap();
        fs::write(root.join(".claude/projects/p/s.jsonl"), b"{}").unwrap();
        assert!(has_data_in("claude-code", &env));

        // Codex：只有 config.toml 不算，sessions 下的 rollout jsonl 或索引才算有数据
        fs::create_dir_all(root.join(".codex/sessions/2026/01/02")).unwrap();
        fs::write(root.join(".codex/config.toml"), b"model = \"x\"").unwrap();
        assert!(!has_data_in("codex", &env));
        fs::write(
            root.join(".codex/sessions/2026/01/02/rollout-1.jsonl"),
            b"{\"type\":\"session_meta\"}\n",
        )
        .unwrap();
        assert!(has_data_in("codex", &env));
        fs::remove_dir_all(root.join(".codex/sessions")).unwrap();
        fs::write(root.join(".codex/session_index.jsonl"), b"{}\n").unwrap();
        assert!(has_data_in("codex", &env));

        // CodeBuddy 工具平台（空目录不误报，有实际文件才点亮）
        fs::create_dir_all(root.join("AppData/Roaming/CodeBuddy CN/User/globalStorage")).unwrap();
        assert!(!has_data_in("codebuddy-ide", &env));
        fs::write(root.join("AppData/Roaming/CodeBuddy CN/User/globalStorage/state.vscdb"), b"db").unwrap();
        assert!(has_data_in("codebuddy-ide", &env));
        fs::create_dir_all(root.join(".codebuddy")).unwrap();
        fs::write(root.join(".codebuddy/settings.json"), b"{}").unwrap();
        assert!(has_data_in("codebuddy-cli", &env));
        fs::create_dir_all(root.join("AppData/Roaming/Code/User/globalStorage/tencent-cloud.coding-copilot")).unwrap();
        assert!(!has_data_in("vscode-codebuddy", &env));
        fs::write(root.join("AppData/Roaming/Code/User/globalStorage/tencent-cloud.coding-copilot/README"), b"x").unwrap();
        assert!(has_data_in("vscode-codebuddy", &env));

        let _ = fs::remove_dir_all(&root);
    }
}

