//! 通用 AI 工具会话资产（统一纳管本机各 CLI 智能体的会话）。
//!
//! 对标 cc-switch 的工具矩阵，Nexum 以「会话资产」而不是「供应商配置」为核心：
//! 把本机各 AI 工具散落的会话记录统一发现、浏览与管理。
//!
//! 当前支持的会话来源（对齐 cc-switch 的工具矩阵）：
//! - `claude-code`：`~/.claude/projects/<project>/<session>.jsonl`
//! - `codex`：`~/.codex/sessions/**/*.jsonl[.zst]` 与 `~/.codex/archived_sessions/**/*.jsonl[.zst]`
//! - `gemini-cli`：`~/.gemini/tmp/<project>/chats/session-*.json(.jsonl)`
//! - `copilot-cli`：`~/.copilot/session-state/<sid>/events.jsonl`
//! - `qoder-cli`：`~/.qoder/projects` 与 `~/.qoder-cn/projects`（Claude Code 同格式）
//! - `opencode`：`~/.local/share/opencode/storage`（JSON）与 `opencode.db`（SQLite v1 / v2）
//! - `openclaw`：`~/.openclaw/agents/<agent>/agent/openclaw-agent.sqlite` 与旧版 `sessions/*.jsonl`
//! - `hermes`：`~/.hermes/state.db`（Windows 为 `%LOCALAPPDATA%\hermes`）与 `sessions/*.jsonl`
//! - `pi` / `omp`：`~/.pi/agent/sessions` 与 `~/.omp/agent/sessions`（JSONL 会话树）
//! - `mcode`：`~/.minimax/v2/sqlite/runtime-state.sqlite`
//! - `kimi`：`~/.kimi-code/sessions/<workspace>/<sid>/`（`state.json` + `agents/main/wire.jsonl`）
//! - `dsh`：`~/.dsh/sessions/<project>/<sid>/session.vN.jsonl[.zstd]`
//! - `agy`：`~/.gemini/antigravity*/brain/<sid>/.system_generated/logs/transcript_full.jsonl`
//! - `grokbuild`：`~/.grok/sessions` 与 `~/.grok/archived_sessions`（`summary.json` + `chat_history.jsonl`）
//! - `zcode`：`~/.zcode/cli/db/db.sqlite`
//!
//! 文件型来源的会话进回收站时把文件 / 目录移到 `~/.nexum/trash/agent-sessions/`；
//! SQLite 型来源（opencode db / openclaw / hermes / mcode / zcode）不改第三方数据库，
//! 软删只在 `~/.nexum/agent-sessions-state.json` 标记，彻底删除前先备份数据库文件再尽力清理库内记录并留隐藏标记。
//!
//! 每条会话都是可管理的资产：
//! - 重命名（有原生标题字段的工具写回原始存储，其余保存在 `~/.nexum/agent-sessions-state.json` 覆盖层）
//! - 置顶
//! - 移入回收站：把会话文件 / 目录移动到 `~/.nexum/trash/agent-sessions/<tool>/<sid>/`
//! - 恢复：按记录的原路径移回
//! - 彻底删除：先备份到 `~/.nexum/backups/agent-sessions/<时间>-<tool>-<sid>/` 再删除
//! - 正文分页懒加载（复用 `transcript::paginate_transcript`）

use serde_json::{json, Value};
#[cfg(test)]
use rusqlite::Connection;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::infrastructure::sqlite::now_ms;
use crate::infrastructure::fs::durable_write_str;
use crate::domain::transcript::paginate_transcript;
pub(crate) use crate::platforms::agents::core::*;
use crate::platforms::agents::{
    agy, claude_code, codex, copilot, dsh, gemini, grok, hermes, kimi, mcode, openclaw, opencode,
    pi, zcode,
};

/// 一个受支持的工具。
#[derive(Debug, Clone, Copy)]
pub struct ToolDef {
    pub id: &'static str,
    pub name: &'static str,
}

/// 第一阶段支持的工具（按界面展示顺序）。
pub const TOOLS: &[ToolDef] = &[
    ToolDef { id: "claude-code", name: "Claude Code" },
    ToolDef { id: "codex", name: "Codex" },
    ToolDef { id: "gemini-cli", name: "Gemini CLI" },
    ToolDef { id: "copilot-cli", name: "GitHub Copilot CLI" },
    ToolDef { id: "qoder-cli", name: "Qoder CLI" },
    ToolDef { id: "opencode", name: "OpenCode" },
    ToolDef { id: "openclaw", name: "OpenClaw" },
    ToolDef { id: "hermes", name: "Hermes" },
    ToolDef { id: "pi", name: "Pi" },
    ToolDef { id: "omp", name: "Oh My Pi" },
    ToolDef { id: "mcode", name: "MiniMax Code" },
    ToolDef { id: "kimi", name: "Kimi Code" },
    ToolDef { id: "dsh", name: "DeepSeek Harness" },
    ToolDef { id: "agy", name: "Antigravity" },
    ToolDef { id: "grokbuild", name: "Grok Build" },
    ToolDef { id: "zcode", name: "ZCode" },
];

fn tool_name(id: &str) -> Option<&'static str> {
    TOOLS.iter().find(|t| t.id == id).map(|t| t.name)
}

fn scan_claude_code(env: &AgentEnv, out: &mut Vec<Scanned>) {
    claude_code::scan_projects(&env.claude.join("projects"), "claude-code", "claude", out);
}

fn scan_qoder(env: &AgentEnv, out: &mut Vec<Scanned>) {
    claude_code::scan_projects(&env.qoder.join("projects"), "qoder-cli", "qodercli", out);
    claude_code::scan_projects(&env.qoder_cn.join("projects"), "qoder-cli", "qoderclicn", out);
}

fn scan_codex(env: &AgentEnv, out: &mut Vec<Scanned>) { codex::rollout::scan(env, out); }
fn scan_gemini(env: &AgentEnv, out: &mut Vec<Scanned>) { gemini::scan(env, out); }
fn scan_copilot(env: &AgentEnv, out: &mut Vec<Scanned>) { copilot::scan(env, out); }
fn scan_opencode(env: &AgentEnv, out: &mut Vec<Scanned>) { opencode::scan(env, out); }
fn scan_openclaw(env: &AgentEnv, out: &mut Vec<Scanned>) { openclaw::scan(env, out); }
fn scan_hermes(env: &AgentEnv, out: &mut Vec<Scanned>) { hermes::scan(env, out); }
fn scan_pi_default(env: &AgentEnv, out: &mut Vec<Scanned>) { pi::scan_pi(env, out); }
fn scan_omp_default(env: &AgentEnv, out: &mut Vec<Scanned>) { pi::scan_omp(env, out); }
fn scan_mcode(env: &AgentEnv, out: &mut Vec<Scanned>) { mcode::scan(env, out); }
fn scan_kimi(env: &AgentEnv, out: &mut Vec<Scanned>) { kimi::scan(env, out); }
fn scan_dsh(env: &AgentEnv, out: &mut Vec<Scanned>) { dsh::scan(env, out); }
fn scan_agy(env: &AgentEnv, out: &mut Vec<Scanned>) { agy::scan(env, out); }
fn scan_grok(env: &AgentEnv, out: &mut Vec<Scanned>) { grok::scan(env, out); }
fn scan_zcode(env: &AgentEnv, out: &mut Vec<Scanned>) { zcode::scan(env, out); }

fn load_claude(_: &str, p: &Path) -> Result<Vec<Value>, String> { claude_code::load_messages(p) }
fn load_codex_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { codex::rollout::load_messages(p) }
fn load_gemini_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { gemini::load_messages(p) }
fn load_copilot_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { copilot::load_messages(p) }
fn load_pi_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { pi::load_messages(p, false) }
fn load_omp_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { pi::load_messages(p, true) }
fn load_kimi_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { kimi::load_messages(p) }
fn load_dsh_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { dsh::load_messages(p) }
fn load_agy_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { agy::load_messages(p) }
fn load_grok_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { grok::load_messages(p) }
fn load_opencode_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { opencode::load_messages(sid, p) }
fn load_openclaw_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { openclaw::load_messages(sid, p) }
fn load_hermes_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { hermes::load_messages(sid, p) }
fn load_mcode_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { mcode::load_messages(sid, p) }
fn load_zcode_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { zcode::load_messages(sid, p) }

fn del_none(_sid: &str, _path: &Path) -> Result<(), String> { Ok(()) }

struct AgentAdapter {
    id: &'static str,
    scan: fn(&AgentEnv, &mut Vec<Scanned>),
    load: fn(&str, &Path) -> Result<Vec<Value>, String>,
    delete_native: fn(&str, &Path) -> Result<(), String>,
}

/// 16 个工具的适配器表——新增工具只需在此加一行。
static ADAPTERS: &[AgentAdapter] = &[
    AgentAdapter { id: "claude-code", scan: scan_claude_code, load: load_claude, delete_native: del_none },
    AgentAdapter { id: "codex", scan: scan_codex, load: load_codex_ad, delete_native: del_none },
    AgentAdapter { id: "gemini-cli", scan: scan_gemini, load: load_gemini_ad, delete_native: del_none },
    AgentAdapter { id: "copilot-cli", scan: scan_copilot, load: load_copilot_ad, delete_native: del_none },
    AgentAdapter { id: "qoder-cli", scan: scan_qoder, load: load_claude, delete_native: del_none },
    AgentAdapter { id: "opencode", scan: scan_opencode, load: load_opencode_ad, delete_native: opencode::delete_native },
    AgentAdapter { id: "openclaw", scan: scan_openclaw, load: load_openclaw_ad, delete_native: openclaw::delete_native },
    AgentAdapter { id: "hermes", scan: scan_hermes, load: load_hermes_ad, delete_native: hermes::delete_native },
    AgentAdapter { id: "pi", scan: scan_pi_default, load: load_pi_ad, delete_native: del_none },
    AgentAdapter { id: "omp", scan: scan_omp_default, load: load_omp_ad, delete_native: del_none },
    AgentAdapter { id: "mcode", scan: scan_mcode, load: load_mcode_ad, delete_native: mcode::delete_native },
    AgentAdapter { id: "kimi", scan: scan_kimi, load: load_kimi_ad, delete_native: kimi::delete_native },
    AgentAdapter { id: "dsh", scan: scan_dsh, load: load_dsh_ad, delete_native: del_none },
    AgentAdapter { id: "agy", scan: scan_agy, load: load_agy_ad, delete_native: del_none },
    AgentAdapter { id: "grokbuild", scan: scan_grok, load: load_grok_ad, delete_native: del_none },
    AgentAdapter { id: "zcode", scan: scan_zcode, load: load_zcode_ad, delete_native: zcode::delete_native },
];

fn adapter_for(tool: &str) -> Option<&'static AgentAdapter> {
    ADAPTERS.iter().find(|a| a.id == tool)
}

fn delete_native_rows(tool: &str, sid: &str, path: &Path) -> Result<(), String> {
    match adapter_for(tool) {
        Some(a) => (a.delete_native)(sid, path),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// 全量扫描与列表
// ---------------------------------------------------------------------------

fn scan_tool(env: &AgentEnv, tool: &str) -> Vec<Scanned> {
    let mut out = Vec::new();
    if let Some(a) = adapter_for(tool) {
        (a.scan)(env, &mut out);
    }
    out
}

fn scan_all(env: &AgentEnv) -> Vec<Scanned> {
    let mut out = Vec::new();
    for tool in TOOLS {
        out.extend(scan_tool(env, tool.id));
    }
    out
}

fn build_item(s: &Scanned, entry: Option<&Entry>) -> Value {
    let custom = entry
        .and_then(|e| e.custom_title.clone())
        .filter(|t| !t.trim().is_empty());
    let pinned = entry.map(|e| e.pinned).unwrap_or(false);
    let title = custom.clone().unwrap_or_else(|| s.raw_title.clone());
    json!({
        "id": key_of(s.tool, &s.sid),
        "tool": s.tool,
        "toolName": tool_name(s.tool).unwrap_or(s.tool),
        "sid": s.sid,
        "title": title,
        "rawTitle": s.raw_title,
        "customTitle": custom,
        "projectDir": s.project_dir,
        "projectName": s.project_dir.as_deref().and_then(path_basename),
        "createdAt": s.created_at,
        "lastActiveAt": s.last_active_at,
        "pinned": pinned,
        "pinnedAt": entry.and_then(|e| e.pinned_at),
        "deletedAt": entry.and_then(|e| e.deleted_at),
        "resumeCommand": s.resume_command,
        "sourcePath": s.read_path.to_string_lossy(),
    })
}

fn build_trash_item(key: &str, entry: &Entry, meta: &TrashedMeta) -> Value {
    let custom = entry.custom_title.clone().filter(|t| !t.trim().is_empty());
    let title = custom.clone().unwrap_or_else(|| meta.raw_title.clone());
    json!({
        "id": key,
        "tool": meta.tool,
        "toolName": tool_name(&meta.tool).unwrap_or(meta.tool.as_str()),
        "sid": meta.sid,
        "title": title,
        "rawTitle": meta.raw_title,
        "customTitle": custom,
        "projectDir": meta.project_dir,
        "projectName": meta.project_dir.as_deref().and_then(path_basename),
        "createdAt": meta.created_at,
        "lastActiveAt": meta.last_active_at,
        "pinned": entry.pinned,
        "pinnedAt": entry.pinned_at,
        "deletedAt": entry.deleted_at,
        "resumeCommand": meta.resume_command,
        "sourcePath": entry
            .trash
            .as_ref()
            .and_then(|t| t.items.first())
            .map(|i| i.original.clone())
            .unwrap_or_default(),
    })
}

fn sort_items(items: &mut [Value]) {
    items.sort_by(|a, b| {
        let a_deleted = a["deletedAt"].as_i64();
        let b_deleted = b["deletedAt"].as_i64();
        match (a_deleted, b_deleted) {
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            _ => {}
        }
        let a_pinned = a["pinned"].as_bool().unwrap_or(false);
        let b_pinned = b["pinned"].as_bool().unwrap_or(false);
        match (a_pinned, b_pinned) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        if a_deleted.is_some() {
            return b_deleted.cmp(&a_deleted);
        }
        let a_ts = a["pinnedAt"]
            .as_i64()
            .filter(|_| a_pinned)
            .unwrap_or_else(|| a["lastActiveAt"].as_i64().unwrap_or(0));
        let b_ts = b["pinnedAt"]
            .as_i64()
            .filter(|_| b_pinned)
            .unwrap_or_else(|| b["lastActiveAt"].as_i64().unwrap_or(0));
        b_ts.cmp(&a_ts)
    });
}

/// 列出所有已纳管工具的会话资产（正常 + 回收站，按置顶与最近活跃排序）。
pub fn list() -> Value {
    list_with_env(&AgentEnv::real())
}

/// 列出某个工具的会话（对应前端某个应用页下的「会话管理」）。
///
/// 只扫描该工具自己的数据目录，回收站条目也仅保留该工具的记录。
pub fn list_for(tool: Option<&str>) -> Result<Value, String> {
    list_for_dirs(tool, None)
}

/// 单工具会话列表，可选按工作目录（归一化后精确匹配）过滤；`dirs` 为空时与 [`list_for`] 等价。
/// `total` 保持未过滤总数，用于前端区分「没有数据」与「有数据但没有匹配」。
pub fn list_for_dirs(tool: Option<&str>, dirs: Option<&[String]>) -> Result<Value, String> {
    match tool {
        None => {
            let mut payload = list();
            if let Some(ds) = dirs.filter(|d| !d.is_empty()) {
                filter_sessions_by_dirs(&mut payload, ds);
            }
            Ok(payload)
        }
        Some(t) if tool_name(t).is_some() => {
            let mut payload = list_scoped_with_env(&AgentEnv::real(), Some(t));
            if let Some(ds) = dirs.filter(|d| !d.is_empty()) {
                filter_sessions_by_dirs(&mut payload, ds);
            }
            Ok(payload)
        }
        Some(t) => Err(format!("不支持的会话来源：{t}")),
    }
}

fn filter_sessions_by_dirs(payload: &mut Value, dirs: &[String]) {
    let keys: HashSet<String> = dirs
        .iter()
        .map(|d| crate::application::spaces::tool_spaces::norm_dir(d))
        .filter(|d| !d.is_empty())
        .collect();
    if keys.is_empty() {
        return;
    }
    if let Some(arr) = payload.get_mut("sessions").and_then(Value::as_array_mut) {
        arr.retain(|s| {
            s.get("projectDir")
                .and_then(Value::as_str)
                .is_some_and(|d| keys.contains(&crate::application::spaces::tool_spaces::norm_dir(d)))
        });
    }
}

fn list_with_env(env: &AgentEnv) -> Value {
    list_scoped_with_env(env, None)
}

pub(crate) fn list_scoped_with_env(env: &AgentEnv, tool_filter: Option<&str>) -> Value {
    let state = load_state(&env.state_path);
    let scanned = match tool_filter {
        Some(tool) => scan_tool(env, tool),
        None => scan_all(env),
    };
    let mut items: Vec<Value> = Vec::new();

    for s in &scanned {
        let key = key_of(s.tool, &s.sid);
        let entry = state.sessions.get(&key);
        if entry.map(|e| e.hidden || e.is_deleted()).unwrap_or(false) {
            // 已进回收站（文件理论上已移走）或已彻底删除，以 state 记录为准。
            continue;
        }
        items.push(build_item(s, entry));
    }
    for (key, entry) in &state.sessions {
        if !entry.is_deleted() || entry.hidden {
            continue;
        }
        let Some(meta) = entry.meta.as_ref() else {
            continue;
        };
        if tool_filter.is_some_and(|tool| meta.tool != tool) {
            continue;
        }
        items.push(build_trash_item(key, entry, meta));
    }
    sort_items(&mut items);

    let tools: Vec<Value> = TOOLS
        .iter()
        .filter(|t| tool_filter.is_none_or(|tool| t.id == tool))
        .map(|t| {
            let active = items
                .iter()
                .filter(|s| s["tool"] == t.id && s["deletedAt"].is_null())
                .count();
            let trashed = items
                .iter()
                .filter(|s| s["tool"] == t.id && !s["deletedAt"].is_null())
                .count();
            json!({ "id": t.id, "name": t.name, "count": active, "trashCount": trashed })
        })
        .collect();

    let total = items.len();
    json!({ "tools": tools, "sessions": items, "total": total })
}

// ---------------------------------------------------------------------------
// 修改：重命名 / 置顶
// ---------------------------------------------------------------------------

/// 修改会话资产（`title` 留空或 null 恢复默认标题，`pin` 置顶 / 取消置顶）。
pub fn update(tool: &str, sid: &str, patch: &Value) -> Result<Value, String> {
    update_with_env(&AgentEnv::real(), tool, sid, patch)
}

pub(crate) fn update_with_env(env: &AgentEnv, tool: &str, sid: &str, patch: &Value) -> Result<Value, String> {
    if tool_name(tool).is_none() {
        return Err("不支持的会话来源".to_string());
    }
    if sid.trim().is_empty() {
        return Err("会话 ID 不能为空".to_string());
    }
    let key = key_of(tool, sid);
    let mut state = load_state(&env.state_path);
    let mut entry = state.sessions.get(&key).cloned().unwrap_or_default();
    let now = now_ms();

    if let Some(obj) = patch.as_object() {
        if let Some(title) = obj.get("title") {
            match title.as_str() {
                Some(t) if !t.trim().is_empty() => {
                    let trimmed: String = t.trim().chars().take(120).collect();
                    entry.custom_title = Some(trimmed);
                }
                Some(_) | None => entry.custom_title = None,
            }
        }
        if let Some(pin) = obj.get("pin").and_then(Value::as_bool) {
            if pin {
                if !entry.pinned {
                    entry.pinned = true;
                    entry.pinned_at = Some(now);
                }
            } else {
                entry.pinned = false;
                entry.pinned_at = None;
            }
        }
        // 跨平台迁移等场景可附带原置顶时间，保留来源会话的置顶先后顺序（仅已置顶时生效）。
        if entry.pinned {
            if let Some(ts) = obj.get("pinnedAt").and_then(Value::as_i64) {
                if ts > 0 {
                    entry.pinned_at = Some(ts);
                }
            }
        }
    }

    let result = json!({
        "ok": true,
        "id": key,
        "customTitle": entry.custom_title,
        "pinned": entry.pinned,
        "pinnedAt": entry.pinned_at,
    });
    if entry.is_blank() {
        state.sessions.remove(&key);
    } else {
        state.sessions.insert(key, entry);
    }
    save_state(&env.state_path, &state)?;
    Ok(result)
}

// ---------------------------------------------------------------------------
// 重命名写回：把自定义标题写回工具原始会话存储（无标题字段的工具退回本地覆盖层）
// ---------------------------------------------------------------------------

/// 该工具的原始会话存储是否有可写的标题字段：
/// - `native`：有标题字段（SQLite `title` 列 / JSON `title` / JSONL `custom-title` / `session_info` 等），
///   重命名会写回工具自己的存储；
/// - `overlay`：没有标题字段（标题由首条提问或目录名派生），只能保存在 Nexum 本地覆盖层。
pub fn title_write_mode(tool: &str) -> &'static str {
    crate::platforms::registry::title_write_mode(tool)
}

/// Codex：`~/.codex/session_index.jsonl` 中移除某个会话的索引行（软删 / 彻底删除 / 迁移回滚时同步清理）。
pub(crate) fn remove_codex_title_index(index: &Path, sid: &str) -> Result<usize, String> {
    codex::index::remove_title_index(index, sid)
}

/// Codex：回收站恢复时把标题记录补回 `session_index.jsonl`（已有则不重复追加）。
fn append_codex_title_index(index: &Path, sid: &str, title: &str) -> Result<(), String> {
    codex::index::append_title_index(index, sid, title)
}

/// 备份并清理 Codex 的 session_index.jsonl 标题记录（备份受全局备份开关控制）。
fn cleanup_codex_title_index(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    dir: &Path,
    backups: &mut Vec<String>,
) -> Result<(), String> {
    if tool != "codex" {
        return Ok(());
    }
    let index = env.codex.join("session_index.jsonl");
    if !index.exists() {
        return Ok(());
    }
    match backup_paths(dir, tool, sid, std::slice::from_ref(&index)) {
        Ok(b) => {
            if let Some(b) = b {
                backups.push(b);
            }
        }
        Err(e) => return Err(format!("备份 Codex 会话索引失败：{e}")),
    }
    remove_codex_title_index(&index, sid)
        .map(|_| ())
        .map_err(|e| format!("清理 Codex 会话索引失败：{e}"))
}

/// GitHub Copilot CLI：会话目录内 `workspace.yaml` 的 `name:` 行。
fn apply_title_change(
    env: &AgentEnv,
    s: &Scanned,
    title: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    match s.tool {
        "claude-code" | "qoder-cli" => claude_code::apply_title(s, title).map(Some),
        "codex" => codex::index::apply_title(env, s, title).map(Some),
        "copilot-cli" => copilot::apply_title(s, title),
        "pi" => pi::apply_title(s, false, title),
        "omp" => pi::apply_title(s, true, title),
        "opencode" => opencode::apply_title(s, title),
        "openclaw" => openclaw::apply_title(s, title),
        "hermes" => hermes::apply_title(s, title),
        "mcode" => mcode::apply_title(s, title),
        "kimi" => kimi::apply_title(s, title),
        "gemini-cli" => gemini::apply_title(s, title),
        "dsh" => dsh::apply_title(s, title),
        "agy" => agy::apply_title(s, title),
        "grokbuild" => grok::apply_title(s, title),
        "zcode" => zcode::apply_title(s, title).map(Some),
        _ => Ok(None),
    }
}

/// 把标题写进本地覆盖层（`~/.nexum/agent-sessions-state.json`）。
fn write_overlay_title(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    title: Option<&str>,
    reason: String,
    backup: Option<String>,
) -> Result<Value, String> {
    let res = update_with_env(env, tool, sid, &json!({ "title": title }))?;
    Ok(json!({
        "ok": true,
        "tool": tool,
        "sid": sid,
        "title": title.unwrap_or_default(),
        "native": false,
        "reason": reason,
        "customTitle": res["customTitle"],
        "steps": [reason],
        "backup": backup,
    }))
}

/// 修改会话标题：有原生标题字段的工具真正写回其原始存储（改写前先备份），
/// 没有标题字段的工具（Gemini CLI / DeepSeek Harness / Antigravity / 旧版 OpenClaw JSONL）
/// 退回 `~/.nexum/agent-sessions-state.json` 的本地覆盖层。
/// `title` 为空表示清除自定义标题、恢复默认标题。
pub fn set_title(tool: &str, sid: &str, title: &str) -> Result<Value, String> {
    set_title_with_env(&AgentEnv::real(), tool, sid, title)
}

fn set_title_with_env(env: &AgentEnv, tool: &str, sid: &str, title: &str) -> Result<Value, String> {
    if tool_name(tool).is_none() {
        return Err("不支持的会话来源".to_string());
    }
    if sid.trim().is_empty() {
        return Err("会话 ID 不能为空".to_string());
    }
    let trimmed = title.trim();
    if trimmed.contains('\0') || trimmed.contains('\n') || trimmed.contains('\r') {
        return Err("会话标题包含非法字符".to_string());
    }
    let normalized: Option<String> = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(120).collect())
    };
    let new_title = normalized.as_deref();

    if title_write_mode(tool) == "overlay" {
        return write_overlay_title(
            env,
            tool,
            sid,
            new_title,
            "该工具的会话记录没有可写的标题字段，标题保存在 Nexum 本地覆盖层".to_string(),
            None,
        );
    }

    let scanned = scan_tool(env, tool);
    let s = scanned
        .iter()
        .find(|s| s.sid == sid)
        .ok_or_else(|| "未找到会话文件（可能已被移入回收站，请先恢复）".to_string())?;

    // 旧版 OpenClaw JSONL 没有标题字段：不备份，直接落本地覆盖层。
    if tool == "openclaw" && !s.move_paths.is_empty() {
        return write_overlay_title(
            env,
            tool,
            sid,
            new_title,
            "旧版 OpenClaw JSONL 会话没有可写的标题字段，标题保存在 Nexum 本地覆盖层".to_string(),
            None,
        );
    }

    let mut backup_targets: Vec<PathBuf> = if s.move_paths.is_empty() {
        vec![s.read_path.clone()]
    } else {
        s.move_paths.clone()
    };
    if tool == "codex" {
        // Codex 的标题写在 ~/.codex/session_index.jsonl，不在 rollout 文件里。
        backup_targets.push(env.codex.join("session_index.jsonl"));
    }
    let dir = backup_dir_for(env, tool, sid);
    let backup = backup_paths(&dir, tool, sid, &backup_targets)?;

    let Some(steps) = apply_title_change(env, s, new_title)? else {
        return write_overlay_title(
            env,
            tool,
            sid,
            new_title,
            "该会话格式没有可写的标题字段，标题保存在 Nexum 本地覆盖层".to_string(),
            backup,
        );
    };

    // 原生写回成功后清掉本地覆盖层标题，避免旧覆盖层遮住原始存储里的新标题。
    let mut state = load_state(&env.state_path);
    let key = key_of(tool, sid);
    if state.sessions.get(&key).is_some_and(|e| e.custom_title.is_some()) {
        if let Some(entry) = state.sessions.get_mut(&key) {
            entry.custom_title = None;
            if entry.is_blank() {
                state.sessions.remove(&key);
            }
        }
        save_state(&env.state_path, &state)?;
    }

    Ok(json!({
        "ok": true,
        "tool": tool,
        "sid": sid,
        "title": new_title.unwrap_or_default(),
        "native": true,
        "customTitle": null,
        "steps": steps,
        "backup": backup,
    }))
}

// ---------------------------------------------------------------------------
// 修改工作目录（= 所属空间）：真正改写工具原始会话存储里的工作目录字段
// ---------------------------------------------------------------------------

/// 目录归一比较（与 tool_spaces::norm_dir / 前端 folderKey 同口径）。
fn same_workspace(a: &str, b: &str) -> bool {
    fn norm(raw: &str) -> String {
        let mut s = raw.trim().replace('/', "\\");
        while s.len() > 1 && s.ends_with('\\') {
            s.pop();
        }
        s.to_lowercase()
    }
    norm(a) == norm(b)
}

fn apply_workspace_change(_env: &AgentEnv, s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    match s.tool {
        "claude-code" | "qoder-cli" => claude_code::apply_workspace(s, new_dir),
        "codex" => codex::rollout::apply_workspace(s, new_dir),
        "gemini-cli" => gemini::apply_workspace(s, new_dir),
        "copilot-cli" => copilot::apply_workspace(s, new_dir),
        "pi" | "omp" => pi::apply_workspace(s, new_dir),
        "opencode" => opencode::apply_workspace(s, new_dir),
        "openclaw" => openclaw::apply_workspace(s, new_dir),
        "hermes" => hermes::apply_workspace(s, new_dir),
        "mcode" => mcode::apply_workspace(s, new_dir),
        "kimi" => kimi::apply_workspace(s, new_dir),
        "dsh" => dsh::apply_workspace(s, new_dir),
        "grokbuild" => grok::apply_workspace(s, new_dir),
        "zcode" => zcode::apply_workspace(s, new_dir),
        "agy" => agy::apply_workspace(s, new_dir),
        other => Err(format!("该会话来源暂不支持修改工作目录：{other}")),
    }
}

/// 修改会话的工作目录（即所属空间）：改写该工具原始会话存储里的工作目录字段
/// （按目录分桶存放的 Claude Code / Qoder CLI / Gemini CLI 还会把会话文件搬到新目录对应的位置）。
/// 改写前先把涉及的原始文件备份到 `~/.nexum/backups/agent-sessions/`。
pub fn set_workspace(tool: &str, sid: &str, workspace: &str) -> Result<Value, String> {
    set_workspace_with_env(&AgentEnv::real(), tool, sid, workspace)
}

fn set_workspace_with_env(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    workspace: &str,
) -> Result<Value, String> {
    if tool_name(tool).is_none() {
        return Err("不支持的会话来源".to_string());
    }
    // 兼容调用方传入 `tool|sid` 复合键（空间级联层的会话 id 口径），统一收敛到纯 sid。
    let sid = match sid.split_once('|') {
        Some((prefix, rest)) if prefix == tool => rest,
        Some(_) => {
            return Err("会话标识的平台不匹配".to_string());
        }
        None => sid,
    };
    if sid.trim().is_empty() {
        return Err("会话 ID 不能为空".to_string());
    }
    let new_dir = workspace.trim();
    if new_dir.is_empty() {
        return Err("工作目录不能为空".to_string());
    }
    if new_dir.contains('\0') {
        return Err("工作目录包含非法字符".to_string());
    }
    if tool == "agy" {
        return Err("Antigravity 的会话记录不保存工作目录，无法修改所属空间".to_string());
    }
    let scanned = scan_tool(env, tool);
    let s = scanned
        .iter()
        .find(|s| s.sid == sid)
        .ok_or_else(|| "未找到会话文件（可能已被移入回收站，请先恢复）".to_string())?;
    // 回收站里的会话在 state 中标记，扫描不到（文件已移走），上面已报错。
    let previous = s.project_dir.clone().unwrap_or_default();
    if !previous.is_empty() && same_workspace(&previous, new_dir) {
        return Ok(json!({
            "ok": true,
            "tool": tool,
            "sid": sid,
            "previousWorkspace": previous,
            "workspace": new_dir,
            "unchanged": true,
            "steps": [],
            "backup": null,
        }));
    }

    let backup_targets: Vec<PathBuf> = if s.move_paths.is_empty() {
        vec![s.read_path.clone()]
    } else {
        s.move_paths.clone()
    };
    let dir = backup_dir_for(env, tool, sid);
    let backup = backup_paths(&dir, tool, sid, &backup_targets)?;
    let steps = apply_workspace_change(env, s, new_dir)?;
    Ok(json!({
        "ok": true,
        "tool": tool,
        "sid": sid,
        "previousWorkspace": previous,
        "workspace": new_dir,
        "unchanged": false,
        "steps": steps,
        "backup": backup,
    }))
}

// ---------------------------------------------------------------------------
// 删除（软删进回收站 / 彻底删除前备份）与恢复
// ---------------------------------------------------------------------------

fn move_to_trash(env: &AgentEnv, s: &Scanned, ts: i64) -> Result<(Trash, TrashedMeta), String> {
    // SQLite 型来源不移动第三方数据库文件：只在本地状态里标记删除。
    if s.move_paths.is_empty() {
        return Ok((
            Trash { items: Vec::new() },
            TrashedMeta {
                tool: s.tool.to_string(),
                sid: s.sid.clone(),
                raw_title: s.raw_title.clone(),
                project_dir: s.project_dir.clone(),
                created_at: s.created_at,
                last_active_at: s.last_active_at,
                resume_command: s.resume_command.clone(),
                read_stored: s.read_path.to_string_lossy().to_string(),
            },
        ));
    }
    let base = env
        .trash_root
        .join(sanitize_segment(s.tool))
        .join(sanitize_segment(&s.sid));
    let dir = if base.exists() {
        base.with_file_name(format!("{}-{ts}", sanitize_segment(&s.sid)))
    } else {
        base
    };
    fs::create_dir_all(&dir).map_err(|e| format!("创建回收站目录失败：{e}"))?;

    let mut used: Vec<String> = Vec::new();
    let mut items: Vec<TrashItem> = Vec::new();
    let mut read_stored: Option<String> = None;
    for path in &s.move_paths {
        if !path.exists() {
            continue;
        }
        // 单目录会话（如 Copilot CLI 的整个会话目录）：直接把目录作为回收站条目，
        // 不再套一层同名子目录。
        let dest = if s.move_paths.len() == 1 && path.is_dir() {
            let _ = fs::remove_dir_all(&dir);
            dir.clone()
        } else {
            dir.join(unique_child_name(path, &mut used))
        };
        if let Err(e) = move_path(path, &dest) {
            // 移动失败时把已经移走的文件恢复回去，避免半截状态。
            for done in &items {
                let _ = move_path(Path::new(&done.stored), Path::new(&done.original));
            }
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        if path == &s.read_path {
            read_stored = Some(dest.to_string_lossy().to_string());
        } else if let Ok(rel) = s.read_path.strip_prefix(path) {
            // 正文文件位于被整体移走的会话目录内：回收站中的正文路径随目录一起映射。
            read_stored = Some(dest.join(rel).to_string_lossy().to_string());
        }
        items.push(TrashItem {
            original: path.to_string_lossy().to_string(),
            stored: dest.to_string_lossy().to_string(),
        });
    }
    if items.is_empty() {
        let _ = fs::remove_dir_all(&dir);
        return Err("会话文件不存在".to_string());
    }
    let read_stored = read_stored.unwrap_or_else(|| items[0].stored.clone());
    Ok((
        Trash { items },
        TrashedMeta {
            tool: s.tool.to_string(),
            sid: s.sid.clone(),
            raw_title: s.raw_title.clone(),
            project_dir: s.project_dir.clone(),
            created_at: s.created_at,
            last_active_at: s.last_active_at,
            resume_command: s.resume_command.clone(),
            read_stored,
        },
    ))
}

fn backup_dir_for(env: &AgentEnv, tool: &str, sid: &str) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let base = env
        .backup_root
        .join(format!("{}-{}-{}", stamp, sanitize_segment(tool), sanitize_segment(sid)));
    if base.exists() {
        base.with_file_name(format!(
            "{}-{}",
            base.file_name().and_then(|n| n.to_str()).unwrap_or("session"),
            now_ms()
        ))
    } else {
        base
    }
}

fn backup_paths(dir: &Path, tool: &str, sid: &str, paths: &[PathBuf]) -> Result<Option<String>, String> {
    if !crate::application::settings::backup_enabled() {
        return Ok(None);
    }
    let mut used: Vec<String> = Vec::new();
    let mut files: Vec<Value> = Vec::new();
    for path in paths {
        if !path.exists() {
            continue;
        }
        let name = unique_child_name(path, &mut used);
        let dest = dir.join(&name);
        copy_path(path, &dest)?;
        files.push(json!({
            "original": path.to_string_lossy(),
            "backup": dest.to_string_lossy(),
            "isDir": path.is_dir(),
        }));
    }
    if files.is_empty() {
        return Ok(None);
    }
    fs::create_dir_all(dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    let manifest = json!({
        "tool": tool,
        "sid": sid,
        "deletedAt": now_ms(),
        "files": files,
    });
    durable_write_str(&dir.join("manifest.json"), &manifest.to_string())
        .map_err(|e| format!("写入备份清单失败：{e}"))?;
    Ok(Some(dir.to_string_lossy().to_string()))
}

/// 删除会话资产：`hard = false` 移入回收站；`hard = true` 先备份再彻底删除。
///
/// `ids` 为 `tool|sid` 形式的复合标识。
pub fn delete(ids: &[String], hard: bool) -> Result<Value, String> {
    delete_with_env(&AgentEnv::real(), ids, hard)
}

pub(crate) fn delete_with_env(env: &AgentEnv, ids: &[String], hard: bool) -> Result<Value, String> {
    if ids.is_empty() {
        return Err("未选择会话".to_string());
    }
    let mut state = load_state(&env.state_path);
    let mut changed = 0usize;
    let mut failed: Vec<String> = Vec::new();
    let mut backups: Vec<String> = Vec::new();
    let now = now_ms();
    let mut scans: Option<Vec<Scanned>> = None;

    for raw in ids {
        let Some((tool, sid)) = raw.split_once('|') else {
            failed.push("无效的会话标识".to_string());
            continue;
        };
        if tool_name(tool).is_none() {
            failed.push("不支持的会话来源".to_string());
            continue;
        }
        let key = key_of(tool, sid);
        let existing = state.sessions.get(&key).cloned();

        if !hard {
            if existing.as_ref().is_some_and(|e| e.is_deleted() || e.hidden) {
                continue;
            }
            let list = scans.get_or_insert_with(|| scan_all(env));
            let Some(s) = list.iter().find(|s| s.tool == tool && s.sid == sid) else {
                failed.push("未找到会话文件".to_string());
                continue;
            };
            // Codex 标题保存在 session_index.jsonl：软删时同步清理该索引行，
            // 否则 Codex 侧仍会显示已进回收站的会话（跨平台迁移迁出后同样生效）。
            let codex_index = if tool == "codex" {
                let index = env.codex.join("session_index.jsonl");
                if index.exists() {
                    let dir = backup_dir_for(env, tool, sid);
                    match cleanup_codex_title_index(env, tool, sid, &dir, &mut backups) {
                        Ok(()) => Some(index),
                        Err(e) => {
                            failed.push(format!("{}：{e}", s.raw_title));
                            continue;
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
            match move_to_trash(env, s, now) {
                Ok((trash, meta)) => {
                    let mut entry = existing.unwrap_or_default();
                    entry.deleted_at = Some(now);
                    entry.trash = Some(trash);
                    entry.meta = Some(meta);
                    state.sessions.insert(key, entry);
                    changed += 1;
                }
                Err(e) => {
                    if let Some(index) = codex_index {
                        let title = existing
                            .as_ref()
                            .and_then(|e| e.custom_title.as_deref())
                            .unwrap_or(&s.raw_title);
                        let _ = append_codex_title_index(&index, sid, title);
                    }
                    failed.push(format!("{}：{e}", s.raw_title));
                }
            }
            continue;
        }

        if existing.as_ref().is_some_and(|e| e.hidden) {
            failed.push("会话已彻底删除".to_string());
            continue;
        }

        let was_deleted = existing.as_ref().is_some_and(|e| e.is_deleted());
        if was_deleted {
            let Some(entry) = existing else {
                continue;
            };
            let Some(trash) = entry.trash.as_ref() else {
                failed.push("回收站记录缺少文件位置".to_string());
                continue;
            };
            if trash.items.is_empty() {
                // 虚拟回收站（SQLite 型来源）：先备份数据库文件，再尽力删除库内记录并留隐藏标记。
                let db_path = entry
                    .meta
                    .as_ref()
                    .map(|m| PathBuf::from(&m.read_stored))
                    .unwrap_or_default();
                if db_path.exists() {
                    let dir = backup_dir_for(env, tool, sid);
                    match backup_paths(&dir, tool, sid, std::slice::from_ref(&db_path)) {
                        Ok(Some(dir)) => backups.push(dir),
                        Ok(None) => {}
                        Err(e) => {
                            failed.push(format!("备份失败：{e}"));
                            continue;
                        }
                    }
                }
                if let Err(e) = delete_native_rows(tool, sid, &db_path) {
                    failed.push(format!("清理数据库记录失败：{e}"));
                }
                let mut hidden = entry;
                hidden.deleted_at = None;
                hidden.trash = None;
                hidden.meta = None;
                hidden.hidden = true;
                state.sessions.insert(key, hidden);
                changed += 1;
                continue;
            }
            let paths: Vec<PathBuf> = trash.items.iter().map(|i| PathBuf::from(&i.stored)).collect();
            let dir = backup_dir_for(env, tool, sid);
            match backup_paths(&dir, tool, sid, &paths) {
                Ok(Some(dir)) => backups.push(dir),
                Ok(None) => {}
                Err(e) => {
                    failed.push(format!("备份失败：{e}"));
                    continue;
                }
            }
            if let Err(e) = cleanup_codex_title_index(env, tool, sid, &dir, &mut backups) {
                failed.push(e);
                continue;
            }
            for p in &paths {
                if p.exists() {
                    if let Err(e) = remove_path(p) {
                        failed.push(format!("删除回收站内容失败：{e}"));
                    }
                }
            }
            let trash_dir = env
                .trash_root
                .join(sanitize_segment(tool))
                .join(sanitize_segment(sid));
            if trash_dir.starts_with(&env.trash_root) && trash_dir.exists() {
                let _ = fs::remove_dir_all(&trash_dir);
            }
            state.sessions.remove(&key);
            changed += 1;
        } else {
            let list = scans.get_or_insert_with(|| scan_all(env));
            let Some(s) = list.iter().find(|s| s.tool == tool && s.sid == sid) else {
                failed.push("未找到会话文件".to_string());
                continue;
            };
            let dir = backup_dir_for(env, tool, sid);
            if s.move_paths.is_empty() {
                if s.read_path.exists() {
                    match backup_paths(&dir, tool, sid, std::slice::from_ref(&s.read_path)) {
                        Ok(Some(dir)) => backups.push(dir),
                        Ok(None) => {}
                        Err(e) => {
                            failed.push(format!("备份失败：{e}"));
                            continue;
                        }
                    }
                }
                if let Err(e) = delete_native_rows(tool, sid, &s.read_path) {
                    failed.push(format!("清理数据库记录失败：{e}"));
                }
                let mut tomb = existing.unwrap_or_default();
                tomb.hidden = true;
                state.sessions.insert(key, tomb);
                changed += 1;
                continue;
            }
            match backup_paths(&dir, tool, sid, &s.move_paths) {
                Ok(Some(dir)) => backups.push(dir),
                Ok(None) => {}
                Err(e) => {
                    failed.push(format!("备份失败：{e}"));
                    continue;
                }
            }
            if let Err(e) = cleanup_codex_title_index(env, tool, sid, &dir, &mut backups) {
                failed.push(e);
                continue;
            }
            for p in &s.move_paths {
                if p.exists() {
                    if let Err(e) = remove_path(p) {
                        failed.push(format!("删除会话文件失败：{e}"));
                    }
                }
            }
            state.sessions.remove(&key);
            changed += 1;
        }
    }
    save_state(&env.state_path, &state)?;
    let backup = backups.into_iter().next_back();
    Ok(json!({
        "ok": failed.is_empty(),
        "changed": changed,
        "failed": failed,
        "backup": backup,
    }))
}

/// 从回收站恢复会话资产（按原路径移回；SQLite 型来源只需清除标记）。
pub fn restore(ids: &[String]) -> Result<Value, String> {
    restore_with_env(&AgentEnv::real(), ids)
}

pub(crate) fn restore_with_env(env: &AgentEnv, ids: &[String]) -> Result<Value, String> {
    if ids.is_empty() {
        return Err("未选择会话".to_string());
    }
    let mut state = load_state(&env.state_path);
    let mut changed = 0usize;
    let mut failed: Vec<String> = Vec::new();

    for raw in ids {
        let Some((tool, sid)) = raw.split_once('|') else {
            failed.push("无效的会话标识".to_string());
            continue;
        };
        let key = key_of(tool, sid);
        let Some(entry) = state.sessions.get(&key).cloned() else {
            failed.push("未找到回收站记录".to_string());
            continue;
        };
        if !entry.is_deleted() {
            failed.push("会话不在回收站".to_string());
            continue;
        }
        let Some(trash) = entry.trash.as_ref() else {
            failed.push("回收站记录缺少文件位置".to_string());
            continue;
        };
        if trash.items.is_empty() {
            let mut restored = entry;
            restored.deleted_at = None;
            restored.trash = None;
            restored.meta = None;
            if restored.is_blank() {
                state.sessions.remove(&key);
            } else {
                state.sessions.insert(key, restored);
            }
            changed += 1;
            continue;
        }
        // 先预检原位置冲突，避免移到一半才发现冲突、留下半截状态
        let conflict = trash.items.iter().any(|item| {
            PathBuf::from(&item.stored).exists() && PathBuf::from(&item.original).exists()
        });
        if conflict {
            failed.push("恢复失败：原位置已存在同名文件".to_string());
            continue;
        }
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut moved_any = false;
        let mut err: Option<String> = None;
        let codex_title = if tool == "codex" {
            Some(
                entry
                    .custom_title
                    .clone()
                    .or_else(|| entry.meta.as_ref().map(|m| m.raw_title.clone()))
                    .unwrap_or_else(|| sid.to_string()),
            )
        } else {
            None
        };
        for item in &trash.items {
            let stored = PathBuf::from(&item.stored);
            let original = PathBuf::from(&item.original);
            if !stored.exists() {
                continue;
            }
            if let Some(parent) = original.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Err(e) = move_path(&stored, &original) {
                err = Some(e);
                break;
            }
            done.push((stored, original));
            moved_any = true;
        }
        if let Some(e) = err {
            // 移动中途失败时把已移回的文件放回回收站，避免「文件在原位、状态仍在回收站」
            for (stored, original) in done.iter().rev() {
                let _ = move_path(original, stored);
            }
            failed.push(format!("恢复失败：{e}"));
            continue;
        }
        if !moved_any {
            failed.push("回收站文件已丢失".to_string());
            continue;
        }
        // 先备份并补回 Codex 索引；失败时一并回滚已移回的文件，保证文件与状态一致
        if let Some(title) = codex_title {
            let index = env.codex.join("session_index.jsonl");
            let dir = backup_dir_for(env, tool, sid);
            let idx_res = backup_paths(&dir, tool, sid, std::slice::from_ref(&index))
                .and_then(|_| append_codex_title_index(&index, sid, &title));
            if let Err(e) = idx_res {
                for (stored, original) in done.iter().rev() {
                    let _ = move_path(original, stored);
                }
                failed.push(format!("恢复 Codex 会话索引失败：{e}"));
                continue;
            }
        }
        if let Some(first) = trash.items.first() {
            if let Some(parent) = PathBuf::from(&first.stored).parent() {
                if parent.starts_with(&env.trash_root) {
                    let _ = fs::remove_dir(parent);
                }
            }
        }
        let mut restored = entry;
        restored.deleted_at = None;
        restored.trash = None;
        restored.meta = None;
        restored.hidden = false;
        if restored.is_blank() {
            state.sessions.remove(&key);
        } else {
            state.sessions.insert(key, restored);
        }
        changed += 1;
    }
    save_state(&env.state_path, &state)?;
    Ok(json!({ "ok": failed.is_empty(), "changed": changed, "failed": failed }))
}

// ---------------------------------------------------------------------------
// 正文（全量解析后交给分页游标，不截断条数与单条长度）
// ---------------------------------------------------------------------------

fn load_messages(tool: &str, sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    match adapter_for(tool) {
        Some(a) => (a.load)(sid, path),
        None => Err("不支持的会话来源".to_string()),
    }
}

/// 读取会话正文（游标分页：默认最新一页，`before` 为不含的截止位置）。
pub fn transcript(
    tool: &str,
    sid: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    transcript_with_env(&AgentEnv::real(), tool, sid, before, limit)
}

pub(crate) fn transcript_with_env(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    if tool_name(tool).is_none() {
        return Err("不支持的会话来源".to_string());
    }
    if sid.trim().is_empty() {
        return Err("会话 ID 不能为空".to_string());
    }
    let state = load_state(&env.state_path);
    let key = key_of(tool, sid);
    if state.sessions.get(&key).is_some_and(|e| e.hidden) {
        return Ok(json!({
            "tool": tool, "sessionId": sid, "found": false,
            "messages": [], "count": 0, "totalMessages": 0,
            "hasMore": false, "nextCursor": null,
        }));
    }
    let read_path: Option<PathBuf> = match state.sessions.get(&key) {
        Some(entry) if entry.is_deleted() => entry.meta.as_ref().map(|m| PathBuf::from(&m.read_stored)),
        _ => scan_tool(env, tool)
            .into_iter()
            .find(|s| s.sid == sid)
            .map(|s| s.read_path),
    };
    let Some(path) = read_path else {
        return Ok(json!({
            "tool": tool, "sessionId": sid, "found": false,
            "messages": [], "count": 0, "totalMessages": 0,
            "hasMore": false, "nextCursor": null,
        }));
    };
    if !path.exists() {
        return Ok(json!({
            "tool": tool, "sessionId": sid, "found": false,
            "messages": [], "count": 0, "totalMessages": 0,
            "hasMore": false, "nextCursor": null,
        }));
    }
    let all = load_messages(tool, sid, &path)?;
    let questions = if before.is_none() {
        crate::domain::transcript::question_index(&all)
    } else {
        Vec::new()
    };
    let (page, total, has_more, next_cursor) = paginate_transcript(all, before, limit);
    let count = page.len();
    Ok(json!({
        "tool": tool, "sessionId": sid, "found": true,
        "messages": page, "questions": questions, "count": count, "totalMessages": total,
        "hasMore": has_more, "nextCursor": next_cursor,
    }))
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempHome {
        path: PathBuf,
    }

    impl TempHome {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let base = std::env::temp_dir().join(format!(
                "nexum-agent-sessions-{tag}-{}-{}-{n}",
                std::process::id(),
                now_ms()
            ));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(&base).unwrap();
            Self { path: base }
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn list_items(env: &AgentEnv) -> Vec<Value> {
        list_with_env(env)["sessions"].as_array().cloned().unwrap_or_default()
    }

    fn find_item<'a>(items: &'a [Value], tool: &str, sid: &str) -> &'a Value {
        items
            .iter()
            .find(|s| s["tool"] == tool && s["sid"] == sid)
            .unwrap_or_else(|| panic!("未找到会话 {tool} / {sid}"))
    }

    fn claude_fixture(home: &Path, session: &str, lines: &[&str]) -> PathBuf {
        let path = home
            .join(".claude")
            .join("projects")
            .join("E--proj")
            .join(format!("{session}.jsonl"));
        write_file(&path, &format!("{}\n", lines.join("\n")));
        path
    }

    #[test]
    fn set_workspace_claude_rewrites_cwd_and_moves_bucket() {
        let tmp = TempHome::new("ws-claude");
        let env = AgentEnv::at(&tmp.path);
        let file = claude_fixture(
            &tmp.path,
            "sess-w",
            &[
                r#"{"type":"user","sessionId":"sess-w","cwd":"E:/work/old","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"改工作目录"}}"#,
                r#"{"type":"assistant","sessionId":"sess-w","cwd":"E:/work/old","timestamp":"2026-01-02T03:04:06Z","message":{"role":"assistant","content":[{"type":"text","text":"好"}]}}"#,
            ],
        );
        let side = tmp.path.join(".claude/projects/E--proj/sess-w");
        write_file(&side.join("sub.txt"), "x");

        let r = set_workspace_with_env(&env, "claude-code", "sess-w", "E:/work/new").unwrap();
        assert_eq!(r["unchanged"], false);
        assert_eq!(r["previousWorkspace"], "E:/work/old");
        assert!(r["backup"].as_str().is_some());
        assert!(r["steps"].as_array().unwrap().len() >= 2);
        assert!(!file.exists());
        assert!(!side.exists());

        let new_bucket = tmp.path.join(".claude/projects").join(claude_code::project_slug("E:/work/new"));
        let new_file = new_bucket.join("sess-w.jsonl");
        assert!(new_file.is_file());
        let raw = fs::read_to_string(&new_file).unwrap();
        assert_eq!(raw.matches("\"cwd\":\"E:/work/new\"").count(), 2);
        assert!(new_bucket.join("sess-w").join("sub.txt").is_file());

        let items = list_items(&env);
        assert_eq!(find_item(&items, "claude-code", "sess-w")["projectDir"], "E:/work/new");

        // 与当前目录只是写法不同（大小写 / 斜杠 / 尾斜杠）：不改动任何文件
        let again = set_workspace_with_env(&env, "claude-code", "sess-w", "e:\\work\\new\\").unwrap();
        assert_eq!(again["unchanged"], true);
        assert!(again["backup"].is_null());
    }

    #[test]
    fn set_workspace_accepts_compound_key_from_space_cascade() {
        let tmp = TempHome::new("ws-compound-key");
        let env = AgentEnv::at(&tmp.path);
        let file = claude_fixture(
            &tmp.path,
            "sess-w",
            &[
                r#"{"type":"user","sessionId":"sess-w","cwd":"E:/work/old","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"空间迁移"}}"#,
            ],
        );
        // 空间级联层传入 `tool|sid` 复合键，应与纯 sid 行为一致。
        let r = set_workspace_with_env(&env, "claude-code", "claude-code|sess-w", "E:/work/new").unwrap();
        assert_eq!(r["unchanged"], false);
        assert_eq!(r["sid"], "sess-w");
        assert_eq!(r["previousWorkspace"], "E:/work/old");
        assert!(!file.exists());
        let new_file = tmp
            .path
            .join(".claude/projects")
            .join(claude_code::project_slug("E:/work/new"))
            .join("sess-w.jsonl");
        assert!(new_file.is_file());
        assert!(fs::read_to_string(&new_file).unwrap().contains("E:/work/new"));

        // 平台前缀不匹配时明确拒绝，不误改任何文件。
        let err = set_workspace_with_env(&env, "claude-code", "codex|sess-w", "E:/work/other").unwrap_err();
        assert!(err.contains("平台不匹配"), "{err}");
    }

    #[test]
    fn set_workspace_rewrites_jsonl_and_sqlite_tools() {
        let tmp = TempHome::new("ws-misc");
        let env = AgentEnv::at(&tmp.path);

        // Codex：session_meta.payload.cwd
        let rollout_dir = tmp.path.join(".codex/sessions/2026/01/02");
        let rollout = rollout_dir.join("rollout-2026-01-02T03-04-05-11111111-2222-3333-4444-555555555555.jsonl");
        write_file(
            &rollout,
            &[
                r#"{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{"id":"cd-w","cwd":"E:/work/codex-old","source":"cli"}}"#,
                r#"{"timestamp":"2026-01-02T03:04:06Z","type":"turn_context","payload":{"cwd":"E:/work/codex-old"}}"#,
            ]
            .join("\n"),
        );
        set_workspace_with_env(&env, "codex", "cd-w", "E:/work/codex-new").unwrap();
        let raw = fs::read_to_string(&rollout).unwrap();
        assert_eq!(raw.matches("E:/work/codex-new").count(), 2);
        assert!(!raw.contains("codex-old"));

        // Copilot CLI：workspace.yaml + events.jsonl（目录不变）
        let sid = "0cb916db-0000-4000-8000-000000000009";
        let cdir = tmp.path.join(".copilot/session-state").join(sid);
        write_file(&cdir.join("workspace.yaml"), &format!("id: {sid}\ncwd: E:/work/copilot-old\nname: cp\n"));
        write_file(
            &cdir.join("events.jsonl"),
            r#"{"type":"session.start","data":{"sessionId":"0cb916db-0000-4000-8000-000000000009","context":{"cwd":"E:/work/copilot-old"}}}"#,
        );
        set_workspace_with_env(&env, "copilot-cli", sid, "E:/work/copilot-new").unwrap();
        assert!(fs::read_to_string(cdir.join("workspace.yaml")).unwrap().contains("cwd: E:/work/copilot-new"));
        assert!(fs::read_to_string(cdir.join("events.jsonl")).unwrap().contains("E:/work/copilot-new"));

        // OpenCode / Hermes / MiniMax / ZCode：各自的 SQLite 列
        let oc_db = tmp.path.join(".local/share/opencode/opencode.db");
        let conn = sqlite_fixture(
            &oc_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER);\
             INSERT INTO session VALUES ('oc-w','OpenCode','E:/work/oc-old',1,2);",
        );
        drop(conn);
        set_workspace_with_env(&env, "opencode", "oc-w", "E:/work/oc-new").unwrap();
        let conn = Connection::open(&oc_db).unwrap();
        let v: String = conn.query_row("SELECT directory FROM session WHERE id='oc-w'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "E:/work/oc-new");

        let h_db = tmp.path.join(".hermes/state.db");
        let conn = sqlite_fixture(
            &h_db,
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT, cwd TEXT, directory TEXT, started_at REAL);\
             INSERT INTO sessions (id,title,cwd,started_at) VALUES ('h-w','Hermes','E:/work/h-old',1);\
             CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, timestamp REAL);",
        );
        drop(conn);
        set_workspace_with_env(&env, "hermes", "h-w", "E:/work/h-new").unwrap();
        let conn = Connection::open(&h_db).unwrap();
        let v: String = conn.query_row("SELECT cwd FROM sessions WHERE id='h-w'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "E:/work/h-new");

        let mc_db = tmp.path.join(".minimax/v2/sqlite/runtime-state.sqlite");
        let conn = sqlite_fixture(
            &mc_db,
            "CREATE TABLE local_runtime_sessions (session_id TEXT, title TEXT, workspace_dir TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, visibility TEXT, archived INTEGER, parent_session_id TEXT, session_kind TEXT);\
             INSERT INTO local_runtime_sessions VALUES ('mc-w','MiniMax','E:/work/mc-old',1,2,'visible',0,NULL,'interactive');\
             CREATE TABLE local_runtime_message_rows (session_id TEXT, role TEXT, data_json TEXT, created_at_ms INTEGER);",
        );
        drop(conn);
        set_workspace_with_env(&env, "mcode", "mc-w", "E:/work/mc-new").unwrap();
        let conn = Connection::open(&mc_db).unwrap();
        let v: String = conn
            .query_row("SELECT workspace_dir FROM local_runtime_sessions WHERE session_id='mc-w'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "E:/work/mc-new");

        let z_db = tmp.path.join(".zcode/cli/db/db.sqlite");
        let conn = sqlite_fixture(
            &z_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER, time_deleted INTEGER, parent_id TEXT, task_type TEXT);\
             INSERT INTO session VALUES ('z-w','ZCode','E:/work/z-old',1,2,NULL,NULL,'interactive');",
        );
        drop(conn);
        set_workspace_with_env(&env, "zcode", "z-w", "E:/work/z-new").unwrap();
        let conn = Connection::open(&z_db).unwrap();
        let v: String = conn.query_row("SELECT directory FROM session WHERE id='z-w'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "E:/work/z-new");

        // Pi：仅改写 JSONL 头部 cwd，文件位置不变
        let pi_file = tmp.path.join(".pi/agent/sessions/p/pi-w.jsonl");
        write_file(
            &pi_file,
            &[
                r#"{"type":"session","id":"pi-w","cwd":"E:/work/pi-old","timestamp":"2026-02-01T10:00:00Z","version":2}"#,
                r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"Pi 会话"}}"#,
            ]
            .join("\n"),
        );
        set_workspace_with_env(&env, "pi", "pi-w", "E:/work/pi-new").unwrap();
        assert!(pi_file.is_file());
        let raw = fs::read_to_string(&pi_file).unwrap();
        assert!(raw.contains("\"cwd\":\"E:/work/pi-new\""));
        assert!(raw.contains("Pi 会话"));
    }

    #[test]
    fn set_workspace_gemini_kimi_dsh_and_grok() {
        let tmp = TempHome::new("ws-move");
        let env = AgentEnv::at(&tmp.path);

        // Gemini CLI：按 sha256(新目录) 搬到新的 tmp 桶并更新 .project_root
        let chats = tmp.path.join(".gemini/tmp/projhash/chats");
        write_file(
            &chats.join("session-g-1.json"),
            r#"{"sessionId":"g-1","startTime":"2026-01-02T03:04:05Z","lastUpdated":"2026-01-02T03:05:00Z","messages":[{"type":"user","content":"Gemini 会话"}]}"#,
        );
        write_file(&tmp.path.join(".gemini/tmp/projhash/.project_root"), "E:/work/g-old\n");
        let r = set_workspace_with_env(&env, "gemini-cli", "g-1", "E:/work/g-new").unwrap();
        assert_eq!(r["unchanged"], false);
        let new_proj = tmp.path.join(".gemini/tmp").join(gemini::sha256_hex("E:/work/g-new"));
        assert!(new_proj.join("chats/session-g-1.json").is_file());
        assert_eq!(fs::read_to_string(new_proj.join(".project_root")).unwrap().trim(), "E:/work/g-new");
        assert!(!chats.join("session-g-1.json").exists());
        let items = list_items(&env);
        assert_eq!(find_item(&items, "gemini-cli", "g-1")["projectDir"], "E:/work/g-new");

        // Kimi Code：改写 state.json 的 cwd（目录不变）
        let kdir = tmp.path.join(".kimi-code/sessions/ws1/kimi-w");
        write_file(
            &kdir.join("state.json"),
            r#"{"title":"Kimi 会话","cwd":"E:/work/k-old","createdAt":"2026-02-01T10:00:00Z","updatedAt":"2026-02-01T10:01:00Z"}"#,
        );
        write_file(&kdir.join("agents/main/wire.jsonl"), "");
        set_workspace_with_env(&env, "kimi", "kimi-w", "E:/work/k-new").unwrap();
        let state = read_json_file(&kdir.join("state.json")).unwrap();
        assert_eq!(state["cwd"], "E:/work/k-new");
        assert_eq!(state["title"], "Kimi 会话");
        assert!(kdir.join("agents/main/wire.jsonl").is_file());

        // DSH：改写 zstd 压缩会话头里的 cwd，仍可被扫描与读取正文
        let ddir = tmp.path.join(".dsh/sessions/proj1/dsh-w");
        fs::create_dir_all(&ddir).unwrap();
        let text = concat!(
            "{\"type\":\"session\",\"id\":\"dsh-w\",\"cwd\":\"E:/work/d-old\",\"createdAt\":1767225600000}\n",
            "{\"type\":\"user/message\",\"time\":1767225601000,\"data\":{\"id\":\"u1\",\"content\":\"DSH 问题\",\"source\":{\"kind\":\"user\"}}}\n",
        );
        fs::write(
            ddir.join("session.v1.jsonl.zstd"),
            zstd::stream::encode_all(text.as_bytes(), 1).unwrap(),
        )
        .unwrap();
        set_workspace_with_env(&env, "dsh", "dsh-w", "E:/work/d-new").unwrap();
        let bytes = fs::read(ddir.join("session.v1.jsonl.zstd")).unwrap();
        let decoded = String::from_utf8(zstd::stream::decode_all(bytes.as_slice()).unwrap()).unwrap();
        assert!(decoded.contains("\"cwd\":\"E:/work/d-new\""));
        assert!(decoded.contains("DSH 问题"));
        let items = list_items(&env);
        let dsh = find_item(&items, "dsh", "dsh-w");
        assert_eq!(dsh["projectDir"], "E:/work/d-new");
        let tr = transcript_with_env(&env, "dsh", "dsh-w", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["DSH 问题".to_string()]);

        // Grok Build：summary.json 的 info.cwd
        let gdir = tmp.path.join(".grok/sessions/g-1");
        write_file(
            &gdir.join("summary.json"),
            r#"{"info":{"id":"gk-1","cwd":"E:/work/gk-old"},"last_active_at":"2026-02-01T10:00:00Z"}"#,
        );
        write_file(&gdir.join("chat_history.jsonl"), "");
        set_workspace_with_env(&env, "grokbuild", "gk-1", "E:/work/gk-new").unwrap();
        let summary = read_json_file(&gdir.join("summary.json")).unwrap();
        assert_eq!(summary["info"]["cwd"], "E:/work/gk-new");
        assert_eq!(summary["info"]["id"], "gk-1");
    }

    #[test]
    fn set_workspace_rejects_antigravity_and_missing_session() {
        let tmp = TempHome::new("ws-err");
        let env = AgentEnv::at(&tmp.path);
        let err = set_workspace_with_env(&env, "agy", "any", "E:/work/x").unwrap_err();
        assert!(err.contains("不保存工作目录"), "err={err}");
        let err = set_workspace_with_env(&env, "codex", "missing", "E:/work/x").unwrap_err();
        assert!(err.contains("未找到会话文件"), "err={err}");
        let err = set_workspace_with_env(&env, "codex", "missing", "   ").unwrap_err();
        assert!(err.contains("工作目录不能为空"), "err={err}");
        assert!(set_workspace_with_env(&env, "nope", "x", "E:/work/x").is_err());
    }

    #[test]
    fn set_workspace_prechecks_move_conflicts_before_writing() {
        let tmp = TempHome::new("ws-conflict");
        let env = AgentEnv::at(&tmp.path);

        // Claude：目标桶已有同名主文件 → 报错且源会话文件 / 内容保持原样（不会先改写 cwd）
        let src = claude_fixture(
            &tmp.path,
            "sess-c",
            &[r#"{"type":"user","sessionId":"sess-c","cwd":"E:/work/old","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"冲突测试"}}"#],
        );
        let before = fs::read_to_string(&src).unwrap();
        let side = tmp.path.join(".claude/projects/E--proj/sess-c");
        write_file(&side.join("keep.txt"), "side");
        let dest_bucket = tmp.path.join(".claude/projects").join(claude_code::project_slug("E:/work/new"));
        // 冲突文件带不同 sessionId，避免扫描时与源会话产生同 sid 歧义（遍历顺序随文件系统变化）
        write_file(
            &dest_bucket.join("sess-c.jsonl"),
            r#"{"type":"user","sessionId":"sess-occupied","cwd":"E:/work/other"}"#,
        );

        let err = set_workspace_with_env(&env, "claude-code", "sess-c", "E:/work/new").unwrap_err();
        assert!(err.contains("已存在同名会话文件"), "err={err}");
        assert_eq!(fs::read_to_string(&src).unwrap(), before);
        assert!(side.join("keep.txt").is_file());

        // 主文件不冲突但目标桶已有同名侧目录 → 同样在写入前报错，源文件与侧目录都不动
        fs::remove_file(dest_bucket.join("sess-c.jsonl")).unwrap();
        fs::create_dir_all(dest_bucket.join("sess-c")).unwrap();
        let err = set_workspace_with_env(&env, "claude-code", "sess-c", "E:/work/new").unwrap_err();
        assert!(err.contains("已存在同名会话侧目录"), "err={err}");
        assert_eq!(fs::read_to_string(&src).unwrap(), before);
        assert!(side.join("keep.txt").is_file());
        assert!(!dest_bucket.join("sess-c.jsonl").exists());

        // Gemini：目标桶已有同名会话文件 → 报错且不创建新桶 .project_root、不移动旧文件
        let old_chats = tmp.path.join(".gemini/tmp/projhash/chats");
        write_file(
            &old_chats.join("session-g-1.json"),
            r#"{"sessionId":"g-1","startTime":"2026-01-02T03:04:05Z","lastUpdated":"2026-01-02T03:05:00Z","messages":[{"type":"user","content":"Gemini 会话"}]}"#,
        );
        write_file(&tmp.path.join(".gemini/tmp/projhash/.project_root"), "E:/work/g-old\n");
        let new_proj = tmp.path.join(".gemini/tmp").join(gemini::sha256_hex("E:/work/g-new"));
        write_file(&new_proj.join("chats/session-g-1.json"), "occupied");

        let err = set_workspace_with_env(&env, "gemini-cli", "g-1", "E:/work/g-new").unwrap_err();
        assert!(err.contains("已存在同名会话文件"), "err={err}");
        assert!(old_chats.join("session-g-1.json").is_file());
        assert_eq!(
            fs::read_to_string(tmp.path.join(".gemini/tmp/projhash/.project_root")).unwrap().trim(),
            "E:/work/g-old"
        );
        assert!(!new_proj.join(".project_root").exists());

        // 清掉冲突后可以正常改写并搬移
        fs::remove_file(new_proj.join("chats/session-g-1.json")).unwrap();
        set_workspace_with_env(&env, "gemini-cli", "g-1", "E:/work/g-new").unwrap();
        assert!(new_proj.join("chats/session-g-1.json").is_file());
        assert!(new_proj.join(".project_root").is_file());
    }

    #[test]
    fn set_workspace_fails_when_no_underlying_field_or_row_updated() {
        let tmp = TempHome::new("ws-noop");
        let scanned = |tool: &'static str, sid: &str, path: PathBuf, moves: Vec<PathBuf>| Scanned {
            tool,
            sid: sid.to_string(),
            raw_title: String::new(),
            project_dir: None,
            created_at: 0,
            last_active_at: 0,
            resume_command: None,
            read_path: path,
            move_paths: moves,
        };

        // SQLite：列不存在 / 行不存在时必须报错，不能静默返回成功
        let m_db = tmp.path.join("mcode.db");
        let conn = sqlite_fixture(
            &m_db,
            "CREATE TABLE local_runtime_sessions (session_id TEXT, title TEXT);",
        );
        drop(conn);
        let err = mcode::apply_workspace(&scanned("mcode", "m-1", m_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("local_runtime_sessions.workspace_dir"), "err={err}");

        let z_db = tmp.path.join("zcode.db");
        let conn = sqlite_fixture(
            &z_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT);",
        );
        drop(conn);
        let err = zcode::apply_workspace(&scanned("zcode", "missing-row", z_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("session.directory"), "err={err}");

        let h_db = tmp.path.join("hermes.db");
        let conn = sqlite_fixture(&h_db, "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT);");
        drop(conn);
        let err = hermes::apply_workspace(&scanned("hermes", "h-1", h_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("sessions.cwd"), "err={err}");

        let o_db = tmp.path.join("opencode.db");
        let conn = sqlite_fixture(
            &o_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT);",
        );
        drop(conn);
        let err = opencode::apply_workspace(&scanned("opencode", "o-1", o_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("session.directory"), "err={err}");

        let c_db = tmp.path.join("openclaw.sqlite");
        let conn = sqlite_fixture(
            &c_db,
            "CREATE TABLE transcript_events (session_id TEXT, event_json TEXT, event_zstd BLOB);",
        );
        drop(conn);
        let err = openclaw::apply_workspace(&scanned("openclaw", "c-1", c_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("OpenClaw"), "err={err}");

        // 文件型：缺少可改字段 / 关键文件时同样报错
        let pi_file = tmp.path.join("pi.jsonl");
        write_file(&pi_file, r#"{"type":"session","id":"p-1"}"#);
        let err = pi::apply_workspace(&scanned("pi", "p-1", pi_file, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("Pi"), "err={err}");

        let dsh_dir = tmp.path.join("dsh-session");
        write_file(
            &dsh_dir.join("session.v1.jsonl"),
            "{\"type\":\"session\",\"id\":\"d-1\"}\n",
        );
        let err = dsh::apply_workspace(
            &scanned("dsh", "d-1", dsh_dir.join("session.v1.jsonl"), vec![dsh_dir.clone()]),
            "E:/work/x",
        )
        .unwrap_err();
        assert!(err.contains("DSH"), "err={err}");

        let grok_file = tmp.path.join("grok/sessions/gk-1/chat_history.jsonl");
        write_file(&grok_file, "");
        let err = grok::apply_workspace(&scanned("grokbuild", "gk-1", grok_file, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("summary.json"), "err={err}");
    }

    #[test]
    fn claude_list_metadata_and_custom_title_pin() {
        let tmp = TempHome::new("claude");
        let env = AgentEnv::at(&tmp.path);
        let file = claude_fixture(
            &tmp.path,
            "sess-1",
            &[
                r#"{"type":"file-history-snapshot","messageId":"m0"}"#,
                r#"{"type":"user","sessionId":"sess-1","cwd":"E:/work/demo","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"帮我梳理一下这个项目的会话管理"}}"#,
                r#"{"type":"assistant","sessionId":"sess-1","cwd":"E:/work/demo","timestamp":"2026-01-02T03:04:10Z","message":{"role":"assistant","content":[{"type":"text","text":"好的，我先看看。"}]}}"#,
            ],
        );

        let payload = list_with_env(&env);
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        let s = &items[0];
        assert_eq!(s["tool"], "claude-code");
        assert_eq!(s["toolName"], "Claude Code");
        assert_eq!(s["sid"], "sess-1");
        assert_eq!(s["title"], "帮我梳理一下这个项目的会话管理");
        assert_eq!(s["projectDir"], "E:/work/demo");
        assert_eq!(s["projectName"], "demo");
        assert_eq!(s["resumeCommand"], "claude --resume sess-1");
        assert!(s["createdAt"].as_i64().unwrap() > 0);
        assert!(s["deletedAt"].is_null());
        assert_eq!(payload["tools"][0]["id"], "claude-code");
        assert_eq!(payload["tools"][0]["count"], 1);

        // 重命名 + 置顶
        let r = update_with_env(&env, "claude-code", "sess-1", &json!({ "title": "  我改的标题  ", "pin": true })).unwrap();
        assert_eq!(r["customTitle"], "我改的标题");
        assert_eq!(r["pinned"], true);
        let items = list_items(&env);
        let s = find_item(&items, "claude-code", "sess-1");
        assert_eq!(s["title"], "我改的标题");
        assert_eq!(s["customTitle"], "我改的标题");
        assert_eq!(s["rawTitle"], "帮我梳理一下这个项目的会话管理");
        assert_eq!(s["pinned"], true);

        // 清空标题回退到默认标题
        update_with_env(&env, "claude-code", "sess-1", &json!({ "title": "   " })).unwrap();
        let items = list_items(&env);
        let s = find_item(&items, "claude-code", "sess-1");
        assert_eq!(s["title"], "帮我梳理一下这个项目的会话管理");
        assert!(s["customTitle"].is_null());
        assert_eq!(s["pinned"], true);

        // 原始文件未被改写
        let raw = fs::read_to_string(&file).unwrap();
        assert!(!raw.contains("我改的标题"));
    }

    #[test]
    fn claude_custom_title_record_and_relocated_cwd() {
        let tmp = TempHome::new("claude-tags");
        let env = AgentEnv::at(&tmp.path);
        claude_fixture(
            &tmp.path,
            "sess-tag",
            &[
                r#"{"type":"user","sessionId":"sess-tag","cwd":"E:/old","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"原始提问"}}"#,
                r#"{"type":"custom-title","sessionId":"sess-tag","customTitle":"扩展里改的名字"}"#,
                r#"{"type":"ai-title","sessionId":"sess-tag","aiTitle":"AI 标题"}"#,
                r#"{"type":"relocated","sessionId":"sess-tag","relocatedCwd":"E:/new/place"}"#,
                r#"{"type":"assistant","sessionId":"sess-tag","timestamp":"2026-01-02T03:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":"完成"}]}}"#,
            ],
        );
        let items = list_items(&env);
        let s = find_item(&items, "claude-code", "sess-tag");
        assert_eq!(s["rawTitle"], "扩展里改的名字");
        assert_eq!(s["projectDir"], "E:/new/place");
    }

    #[test]
    fn claude_soft_delete_restore_and_hard_delete_with_backup() {
        let tmp = TempHome::new("claude-del");
        let env = AgentEnv::at(&tmp.path);
        let file = claude_fixture(
            &tmp.path,
            "sess-del",
            &[
                r#"{"type":"user","sessionId":"sess-del","cwd":"E:/work/demo","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"要被删除的会话"}}"#,
            ],
        );
        // 旁边还有会话侧目录（subagents 等）
        let side = tmp.path.join(".claude/projects/E--proj/sess-del");
        write_file(&side.join("subagents/agent-1.jsonl"), "{}\n");
        let key = "claude-code|sess-del".to_string();

        // 先自定义标题，确认回收站里保留
        update_with_env(&env, "claude-code", "sess-del", &json!({ "title": "保留的标题" })).unwrap();

        // 软删
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(r["failed"].as_array().unwrap().is_empty());
        assert!(!file.exists());
        assert!(!side.exists());
        let trash_dir = tmp.path.join(".nexum/trash/agent-sessions/claude-code/sess-del");
        assert!(trash_dir.is_dir());
        let mut trash_files: Vec<String> = fs::read_dir(&trash_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        trash_files.sort();
        assert!(trash_files.contains(&"sess-del.jsonl".to_string()));

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let s = find_item(&items, "claude-code", "sess-del");
        assert_eq!(s["title"], "保留的标题");
        assert!(s["deletedAt"].as_i64().unwrap() > 0);
        assert_eq!(s["id"], key);

        // 回收站里也能读正文
        let tr = transcript_with_env(&env, "claude-code", "sess-del", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 1);
        let msgs = tr["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["text"], "要被删除的会话");

        // 恢复
        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(file.is_file());
        assert!(side.join("subagents/agent-1.jsonl").is_file());
        assert!(!trash_dir.exists());
        let items = list_items(&env);
        let s = find_item(&items, "claude-code", "sess-del");
        assert!(s["deletedAt"].is_null());
        assert_eq!(s["title"], "保留的标题");

        // 再次软删后彻底删除
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        let r = delete_with_env(&env, std::slice::from_ref(&key), true).unwrap();
        assert_eq!(r["changed"], 1);
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        assert!(backup.is_dir());
        assert!(backup.join("sess-del.jsonl").is_file());
        assert!(backup.join("sess-del/subagents/agent-1.jsonl").is_file());
        assert!(backup.join("manifest.json").is_file());
        assert!(!file.exists());
        assert!(!trash_dir.exists());
        let state = load_state(&env.state_path);
        assert!(!state.sessions.contains_key(&key));
        assert!(list_items(&env).is_empty());
    }

    #[test]
    fn claude_transcript_paginates_latest_first() {
        let tmp = TempHome::new("claude-page");
        let env = AgentEnv::at(&tmp.path);
        let mut lines: Vec<String> = Vec::new();
        for i in 0..130 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let content = if i == 129 {
                // 超长单条消息不截断
                "长".repeat(30_000)
            } else {
                format!("第 {i} 条消息")
            };
            lines.push(format!(
                r#"{{"type":"{role}","sessionId":"sess-page","cwd":"E:/p","timestamp":"2026-01-02T03:04:{:02}Z","message":{{"role":"{role}","content":"{content}"}}}}"#,
                i % 60
            ));
        }
        let joined = lines.join("\n");
        claude_fixture(&tmp.path, "sess-page", &[&joined]);

        // 默认页：最新 60 条
        let p = transcript_with_env(&env, "claude-code", "sess-page", None, None).unwrap();
        assert_eq!(p["found"], true);
        assert_eq!(p["totalMessages"], 130);
        assert_eq!(p["count"], 60);
        assert_eq!(p["hasMore"], true);
        assert_eq!(p["nextCursor"], 70);
        let msgs = p["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["seq"], 70);
        assert_eq!(msgs[59]["seq"], 129);
        assert_eq!(msgs[59]["text"].as_str().unwrap().chars().count(), 30_000);

        // 再往前一页
        let p = transcript_with_env(&env, "claude-code", "sess-page", Some(70), None).unwrap();
        assert_eq!(p["count"], 60);
        assert_eq!(p["hasMore"], true);
        assert_eq!(p["nextCursor"], 10);
        assert_eq!(p["messages"][0]["seq"], 10);

        // 最后一页
        let p = transcript_with_env(&env, "claude-code", "sess-page", Some(10), None).unwrap();
        assert_eq!(p["count"], 10);
        assert_eq!(p["hasMore"], false);
        assert!(p["nextCursor"].is_null());
        assert_eq!(p["messages"][0]["seq"], 0);

        // 未知会话返回 found=false，不报错
        let p = transcript_with_env(&env, "claude-code", "missing", None, None).unwrap();
        assert_eq!(p["found"], false);
        assert!(p["messages"].as_array().unwrap().is_empty());
    }

    #[test]
    fn claude_subagent_files_are_ignored() {
        let tmp = TempHome::new("claude-sub");
        let env = AgentEnv::at(&tmp.path);
        let sub = tmp
            .path
            .join(".claude/projects/E--proj/sess-main/subagents/agent-abc.jsonl");
        write_file(
            &sub,
            r#"{"type":"user","sessionId":"sub","cwd":"E:/x","message":{"role":"user","content":"子代理"}}"#,
        );
        write_file(
            &tmp.path.join(".claude/projects/E--proj/journal.jsonl"),
            r#"{"type":"user","sessionId":"j","message":{"role":"user","content":"journal"}}"#,
        );
        assert!(list_items(&env).is_empty());
    }

    #[test]
    fn codex_list_and_transcript() {
        let tmp = TempHome::new("codex");
        let env = AgentEnv::at(&tmp.path);
        let sid = "019cc369-bd7c-7891-b371-7b20b4fe0b18";
        write_file(
            &tmp.path.join(".codex/session_index.jsonl"),
            &format!(r#"{{"id":"{sid}","thread_name":"线程里改的标题"}}"#),
        );
        let rollout = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join(format!("rollout-2026-01-02T03-04-05-{sid}.jsonl"));
        write_file(
            &rollout,
            &format!(
                "{}\n{}\n{}\n{}\n",
                format_args!(
                    r#"{{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{{"id":"{sid}","cwd":"E:/work/codex-demo","timestamp":"2026-01-02T03:04:05Z"}}}}"#
                ),
                r##"{"timestamp":"2026-01-02T03:04:06Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for E:\\work"}]}}"##,
                r#"{"timestamp":"2026-01-02T03:04:07Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Codex 里的第一个提问"}]}}"#,
                r#"{"timestamp":"2026-01-02T03:04:09Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Codex 的回答"}]}}"#,
            ),
        );
        // 子代理线程应被忽略
        let sub = tmp.path.join(".codex/sessions/2026/01/02/rollout-sub.jsonl");
        write_file(
            &sub,
            r#"{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{"id":"sub-id","cwd":"E:/x","source":{"subagent":"x"}}}"#,
        );

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let s = find_item(&items, "codex", sid);
        assert_eq!(s["title"], "线程里改的标题");
        assert_eq!(s["projectDir"], "E:/work/codex-demo");
        assert_eq!(s["resumeCommand"], format!("codex resume {sid}"));

        let tr = transcript_with_env(&env, "codex", sid, None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 2);
        let msgs = tr["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["text"], "Codex 里的第一个提问");
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[1]["text"], "Codex 的回答");
    }

    #[test]
    fn codex_trash_syncs_session_index_and_restore() {
        let tmp = TempHome::new("codex-trash-index");
        let env = AgentEnv::at(&tmp.path);
        let sid = "019cc369-bd7c-7891-b371-7b20b4fe0b18";
        let other = "019cc369-bd7c-7891-b371-7b20b4fe0b19";
        let index = tmp.path.join(".codex/session_index.jsonl");
        write_file(
            &index,
            &format!(
                "{{\"id\":\"{sid}\",\"thread_name\":\"待迁移的会话\"}}\n{{\"id\":\"{other}\",\"thread_name\":\"保留的会话\"}}\n"
            ),
        );
        let rollout = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join(format!("rollout-2026-01-02T03-04-05-{sid}.jsonl"));
        write_file(
            &rollout,
            &format!(
                "{}\n{}\n",
                format_args!(
                    r#"{{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{{"id":"{sid}","cwd":"E:/work/codex-demo","timestamp":"2026-01-02T03:04:05Z"}}}}"#
                ),
                r#"{"timestamp":"2026-01-02T03:04:07Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"提问"}]}}"#,
            ),
        );

        let key = format!("codex|{sid}");
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1, "{r}");
        assert!(!rollout.exists());
        let idx = fs::read_to_string(&index).unwrap();
        assert!(!idx.contains(sid), "软删后 session_index 不应再包含该会话：{idx}");
        assert!(idx.contains(other), "其它会话的索引必须保留：{idx}");
        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        assert!(items[0]["deletedAt"].as_i64().is_some());
        assert_eq!(items[0]["title"], "待迁移的会话");
        assert_eq!(
            items[0]["sourcePath"],
            rollout.to_string_lossy().replace('/', "\\")
        );

        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1, "{r}");
        assert!(rollout.exists());
        let idx = fs::read_to_string(&index).unwrap();
        assert!(idx.contains(&format!("\"id\":\"{sid}\"")), "恢复后应补回索引：{idx}");
        assert!(idx.contains("待迁移的会话"), "恢复后应补回标题：{idx}");
        assert!(idx.contains(other));
        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        assert!(items[0]["deletedAt"].is_null());

        // 原位置被占用时恢复失败：不得补回索引行，也不能把回收站条目误清掉
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        write_file(&rollout, "占位文件");
        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 0, "{r}");
        assert_eq!(r["failed"].as_array().unwrap().len(), 1);
        let idx = fs::read_to_string(&index).unwrap();
        assert!(!idx.contains(&format!("\"id\":\"{sid}\"")), "恢复失败不应补回索引：{idx}");
        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        assert!(items[0]["deletedAt"].as_i64().is_some());
    }

    #[test]
    fn codex_zstd_rollout_list_transcript_and_workspace() {
        let tmp = TempHome::new("codex-zstd");
        let env = AgentEnv::at(&tmp.path);
        let sid = "019eacf3-c1fd-77c2-8205-79b59c396245";
        let dir = tmp.path.join(".codex/sessions/2026/06/09");
        fs::create_dir_all(&dir).unwrap();
        let rollout = dir.join(format!("rollout-2026-06-09T23-15-16-{sid}.jsonl.zst"));
        let text = format!(
            "{}\n{}\n{}\n{}\n",
            format_args!(
                r#"{{"timestamp":"2026-06-09T23:15:16Z","type":"session_meta","payload":{{"id":"{sid}","cwd":"E:/work/codex-old","source":"cli"}}}}"#
            ),
            r#"{"timestamp":"2026-06-09T23:15:16Z","type":"turn_context","payload":{"cwd":"E:/work/codex-old"}}"#,
            r#"{"timestamp":"2026-06-09T23:15:17Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"压缩会话里的提问"}]}}"#,
            r#"{"timestamp":"2026-06-09T23:15:18Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"压缩会话里的回答"}]}}"#,
        );
        fs::write(&rollout, zstd::stream::encode_all(text.as_bytes(), 1).unwrap()).unwrap();

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let s = find_item(&items, "codex", sid);
        assert_eq!(s["projectDir"], "E:/work/codex-old");
        assert_eq!(s["title"], "压缩会话里的提问");

        let tr = transcript_with_env(&env, "codex", sid, None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(tr["messages"][0]["text"], "压缩会话里的提问");
        assert_eq!(tr["messages"][1]["text"], "压缩会话里的回答");

        // 修改工作目录后仍保持 zstd 压缩格式，且解码后 cwd 已更新
        set_workspace_with_env(&env, "codex", sid, "E:/work/codex-new").unwrap();
        let decoded = zstd_decode(&fs::read(&rollout).unwrap()).unwrap();
        let decoded = String::from_utf8(decoded).unwrap();
        assert_eq!(decoded.matches("E:/work/codex-new").count(), 2);
        assert!(!decoded.contains("codex-old"));
        assert!(crate::platforms::agents::codex::rollout::codex_zstd_path(&rollout));
        assert_eq!(list_items(&env).len(), 1);
    }

    #[test]
    fn gemini_list_and_jsonl_replay() {
        let tmp = TempHome::new("gemini");
        let env = AgentEnv::at(&tmp.path);
        let chats = tmp.path.join(".gemini/tmp/projhash/chats");
        write_file(&tmp.path.join(".gemini/tmp/projhash/.project_root"), "E:/work/gemini-demo\n");
        write_file(
            &chats.join("session-2026-01-02T03-04-abc.json"),
            r#"{
              "sessionId": "gem-1",
              "startTime": "2026-01-02T03:04:05.000Z",
              "lastUpdated": "2026-01-02T03:05:00.000Z",
              "messages": [
                {"id":"m1","timestamp":"2026-01-02T03:04:05.000Z","type":"user","content":"Gemini 的第一个提问"},
                {"id":"m2","timestamp":"2026-01-02T03:04:08.000Z","type":"gemini","content":"Gemini 的回答"}
              ]
            }"#,
        );
        // 新版 JSONL：同 id 覆盖、$set 合并元数据
        write_file(
            &chats.join("session-2026-01-03T10-00-def.jsonl"),
            &[
                r#"{"sessionId":"gem-2","startTime":"2026-01-03T10:00:00Z","lastUpdated":"2026-01-03T10:01:00Z"}"#.to_string(),
                r#"{"id":"m1","type":"user","content":"旧提问","timestamp":"2026-01-03T10:00:01Z"}"#.to_string(),
                r#"{"id":"m2","type":"gemini","content":"旧回答","timestamp":"2026-01-03T10:00:02Z"}"#.to_string(),
                r#"{"id":"m1","type":"user","content":"被覆盖的提问","timestamp":"2026-01-03T10:00:03Z"}"#.to_string(),
                r#"{"$set":{"summary":"摘要"}}"#.to_string(),
            ]
            .join("\n"),
        );
        // 残留的旧 .json 不应与 .jsonl 重复列出
        write_file(
            &chats.join("session-2026-01-03T10-00-def.json"),
            r#"{"sessionId":"gem-2","messages":[]}"#,
        );

        let items = list_items(&env);
        assert_eq!(items.len(), 2);
        let s1 = find_item(&items, "gemini-cli", "gem-1");
        assert_eq!(s1["title"], "Gemini 的第一个提问");
        assert_eq!(s1["projectDir"], "E:/work/gemini-demo");
        assert_eq!(s1["resumeCommand"], "gemini --resume gem-1");

        let s2 = find_item(&items, "gemini-cli", "gem-2");
        assert_eq!(s2["title"], "被覆盖的提问");

        let tr = transcript_with_env(&env, "gemini-cli", "gem-2", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(tr["messages"][0]["text"], "被覆盖的提问");
        assert_eq!(tr["messages"][1]["text"], "旧回答");

        // 软删会连同同名旧 .json 一起移走
        let key = "gemini-cli|gem-2".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert!(!chats.join("session-2026-01-03T10-00-def.jsonl").exists());
        assert!(!chats.join("session-2026-01-03T10-00-def.json").exists());
        restore_with_env(&env, &[key]).unwrap();
        assert!(chats.join("session-2026-01-03T10-00-def.jsonl").exists());
        assert!(chats.join("session-2026-01-03T10-00-def.json").exists());
    }

    #[test]
    fn gemini_rewind_and_checkpoint() {
        let data = [
            r#"{"sessionId":"g","startTime":"2026-01-01T00:00:00Z"}"#,
            r#"{"id":"a","type":"user","content":"一"}"#,
            r#"{"id":"b","type":"gemini","content":"二"}"#,
            r#"{"id":"c","type":"user","content":"三"}"#,
            r#"{"$rewindTo":"b"}"#,
            r#"{"id":"d","type":"user","content":"新的三"}"#,
        ]
        .join("\n");
        let doc = gemini::parse_gemini_doc(&data).unwrap();
        let msgs = doc["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1]["id"], "d");

        let checkpoint = [
            r#"{"$set":{"messages":[{"id":"x","type":"user","content":"检查点"}]}}"#,
            r#"{"id":"y","type":"gemini","content":"之后"}"#,
        ]
        .join("\n");
        let doc = gemini::parse_gemini_doc(&checkpoint).unwrap();
        let msgs = doc["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["id"], "x");
    }

    #[test]
    fn copilot_list_transcript_and_delete_dir() {
        let tmp = TempHome::new("copilot");
        let env = AgentEnv::at(&tmp.path);
        let sid = "0cb916db-0000-4000-8000-000000000001";
        let dir = tmp.path.join(".copilot/session-state").join(sid);
        write_file(
            &dir.join("workspace.yaml"),
            &format!(
                "id: {sid}\ncwd: E:/work/copilot-demo\nname: Copilot 工作区\ncreated_at: 2026-01-02T03:04:05Z\nupdated_at: 2026-01-02T03:05:00Z\n"
            ),
        );
        write_file(
            &dir.join("events.jsonl"),
            &[
                format!(r#"{{"type":"session.start","timestamp":"2026-01-02T03:04:05Z","data":{{"sessionId":"{sid}","startTime":"2026-01-02T03:04:05Z","context":{{"cwd":"E:/work/copilot-demo"}}}}}}"#),
                r#"{"type":"user.message","timestamp":"2026-01-02T03:04:06Z","data":{"content":"Copilot 的提问"}}"#.to_string(),
                r#"{"type":"assistant.message","timestamp":"2026-01-02T03:04:09Z","data":{"content":"Copilot 的回答"}}"#.to_string(),
            ]
            .join("\n"),
        );

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let s = find_item(&items, "copilot-cli", sid);
        assert_eq!(s["title"], "Copilot 工作区");
        assert_eq!(s["projectName"], "copilot-demo");
        assert_eq!(s["resumeCommand"], format!("copilot --resume={sid}"));

        let tr = transcript_with_env(&env, "copilot-cli", sid, None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(tr["messages"][0]["text"], "Copilot 的提问");
        assert_eq!(tr["messages"][1]["text"], "Copilot 的回答");

        // 软删移动整个会话目录
        let key = format!("copilot-cli|{sid}");
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert!(!dir.exists());
        let trash = tmp.path.join(".nexum/trash/agent-sessions/copilot-cli").join(sid);
        assert!(trash.join("events.jsonl").is_file());
        assert!(trash.join("workspace.yaml").is_file());
        restore_with_env(&env, &[key]).unwrap();
        assert!(dir.join("events.jsonl").is_file());
        assert!(dir.join("workspace.yaml").is_file());
    }

    #[test]
    fn qoder_global_and_cn_resume_commands() {
        let tmp = TempHome::new("qoder");
        let env = AgentEnv::at(&tmp.path);
        write_file(
            &tmp.path.join(".qoder/projects/p/g-sess.jsonl"),
            r#"{"type":"user","sessionId":"g-sess","cwd":"E:/g","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"全球版提问"}}"#,
        );
        write_file(
            &tmp.path.join(".qoder-cn/projects/p/c-sess.jsonl"),
            r#"{"type":"user","sessionId":"c-sess","cwd":"E:/c","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"国内版提问"}}"#,
        );
        let items = list_items(&env);
        assert_eq!(items.len(), 2);
        let g = find_item(&items, "qoder-cli", "g-sess");
        assert_eq!(g["resumeCommand"], "qodercli --resume g-sess");
        let c = find_item(&items, "qoder-cli", "c-sess");
        assert_eq!(c["resumeCommand"], "qoderclicn --resume c-sess");
    }

    #[test]
    fn list_for_tool_only_reads_that_tool() {
        let tmp = TempHome::new("scope");
        let env = AgentEnv::at(&tmp.path);
        claude_fixture(
            &tmp.path,
            "claude-1",
            &[
                r#"{"type":"user","sessionId":"claude-1","cwd":"E:/work/claude","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"Claude 会话"}}"#,
            ],
        );
        let codex_file = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join("rollout-2026-01-02T03-04-05-codex-1.jsonl");
        write_file(
            &codex_file,
            concat!(
                r#"{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{"id":"codex-1","cwd":"E:/work/codex"}}"#,
                "\n",
                r#"{"timestamp":"2026-01-02T03:04:06Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Codex 会话"}]}}"#,
                "\n",
                r#"{"timestamp":"2026-01-02T03:04:07Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"收到"}]}}"#,
                "\n"
            ),
        );

        // 全量：两个工具都在
        let all = list_scoped_with_env(&env, None);
        assert_eq!(all["sessions"].as_array().unwrap().len(), 2);
        assert_eq!(all["tools"].as_array().unwrap().len(), TOOLS.len());

        // 只看 Claude Code
        let claude = list_scoped_with_env(&env, Some("claude-code"));
        let items = claude["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["tool"], "claude-code");
        assert_eq!(items[0]["sid"], "claude-1");
        let tools = claude["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["id"], "claude-code");
        assert_eq!(tools[0]["count"], 1);

        // 只看 Codex
        let codex = list_scoped_with_env(&env, Some("codex"));
        let items = codex["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["tool"], "codex");
        assert_eq!(items[0]["sid"], "codex-1");
        assert_eq!(codex["tools"][0]["id"], "codex");

        // 未知工具报错
        assert!(list_for(Some("not-a-tool")).is_err());
        let _ = env;
    }

    #[test]
    fn update_rejects_unknown_tool_and_empty_sid() {
        let tmp = TempHome::new("bad");
        let env = AgentEnv::at(&tmp.path);
        assert!(update_with_env(&env, "cursor", "x", &json!({ "pin": true })).is_err());
        assert!(update_with_env(&env, "claude-code", "  ", &json!({ "pin": true })).is_err());
        assert!(transcript_with_env(&env, "cursor", "x", None, None).is_err());
    }

    #[test]
    fn state_roundtrip_keeps_entries() {
        let tmp = TempHome::new("state");
        let env = AgentEnv::at(&tmp.path);
        update_with_env(&env, "codex", "s-1", &json!({ "title": "标题", "pin": true })).unwrap();
        let state = load_state(&env.state_path);
        let entry = state.sessions.get("codex|s-1").unwrap();
        assert_eq!(entry.custom_title.as_deref(), Some("标题"));
        assert!(entry.pinned);
        assert!(entry.pinned_at.is_some());
        // 取消置顶并清空标题后，状态条目应被清理
        update_with_env(&env, "codex", "s-1", &json!({ "title": "", "pin": false })).unwrap();
        assert!(load_state(&env.state_path).sessions.is_empty());
    }
    // -----------------------------------------------------------------------
    // cc-switch 对齐的 11 个新来源
    // -----------------------------------------------------------------------

    fn sqlite_fixture(path: &Path, sql: &str) -> Connection {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(sql).unwrap();
        conn
    }

    fn transcript_texts(tr: &Value) -> Vec<String> {
        tr["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap_or("").to_string())
            .collect()
    }

    #[test]
    fn tools_registry_covers_sixteen_sources() {
        assert_eq!(TOOLS.len(), 16);
        let ids: Vec<&str> = TOOLS.iter().map(|t| t.id).collect();
        for expected in [
            "claude-code", "codex", "gemini-cli", "copilot-cli", "qoder-cli", "opencode",
            "openclaw", "hermes", "pi", "omp", "mcode", "kimi", "dsh", "agy", "grokbuild", "zcode",
        ] {
            assert!(ids.contains(&expected), "缺少来源 {expected}");
        }
        let tmp = TempHome::new("registry");
        let env = AgentEnv::at(&tmp.path);
        let payload = list_scoped_with_env(&env, None);
        assert_eq!(payload["tools"].as_array().unwrap().len(), 16);
        for t in TOOLS {
            let one = list_scoped_with_env(&env, Some(t.id));
            assert_eq!(one["tools"].as_array().unwrap().len(), 1);
            assert_eq!(one["tools"][0]["id"], t.id);
            assert!(one["sessions"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn pi_and_omp_session_tree_activity_branch() {
        let tmp = TempHome::new("pi");
        let env = AgentEnv::at(&tmp.path);
        let pi_file = tmp.path.join(".pi/agent/sessions/E--proj/pi-1.jsonl");
        let pi_lines = [
            r#"{"type":"session","id":"pi-1","cwd":"E:/work/pi-demo","timestamp":"2026-02-01T10:00:00Z","version":2}"#,
            r#"{"type":"session_info","name":"Pi 显式会话名"}"#,
            r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":[{"type":"text","text":"帮我看看 pi 的会话树"}]}}"#,
            r#"{"type":"message","id":"m2","parentId":"m1","timestamp":"2026-02-01T10:00:02Z","message":{"role":"assistant","content":[{"type":"text","text":"好的"}]}}"#,
            r#"{"type":"message","id":"m3","parentId":"m1","timestamp":"2026-02-01T10:00:03Z","message":{"role":"user","content":[{"type":"text","text":"被放弃的分支"}]}}"#,
            r#"{"type":"message","id":"m4","parentId":"m2","timestamp":"2026-02-01T10:00:04Z","message":{"role":"assistant","content":[{"type":"toolCall","name":"bash"},{"type":"text","text":"活动分支的回复"}]}}"#,
        ];
        write_file(&pi_file, &format!("{}\n", pi_lines.join("\n")));

        let omp_file = tmp.path.join(".omp/agent/sessions/p/omp-1.jsonl");
        let omp_lines = [
            r#"{"type":"title","title":"OMP 显式标题"}"#,
            r#"{"type":"session","id":"omp-1","cwd":"E:/work/omp-demo","timestamp":"2026-02-01T11:00:00Z","version":2}"#,
            r#"{"type":"message","id":"a1","parentId":null,"timestamp":"2026-02-01T11:00:01Z","message":{"role":"user","content":"OMP 的问题"}}"#,
        ];
        write_file(&omp_file, &format!("{}\n", omp_lines.join("\n")));
        let artifacts = omp_file.with_extension("");
        write_file(&artifacts.join("artifact.txt"), "x");

        let items = list_items(&env);
        assert_eq!(items.len(), 2);
        let pi = find_item(&items, "pi", "pi-1");
        assert_eq!(pi["toolName"], "Pi");
        assert_eq!(pi["title"], "Pi 显式会话名");
        assert_eq!(pi["projectDir"], "E:/work/pi-demo");
        let resume = pi["resumeCommand"].as_str().unwrap();
        assert!(resume.starts_with("pi --session "));
        assert!(resume.ends_with("pi-1.jsonl"));
        let tr = transcript_with_env(&env, "pi", "pi-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 3);
        let texts = transcript_texts(&tr);
        assert_eq!(texts[0], "帮我看看 pi 的会话树");
        assert_eq!(texts[1], "好的");
        assert_eq!(texts[2], "[工具调用] bash\n\n活动分支的回复");
        assert!(!texts.iter().any(|t| t.contains("被放弃的分支")));

        let omp = find_item(&items, "omp", "omp-1");
        assert_eq!(omp["toolName"], "Oh My Pi");
        assert_eq!(omp["title"], "OMP 显式标题");
        assert!(omp["resumeCommand"].as_str().unwrap().starts_with("omp --resume "));
        let tr = transcript_with_env(&env, "omp", "omp-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 1);
        assert_eq!(transcript_texts(&tr)[0], "OMP 的问题");

        // 软删移动会话文件与产物目录，回收站里仍能读正文，恢复后原样回来
        let key = "omp|omp-1".to_string();
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!omp_file.exists());
        assert!(!artifacts.exists());
        let tr = transcript_with_env(&env, "omp", "omp-1", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 1);
        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(omp_file.is_file());
        assert!(artifacts.join("artifact.txt").is_file());
        let items = list_items(&env);
        assert!(find_item(&items, "omp", "omp-1")["deletedAt"].is_null());
    }

    #[test]
    fn pi_title_falls_back_to_first_user() {
        let tmp = TempHome::new("pi-title");
        let env = AgentEnv::at(&tmp.path);
        let file = tmp.path.join(".pi/agent/sessions/p/pi-2.jsonl");
        let lines = [
            r#"{"type":"session","id":"pi-2","cwd":"E:/work/pi-demo","timestamp":"2026-02-01T10:00:00Z","version":1}"#,
            r#"{"type":"message","timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"回退到首个提问"}}"#,
            r#"{"type":"message","timestamp":"2026-02-01T10:00:02Z","message":{"role":"assistant","content":"嗯"}}"#,
        ];
        write_file(&file, &format!("{}\n", lines.join("\n")));
        let items = list_items(&env);
        let pi = find_item(&items, "pi", "pi-2");
        assert_eq!(pi["title"], "回退到首个提问");
        let tr = transcript_with_env(&env, "pi", "pi-2", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
    }

    #[test]
    fn opencode_sqlite_and_json_sources_with_virtual_trash() {
        let tmp = TempHome::new("opencode");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".local/share/opencode/opencode.db");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER);
CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
CREATE TABLE part (id TEXT PRIMARY KEY, session_id TEXT, message_id TEXT, time_created INTEGER, data TEXT);
"#,
        );
        conn.execute(
            "INSERT INTO session VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params!["oc-db", "OpenCode 数据库会话", "E:/work/oc", 1767225600000i64, 1767225660000i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m1", "oc-db", 1767225601000i64, r#"{"role":"user"}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m2", "oc-db", 1767225602000i64, r#"{"role":"assistant"}"#],
        )
        .unwrap();
        for (id, mid, ts, data) in [
            ("p1", "m1", 1767225601100i64, r#"{"type":"text","text":"数据库里的问题"}"#),
            ("p2", "m2", 1767225602100i64, r#"{"type":"tool","tool":"read"}"#),
            ("p3", "m2", 1767225602200i64, r#"{"type":"text","text":"数据库里的回答"}"#),
        ] {
            conn.execute(
                "INSERT INTO part VALUES (?1,?2,?3,?4,?5)",
                rusqlite::params![id, "oc-db", mid, ts, data],
            )
            .unwrap();
        }
        drop(conn);

        let storage = tmp.path.join(".local/share/opencode/storage");
        let json_session = storage.join("session/proj-1/sess-json.json");
        write_file(
            &json_session,
            r#"{"id":"oc-json","title":"","directory":"E:/work/jsonproj","time":{"created":1767225600000,"updated":1767225660000}}"#,
        );
        let msg_dir = storage.join("message/oc-json");
        write_file(
            &msg_dir.join("msg-j1.json"),
            r#"{"id":"msg-j1","sessionId":"oc-json","role":"user","time":{"created":1767225601000}}"#,
        );
        let part_dir = storage.join("part/msg-j1");
        write_file(
            &part_dir.join("prt-j1.json"),
            r#"{"id":"prt-j1","messageId":"msg-j1","sessionId":"oc-json","type":"text","text":"JSON 来源的问题"}"#,
        );

        let payload = list_scoped_with_env(&env, Some("opencode"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let db_item = find_item(items, "opencode", "oc-db");
        assert_eq!(db_item["title"], "OpenCode 数据库会话");
        assert_eq!(db_item["projectDir"], "E:/work/oc");
        assert_eq!(db_item["resumeCommand"], "opencode -s oc-db");
        let json_item = find_item(items, "opencode", "oc-json");
        assert_eq!(json_item["title"], "jsonproj");

        let tr = transcript_with_env(&env, "opencode", "oc-db", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        let texts = transcript_texts(&tr);
        assert_eq!(texts[0], "数据库里的问题");
        assert_eq!(texts[1], "[工具调用] read\n\n数据库里的回答");
        let tr = transcript_with_env(&env, "opencode", "oc-json", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["JSON 来源的问题".to_string()]);

        // JSON 来源：软删移动会话文件、消息目录与 part 目录，恢复后原样回来
        let json_key = "opencode|oc-json".to_string();
        let r = delete_with_env(&env, std::slice::from_ref(&json_key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!json_session.exists());
        assert!(!msg_dir.exists());
        assert!(!part_dir.exists());
        let tr = transcript_with_env(&env, "opencode", "oc-json", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(transcript_texts(&tr), vec!["JSON 来源的问题".to_string()]);
        let r = restore_with_env(&env, std::slice::from_ref(&json_key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(json_session.is_file());
        assert!(msg_dir.join("msg-j1.json").is_file());
        assert!(part_dir.join("prt-j1.json").is_file());

        // SQLite 来源：虚拟回收站不改第三方数据库，彻底删除前备份再删库内记录
        let db_key = "opencode|oc-db".to_string();
        let r = delete_with_env(&env, std::slice::from_ref(&db_key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(db.is_file());
        let payload = list_scoped_with_env(&env, Some("opencode"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let trashed = find_item(items, "opencode", "oc-db");
        assert!(trashed["deletedAt"].as_i64().unwrap() > 0);
        assert_eq!(payload["tools"][0]["count"], 1);
        assert_eq!(payload["tools"][0]["trashCount"], 1);
        let tr = transcript_with_env(&env, "opencode", "oc-db", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 2);

        let r = restore_with_env(&env, std::slice::from_ref(&db_key)).unwrap();
        assert_eq!(r["changed"], 1);
        let items = list_items(&env);
        assert!(find_item(&items, "opencode", "oc-db")["deletedAt"].is_null());

        delete_with_env(&env, std::slice::from_ref(&db_key), false).unwrap();
        let r = delete_with_env(&env, std::slice::from_ref(&db_key), true).unwrap();
        assert_eq!(r["changed"], 1);
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        assert!(backup.join("opencode.db").is_file());
        assert!(backup.join("manifest.json").is_file());
        let state = load_state(&env.state_path);
        let entry = state.sessions.get(&db_key).unwrap();
        assert!(entry.hidden);
        assert!(entry.deleted_at.is_none());
        let conn = Connection::open(&db).unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM session WHERE id = 'oc-db'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM part WHERE session_id = 'oc-db'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        drop(conn);
        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let tr = transcript_with_env(&env, "opencode", "oc-db", None, None).unwrap();
        assert_eq!(tr["found"], false);
        // 已彻底删除的会话再次删除会明确报错
        let r = delete_with_env(&env, std::slice::from_ref(&db_key), true).unwrap();
        assert_eq!(r["changed"], 0);
        assert_eq!(r["failed"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn openclaw_sqlite_zstd_and_legacy_jsonl() {
        let tmp = TempHome::new("openclaw");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".openclaw/agents/main/agent/openclaw-agent.sqlite");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE session_windows (session_key TEXT, session_id TEXT, display_name TEXT, created_at INTEGER, updated_at INTEGER);
CREATE TABLE session_nodes (session_key TEXT, current_session_id TEXT, label TEXT, display_name TEXT, last_activity_at INTEGER);
CREATE TABLE transcript_events (session_id TEXT, seq INTEGER, event_json TEXT, event_zstd BLOB);
"#,
        );
        conn.execute(
            "INSERT INTO session_windows VALUES ('sk-1','claw-1','窗口旧名',1767225600000,1767225600000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_nodes VALUES ('sk-1','claw-1','节点标题',NULL,1767225660000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1,?2,?3,?4)",
            rusqlite::params![
                "claw-1",
                1,
                Some(r#"{"type":"session","id":"claw-1","cwd":"E:/work/claw"}"#),
                Option::<Vec<u8>>::None
            ],
        )
        .unwrap();
        let user_event = r#"{"type":"message","timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"OpenClaw 的问题"}}"#;
        let z = zstd::stream::encode_all(user_event.as_bytes(), 1).unwrap();
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1,?2,?3,?4)",
            rusqlite::params!["claw-1", 2, Option::<String>::None, Some(z)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1,?2,?3,?4)",
            rusqlite::params![
                "claw-1",
                3,
                Some(r#"{"type":"message","timestamp":"2026-02-01T10:00:02Z","message":{"role":"assistant","content":"OpenClaw 的回答"}}"#),
                Option::<Vec<u8>>::None
            ],
        )
        .unwrap();
        drop(conn);

        let legacy = tmp.path.join(".openclaw/agents/main/sessions/legacy.jsonl");
        write_file(
            &legacy,
            &[
                r#"{"type":"session","id":"claw-json","cwd":"E:/work/claw2","timestamp":"2026-02-01T10:00:00Z"}"#,
                r#"{"type":"message","timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"OpenClaw 文件会话"}}"#,
            ]
            .join("\n"),
        );
        let dead = tmp.path.join(".openclaw/agents/main/sessions/x.jsonl.deleted.1.jsonl");
        write_file(
            &dead,
            r#"{"type":"session","id":"claw-dead","cwd":"E:/work/dead","timestamp":"2026-02-01T10:00:00Z"}"#,
        );

        let payload = list_scoped_with_env(&env, Some("openclaw"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let claw = find_item(items, "openclaw", "claw-1");
        assert_eq!(claw["title"], "节点标题");
        assert_eq!(claw["projectDir"], "E:/work/claw");
        assert!(claw["resumeCommand"].is_null());
        assert_eq!(claw["lastActiveAt"].as_i64().unwrap(), 1767225660000);
        let tr = transcript_with_env(&env, "openclaw", "claw-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(transcript_texts(&tr), vec!["OpenClaw 的问题".to_string(), "OpenClaw 的回答".to_string()]);

        let legacy_item = find_item(items, "openclaw", "claw-json");
        assert_eq!(legacy_item["title"], "OpenClaw 文件会话");
        assert_eq!(legacy_item["projectDir"], "E:/work/claw2");
        let tr = transcript_with_env(&env, "openclaw", "claw-json", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["OpenClaw 文件会话".to_string()]);
        assert!(items.iter().all(|i| i["sid"] != "claw-dead"));
    }

    #[test]
    fn hermes_sqlite_and_jsonl_with_virtual_trash() {
        let tmp = TempHome::new("hermes");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".hermes/state.db");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT, cwd TEXT, directory TEXT, started_at REAL, created_at REAL, last_activity_at REAL, ended_at REAL, updated_at REAL);
CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, role TEXT, content TEXT, timestamp REAL, active INTEGER DEFAULT 1, compacted INTEGER DEFAULT 0);
"#,
        );
        conn.execute(
            "INSERT INTO sessions (id,title,cwd,started_at,last_activity_at) VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params!["h-db", "Hermes 数据库会话", "E:/work/hermes", 1767225600.0f64, 1767225660.0f64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id,started_at) VALUES (?1,?2)",
            rusqlite::params!["h-db2", 1767225500.0f64],
        )
        .unwrap();
        let structured = format!("\u{0}json:{}", r#"[{"type":"text","text":"Hermes 的问题"}]"#);
        for (sid, role, content, ts, active, compacted) in [
            ("h-db", "user", structured.as_str(), 1767225601.0f64, 1i64, 0i64),
            ("h-db", "assistant", "Hermes 的回答", 1767225602.0f64, 1, 0),
            ("h-db", "user", "被停用的旧消息", 1767225603.0f64, 0, 0),
            ("h-db", "assistant", "压缩摘要", 1767225604.0f64, 0, 1),
            ("h-db2", "user", "请帮我整理 Hermes 会话", 1767225501.0f64, 1, 0),
        ] {
            conn.execute(
                "INSERT INTO messages (session_id,role,content,timestamp,active,compacted) VALUES (?1,?2,?3,?4,?5,?6)",
                rusqlite::params![sid, role, content, ts, active, compacted],
            )
            .unwrap();
        }
        drop(conn);

        let file = tmp.path.join(".hermes/sessions/h-file.jsonl");
        write_file(
            &file,
            &[
                r#"{"type":"session","id":"h-file","cwd":"E:/work/hermes-file","timestamp":"2026-02-01T10:00:00Z"}"#,
                r#"{"type":"message","timestamp":"2026-02-01T10:00:05Z","message":{"role":"user","content":"Hermes 文件会话"}}"#,
            ]
            .join("\n"),
        );

        let payload = list_scoped_with_env(&env, Some("hermes"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        let db_item = find_item(items, "hermes", "h-db");
        assert_eq!(db_item["title"], "Hermes 数据库会话");
        assert_eq!(db_item["projectDir"], "E:/work/hermes");
        assert!(db_item["resumeCommand"].is_null());
        let notitle = find_item(items, "hermes", "h-db2");
        assert_eq!(notitle["title"], "请帮我整理 Hermes 会话");
        let file_item = find_item(items, "hermes", "h-file");
        assert_eq!(file_item["title"], "Hermes 文件会话");
        assert_eq!(file_item["projectDir"], "E:/work/hermes-file");

        let tr = transcript_with_env(&env, "hermes", "h-db", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 3);
        assert_eq!(
            transcript_texts(&tr),
            vec!["Hermes 的问题".to_string(), "Hermes 的回答".to_string(), "压缩摘要".to_string()]
        );
        let tr = transcript_with_env(&env, "hermes", "h-file", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["Hermes 文件会话".to_string()]);

        let key = "hermes|h-db".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        let tr = transcript_with_env(&env, "hermes", "h-db", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 3);
        let r = delete_with_env(&env, std::slice::from_ref(&key), true).unwrap();
        assert_eq!(r["changed"], 1);
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        assert!(backup.join("state.db").is_file());
        let conn = Connection::open(&db).unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions WHERE id = 'h-db'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE session_id = 'h-db'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        drop(conn);
        assert_eq!(list_items(&env).len(), 2);
        let tr = transcript_with_env(&env, "hermes", "h-db", None, None).unwrap();
        assert_eq!(tr["found"], false);
    }

    #[test]
    fn mcode_sqlite_sessions_and_transcript() {
        let tmp = TempHome::new("mcode");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".minimax/v2/sqlite/runtime-state.sqlite");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE local_runtime_sessions (session_id TEXT, title TEXT, workspace_dir TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, visibility TEXT, archived INTEGER, parent_session_id TEXT, session_kind TEXT);
CREATE TABLE local_runtime_message_rows (session_id TEXT, role TEXT, data_json TEXT, created_at_ms INTEGER);
"#,
        );
        for (sid, title, dir, vis, arch, parent, kind) in [
            ("mc-1", Some("MiniMax 会话"), Some("E:/work/mc"), "visible", 0, None, "interactive"),
            ("mc-hidden", Some("隐藏"), Some("E:/work/h"), "hidden", 0, None, "interactive"),
            ("mc-arch", Some("归档"), Some("E:/work/a"), "visible", 1, None, "interactive"),
            ("mc-child", Some("子会话"), Some("E:/work/c"), "visible", 0, Some("mc-1"), "interactive"),
            ("mc-peek", Some("窥探"), Some("E:/work/p"), "visible", 0, None, "peek"),
        ] {
            conn.execute(
                "INSERT INTO local_runtime_sessions VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                rusqlite::params![sid, title, dir, 1767225600000i64, 1767225660000i64, vis, arch, parent, kind],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO local_runtime_message_rows VALUES (?1,?2,?3,?4)",
            rusqlite::params![
                "mc-1",
                "user",
                r#"{"msg_content":[{"type":"text","text":"MCode 的问题"}]}"#,
                1767225601000i64
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows VALUES (?1,?2,?3,?4)",
            rusqlite::params!["mc-1", "assistant", r#"{"msg_content":"MCode 的回答"}"#, 1767225602000i64],
        )
        .unwrap();
        drop(conn);

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let mc = find_item(&items, "mcode", "mc-1");
        assert_eq!(mc["toolName"], "MiniMax Code");
        assert_eq!(mc["title"], "MiniMax 会话");
        assert_eq!(mc["projectDir"], "E:/work/mc");
        assert_eq!(mc["resumeCommand"], "mcode --session mc-1");
        let tr = transcript_with_env(&env, "mcode", "mc-1", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["MCode 的问题".to_string(), "MCode 的回答".to_string()]);

        let key = "mcode|mc-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        let payload = list_scoped_with_env(&env, Some("mcode"));
        assert_eq!(payload["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(payload["tools"][0]["trashCount"], 1);
        let r = delete_with_env(&env, std::slice::from_ref(&key), true).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(PathBuf::from(r["backup"].as_str().unwrap()).join("runtime-state.sqlite").is_file());
        let conn = Connection::open(&db).unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM local_runtime_sessions WHERE session_id = 'mc-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM local_runtime_message_rows WHERE session_id = 'mc-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
        assert!(list_items(&env).is_empty());
    }

    #[test]
    fn kimi_kode_session_dir_delete_restore() {
        let tmp = TempHome::new("kimi");
        let env = AgentEnv::at(&tmp.path);
        let dir = tmp.path.join(".kimi-code/sessions/ws1/kimi-1");
        write_file(
            &dir.join("state.json"),
            r#"{"title":"Kimi 会话","cwd":"E:/work/kimi","createdAt":"2026-02-01T10:00:00Z","updatedAt":"2026-02-01T10:01:00Z"}"#,
        );
        let wire = dir.join("agents/main/wire.jsonl");
        write_file(
            &wire,
            &[
                r#"{"type":"agent.message.appended","time":1767225601000,"message":{"message":{"role":"user","content":[{"type":"text","text":"Kimi 的问题"}]}}}"#,
                r#"{"type":"human.agent.message.appended","time":1767225602000,"message":{"message":{"role":"assistant","content":[{"type":"toolCall","name":"Bash"},{"type":"text","text":"Kimi 的回答"}]}}}"#,
            ]
            .join("\n"),
        );
        for (sid, state) in [
            ("kimi-child", r#"{"title":"子会话","archived":false,"custom":{"session_kind":"child"}}"#),
            ("kimi-arch", r#"{"title":"归档会话","archived":true}"#),
        ] {
            let other = tmp.path.join(".kimi-code/sessions/ws1").join(sid);
            write_file(&other.join("state.json"), state);
            write_file(&other.join("agents/main/wire.jsonl"), "");
        }

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let kimi = find_item(&items, "kimi", "kimi-1");
        assert_eq!(kimi["toolName"], "Kimi Code");
        assert_eq!(kimi["title"], "Kimi 会话");
        assert_eq!(kimi["projectDir"], "E:/work/kimi");
        assert_eq!(kimi["resumeCommand"], "kimi --session kimi-1");
        let tr = transcript_with_env(&env, "kimi", "kimi-1", None, None).unwrap();
        assert_eq!(
            transcript_texts(&tr),
            vec!["Kimi 的问题".to_string(), "[工具调用] Bash\n\nKimi 的回答".to_string()]
        );

        let key = "kimi|kimi-1".to_string();
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!dir.exists());
        let trashed = tmp.path.join(".nexum/trash/agent-sessions/kimi/kimi-1");
        assert!(trashed.join("state.json").is_file());
        let tr = transcript_with_env(&env, "kimi", "kimi-1", None, None).unwrap();
        assert_eq!(tr["found"], true);
        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(wire.is_file());
        assert!(dir.join("state.json").is_file());
        let items = list_items(&env);
        assert!(find_item(&items, "kimi", "kimi-1")["deletedAt"].is_null());
    }

    #[test]
    fn dsh_multiframe_zstd_dedup_and_subagent_filter() {
        let tmp = TempHome::new("dsh");
        let env = AgentEnv::at(&tmp.path);
        let dir = tmp.path.join(".dsh/sessions/proj1/dsh-1");
        let part1 = concat!(
            "{\"type\":\"session\",\"id\":\"dsh-1\",\"cwd\":\"E:/work/dsh\",\"createdAt\":1767225600000}\n",
            "{\"type\":\"user/message\",\"time\":1767225601000,\"data\":{\"id\":\"u1\",\"content\":\"DSH 的问题\",\"source\":{\"kind\":\"user\"}}}\n",
            "{\"type\":\"assistant/message\",\"time\":1767225602000,\"data\":{\"message\":{\"id\":\"a1\",\"content\":[{\"type\":\"text\",\"text\":\"DSH 的回答\"}]}}}\n",
        );
        let part2 = concat!(
            "{\"type\":\"user/message\",\"time\":1767225603000,\"data\":{\"id\":\"u1\",\"content\":\"重复的问题\",\"source\":{\"kind\":\"user\"}}}\n",
            "{\"type\":\"user/message\",\"time\":1767225604000,\"surfaceOp\":{\"op\":\"replace\"},\"data\":{\"id\":\"u2\",\"content\":\"被替换的内容\"}}\n",
            "{\"type\":\"user/message\",\"time\":1767225605000,\"data\":{\"id\":\"u3\",\"content\":\"非用户注入\",\"source\":{\"kind\":\"system\"}}}\n",
            "{\"type\":\"user/message\",\"time\":1767225606000,\"data\":{\"id\":\"u4\",\"content\":\"半截",
        );
        let mut bytes = zstd::stream::encode_all(part1.as_bytes(), 1).unwrap();
        bytes.extend_from_slice(&zstd::stream::encode_all(part2.as_bytes(), 1).unwrap());
        let zstd_file = dir.join("session.v2.jsonl.zstd");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&zstd_file, &bytes).unwrap();
        write_file(
            &dir.join("session.v1.jsonl"),
            "{\"type\":\"session\",\"id\":\"dsh-1\",\"cwd\":\"E:/work/dsh\",\"createdAt\":1}\n{\"type\":\"user/message\",\"time\":2,\"data\":{\"id\":\"old\",\"content\":\"旧版本内容\",\"source\":{\"kind\":\"user\"}}}\n",
        );
        let legacy_dir = tmp.path.join(".dsh/sessions/proj2/session-legacy-1");
        let legacy_text = concat!(
            "{\"type\":\"session\",\"version\":0,\"id\":\"session-legacy-1\",\"createdAt\":1767225600000,\"cwd\":\"E:/work/dsh-legacy\",\"delegationDepth\":0}\n",
            "{\"type\":\"user/message\",\"seq\":1,\"time\":1767225601000,\"data\":{\"role\":\"user\",\"id\":\"lu1\",\"content\":[{\"type\":\"text\",\"text\":\"旧布局会话的问题\"}],\"source\":{\"kind\":\"user\"}}}\n",
            "{\"type\":\"assistant/message\",\"seq\":2,\"time\":1767225602000,\"data\":{\"message\":{\"id\":\"la1\",\"content\":[{\"type\":\"text\",\"text\":\"旧布局会话的回答\"}]}}}\n",
        );
        fs::create_dir_all(&legacy_dir).unwrap();
        fs::write(
            legacy_dir.join("session.jsonl.zstd"),
            zstd::stream::encode_all(legacy_text.as_bytes(), 1).unwrap(),
        )
        .unwrap();
        for (sub, header) in [
            ("sub-1", r#"{"type":"session","id":"dsh-sub","origin":"subagent","createdAt":1}"#),
            ("sub-2", r#"{"type":"session","id":"dsh-deep","delegationDepth":2,"createdAt":1}"#),
        ] {
            let p = tmp.path.join(".dsh/sessions/proj1").join(sub).join("session.v1.jsonl");
            write_file(
                &p,
                &format!(
                    "{}\n{}\n",
                    header,
                    r#"{"type":"user/message","time":2,"data":{"id":"x","content":"子代理内容","source":{"kind":"user"}}}"#
                ),
            );
        }

        let items = list_items(&env);
        assert_eq!(items.len(), 2);
        let legacy = find_item(&items, "dsh", "session-legacy-1");
        assert_eq!(legacy["title"], "旧布局会话的问题");
        assert_eq!(legacy["projectDir"], "E:/work/dsh-legacy");
        let legacy_tr = transcript_with_env(&env, "dsh", "session-legacy-1", None, None).unwrap();
        assert_eq!(
            transcript_texts(&legacy_tr),
            vec!["旧布局会话的问题".to_string(), "旧布局会话的回答".to_string()]
        );
        let dsh = find_item(&items, "dsh", "dsh-1");
        assert_eq!(dsh["toolName"], "DeepSeek Harness");
        assert_eq!(dsh["title"], "DSH 的问题");
        assert_eq!(dsh["projectDir"], "E:/work/dsh");
        assert!(dsh["resumeCommand"].is_null());
        let tr = transcript_with_env(&env, "dsh", "dsh-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(transcript_texts(&tr), vec!["DSH 的问题".to_string(), "DSH 的回答".to_string()]);

        let key = "dsh|dsh-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert!(!dir.exists());
        restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert!(zstd_file.is_file());
        assert_eq!(list_items(&env).len(), 2);
    }

    #[test]
    fn antigravity_transcript_and_grok_build_sessions() {
        let tmp = TempHome::new("agy-grok");
        let env = AgentEnv::at(&tmp.path);
        let transcript = tmp
            .path
            .join(".gemini/antigravity/brain/agy-1/.system_generated/logs/transcript_full.jsonl");
        write_file(
            &transcript,
            &[
                r#"{"type":"USER_INPUT","content":"<USER_REQUEST>打开项目并检查</USER_REQUEST>","created_at":"2026-02-01T10:00:00Z"}"#,
                r#"{"type":"PLANNER_RESPONSE","content":"好的，开始检查。","created_at":"2026-02-01T10:00:05Z"}"#,
                r#"{"type":"SYSTEM_MESSAGE","content":"系统消息"}"#,
                r#"{"type":"GREP_SEARCH","content":"工具输出噪声","source":"MODEL","created_at":"2026-02-01T10:00:06Z"}"#,
                r#"{"type":"PLANNER_RESPONSE","thinking":"内部思考","content":"","source":"MODEL","tool_calls":[{"name":"list_dir"}],"created_at":"2026-02-01T10:00:07Z"}"#,
            ]
            .join("\n"),
        );
        let bad = tmp
            .path
            .join(".gemini/antigravity/brain/bad_name/.system_generated/logs/transcript_full.jsonl");
        write_file(&bad, r#"{"type":"USER_INPUT","content":"坏目录"}"#);

        let grok_dir = tmp.path.join(".grok/sessions/proj/grok-1");
        write_file(
            &grok_dir.join("summary.json"),
            r#"{"info":{"id":"grok-1","cwd":"E:/work/grok"},"generated_title":"Grok 会话","created_at":"2026-02-01T10:00:00Z","last_active_at":"2026-02-01T10:05:00Z"}"#,
        );
        write_file(
            &grok_dir.join("chat_history.jsonl"),
            &[
                r#"{"type":"system","content":"系统提示"}"#,
                r#"{"type":"user","timestamp":"2026-02-01T10:00:01Z","content":"Grok 的问题"}"#,
                r#"{"type":"assistant","content":"Grok 的回答"}"#,
            ]
            .join("\n"),
        );
        let archived_dir = tmp.path.join(".grok/archived_sessions/old/grok-2");
        write_file(
            &archived_dir.join("summary.json"),
            r#"{"info":{"id":"grok-2","cwd":"E:/work/grok-old"},"session_summary":"归档的 Grok 会话","created_at":"2026-01-01T00:00:00Z"}"#,
        );
        write_file(
            &archived_dir.join("chat_history.jsonl"),
            r#"{"type":"user","content":"归档里的问题"}"#,
        );

        let items = list_items(&env);
        assert_eq!(items.len(), 3);
        let agy = find_item(&items, "agy", "agy-1");
        assert_eq!(agy["toolName"], "Antigravity");
        assert_eq!(agy["title"], "打开项目并检查");
        assert!(agy["projectDir"].is_null());
        assert_eq!(agy["resumeCommand"], "agy --conversation=agy-1");
        let tr = transcript_with_env(&env, "agy", "agy-1", None, None).unwrap();
        assert_eq!(
            transcript_texts(&tr),
            vec![
                "打开项目并检查".to_string(),
                "好的，开始检查。".to_string(),
                "内部思考\n\n[工具调用] list_dir".to_string(),
            ]
        );
        assert!(items.iter().all(|i| !i["sid"].as_str().unwrap().contains("bad_name")));

        let grok = find_item(&items, "grokbuild", "grok-1");
        assert_eq!(grok["toolName"], "Grok Build");
        assert_eq!(grok["title"], "Grok 会话");
        assert_eq!(grok["projectDir"], "E:/work/grok");
        assert_eq!(grok["resumeCommand"], "grok --resume grok-1");
        let tr = transcript_with_env(&env, "grokbuild", "grok-1", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["Grok 的问题".to_string(), "Grok 的回答".to_string()]);
        let archived = find_item(&items, "grokbuild", "grok-2");
        assert_eq!(archived["title"], "归档的 Grok 会话");
        assert_eq!(archived["projectDir"], "E:/work/grok-old");
        let tr = transcript_with_env(&env, "grokbuild", "grok-2", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["归档里的问题".to_string()]);

        // AGY 软删移动对话记录文件并恢复
        let agy_key = "agy|agy-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&agy_key), false).unwrap();
        assert!(!transcript.exists());
        restore_with_env(&env, std::slice::from_ref(&agy_key)).unwrap();
        assert!(transcript.is_file());

        // Grok 会话整目录移动与恢复
        let grok_key = "grokbuild|grok-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&grok_key), false).unwrap();
        assert!(!grok_dir.exists());
        restore_with_env(&env, std::slice::from_ref(&grok_key)).unwrap();
        assert!(grok_dir.join("summary.json").is_file());
        assert!(grok_dir.join("chat_history.jsonl").is_file());
    }

    #[test]
    fn zcode_filtered_sessions_and_virtual_trash() {
        let tmp = TempHome::new("zcode");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".zcode/cli/db/db.sqlite");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE session (id TEXT, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER, time_deleted INTEGER, parent_id TEXT, task_type TEXT);
CREATE TABLE message (id TEXT, session_id TEXT, sequence INTEGER, data TEXT);
CREATE TABLE part (message_id TEXT, session_id TEXT, sequence INTEGER, data TEXT);
"#,
        );
        for (id, title, dir, td, parent, kind) in [
            ("zc-1", Some("ZCode 会话"), Some("E:/work/zc"), None, None, "interactive"),
            ("zc-plain", None, Some("E:/work/zc-plain"), None, None, "interactive"),
            ("zc-deleted", Some("已删"), Some("E:/x"), Some(1767225700000i64), None, "interactive"),
            ("zc-sub", Some("子任务"), Some("E:/x"), None, Some("zc-1"), "subagent"),
            ("zc-archive", Some("归档"), Some("E:/x"), None, None, "archive"),
            ("zc-fork", Some("分支会话"), Some("E:/work/zc"), None, Some("zc-1"), "fork"),
        ] {
            conn.execute(
                "INSERT INTO session VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                rusqlite::params![id, title, dir, 1767225600000i64, 1767225660000i64, td, parent, kind],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m1", "zc-1", 1i64, r#"{"role":"user","time":{"created":1767225601000}}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m2", "zc-1", 2i64, r#"{"role":"assistant","time":{"created":1767225602000}}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m3", "zc-1", 3i64, r#"{"role":"system"}"#],
        )
        .unwrap();
        for (mid, seq, data) in [
            ("m1", 1i64, r#"{"type":"text","text":"ZCode 的问题"}"#),
            ("m2", 1i64, r#"{"type":"tool","tool":"edit"}"#),
            ("m2", 2i64, r#"{"type":"text","text":"ZCode 的回答"}"#),
        ] {
            conn.execute(
                "INSERT INTO part VALUES (?1,?2,?3,?4)",
                rusqlite::params![mid, "zc-1", seq, data],
            )
            .unwrap();
        }
        drop(conn);

        let payload = list_scoped_with_env(&env, Some("zcode"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        let zc = find_item(items, "zcode", "zc-1");
        assert_eq!(zc["toolName"], "ZCode");
        assert_eq!(zc["title"], "ZCode 会话");
        assert_eq!(zc["projectDir"], "E:/work/zc");
        assert!(zc["resumeCommand"].is_null());
        let plain = find_item(items, "zcode", "zc-plain");
        assert_eq!(plain["title"], "zc-plain");
        assert!(items.iter().any(|i| i["sid"] == "zc-fork"));
        assert!(items.iter().all(|i| !["zc-deleted", "zc-sub", "zc-archive"].contains(&i["sid"].as_str().unwrap())));

        let tr = transcript_with_env(&env, "zcode", "zc-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(
            transcript_texts(&tr),
            vec!["ZCode 的问题".to_string(), "[工具调用] edit\n\nZCode 的回答".to_string()]
        );

        let key = "zcode|zc-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert!(db.is_file());
        let payload = list_scoped_with_env(&env, Some("zcode"));
        assert_eq!(payload["sessions"].as_array().unwrap().len(), 3);
        assert_eq!(payload["tools"][0]["trashCount"], 1);
        let tr = transcript_with_env(&env, "zcode", "zc-1", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 2);

        let r = delete_with_env(&env, std::slice::from_ref(&key), true).unwrap();
        assert_eq!(r["changed"], 1);
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        assert!(backup.join("db.sqlite").is_file());
        let conn = Connection::open(&db).unwrap();
        for (table, col, val) in [
            ("session", "id", "zc-1"),
            ("message", "session_id", "zc-1"),
            ("part", "session_id", "zc-1"),
        ] {
            let sql = format!("SELECT COUNT(*) FROM {table} WHERE {col} = ?1");
            let left: i64 = conn.query_row(&sql, [val], |r| r.get(0)).unwrap();
            assert_eq!(left, 0, "{table} 未清理");
        }
        drop(conn);
        let state = load_state(&env.state_path);
        assert!(state.sessions.get(&key).unwrap().hidden);
        let payload = list_scoped_with_env(&env, Some("zcode"));
        assert_eq!(payload["sessions"].as_array().unwrap().len(), 2);
        let tr = transcript_with_env(&env, "zcode", "zc-1", None, None).unwrap();
        assert_eq!(tr["found"], false);
    }

    // -----------------------------------------------------------------------
    // 重命名写回（原生字段 vs 本地覆盖层）
    // -----------------------------------------------------------------------

    #[test]
    fn set_title_native_writeback_jsonl_tools_and_overlay_fallback() {
        let tmp = TempHome::new("title-jsonl");
        let env = AgentEnv::at(&tmp.path);

        // 能力契约：3 个无标题字段的工具走覆盖层，其余 13 个原生写回
        for tool in ["claude-code", "qoder-cli", "codex", "copilot-cli", "opencode", "openclaw", "hermes", "pi", "omp", "mcode", "kimi", "grokbuild", "zcode"] {
            assert_eq!(title_write_mode(tool), "native", "{tool}");
        }
        for tool in ["gemini-cli", "dsh", "agy"] {
            assert_eq!(title_write_mode(tool), "overlay", "{tool}");
        }

        // Claude Code：追加 custom-title 记录写回，清除时移除记录；旧的本地覆盖层被清掉
        let claude = claude_fixture(
            &tmp.path,
            "claude-t",
            &[r#"{"type":"user","sessionId":"claude-t","cwd":"E:/work/claude","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"Claude 首条提问"}}"#],
        );
        update_with_env(&env, "claude-code", "claude-t", &json!({ "title": "旧本地覆盖" })).unwrap();
        assert_eq!(find_item(&list_items(&env), "claude-code", "claude-t")["title"], "旧本地覆盖");
        let r = set_title_with_env(&env, "claude-code", "claude-t", "Claude 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(r["backup"].as_str().is_some_and(|p| Path::new(p).is_dir()));
        assert!(fs::read_to_string(&claude).unwrap().contains("custom-title"));
        assert_eq!(find_item(&list_items(&env), "claude-code", "claude-t")["title"], "Claude 原生标题");
        // 原生写回成功后本地覆盖层被清空
        assert!(!load_state(&env.state_path).sessions.contains_key("claude-code|claude-t"));
        let r = set_title_with_env(&env, "claude-code", "claude-t", "").unwrap();
        assert_eq!(r["native"], true);
        assert!(!fs::read_to_string(&claude).unwrap().contains("custom-title"));
        assert_eq!(find_item(&list_items(&env), "claude-code", "claude-t")["title"], "Claude 首条提问");
        // 再清一次：没有可删记录也不报错
        let r = set_title_with_env(&env, "claude-code", "claude-t", "  ").unwrap();
        assert_eq!(r["native"], true);

        // Pi：追加 session_info 记录写回，清除后回退首条提问
        let pi_file = tmp.path.join(".pi/agent/sessions/p/pi-t.jsonl");
        write_file(
            &pi_file,
            &[
                r#"{"type":"session","id":"pi-t","cwd":"E:/work/pi","timestamp":"2026-02-01T10:00:00Z","version":2}"#,
                r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"Pi 首条提问"}}"#,
            ]
            .join("\n"),
        );
        let r = set_title_with_env(&env, "pi", "pi-t", "Pi 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(fs::read_to_string(&pi_file).unwrap().contains("\"session_info\""));
        assert_eq!(find_item(&list_items(&env), "pi", "pi-t")["title"], "Pi 原生标题");
        set_title_with_env(&env, "pi", "pi-t", "").unwrap();
        assert!(!fs::read_to_string(&pi_file).unwrap().contains("session_info"));
        assert_eq!(find_item(&list_items(&env), "pi", "pi-t")["title"], "Pi 首条提问");

        // Codex：更新 session_index.jsonl 的 thread_name（没有记录时追加）
        let sid = "019cc369-bd7c-7891-b371-7b20b4fe0b19";
        let rollout = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join(format!("rollout-2026-01-02T03-04-05-{sid}.jsonl"));
        write_file(
            &rollout,
            &[
                format!(r#"{{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{{"id":"{sid}","cwd":"E:/work/codex","source":"cli"}}}}"#).as_str(),
                r#"{"timestamp":"2026-01-02T03:04:07Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Codex 首条提问"}]}}"#,
            ]
            .join("\n"),
        );
        let index = tmp.path.join(".codex/session_index.jsonl");
        write_file(&index, &format!("{{\"id\":\"{sid}\",\"thread_name\":\"旧线程名\"}}\n"));
        let r = set_title_with_env(&env, "codex", sid, "Codex 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(fs::read_to_string(&index).unwrap().contains("\"thread_name\":\"Codex 原生标题\""));
        assert_eq!(find_item(&list_items(&env), "codex", sid)["title"], "Codex 原生标题");
        // 备份包含 session_index.jsonl 与 rollout 两个文件（外加 manifest.json）
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        let backup_names: Vec<String> = fs::read_dir(&backup)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(backup_names.iter().any(|n| n == "session_index.jsonl"), "{backup_names:?}");
        assert!(backup_names.iter().any(|n| n == "manifest.json"), "{backup_names:?}");
        assert_eq!(backup_names.len(), 3);
        set_title_with_env(&env, "codex", sid, "").unwrap();
        assert!(!fs::read_to_string(&index).unwrap().contains("thread_name"));
        assert_eq!(find_item(&list_items(&env), "codex", sid)["title"], "Codex 首条提问");
        let sid2 = "019cc369-bd7c-7891-b371-7b20b4fe0b20";
        let rollout2 = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join(format!("rollout-2026-01-02T03-04-05-{sid2}.jsonl"));
        write_file(
            &rollout2,
            &format!(r#"{{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{{"id":"{sid2}","cwd":"E:/work/codex2","source":"cli"}}}}"#),
        );
        set_title_with_env(&env, "codex", sid2, "Codex 追加标题").unwrap();
        assert!(fs::read_to_string(&index).unwrap().contains("\"id\":\"019cc369-bd7c-7891-b371-7b20b4fe0b20\",\"thread_name\":\"Codex 追加标题\""));
        assert_eq!(find_item(&list_items(&env), "codex", sid2)["title"], "Codex 追加标题");

        // Copilot CLI：workspace.yaml 的 name 字段
        let cp_sid = "0cb916db-0000-4000-8000-000000000010";
        let cdir = tmp.path.join(".copilot/session-state").join(cp_sid);
        let ws = cdir.join("workspace.yaml");
        write_file(&ws, &format!("id: {cp_sid}\ncwd: E:/work/cp\nname: 旧名称\n"));
        write_file(
            &cdir.join("events.jsonl"),
            &[
                format!(r#"{{"type":"session.start","data":{{"sessionId":"{cp_sid}","context":{{"cwd":"E:/work/cp"}}}}}}"#).as_str(),
                r#"{"type":"user.message","timestamp":"2026-01-02T03:04:06Z","data":{"content":"Copilot 首条提问"}}"#,
            ]
            .join("\n"),
        );
        let r = set_title_with_env(&env, "copilot-cli", cp_sid, "Copilot 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(fs::read_to_string(&ws).unwrap().contains("name: Copilot 原生标题"));
        assert!(!fs::read_to_string(&ws).unwrap().contains("旧名称"));
        assert_eq!(find_item(&list_items(&env), "copilot-cli", cp_sid)["title"], "Copilot 原生标题");
        set_title_with_env(&env, "copilot-cli", cp_sid, "").unwrap();
        assert!(!fs::read_to_string(&ws).unwrap().contains("name:"));
        assert_eq!(find_item(&list_items(&env), "copilot-cli", cp_sid)["title"], "Copilot 首条提问");

        // Kimi：state.json 的 title
        let kdir = tmp.path.join(".kimi-code/sessions/ws1/kimi-t");
        write_file(
            &kdir.join("state.json"),
            r#"{"title":"Kimi 旧标题","cwd":"E:/work/kimi","createdAt":"2026-01-02T03:04:05Z","updatedAt":"2026-01-02T03:05:00Z"}"#,
        );
        write_file(&kdir.join("agents/main/wire.jsonl"), "{}\n");
        let r = set_title_with_env(&env, "kimi", "kimi-t", "Kimi 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let state: Value = serde_json::from_str(&fs::read_to_string(kdir.join("state.json")).unwrap()).unwrap();
        assert_eq!(state["title"], "Kimi 原生标题");
        assert_eq!(find_item(&list_items(&env), "kimi", "kimi-t")["title"], "Kimi 原生标题");
        set_title_with_env(&env, "kimi", "kimi-t", "").unwrap();
        let state: Value = serde_json::from_str(&fs::read_to_string(kdir.join("state.json")).unwrap()).unwrap();
        assert!(state.get("title").is_none());
        assert_eq!(find_item(&list_items(&env), "kimi", "kimi-t")["title"], "kimi");

        // Grok Build：summary.json 的 generated_title
        let gdir = tmp.path.join(".grok/sessions/g1");
        write_file(
            &gdir.join("summary.json"),
            r#"{"info":{"id":"grok-t","cwd":"E:/work/grok"},"generated_title":"Grok 旧标题","created_at":"2026-01-02T03:04:05Z","updated_at":"2026-01-02T03:05:00Z"}"#,
        );
        write_file(&gdir.join("chat_history.jsonl"), "{\"type\":\"user\",\"content\":\"Grok 提问\"}\n");
        let r = set_title_with_env(&env, "grokbuild", "grok-t", "Grok 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let summary: Value = serde_json::from_str(&fs::read_to_string(gdir.join("summary.json")).unwrap()).unwrap();
        assert_eq!(summary["generated_title"], "Grok 原生标题");
        assert_eq!(find_item(&list_items(&env), "grokbuild", "grok-t")["title"], "Grok 原生标题");
        set_title_with_env(&env, "grokbuild", "grok-t", "").unwrap();
        let summary: Value = serde_json::from_str(&fs::read_to_string(gdir.join("summary.json")).unwrap()).unwrap();
        assert!(summary.get("generated_title").is_none());
        assert_eq!(find_item(&list_items(&env), "grokbuild", "grok-t")["title"], "grok");

        // Hermes 旧版 JSONL：改写 session 头记录的 title
        let hj = tmp.path.join(".hermes/sessions/h-json.jsonl");
        write_file(
            &hj,
            &[
                r#"{"type":"session","id":"h-json","title":"Hermes 旧标题","cwd":"E:/work/hj","timestamp":"2026-01-02T03:04:05Z"}"#,
                r#"{"type":"message","message":{"role":"user","content":"Hermes 提问"},"timestamp":"2026-01-02T03:04:06Z"}"#,
            ]
            .join("\n"),
        );
        let r = set_title_with_env(&env, "hermes", "h-json", "Hermes 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(fs::read_to_string(&hj).unwrap().contains("\"title\":\"Hermes 原生标题\""));
        assert_eq!(find_item(&list_items(&env), "hermes", "h-json")["title"], "Hermes 原生标题");
        set_title_with_env(&env, "hermes", "h-json", "").unwrap();
        assert!(!fs::read_to_string(&hj).unwrap().contains("Hermes 旧标题"));
        assert_eq!(find_item(&list_items(&env), "hermes", "h-json")["title"], "Hermes 提问");

        // Gemini CLI：没有标题字段 → 本地覆盖层（native = false）
        write_file(
            &tmp.path.join(".gemini/tmp/projhash/chats/session-g-t.json"),
            r#"{"sessionId":"g-t","startTime":"2026-01-02T03:04:05Z","lastUpdated":"2026-01-02T03:05:00Z","messages":[{"type":"user","content":"Gemini 首条提问"}]}"#,
        );
        write_file(&tmp.path.join(".gemini/tmp/projhash/.project_root"), "E:/work/gem\n");
        let r = set_title_with_env(&env, "gemini-cli", "g-t", "Gemini 本地标题").unwrap();
        assert_eq!(r["native"], false);
        assert_eq!(r["customTitle"], "Gemini 本地标题");
        assert_eq!(find_item(&list_items(&env), "gemini-cli", "g-t")["title"], "Gemini 本地标题");
        let r = set_title_with_env(&env, "gemini-cli", "g-t", "").unwrap();
        assert_eq!(r["native"], false);
        assert!(r["customTitle"].is_null());
        assert_eq!(find_item(&list_items(&env), "gemini-cli", "g-t")["title"], "Gemini 首条提问");

        // OpenClaw 旧版 JSONL：没有标题字段 → 本地覆盖层
        write_file(
            &tmp.path.join(".openclaw/agents/a1/sessions/ow-legacy.jsonl"),
            &[
                r#"{"type":"session","id":"ow-legacy","cwd":"E:/work/ow","timestamp":"2026-01-02T03:04:05Z"}"#,
                r#"{"type":"message","timestamp":"2026-01-02T03:04:06Z","message":{"role":"user","content":"OpenClaw 旧会话提问"}}"#,
            ]
            .join("\n"),
        );
        let r = set_title_with_env(&env, "openclaw", "ow-legacy", "OpenClaw 本地标题").unwrap();
        assert_eq!(r["native"], false);
        assert_eq!(find_item(&list_items(&env), "openclaw", "ow-legacy")["title"], "OpenClaw 本地标题");
        set_title_with_env(&env, "openclaw", "ow-legacy", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "openclaw", "ow-legacy")["title"], "OpenClaw 旧会话提问");

        // 未找到会话（被回收 / sid 不存在）时原生写回报错，不静默成功
        let err = set_title_with_env(&env, "claude-code", "missing-sid", "x").unwrap_err();
        assert!(err.contains("未找到会话文件"), "err={err}");
    }

    #[test]
    fn set_title_native_writeback_sqlite_tools_and_missing_row_errors() {
        let tmp = TempHome::new("title-sqlite");
        let env = AgentEnv::at(&tmp.path);

        // OpenCode SQLite：session.title
        let oc_db = tmp.path.join(".local/share/opencode/opencode.db");
        let conn = sqlite_fixture(
            &oc_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER);\
             INSERT INTO session VALUES ('oc-t','OpenCode 旧标题','E:/work/ocdir',1,2);",
        );
        drop(conn);
        let r = set_title_with_env(&env, "opencode", "oc-t", "OpenCode 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&oc_db).unwrap();
        let title: String = conn.query_row("SELECT title FROM session WHERE id='oc-t'", [], |row| row.get(0)).unwrap();
        drop(conn);
        assert_eq!(title, "OpenCode 原生标题");
        assert_eq!(find_item(&list_items(&env), "opencode", "oc-t")["title"], "OpenCode 原生标题");
        set_title_with_env(&env, "opencode", "oc-t", "").unwrap();
        let conn = Connection::open(&oc_db).unwrap();
        let title: String = conn.query_row("SELECT title FROM session WHERE id='oc-t'", [], |row| row.get(0)).unwrap();
        drop(conn);
        assert_eq!(title, "");
        assert_eq!(find_item(&list_items(&env), "opencode", "oc-t")["title"], "ocdir");

        // OpenCode 旧版 JSON：title 字段
        let oc_json = tmp.path.join(".local/share/opencode/storage/session/p1/oc-json.json");
        write_file(
            &oc_json,
            r#"{"id":"oc-json","title":"旧 JSON 标题","directory":"E:/work/ocjson","time":{"created":1767323045000,"updated":1767323100000}}"#,
        );
        let r = set_title_with_env(&env, "opencode", "oc-json", "OpenCode JSON 标题").unwrap();
        assert_eq!(r["native"], true);
        let v: Value = serde_json::from_str(&fs::read_to_string(&oc_json).unwrap()).unwrap();
        assert_eq!(v["title"], "OpenCode JSON 标题");
        assert_eq!(find_item(&list_items(&env), "opencode", "oc-json")["title"], "OpenCode JSON 标题");
        set_title_with_env(&env, "opencode", "oc-json", "").unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&oc_json).unwrap()).unwrap();
        assert!(v.get("title").is_none());
        assert_eq!(find_item(&list_items(&env), "opencode", "oc-json")["title"], "ocjson");

        // OpenClaw SQLite：session_nodes.label / session_windows.display_name
        let ow_db = tmp.path.join(".openclaw/agents/a2/agent/openclaw-agent.sqlite");
        let conn = sqlite_fixture(
            &ow_db,
            "CREATE TABLE session_windows (session_id TEXT, session_key TEXT, display_name TEXT, created_at INTEGER, updated_at INTEGER);\
             CREATE TABLE session_nodes (session_key TEXT, current_session_id TEXT, label TEXT, display_name TEXT, last_activity_at INTEGER);\
             CREATE TABLE transcript_events (session_id TEXT, seq INTEGER, event_json TEXT, event_zstd BLOB);\
             INSERT INTO session_windows VALUES ('ow-db','k1',NULL,1767323045000,1767323100000);\
             INSERT INTO session_nodes VALUES ('k1','ow-db','OpenClaw 旧标题',NULL,1767323100000);\
             INSERT INTO transcript_events VALUES ('ow-db',1,'{\"type\":\"session\",\"cwd\":\"E:/work/owdb\"}',NULL);",
        );
        drop(conn);
        let r = set_title_with_env(&env, "openclaw", "ow-db", "OpenClaw 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&ow_db).unwrap();
        let label: String = conn
            .query_row("SELECT label FROM session_nodes WHERE current_session_id='ow-db'", [], |row| row.get(0))
            .unwrap();
        drop(conn);
        assert_eq!(label, "OpenClaw 原生标题");
        assert_eq!(find_item(&list_items(&env), "openclaw", "ow-db")["title"], "OpenClaw 原生标题");
        set_title_with_env(&env, "openclaw", "ow-db", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "openclaw", "ow-db")["title"], "owdb");

        // Hermes SQLite：sessions.title
        let h_db = tmp.path.join(".hermes/state.db");
        let conn = sqlite_fixture(
            &h_db,
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT, cwd TEXT, started_at REAL);\
             INSERT INTO sessions (id,title,cwd,started_at) VALUES ('h-db','Hermes 旧标题','E:/work/hdb',1);",
        );
        drop(conn);
        let r = set_title_with_env(&env, "hermes", "h-db", "Hermes 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&h_db).unwrap();
        let title: String = conn.query_row("SELECT title FROM sessions WHERE id='h-db'", [], |row| row.get(0)).unwrap();
        drop(conn);
        assert_eq!(title, "Hermes 原生标题");
        assert_eq!(find_item(&list_items(&env), "hermes", "h-db")["title"], "Hermes 原生标题");
        set_title_with_env(&env, "hermes", "h-db", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "hermes", "h-db")["title"], "hdb");

        // MiniMax Code：local_runtime_sessions.title
        let mc_db = tmp.path.join(".minimax/v2/sqlite/runtime-state.sqlite");
        let conn = sqlite_fixture(
            &mc_db,
            "CREATE TABLE local_runtime_sessions (session_id TEXT, title TEXT, workspace_dir TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, visibility TEXT, archived INTEGER, parent_session_id TEXT, session_kind TEXT);\
             INSERT INTO local_runtime_sessions VALUES ('mc-t','MiniMax 旧标题','E:/work/mcdir',1,2,'visible',0,NULL,'interactive');",
        );
        drop(conn);
        let r = set_title_with_env(&env, "mcode", "mc-t", "MiniMax 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&mc_db).unwrap();
        let title: String = conn
            .query_row("SELECT title FROM local_runtime_sessions WHERE session_id='mc-t'", [], |row| row.get(0))
            .unwrap();
        drop(conn);
        assert_eq!(title, "MiniMax 原生标题");
        assert_eq!(find_item(&list_items(&env), "mcode", "mc-t")["title"], "MiniMax 原生标题");
        set_title_with_env(&env, "mcode", "mc-t", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "mcode", "mc-t")["title"], "mcdir");

        // ZCode：session.title
        let z_db = tmp.path.join(".zcode/cli/db/db.sqlite");
        let conn = sqlite_fixture(
            &z_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER, time_deleted INTEGER, parent_id TEXT, task_type TEXT);\
             INSERT INTO session VALUES ('zc-t','ZCode 旧标题','E:/work/zcdir',1,2,NULL,NULL,'interactive');",
        );
        drop(conn);
        let r = set_title_with_env(&env, "zcode", "zc-t", "ZCode 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&z_db).unwrap();
        let title: String = conn.query_row("SELECT title FROM session WHERE id='zc-t'", [], |row| row.get(0)).unwrap();
        drop(conn);
        assert_eq!(title, "ZCode 原生标题");
        assert_eq!(find_item(&list_items(&env), "zcode", "zc-t")["title"], "ZCode 原生标题");
        set_title_with_env(&env, "zcode", "zc-t", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "zcode", "zc-t")["title"], "zcdir");

        // 行不存在 / 表缺列：底层改写必须报错而不是静默成功
        let scanned = |tool: &'static str, sid: &str, path: PathBuf| Scanned {
            tool,
            sid: sid.to_string(),
            raw_title: String::new(),
            project_dir: None,
            created_at: 0,
            last_active_at: 0,
            resume_command: None,
            read_path: path,
            move_paths: Vec::new(),
        };
        let err = mcode::apply_title(&scanned("mcode", "missing", mc_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("local_runtime_sessions.title"), "err={err}");
        let err = zcode::apply_title(&scanned("zcode", "missing", z_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("session.title"), "err={err}");
        let err = hermes::apply_title(&scanned("hermes", "missing", h_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("sessions.title"), "err={err}");
        let err = opencode::apply_title(&scanned("opencode", "missing", oc_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("session.title"), "err={err}");
        let err = openclaw::apply_title(&scanned("openclaw", "missing", ow_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("session_nodes.label"), "err={err}");
        // 清除不存在的原生标题记录：不报错，保持默认标题
        assert!(zcode::apply_title(&scanned("zcode", "missing", z_db), None).is_ok());
    }

    #[test]
    fn backup_paths_respects_auto_backup_setting() {
        let base = std::env::temp_dir().join(format!(
            "nexum-agent-backup-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("session.jsonl");
        std::fs::write(&src, "hello").unwrap();
        let dir = base.join("bak");
        {
            let _g = crate::application::settings::backup_override(false);
            assert_eq!(backup_paths(&dir, "codex", "s1", std::slice::from_ref(&src)).unwrap(), None);
            assert!(!dir.exists(), "关闭备份后不应创建备份目录");
        }
        {
            let _g = crate::application::settings::backup_override(true);
            assert_eq!(
                backup_paths(&dir, "codex", "s1", std::slice::from_ref(&src)).unwrap(),
                Some(dir.to_string_lossy().to_string())
            );
            assert!(dir.join("manifest.json").is_file());
            assert!(dir.join("session.jsonl").is_file());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

}
