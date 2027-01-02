//! 跨平台迁移：把会话记录从任意已适配平台复制到「文件型存储」的目标平台。
//!
//! 口径（与产品确认）：
//! - **来源**：所有 supported 平台（WorkBuddy、3 个 CodeBuddy 平台、16 个 AI 工具），只读读取；
//! - **目标**：12 个以文件 / JSONL / JSON 存储的平台
//!   （WorkBuddy、Claude Code、Qoder CLI、Codex、Gemini CLI、GitHub Copilot CLI、Pi、Oh My Pi、
//!   Kimi Code、DeepSeek Harness、Antigravity、Grok Build）；其余平台的会话存在第三方 SQLite /
//!   扩展数据库里，直接写入有损坏风险，明确提示暂不支持；
//! - **迁移语义（move）**：选中的会话写入目标平台后，迁移成功的来源会话被移入来源平台回收站
//!   （可在来源平台回收站恢复），来源列表不再保留副本，避免同一段对话散落在多个平台；
//! - **字段映射**：会话级字段有对应的全部带走——标题、置顶（含置顶时间）、创建 / 最后活跃时间、
//!   工作目录、所属空间（迁入 WorkBuddy 写空间与目录关联；迁入其它文件型平台同步登记 Nexum
//!   空间定义并沿用来源空间名）、模型（来源暴露时有对应字段则写回）、对话正文与每条消息时间戳；
//!   无原生标题 / 置顶字段的平台由 Nexum 覆盖层承载，来源平台没有的字段不会伪造；
//! - **幂等**：`~/.nexum/cross-migrate.json` 记录「来源平台 + 来源会话 → 目标会话」，
//!   目标文件仍在时再次迁移会跳过，不重复写入；
//! - **备份**：受 `backupBeforeWrite` 开关控制；开启时只对会被改写的既有文件做备份
//!   （WorkBuddy 数据库、Codex `session_index.jsonl`）并写 `manifest.json`，新建的会话文件
//!   本身就是新增数据，不复制回备份目录；关闭时不创建备份目录，返回 `backup: null`。
//!
//! 目标平台写入的格式与 `agent_sessions` 的读取器逐字段对齐（单测用现有读取器回读校验）。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{TimeZone, Utc};
use rusqlite::types::Value as Sql;
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::agent_sessions::{self, AgentEnv};
use crate::auth;
use crate::db::{self, col_or_null, column_exists, table_exists};
use crate::dedup;
use crate::fsutil;
use crate::paths::Variant;
use crate::providers;
use crate::sessions;
use crate::settings;
use crate::spaces;
use crate::tool_sessions;
use crate::tool_spaces;

/// 支持作为迁移接收方的平台（文件 / JSONL / JSON 存储）。
const TARGETS: &[&str] = &[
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

/// 该平台是否支持作为迁移接收方。
pub fn supports_target(platform: &str) -> bool {
    TARGETS.contains(&platform)
}

fn platform_payload() -> Vec<Value> {
    providers::platforms_payload()["platforms"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn platform_name(id: &str) -> String {
    platform_payload()
        .into_iter()
        .find(|p| p["id"] == id)
        .and_then(|p| p["name"].as_str().map(str::to_string))
        .unwrap_or_else(|| id.to_string())
}

fn validate_source(source: &str) -> Result<(), String> {
    let ok = platform_payload().iter().any(|p| {
        p["id"] == source && p["supported"] == true && p["sessions"] == true
    });
    if ok {
        Ok(())
    } else {
        Err("不支持的会话来源".to_string())
    }
}

/// 跨平台迁移可用平台清单：来源（全部支持会话管理的平台）与能否作为目标。
pub fn targets_payload() -> Value {
    let list: Vec<Value> = platform_payload()
        .into_iter()
        .filter(|p| p["supported"] == true && p["sessions"] == true)
        .map(|p| {
            let id = p["id"].as_str().unwrap_or("");
            json!({
                "id": id,
                "name": p["name"],
                "canTarget": supports_target(id),
                "variants": p["variants"],
            })
        })
        .collect();
    json!({ "sources": list })
}

// ---------------------------------------------------------------------------
// 数据模型
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct SourceMeta {
    id: String,
    title: String,
    cwd: Option<String>,
    /// 来源空间 / 分组名（WorkBuddy 空间名；其它平台取 Nexum 空间定义名，再退回目录名）。
    space_name: Option<String>,
    created_at: i64,
    updated_at: i64,
    pinned: bool,
    /// 来源置顶时间（有则带到目标平台的 Nexum 覆盖层，保留置顶先后顺序）。
    pinned_at: Option<i64>,
    /// 来源暴露的模型标识（WorkBuddy `sessions.model` / 工具平台会话 `model`）；没有则为 None。
    model: Option<String>,
}

#[derive(Clone, Debug)]
struct Message {
    role: String,
    text: String,
    timestamp: i64,
}

#[derive(Clone, Debug)]
struct FullSession {
    title: String,
    cwd: Option<String>,
    /// 来源平台分组名（WorkBuddy 空间名 / 其它平台取 Nexum 空间名或工作目录名），
    /// 迁入 WorkBuddy 时用作空间名，迁入其它平台时登记为目标平台的空间名。
    space_name: Option<String>,
    /// 会话级创建时间（来源记录的时间，非首条消息时间）。
    created_at: i64,
    /// 会话级最后活跃时间（来源记录的时间，缺失时才用末条消息时间）。
    updated_at: i64,
    pinned: bool,
    pinned_at: Option<i64>,
    model: Option<String>,
    messages: Vec<Message>,
}

/// 一次目标写入的结果。
#[derive(Debug)]
struct Written {
    sid: String,
    paths: Vec<PathBuf>,
    /// 目标平台原生存储是否自带标题字段（否则标题进 Nexum 覆盖层）。
    title_native: bool,
    /// 目标侧归入 / 新建的空间标识（用于统计归组数量；无空间时不参与统计）。
    space_key: Option<String>,
}

// ---------------------------------------------------------------------------
// 迁移记录（幂等 / 已迁移标记）
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Link {
    source: String,
    source_id: String,
    target: String,
    target_id: String,
    target_paths: Vec<String>,
    at: i64,
}

#[derive(Default)]
struct Links {
    links: Vec<Link>,
}

fn links_file() -> PathBuf {
    crate::paths::home_dir()
        .join(".nexum")
        .join("cross-migrate.json")
}

fn load_links(path: &Path) -> Links {
    let Ok(text) = fs::read_to_string(path) else {
        return Links::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Links::default();
    };
    let mut links = Vec::new();
    for item in v["links"].as_array().cloned().unwrap_or_default() {
        let (Some(source), Some(source_id), Some(target), Some(target_id)) = (
            item["source"].as_str().map(str::to_string),
            item["sourceId"].as_str().map(str::to_string),
            item["target"].as_str().map(str::to_string),
            item["targetId"].as_str().map(str::to_string),
        ) else {
            continue;
        };
        links.push(Link {
            source,
            source_id,
            target,
            target_id,
            target_paths: item["targetPaths"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|p| p.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            at: item["at"].as_i64().unwrap_or(0),
        });
    }
    Links { links }
}

fn save_links(path: &Path, links: &Links) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let arr: Vec<Value> = links
        .links
        .iter()
        .map(|l| {
            json!({
                "source": l.source,
                "sourceId": l.source_id,
                "target": l.target,
                "targetId": l.target_id,
                "targetPaths": l.target_paths,
                "at": l.at,
            })
        })
        .collect();
    let text = serde_json::to_string_pretty(&json!({ "links": arr })).unwrap_or_default();
    fsutil::durable_write_str(path, &text).map_err(|e| format!("保存迁移记录失败：{e}"))
}

fn link_still_valid(link: &Link) -> bool {
    !link.target_paths.is_empty() && link.target_paths.iter().all(|p| Path::new(p).exists())
}

fn find_link<'a>(links: &'a Links, source: &str, source_id: &str, target: &str) -> Option<&'a Link> {
    links
        .links
        .iter()
        .find(|l| l.source == source && l.source_id == source_id && l.target == target)
}

// ---------------------------------------------------------------------------
// 基础辅助
// ---------------------------------------------------------------------------

fn workbuddy_variant(explicit: Option<&str>) -> Variant {
    match explicit.map(|s| s.trim().to_ascii_lowercase()) {
        Some(v) if v == "ai" => Variant::Ai,
        Some(v) if v == "cn" => Variant::Cn,
        _ => {
            if auth::current_uid(Variant::Cn).is_none() && auth::current_uid(Variant::Ai).is_some() {
                Variant::Ai
            } else {
                Variant::Cn
            }
        }
    }
}

fn iso(ms: i64) -> String {
    chrono::Utc
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_string())
}

/// 与 `agent_sessions::project_slug` 同口径：非 ASCII 字母数字一律替换为 `-`。
fn dir_slug(dir: &str) -> String {
    dir.trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// 与 dsh `projectKey` 完全同构的项目目录名：分隔符/盘符冒号折叠为单个 `-`，
/// 非安全字符转义成 `~XXXX`，首尾包 `--`，最长 251 字符。dsh 持久化层通过
/// `assertStoredIdentity` 由头部 cwd 计算规范路径，目录名不符的会话会被静默排除在
/// `list()` 索引外（工作区树下看不到）。
fn dsh_project_key(cwd: &str) -> String {
    let mut readable = String::new();
    let mut separator_run = false;
    for ch in cwd.chars() {
        if ch == '/' || ch == '\\' || ch == ':' {
            if !separator_run {
                readable.push('-');
            }
            separator_run = true;
        } else if ch != '~' && (ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')) {
            readable.push(ch);
            separator_run = false;
        } else {
            readable.push_str(&format!("~{:04X}", ch as u32));
            separator_run = false;
        }
    }
    let trimmed = readable.trim_start_matches('-');
    let base = if trimmed.is_empty() { "root" } else { trimmed };
    format!("--{}--", &base[..base.len().min(251)])
}

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let out = Sha256::digest(text.as_bytes());
    out.iter().map(|b| format!("{b:02x}")).collect()
}

fn basename(p: &str) -> Option<String> {
    let t = p.trim_end_matches(['/', '\\']);
    if t.is_empty() {
        return None;
    }
    t.rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn truncate_title(text: &str, max: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max {
        return collapsed;
    }
    let mut out: String = collapsed.chars().take(max).collect();
    out.push('…');
    out
}

fn msg_from_value(v: &Value) -> Option<Message> {
    let role = v.get("role").and_then(Value::as_str)?.trim().to_string();
    if role != "user" && role != "assistant" {
        return None;
    }
    let text = v.get("text").and_then(Value::as_str).unwrap_or("").to_string();
    if text.trim().is_empty() {
        return None;
    }
    let timestamp = v.get("timestamp").and_then(Value::as_i64).unwrap_or(0);
    Some(Message { role, text, timestamp })
}

/// 给消息补齐单调递增的毫秒时间戳（源缺时间时按 1 秒步进补）。
fn stamped_messages(session: &FullSession) -> Vec<Message> {
    let first_valid = session.messages.iter().find(|m| m.timestamp > 0).map(|m| m.timestamp);
    let base = if session.created_at > 0 {
        session.created_at
    } else {
        first_valid.unwrap_or_else(db::now_ms)
    };
    let mut prev = base.saturating_sub(1000);
    let mut out = Vec::with_capacity(session.messages.len());
    for m in &session.messages {
        let ts = if m.timestamp > 0 {
            m.timestamp.max(prev + 1)
        } else {
            prev + 1000
        };
        prev = ts;
        out.push(Message {
            role: m.role.clone(),
            text: m.text.clone(),
            timestamp: ts,
        });
    }
    out
}

fn title_for(session: &FullSession, msgs: &[Message]) -> String {
    let raw = session.title.trim();
    if !raw.is_empty() && raw != "未命名会话" {
        return raw.to_string();
    }
    msgs.iter()
        .find(|m| m.role == "user")
        .map(|m| truncate_title(&m.text, 60))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "未命名会话".to_string())
}

fn cwd_for(env: &AgentEnv, session: &FullSession) -> String {
    session
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| env.home.to_string_lossy().to_string())
}

fn single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ").trim().to_string()
}

// ---------------------------------------------------------------------------
// 来源：会话枚举
// ---------------------------------------------------------------------------

fn workbuddy_metas(db_path: &Path, projects_root: &Path, uid: &str) -> Result<Vec<SourceMeta>, String> {
    let conn = db::open_ro(db_path)?;
    if !table_exists(&conn, "sessions") {
        return Err("当前数据库没有会话表".to_string());
    }
    let body_ids = dedup::nonempty_body_ids(projects_root);
    let active = if column_exists(&conn, "sessions", "deleted_at") {
        "(deleted_at IS NULL OR deleted_at < 0)"
    } else {
        "1=1"
    };
    let local = if column_exists(&conn, "sessions", "transport") {
        " AND COALESCE(transport, '') <> 'cloud'"
    } else {
        ""
    };
    let title_expr = format!(
        "COALESCE(NULLIF(TRIM({}), ''), NULLIF(TRIM({}), ''), '未命名会话')",
        col_or_null(&conn, "sessions", "custom_title"),
        col_or_null(&conn, "sessions", "title")
    );
    let cwd_expr = col_or_null(&conn, "sessions", "cwd");
    let space_expr = col_or_null(&conn, "sessions", "space_id");
    let created_expr = format!("COALESCE({}, 0)", col_or_null(&conn, "sessions", "created_at"));
    let updated_expr = format!(
        "COALESCE({}, {}, {}, 0)",
        col_or_null(&conn, "sessions", "last_activity_at"),
        col_or_null(&conn, "sessions", "updated_at"),
        col_or_null(&conn, "sessions", "created_at"),
    );
    let pin_expr = format!("COALESCE({}, 0)", col_or_null(&conn, "sessions", "pin_order"));
    let model_expr = format!("COALESCE({}, '')", col_or_null(&conn, "sessions", "model"));

    let mut space_names: HashMap<String, String> = HashMap::new();
    if table_exists(&conn, "spaces") {
        let sql = "SELECT id, COALESCE(name, '') FROM spaces WHERE user_id = ?1";
        if let Ok(mut stmt) = conn.prepare(sql) {
            if let Ok(rows) = stmt.query_map([uid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for (id, name) in rows.flatten() {
                    space_names.insert(id, name);
                }
            }
        }
    }

    let sql = format!(
        "SELECT id, {title_expr}, {cwd_expr}, {space_expr}, {created_expr}, {updated_expr}, {pin_expr}, {model_expr} \
         FROM sessions WHERE user_id = ?1 AND {active}{local}"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("读取会话列表失败：{e}"))?;
    let rows = stmt
        .query_map([uid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })
        .map_err(|e| format!("读取会话列表失败：{e}"))?;

    let mut out: Vec<SourceMeta> = Vec::new();
    for row in rows.flatten() {
        let (id, title, cwd, space_id, created, updated, pin, model) = row;
        if !body_ids.contains(&id) {
            continue;
        }
        let space_name = space_id
            .as_deref()
            .and_then(|sid| space_names.get(sid).cloned())
            .filter(|s| !s.trim().is_empty());
        out.push(SourceMeta {
            id,
            title,
            cwd: cwd.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
            space_name,
            created_at: created.unwrap_or(0),
            updated_at: updated.unwrap_or(0),
            pinned: pin.unwrap_or(0) != 0,
            // WorkBuddy 的 sessions 表没有 pinnedAt 字段，置顶顺序由 pin_order 表示。
            pinned_at: None,
            model: model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
        });
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
    Ok(out)
}

fn parse_agent_metas(payload: &Value) -> Vec<SourceMeta> {
    let mut out = Vec::new();
    for s in payload["sessions"].as_array().cloned().unwrap_or_default() {
        if !s["deletedAt"].is_null() {
            continue;
        }
        let Some(sid) = s["sid"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let cwd = s["projectDir"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let title = s["title"].as_str().unwrap_or("").trim().to_string();
        out.push(SourceMeta {
            id: sid.to_string(),
            title: if title.is_empty() { "未命名会话".to_string() } else { title },
            space_name: cwd.as_deref().and_then(basename),
            cwd,
            created_at: s["createdAt"].as_i64().unwrap_or(0),
            updated_at: s["lastActiveAt"].as_i64().unwrap_or(0),
            pinned: s["pinned"].as_bool().unwrap_or(false),
            pinned_at: s["pinnedAt"].as_i64().filter(|t| *t > 0),
            model: None,
        });
    }
    out
}

fn parse_tool_metas(payload: &Value) -> Vec<SourceMeta> {
    let mut out = Vec::new();
    for s in payload["sessions"].as_array().cloned().unwrap_or_default() {
        if !s["deletedAt"].is_null() {
            continue;
        }
        let Some(id) = s["id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let cwd = s["workspace"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let title = s["title"]
            .as_str()
            .or_else(|| s["rawTitle"].as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        out.push(SourceMeta {
            id: id.to_string(),
            title: if title.is_empty() { "未命名会话".to_string() } else { title },
            space_name: cwd.as_deref().and_then(basename),
            cwd,
            created_at: s["createdAt"].as_i64().unwrap_or(0),
            updated_at: s["lastMessageAt"].as_i64().unwrap_or(0),
            pinned: s["pinned"].as_bool().unwrap_or(false),
            pinned_at: s["pinnedAt"].as_i64().filter(|t| *t > 0),
            model: s["model"]
                .as_str()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_string),
        });
    }
    out
}

/// 用 Nexum 空间定义里用户自定义的空间名覆盖来源分组名（agent / tool 平台的空间按目录归属）。
fn apply_space_names(metas: &mut [SourceMeta], spaces_path: &Path, platform: &str) {
    for m in metas.iter_mut() {
        let Some(cwd) = m.cwd.as_deref() else {
            continue;
        };
        if let Some(name) = tool_spaces::space_name_for_folder_at(spaces_path, platform, cwd) {
            m.space_name = Some(name);
        }
    }
}

/// 列出某来源平台的会话，返回 `(向量, WorkBuddy 实际使用的版本)`。
fn list_metas_with(
    env: &AgentEnv,
    source: &str,
    variant: Option<&str>,
    spaces_path: &Path,
) -> Result<(Vec<SourceMeta>, Option<String>), String> {
    if source == "workbuddy" {
        let v = workbuddy_variant(variant);
        let uid = auth::current_uid(v).ok_or_else(|| {
            format!(
                "尚未登录 WorkBuddy（{}），无法读取该平台的会话",
                if v == Variant::Ai { "国际版" } else { "国内版" }
            )
        })?;
        let db_path = db::workbuddy_db(v)?;
        let metas = workbuddy_metas(&db_path, &v.data_root().join("projects"), &uid)?;
        return Ok((metas, Some(v.as_str().to_string())));
    }
    if agent_sessions::is_agent_tool(source) {
        let payload = agent_sessions::list_scoped_with_env(env, Some(source));
        let mut metas = parse_agent_metas(&payload);
        apply_space_names(&mut metas, spaces_path, source);
        return Ok((metas, None));
    }
    let source_key = providers::session_source_of(source);
    let payload = tool_sessions::list(&source_key)?;
    let mut metas = parse_tool_metas(&payload);
    apply_space_names(&mut metas, spaces_path, source);
    Ok((metas, None))
}

fn tool_spaces_file() -> PathBuf {
    crate::accounts::store_dir().join("tool-spaces.json")
}

/// 列出某来源平台可迁移的会话（供前端预览勾选）。
///
/// `target` 给出时，`migrated` 只表示「已迁移到该目标平台且目标文件仍在」，
/// 这样切换目标平台后已迁移标记不会串台；未给出时按任意目标统计。
pub fn sessions_payload(
    source: &str,
    variant: Option<&str>,
    target: Option<&str>,
) -> Result<Value, String> {
    let source = source.trim();
    validate_source(source)?;
    let target = target.map(str::trim).filter(|t| !t.is_empty());
    let env = AgentEnv::real();
    let (metas, variant_used) = list_metas_with(&env, source, variant, &tool_spaces_file())?;
    let links = load_links(&links_file());
    let items: Vec<Value> = metas
        .iter()
        .map(|m| {
            let migrated = links
                .links
                .iter()
                .filter(|l| {
                    l.source == source
                        && l.source_id == m.id
                        && target.is_none_or(|t| l.target == t)
                })
                .any(link_still_valid);
            json!({
                "id": m.id,
                "title": m.title,
                "cwd": m.cwd,
                "spaceName": m.space_name,
                "createdAt": m.created_at,
                "updatedAt": m.updated_at,
                "pinned": m.pinned,
                "migrated": migrated,
            })
        })
        .collect();
    Ok(json!({
        "platform": source,
        "variant": variant_used,
        "sessions": items,
    }))
}

// ---------------------------------------------------------------------------
// 来源：读取整段对话
// ---------------------------------------------------------------------------

fn read_messages_with(
    env: &AgentEnv,
    source: &str,
    id: &str,
    variant: Option<&str>,
) -> Result<Vec<Message>, String> {
    if source == "workbuddy" {
        let v = workbuddy_variant(variant);
        let index = dedup::jsonl_index(&v.data_root().join("projects"));
        let Some(path) = index.get(id) else {
            return Err("没有找到本地会话正文，无法迁移".to_string());
        };
        let file = fs::File::open(path).map_err(|e| format!("读取会话正文失败：{e}"))?;
        let all = sessions::parse_transcript(std::io::BufReader::with_capacity(256 * 1024, file));
        return Ok(all.iter().filter_map(msg_from_value).collect());
    }
    let is_agent = agent_sessions::is_agent_tool(source);
    let tool_source = if is_agent {
        String::new()
    } else {
        providers::session_source_of(source)
    };
    let mut before: Option<usize> = None;
    let mut out: Vec<Message> = Vec::new();
    for _ in 0..1000 {
        let page = if is_agent {
            agent_sessions::transcript_with_env(env, source, id, before, Some(200))?
        } else {
            tool_sessions::transcript(&tool_source, id, before, Some(200))?
        };
        if page["found"].as_bool() == Some(false) && out.is_empty() {
            return Err("没有找到可迁移的会话正文".to_string());
        }
        let msgs = page["messages"].as_array().cloned().unwrap_or_default();
        let mut chunk: Vec<Message> = msgs.iter().filter_map(msg_from_value).collect();
        chunk.extend(out);
        out = chunk;
        if page["hasMore"].as_bool() != Some(true) {
            break;
        }
        let Some(cursor) = page["nextCursor"].as_u64() else {
            break;
        };
        let next = cursor as usize;
        if before.is_some_and(|b| next >= b) {
            break;
        }
        before = Some(next);
    }
    Ok(out)
}

fn read_full_with(
    env: &AgentEnv,
    source: &str,
    meta: &SourceMeta,
    variant: Option<&str>,
) -> Result<FullSession, String> {
    let messages = read_messages_with(env, source, &meta.id, variant)?;
    if messages.is_empty() {
        return Err("该会话没有可迁移的对话内容（可能是云端会话或正文已被清理）".to_string());
    }
    let first_ts = messages.iter().find(|m| m.timestamp > 0).map(|m| m.timestamp);
    let last_ts = messages.iter().rev().find(|m| m.timestamp > 0).map(|m| m.timestamp);
    let created_at = if meta.created_at > 0 {
        meta.created_at
    } else {
        first_ts.unwrap_or_else(db::now_ms)
    };
    let updated_at = meta.updated_at.max(last_ts.unwrap_or(0)).max(created_at);
    Ok(FullSession {
        title: meta.title.clone(),
        cwd: meta.cwd.clone(),
        space_name: meta.space_name.clone(),
        created_at,
        updated_at,
        pinned: meta.pinned,
        pinned_at: meta.pinned_at,
        model: meta.model.clone(),
        messages,
    })
}

/// 会话级创建 / 最后活跃时间：优先来源记录的会话时间，缺失时才回退到首末消息时间。
fn session_times(session: &FullSession, msgs: &[Message], now: i64) -> (i64, i64) {
    let first = msgs.first().map(|m| m.timestamp).filter(|t| *t > 0);
    let last = msgs.last().map(|m| m.timestamp).filter(|t| *t > 0);
    let created = if session.created_at > 0 {
        session.created_at
    } else {
        first.unwrap_or(now)
    };
    let updated = session.updated_at.max(last.unwrap_or(0)).max(created);
    (created, updated)
}

/// 目标空间名：优先来源分组 / 空间名，其次工作目录名，最后兜底「迁移空间」。
fn space_name_for(session: &FullSession, cwd: &str) -> String {
    session
        .space_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| basename(cwd))
        .unwrap_or_else(|| "迁移空间".to_string())
}

// ---------------------------------------------------------------------------
// 目标：文件写入辅助
// ---------------------------------------------------------------------------

fn write_lines(path: &Path, lines: &[Value]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目标目录失败：{e}"))?;
    }
    if path.exists() {
        return Err("目标位置已存在同名会话文件，已跳过写入".to_string());
    }
    let mut text = String::new();
    for line in lines {
        text.push_str(&serde_json::to_string(line).map_err(|e| format!("序列化会话失败：{e}"))?);
        text.push('\n');
    }
    fsutil::durable_write_str(path, &text).map_err(|e| format!("写入会话文件失败：{e}"))
}

fn write_json_file(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目标目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|e| format!("序列化会话失败：{e}"))?;
    fsutil::durable_write_str(path, &text).map_err(|e| format!("写入会话文件失败：{e}"))
}

// ---------------------------------------------------------------------------
// 目标：各 AI 工具原生格式写入
// ---------------------------------------------------------------------------

fn write_agent_target(
    env: &AgentEnv,
    target: &str,
    sid: &str,
    session: &FullSession,
) -> Result<Written, String> {
    let msgs = stamped_messages(session);
    let title = title_for(session, &msgs);
    let cwd = cwd_for(env, session);
    let (created, updated) = session_times(session, &msgs, db::now_ms());
    let model = session.model.as_deref();
    match target {
        "claude-code" => write_claude_like(&env.claude.join("projects"), sid, &title, &cwd, &msgs, model),
        "qoder-cli" => {
            let prefer_cn =
                !env.qoder.join("projects").exists() && env.qoder_cn.join("projects").exists();
            let root = if prefer_cn { env.qoder_cn.clone() } else { env.qoder.clone() };
            write_claude_like(&root.join("projects"), sid, &title, &cwd, &msgs, model)
        }
        "codex" => write_codex(env, sid, &title, &cwd, &msgs, created),
        "gemini-cli" => write_gemini(env, sid, &cwd, &msgs, created, updated),
        "copilot-cli" => write_copilot(env, sid, &title, &cwd, &msgs, created, updated),
        "pi" => write_pi(env, "pi", sid, &title, &cwd, &msgs, created),
        "omp" => write_pi(env, "omp", sid, &title, &cwd, &msgs, created),
        "kimi" => write_kimi(env, sid, &title, &cwd, &msgs, created, updated),
        "dsh" => write_dsh(env, sid, &cwd, &title, &msgs, created),
        "agy" => write_agy(env, sid, &msgs),
        "grokbuild" => write_grok(env, sid, &title, &cwd, &msgs, created, updated),
        other => Err(format!(
            "{} 暂不支持作为迁移接收方（其会话保存在数据库里，直接写入有损坏风险）",
            platform_name(other)
        )),
    }
}

/// Claude Code / Qoder CLI（同一套 JSONL 格式）。
fn write_claude_like(
    projects_root: &Path,
    sid: &str,
    title: &str,
    cwd: &str,
    msgs: &[Message],
    model: Option<&str>,
) -> Result<Written, String> {
    let dir = projects_root.join(dir_slug(cwd));
    let path = dir.join(format!("{sid}.jsonl"));
    let mut lines: Vec<Value> = Vec::with_capacity(msgs.len() + 1);
    lines.push(json!({ "type": "custom-title", "customTitle": title, "sessionId": sid }));
    let mut parent: Option<String> = None;
    for m in msgs {
        let uuid = uuid::Uuid::new_v4().to_string();
        let line = if m.role == "user" {
            json!({
                "type": "user",
                "sessionId": sid,
                "uuid": uuid,
                "parentUuid": parent,
                "cwd": cwd,
                "timestamp": iso(m.timestamp),
                "isSidechain": false,
                "message": { "role": "user", "content": m.text }
            })
        } else {
            json!({
                "type": "assistant",
                "sessionId": sid,
                "uuid": uuid,
                "parentUuid": parent,
                "cwd": cwd,
                "timestamp": iso(m.timestamp),
                "isSidechain": false,
                "message": {
                    "id": format!("msg_{uuid}"),
                    "type": "message",
                    "role": "assistant",
                    "model": model.unwrap_or("migrated"),
                    "content": [{ "type": "text", "text": m.text }],
                    "stop_reason": "end_turn",
                    "usage": { "input_tokens": 0, "output_tokens": 0 }
                }
            })
        };
        parent = Some(uuid);
        lines.push(line);
    }
    write_lines(&path, &lines)?;
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![path],
        title_native: true,
        space_key: None,
    })
}

fn append_codex_title(index: &Path, sid: &str, title: &str) -> Result<(), String> {
    if let Some(parent) = index.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 Codex 配置目录失败：{e}"))?;
    }
    let mut text = fs::read_to_string(index).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let line = json!({ "id": sid, "thread_name": title });
    text.push_str(&serde_json::to_string(&line).map_err(|e| format!("序列化索引失败：{e}"))?);
    text.push('\n');
    fsutil::durable_write_str(index, &text).map_err(|e| format!("写入 Codex 会话索引失败：{e}"))
}

fn write_codex(
    env: &AgentEnv,
    sid: &str,
    title: &str,
    cwd: &str,
    msgs: &[Message],
    created: i64,
) -> Result<Written, String> {
    let dt = chrono::Utc
        .timestamp_millis_opt(created)
        .single()
        .unwrap_or_else(|| chrono::Utc.timestamp_millis_opt(0).unwrap());
    let dir = env
        .codex
        .join("sessions")
        .join(dt.format("%Y").to_string())
        .join(dt.format("%m").to_string())
        .join(dt.format("%d").to_string());
    let path = dir.join(format!(
        "rollout-{}-{sid}.jsonl",
        dt.format("%Y-%m-%dT%H-%M-%S")
    ));
    let mut lines: Vec<Value> = Vec::with_capacity(msgs.len() + 1);
    lines.push(json!({
        "timestamp": iso(created),
        "type": "session_meta",
        "payload": {
            "id": sid,
            "timestamp": iso(created),
            "cwd": cwd,
            "originator": "codex_cli_rs",
            "cli_version": "0.0.0",
            "source": "cli"
        }
    }));
    for m in msgs {
        let (role, kind) = if m.role == "user" {
            ("user", "input_text")
        } else {
            ("assistant", "output_text")
        };
        lines.push(json!({
            "timestamp": iso(m.timestamp),
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": role,
                "content": [{ "type": kind, "text": m.text }]
            }
        }));
    }
    write_lines(&path, &lines)?;
    append_codex_title(&env.codex.join("session_index.jsonl"), sid, title)?;
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![path],
        title_native: true,
        space_key: None,
    })
}

fn write_gemini(
    env: &AgentEnv,
    sid: &str,
    cwd: &str,
    msgs: &[Message],
    created: i64,
    updated: i64,
) -> Result<Written, String> {
    let hash = sha256_hex(cwd);
    let proj = env.gemini.join("tmp").join(&hash);
    let dir = proj.join("chats");
    let path = dir.join(format!("session-{sid}.json"));
    if path.exists() {
        return Err("目标位置已存在同名会话文件，已跳过写入".to_string());
    }
    fs::create_dir_all(&dir).map_err(|e| format!("创建目标目录失败：{e}"))?;
    let root_file = proj.join(".project_root");
    if !root_file.exists() {
        let _ = fsutil::durable_write_str(&root_file, &format!("{cwd}\n"));
    }
    let messages: Vec<Value> = msgs
        .iter()
        .map(|m| {
            json!({
                "id": uuid::Uuid::new_v4().to_string(),
                "timestamp": iso(m.timestamp),
                "type": if m.role == "user" { "user" } else { "gemini" },
                "content": m.text,
            })
        })
        .collect();
    let doc = json!({
        "sessionId": sid,
        "projectHash": hash,
        "startTime": iso(created),
        "lastUpdated": iso(updated),
        "messages": messages,
    });
    write_json_file(&path, &doc)?;
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![path],
        title_native: false,
        space_key: None,
    })
}

fn write_copilot(
    env: &AgentEnv,
    sid: &str,
    title: &str,
    cwd: &str,
    msgs: &[Message],
    created: i64,
    updated: i64,
) -> Result<Written, String> {
    let dir = env.copilot.join("session-state").join(sid);
    if dir.exists() {
        return Err("目标位置已存在同名会话目录，已跳过写入".to_string());
    }
    fs::create_dir_all(&dir).map_err(|e| format!("创建目标目录失败：{e}"))?;
    let ws = format!(
        "id: {sid}\ncwd: {}\nname: {}\ncreated_at: {}\nupdated_at: {}\n",
        single_line(cwd),
        single_line(title),
        iso(created),
        iso(updated)
    );
    fsutil::durable_write_str(&dir.join("workspace.yaml"), &ws)
        .map_err(|e| format!("写入 workspace.yaml 失败：{e}"))?;
    let mut lines: Vec<Value> = Vec::with_capacity(msgs.len() + 1);
    lines.push(json!({
        "type": "session.start",
        "timestamp": iso(created),
        "data": { "sessionId": sid, "startTime": iso(created), "context": { "cwd": cwd } }
    }));
    for m in msgs {
        let ty = if m.role == "user" { "user.message" } else { "assistant.message" };
        lines.push(json!({
            "type": ty,
            "timestamp": iso(m.timestamp),
            "data": { "content": m.text }
        }));
    }
    let events = dir.join("events.jsonl");
    write_lines(&events, &lines)?;
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![dir],
        title_native: true,
        space_key: None,
    })
}

fn write_pi(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    title: &str,
    cwd: &str,
    msgs: &[Message],
    created: i64,
) -> Result<Written, String> {
    let base = if tool == "pi" { &env.pi } else { &env.omp };
    let dir = base.join("sessions").join(dir_slug(cwd));
    let path = dir.join(format!("{sid}.jsonl"));
    let mut lines: Vec<Value> = Vec::with_capacity(msgs.len() + 1);
    // 头部与 Pi / Oh My Pi 自身格式一致：标题写在 `session_info` 记录里（原生重命名同口径）。
    lines.push(json!({
        "type": "session",
        "id": sid,
        "cwd": cwd,
        "timestamp": iso(created),
        "version": 2,
    }));
    lines.push(json!({ "type": "session_info", "name": title }));
    let mut parent: Option<String> = None;
    for m in msgs {
        let eid = uuid::Uuid::new_v4().to_string();
        lines.push(json!({
            "type": "message",
            "id": eid,
            "parentId": parent,
            "timestamp": iso(m.timestamp),
            "message": {
                "role": m.role,
                "content": [{ "type": "text", "text": m.text }],
                "timestamp": iso(m.timestamp)
            }
        }));
        parent = Some(eid);
    }
    write_lines(&path, &lines)?;
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![path],
        title_native: true,
        space_key: None,
    })
}

fn write_kimi(
    env: &AgentEnv,
    sid: &str,
    title: &str,
    cwd: &str,
    msgs: &[Message],
    created: i64,
    updated: i64,
) -> Result<Written, String> {
    let dir = env.kimi.join("sessions").join(dir_slug(cwd)).join(sid);
    if dir.exists() {
        return Err("目标位置已存在同名会话目录，已跳过写入".to_string());
    }
    let last_user = msgs
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.text.clone())
        .unwrap_or_default();
    let state = json!({
        "title": title,
        "cwd": cwd,
        "createdAt": iso(created),
        "updatedAt": iso(updated),
        "lastPrompt": last_user,
    });
    write_json_file(&dir.join("state.json"), &state)?;
    let mut lines: Vec<Value> = Vec::with_capacity(msgs.len());
    for m in msgs {
        let ty = if m.role == "user" {
            "human.agent.message.appended"
        } else {
            "agent.message.appended"
        };
        lines.push(json!({
            "type": ty,
            "time": m.timestamp,
            "message": {
                "message": {
                    "role": m.role,
                    "content": [{ "type": "text", "text": m.text }]
                }
            }
        }));
    }
    let wire = dir.join("agents").join("main").join("wire.jsonl");
    write_lines(&wire, &lines)?;
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![dir],
        title_native: true,
        space_key: None,
    })
}

/// 追加一条 dsh v4 事件行（seq 从 0 连续递增，结构事件带 time=created）。
fn push_dsh_event(
    lines: &mut Vec<Value>,
    seq: &mut u64,
    created: i64,
    ty: &str,
    data: Value,
    surface_op: Option<&str>,
) {
    let mut rec = json!({ "type": ty, "seq": *seq, "time": created, "data": data });
    *seq += 1;
    if let Some(op) = surface_op {
        rec["surfaceOp"] = json!(op);
    }
    lines.push(rec);
}

/// 关闭当前打开的 step 与 turn（dsh v4 要求 turn/end 前 step 必须先 step/end）。
fn dsh_close_turn(
    lines: &mut Vec<Value>,
    seq: &mut u64,
    created: i64,
    turn: u64,
    step: u64,
    turn_open: &mut bool,
    step_open: &mut bool,
) {
    if *step_open {
        push_dsh_event(lines, seq, created, "step/end", json!({ "turn": turn, "step": step }), None);
        *step_open = false;
    }
    if *turn_open {
        // dsh 的 subagent / 状态投影直接读取 turn/end 的 data.reason.kind，缺失会抛
        // "Cannot read properties of undefined (reading 'kind')"；正常闭合用 completed。
        push_dsh_event(
            lines,
            seq,
            created,
            "turn/end",
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
            None,
        );
        *turn_open = false;
    }
}

fn write_dsh(
    env: &AgentEnv,
    sid: &str,
    cwd: &str,
    title: &str,
    msgs: &[Message],
    created: i64,
) -> Result<Written, String> {
    // DeepSeek Harness 现行后端（dsh-session-persistence-jsonl，compression = "zstd"）只认
    // 「session-<id>/session.v<N>.jsonl.zstd」压缩工件，目录名必须与头部 id 一致；
    // 明文 session.jsonl 会被判 encodingMismatch，导致 workspace 服务拒绝激活。
    // 这里按 dsh v4 原生格式写入：头部带 version / isSeeded / delegationDepth / agentPreset，
    // 消息 content 用 [{type:"text",text}] 数组，事件带 surfaceOp:"append"。
    let native_sid = format!("session-{sid}");
    let dir = env
        .dsh
        .join("sessions")
        .join(dsh_project_key(cwd))
        .join(&native_sid);
    if dir.exists() {
        return Err("目标位置已存在同名会话目录，已跳过写入".to_string());
    }
    let path = dir.join("session.v4.jsonl.zstd");
    let mut lines: Vec<Value> = Vec::with_capacity(msgs.len() + 1);
    lines.push(json!({
        "type": "session",
        "version": 4,
        "id": native_sid,
        "createdAt": created,
        "cwd": cwd,
        "isSeeded": false,
        "delegationDepth": 0,
        "agentPreset": "standard"
    }));
    // dsh v4 恢复解码要求 assistant/message 处于打开的 turn/step 生命周期内：
    // 每条用户消息开启新 turn + step 1，每条助手消息开启 turn 内新 step，
    // 切换/结束时按 step/end → turn/end 顺序闭合。
    let mut turn = 0u64;
    let mut step = 0u64;
    let mut seq = 0u64;
    let mut turn_open = false;
    let mut step_open = false;
    for m in msgs {
        let mid = uuid::Uuid::new_v4().to_string();
        if m.role == "user" {
            dsh_close_turn(&mut lines, &mut seq, created, turn, step, &mut turn_open, &mut step_open);
            turn += 1;
            step = 1;
            push_dsh_event(&mut lines, &mut seq, created, "turn/start", json!({ "turn": turn }), None);
            turn_open = true;
            push_dsh_event(&mut lines, &mut seq, created, "step/start", json!({ "turn": turn, "step": step }), None);
            step_open = true;
            push_dsh_event(
                &mut lines,
                &mut seq,
                m.timestamp,
                "user/message",
                json!({
                    "id": mid,
                    "role": "user",
                    "content": [{ "type": "text", "text": m.text }],
                    "source": { "kind": "user" }
                }),
                Some("append"),
            );
        } else {
            if !turn_open {
                turn += 1;
                step = 0;
                push_dsh_event(&mut lines, &mut seq, created, "turn/start", json!({ "turn": turn }), None);
                turn_open = true;
            }
            if step_open {
                push_dsh_event(&mut lines, &mut seq, created, "step/end", json!({ "turn": turn, "step": step }), None);
            }
            step += 1;
            push_dsh_event(&mut lines, &mut seq, created, "step/start", json!({ "turn": turn, "step": step }), None);
            step_open = true;
            push_dsh_event(
                &mut lines,
                &mut seq,
                m.timestamp,
                "assistant/message",
                json!({
                    "turn": turn,
                    "step": step,
                    "message": {
                        "id": mid,
                        "role": "assistant",
                        "content": [{ "type": "text", "text": m.text }],
                        // dsh 校验 assistant/message 必须有 producer-owned model source，
                        // provider/model 均为非空字符串；迁移无原始模型元数据，用稳定哨兵值。
                        "source": { "kind": "model", "provider": "nexum-migration", "model": "migrated" }
                    },
                    "stream": []
                }),
                Some("append"),
            );
        }
    }
    dsh_close_turn(&mut lines, &mut seq, created, turn, step, &mut turn_open, &mut step_open);
    // dsh web 侧栏标题由 foldSessionTitle 取最后一条 session/title 事件；
    // source.kind="user" 表示用户显式标题（pin），不会被自动标题生成覆盖。
    if !title.trim().is_empty() {
        push_dsh_event(
            &mut lines,
            &mut seq,
            created,
            "session/title",
            json!({
                "title": title.trim(),
                "messageSeqs": [],
                "source": { "kind": "user" }
            }),
            None,
        );
    }
    write_dsh_zstd(&path, &lines)?;
    if let Err(e) = register_dsh_workspace_session(env, &native_sid, cwd) {
        // 工件已写但工作区登记失败：dsh web 只按工作区 registry 列会话，不登记则
        // UI 里完全看不到。与标题/置顶覆盖层同等对待——清掉刚写的工件并报失败，
        // 避免来源已进回收站、目标却不可见的半截迁移。
        let _ = fs::remove_dir_all(&dir);
        return Err(format!("写入 dsh 工作区登记失败：{e}"));
    }
    Ok(Written {
        // scan_dsh 以头部 id 作为 sid，返回原生 id 供幂等记录与覆盖层后续操作。
        sid: native_sid,
        paths: vec![dir],
        title_native: false,
        space_key: None,
    })
}

/// 把迁移写入的 dsh 会话登记进 dsh 工作区注册表（`<dsh>/storages/workspace.json`）。
/// dsh web 的左侧会话列表按工作区组织，读取的是各工作区 `sessionIds`（再按启动时
/// 扫描到的会话头过滤），只写工件文件不会让会话出现在任何工作区里。归属口径与
/// dsh `resolveByPath` 一致：工作区默认环境的第一个 dir 资源（主目录）等于会话 cwd
/// （分隔符与大小写不敏感）；没有匹配工作区时新建「目录名」工作区 + 同目录环境，
/// 并前插到注册表顺序。registry 不存在或未初始化（`global.initialized != true`）时
/// 静默跳过——老版本 dsh / 从未启动过 web 的机器上没有该文件，dsh 首次启动会自行
/// bootstrap。注意：dsh web 运行期间持有的内存态可能在退出时回写覆盖本文件的修改，
/// 迁入前最好先退出 dsh；本函数不做文件锁，与 dsh 并发写以 dsh 最后回写为准。
fn register_dsh_workspace_session(env: &AgentEnv, sid: &str, cwd: &str) -> Result<(), String> {
    let path = env.dsh.join("storages").join("workspace.json");
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(());
    };
    let Ok(mut registry) = serde_json::from_str::<Value>(&text) else {
        return Ok(());
    };
    if registry.pointer("/global/initialized").and_then(Value::as_bool) != Some(true) {
        return Ok(());
    }
    let Some(tables) = registry.pointer_mut("/tables").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    // environments 整表取出操作（避免与 workspaces 同时可变借用），结束前放回 tables
    let mut environments = match tables.remove("environments") {
        Some(Value::Object(map)) => map,
        Some(other) => {
            tables.insert("environments".to_string(), other);
            return Ok(());
        }
        None => return Ok(()),
    };
    let Some(workspaces) = tables.get_mut("workspaces").and_then(Value::as_object_mut) else {
        tables.insert("environments".to_string(), Value::Object(std::mem::take(&mut environments)));
        return Ok(());
    };
    let norm = |s: &str| s.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let cwd_key = norm(cwd);
    // 先快照「环境 id → 主目录（第一个 dir 资源）」映射，避免闭包与后续可变写入冲突
    let mut env_dirs: HashMap<String, String> = HashMap::new();
    for (env_id, rec) in environments.iter() {
        let Some(res) = rec.get("resources").and_then(Value::as_array).and_then(|r| r.first())
        else {
            continue;
        };
        if res.get("kind").and_then(Value::as_str) != Some("dir") {
            continue;
        }
        if let Some(path) = res.get("path").and_then(Value::as_str) {
            env_dirs.insert(env_id.clone(), norm(path));
        }
    }
    let matched = workspaces
        .iter()
        .find(|(_, ws)| {
            ws.get("defaultEnvironmentId")
                .and_then(Value::as_str)
                .and_then(|env_id| env_dirs.get(env_id))
                .is_some_and(|d| *d == cwd_key)
        })
        .map(|(id, _)| id.clone());
    let created_workspace = matched.is_none();
    let ws_id = match matched {
        Some(id) => id,
        None => {
            let env_id = uuid::Uuid::new_v4().to_string();
            let id = uuid::Uuid::new_v4().to_string();
            let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            environments.insert(
                env_id.clone(),
                json!({
                    "resources": [{ "kind": "dir", "path": cwd }],
                    "createdAt": now,
                    "updatedAt": now
                }),
            );
            let title = cwd
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(cwd)
                .to_string();
            workspaces.insert(
                id.clone(),
                json!({
                    "title": title,
                    "defaultEnvironmentId": env_id,
                    "sessionIds": [],
                    "createdAt": now,
                    "updatedAt": now
                }),
            );
            id
        }
    };
    let Some(ws) = workspaces.get_mut(&ws_id) else {
        return Err("工作区登记后读取失败".to_string());
    };
    let Some(ids) = ws.get_mut("sessionIds").and_then(Value::as_array_mut) else {
        return Err("工作区 sessionIds 字段异常".to_string());
    };
    // 已登记则提到最前（与 dsh 追加会话的 prepend 顺序一致），否则前插
    ids.retain(|v| v.as_str() != Some(sid));
    ids.insert(0, json!(sid));
    if let Some(ws_obj) = ws.as_object_mut() {
        ws_obj.insert(
            "updatedAt".to_string(),
            json!(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        );
    }
    // workspaces 借用到此结束：放回 environments，再更新注册表顺序（新工作区前插）
    tables.insert("environments".to_string(), Value::Object(std::mem::take(&mut environments)));
    if created_workspace {
        if let Some(order) = registry
            .pointer_mut("/global/workspaceIds")
            .and_then(Value::as_array_mut)
        {
            order.insert(0, json!(ws_id));
        }
    }
    let text = serde_json::to_string_pretty(&registry)
        .map_err(|e| format!("序列化工作区注册表失败：{e}"))?;
    fsutil::durable_write_str(&path, &text).map_err(|e| format!("写回工作区注册表失败：{e}"))
}

/// 把 JSONL 行按 dsh 现行 compression="zstd" 物理编码写盘（临时文件 → fsync → rename）。
/// dsh 的 zstd 日志是「逐行独立帧」：首帧解压后必须恰好只有头部一行
/// （`assertZstdHeaderFrame`），且每个完整帧不能截断 JSONL 记录。因此逐行压缩并拼接，
/// 不能把整个多行文本压成单个帧——后者会被 dsh 判为损坏日志并静默跳过。
fn write_dsh_zstd(path: &Path, lines: &[Value]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目标目录失败：{e}"))?;
    }
    if path.exists() {
        return Err("目标位置已存在同名会话文件，已跳过写入".to_string());
    }
    let mut compressed = Vec::new();
    for line in lines {
        let mut text = serde_json::to_string(line).map_err(|e| format!("序列化会话失败：{e}"))?;
        text.push('\n');
        let frame = zstd::stream::encode_all(text.as_bytes(), 1)
            .map_err(|e| format!("压缩会话行失败：{e}"))?;
        compressed.extend_from_slice(&frame);
    }
    fsutil::durable_write_bytes(path, &compressed).map_err(|e| format!("写入会话文件失败：{e}"))
}

fn write_agy(env: &AgentEnv, sid: &str, msgs: &[Message]) -> Result<Written, String> {
    let Some(root) = env.agy_roots.first() else {
        return Err("未配置 Antigravity 会话目录".to_string());
    };
    let dir = root.join(sid);
    if dir.exists() {
        return Err("目标位置已存在同名会话目录，已跳过写入".to_string());
    }
    let path = dir
        .join(".system_generated")
        .join("logs")
        .join("transcript_full.jsonl");
    let lines: Vec<Value> = msgs
        .iter()
        .map(|m| {
            if m.role == "user" {
                json!({
                    "type": "USER_INPUT",
                    "content": format!("<USER_REQUEST>{}</USER_REQUEST>", m.text),
                    "created_at": iso(m.timestamp)
                })
            } else {
                json!({
                    "type": "PLANNER_RESPONSE",
                    "content": m.text,
                    "created_at": iso(m.timestamp)
                })
            }
        })
        .collect();
    write_lines(&path, &lines)?;
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![dir],
        title_native: false,
        space_key: None,
    })
}

fn write_grok(
    env: &AgentEnv,
    sid: &str,
    title: &str,
    cwd: &str,
    msgs: &[Message],
    created: i64,
    updated: i64,
) -> Result<Written, String> {
    let dir = env.grok.join("sessions").join(sid);
    if dir.exists() {
        return Err("目标位置已存在同名会话目录，已跳过写入".to_string());
    }
    let summary = json!({
        "info": { "id": sid, "cwd": cwd },
        "generated_title": title,
        "created_at": iso(created),
        "last_active_at": iso(updated),
        "updated_at": iso(updated),
        "session_summary": ""
    });
    write_json_file(&dir.join("summary.json"), &summary)?;
    let lines: Vec<Value> = msgs
        .iter()
        .map(|m| {
            json!({
                "type": m.role,
                "content": m.text,
                "timestamp": iso(m.timestamp)
            })
        })
        .collect();
    write_lines(&dir.join("chat_history.jsonl"), &lines)?;
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![dir],
        title_native: true,
        space_key: None,
    })
}

// ---------------------------------------------------------------------------
// 目标：WorkBuddy（数据库行 + 正文 JSONL + 空间归属）
// ---------------------------------------------------------------------------

fn push_col(conn: &Connection, cols: &mut Vec<(&'static str, Sql)>, name: &'static str, val: Sql) {
    if column_exists(conn, "sessions", name) {
        cols.push((name, val));
    }
}

#[allow(clippy::too_many_arguments)]
fn write_workbuddy_session(
    conn: &Connection,
    v: Variant,
    projects_root: &Path,
    uid: &str,
    sid: &str,
    session: &FullSession,
    with_groups: bool,
    now: i64,
) -> Result<Written, String> {
    let msgs = stamped_messages(session);
    let title = title_for(session, &msgs);
    let cwd = session
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| crate::paths::home_dir().to_string_lossy().to_string());
    let (created, updated) = session_times(session, &msgs, now);
    let bucket = projects_root.join(spaces::workbuddy_project_dir_name(&cwd));
    let path = bucket.join(format!("{sid}.jsonl"));
    if path.exists() {
        return Err("目标位置已存在同名会话文件，已跳过写入".to_string());
    }
    let lines: Vec<Value> = msgs
        .iter()
        .map(|m| {
            json!({
                "type": "message",
                "id": uuid::Uuid::new_v4().to_string(),
                "role": m.role,
                "content": m.text,
                "timestamp": m.timestamp
            })
        })
        .collect();
    write_lines(&path, &lines)?;

    let result = db::in_transaction(conn, || {
        let space_id = if with_groups {
            let space_name = space_name_for(session, &cwd);
            Some(spaces::ensure_space_for_folder(conn, uid, &space_name, &cwd, v, now)?)
        } else {
            None
        };
        let next_pin: i64 = if session.pinned && column_exists(conn, "sessions", "pin_order") {
            conn.query_row(
                "SELECT COALESCE(MAX(pin_order), 0) + 1 FROM sessions WHERE user_id = ?1 AND pin_order > 0",
                [uid],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(1)
        } else {
            0
        };
        let mut cols: Vec<(&'static str, Sql)> = Vec::new();
        push_col(conn, &mut cols, "id", Sql::Text(sid.to_string()));
        push_col(conn, &mut cols, "cwd", Sql::Text(cwd.clone()));
        push_col(conn, &mut cols, "user_id", Sql::Text(uid.to_string()));
        push_col(conn, &mut cols, "title", Sql::Text(title.clone()));
        push_col(conn, &mut cols, "custom_title", Sql::Null);
        push_col(conn, &mut cols, "created_at", Sql::Integer(created));
        push_col(conn, &mut cols, "updated_at", Sql::Integer(updated));
        push_col(conn, &mut cols, "last_activity_at", Sql::Integer(updated));
        push_col(conn, &mut cols, "transport", Sql::Text("local".to_string()));
        push_col(conn, &mut cols, "deleted_at", Sql::Null);
        push_col(conn, &mut cols, "is_playground", Sql::Integer(0));
        push_col(conn, &mut cols, "pin_order", Sql::Integer(next_pin));
        push_col(
            conn,
            &mut cols,
            "model",
            session
                .model
                .as_deref()
                .map(|m| Sql::Text(m.to_string()))
                .unwrap_or(Sql::Null),
        );
        if let Some(space_id) = &space_id {
            push_col(conn, &mut cols, "space_id", Sql::Text(space_id.clone()));
        }
        let names: Vec<&str> = cols.iter().map(|(c, _)| *c).collect();
        let holders = vec!["?"; names.len()].join(",");
        let vals: Vec<Sql> = cols.into_iter().map(|(_, v)| v).collect();
        conn.execute(
            &format!("INSERT INTO sessions ({}) VALUES ({holders})", names.join(",")),
            rusqlite::params_from_iter(vals),
        )
        .map_err(|e| format!("写入会话记录失败：{e}"))?;
        Ok(space_id)
    });
    let space_id = match result {
        Ok(space_id) => space_id,
        Err(e) => {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
    };
    Ok(Written {
        sid: sid.to_string(),
        paths: vec![path],
        title_native: true,
        space_key: space_id.map(|id| format!("workbuddy|{id}")),
    })
}

// ---------------------------------------------------------------------------
// 来源：可选「迁移后移入回收站」
// ---------------------------------------------------------------------------

fn trash_source(
    env: &AgentEnv,
    source: &str,
    variant: Option<&str>,
    ids: &[String],
) -> Result<(usize, usize), String> {
    fn counts(r: &Value) -> (usize, usize) {
        let changed = r["changed"].as_u64().unwrap_or(0) as usize;
        let failed = r["failed"]
            .as_array()
            .map(|a| a.len())
            .or_else(|| r["failed"].as_u64().map(|n| n as usize))
            .unwrap_or(0);
        (changed, failed)
    }
    if source == "workbuddy" {
        let v = workbuddy_variant(variant);
        let r = sessions::delete(v.as_str(), ids.to_vec(), false)?;
        return Ok(counts(&r));
    }
    if agent_sessions::is_agent_tool(source) {
        let keys: Vec<String> = ids.iter().map(|sid| format!("{source}|{sid}")).collect();
        let r = agent_sessions::delete_with_env(env, &keys, false)?;
        return Ok(counts(&r));
    }
    let source_key = providers::session_source_of(source);
    let r = tool_sessions::delete(&source_key, ids, false)?;
    Ok(counts(&r))
}

// ---------------------------------------------------------------------------
// 执行迁移
// ---------------------------------------------------------------------------

/// 迁移请求参数（迁移语义：写入成功的来源会话会移入来源平台回收站）。
#[derive(Clone, Debug)]
pub struct RunInput {
    pub source: String,
    pub target: String,
    pub ids: Vec<String>,
    /// WorkBuddy 作为来源时的版本（cn / ai）；其它来源忽略。
    pub source_variant: Option<String>,
    /// WorkBuddy 作为目标时的版本（cn / ai）；其它目标忽略。
    pub target_variant: Option<String>,
    /// 是否在目标平台按来源空间名 / 工作目录归入或新建空间（默认开启；Antigravity 无空间概念）。
    pub with_groups: bool,
}

fn run_core(
    input: RunInput,
    env: &AgentEnv,
    links_path: &Path,
    spaces_path: &Path,
    backup_base: &Path,
    backup_enabled: bool,
) -> Result<Value, String> {
    let source = input.source.trim().to_string();
    let target = input.target.trim().to_string();
    validate_source(&source)?;
    if !supports_target(&target) {
        return Err(format!(
            "{} 暂不支持作为迁移接收方（其会话保存在数据库里，直接写入有损坏风险）",
            platform_name(&target)
        ));
    }
    if source == target {
        return Err("来源平台与目标平台不能是同一个平台".to_string());
    }
    if input.ids.is_empty() {
        return Err("请先选择要迁移的会话".to_string());
    }

    let (all_metas, _variant_used) =
        list_metas_with(env, &source, input.source_variant.as_deref(), spaces_path)?;
    let wanted: HashSet<&str> = input.ids.iter().map(String::as_str).collect();
    let metas: Vec<SourceMeta> = all_metas
        .into_iter()
        .filter(|m| wanted.contains(m.id.as_str()))
        .collect();
    if metas.is_empty() {
        return Err("选中的会话已不存在，请刷新列表后重试".to_string());
    }

    // 目标为 WorkBuddy：需要当前登录账号与数据库
    let target_wb: Option<(Variant, String, PathBuf, PathBuf)> = if target == "workbuddy" {
        let v = workbuddy_variant(input.target_variant.as_deref());
        let uid = auth::current_uid(v).ok_or_else(|| {
            format!(
                "请先登录 WorkBuddy（{}）后再迁入",
                if v == Variant::Ai { "国际版" } else { "国内版" }
            )
        })?;
        let db_path = db::workbuddy_db(v)?;
        let projects = v.data_root().join("projects");
        Some((v, uid, db_path, projects))
    } else {
        None
    };
    let source_wb_variant: Option<Variant> =
        (source == "workbuddy").then(|| workbuddy_variant(input.source_variant.as_deref()));

    // 备份目录（受「操作前自动备份」开关控制）
    let backup_dir: Option<PathBuf> = if backup_enabled {
        let dir = backup_base.join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string());
        fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
        Some(dir)
    } else {
        None
    };

    // 会被改写的既有文件先备份：Codex 会话索引、WorkBuddy 数据库、Nexum 空间状态
    if let Some(dir) = &backup_dir {
        if target == "codex" {
            let index = env.codex.join("session_index.jsonl");
            if index.is_file() {
                let _ = fs::copy(&index, dir.join("codex-session_index.jsonl"));
            }
        }
        if let Some((_, _, db_path, _)) = &target_wb {
            let _ = db::backup_sqlite(db_path, dir, "workbuddy.db");
        }
        if let Some(v) = source_wb_variant {
            let same_db = target_wb
                .as_ref()
                .is_some_and(|(tv, ..)| *tv == v);
            if !same_db {
                let db_path = v.workbuddy_db();
                if db_path.is_file() {
                    let _ = db::backup_sqlite(&db_path, dir, "workbuddy-source.db");
                }
            }
        }
        if target != "workbuddy" && target != "agy" && spaces_path.is_file() {
            let _ = fs::copy(spaces_path, dir.join("tool-spaces.json"));
        }
    }

    let now = db::now_ms();
    let mut links = load_links(links_path);
    let mut migrated = 0usize;
    let mut skipped = 0usize;
    let mut failed: Vec<Value> = Vec::new();
    let mut created: Vec<Value> = Vec::new();
    let mut migrated_source_ids: Vec<String> = Vec::new();
    let mut groups_touched: HashSet<String> = HashSet::new();

    let wb_conn: Option<Connection> = match &target_wb {
        Some((_, _, db_path, _)) => Some(db::open_rw(db_path)?),
        None => None,
    };

    for meta in &metas {
        if let Some(link) = find_link(&links, &source, &meta.id, &target) {
            if link_still_valid(link) {
                skipped += 1;
                continue;
            }
        }
        let full = match read_full_with(env, &source, meta, input.source_variant.as_deref()) {
            Ok(f) => f,
            Err(e) => {
                failed.push(json!({ "title": meta.title, "error": e }));
                continue;
            }
        };
        let new_sid = uuid::Uuid::new_v4().to_string();
        let written = if let Some((v, uid, _, projects)) = &target_wb {
            match wb_conn.as_ref() {
                Some(conn) => write_workbuddy_session(
                    conn,
                    *v,
                    projects,
                    uid,
                    &new_sid,
                    &full,
                    input.with_groups,
                    now,
                ),
                None => Err("WorkBuddy 数据库未就绪".to_string()),
            }
        } else {
            // 目标平台空间登记（Antigravity 不保存工作目录，没有空间概念；关闭分组时跳过）
            let cwd = cwd_for(env, &full);
            let space_id = if target == "agy" || !input.with_groups {
                Ok(None)
            } else {
                tool_spaces::ensure_space_for_folder_at(
                    spaces_path,
                    &target,
                    &space_name_for(&full, &cwd),
                    &cwd,
                    now,
                )
                .map(Some)
            };
            match space_id {
                Ok(space_id) => match write_agent_target(env, &target, &new_sid, &full) {
                    Ok(mut w) => {
                        w.space_key = space_id.map(|id| format!("{target}|{id}"));
                        Ok(w)
                    }
                    Err(e) => Err(e),
                },
                Err(e) => Err(format!("登记目标平台空间失败：{e}")),
            }
        };
        match written {
            Ok(w) => {
                if let Some(key) = &w.space_key {
                    groups_touched.insert(key.clone());
                }
                let title = title_for(&full, &stamped_messages(&full));
                if agent_sessions::is_agent_tool(&target) && (!w.title_native || full.pinned) {
                    let mut patch = serde_json::Map::new();
                    if !w.title_native {
                        patch.insert("title".to_string(), json!(title));
                    }
                    if full.pinned {
                        patch.insert("pin".to_string(), json!(true));
                        if let Some(ts) = full.pinned_at {
                            patch.insert("pinnedAt".to_string(), json!(ts));
                        }
                    }
                    if !patch.is_empty() {
                        if let Err(e) = agent_sessions::update_with_env(
                            env,
                            &target,
                            &w.sid,
                            &Value::Object(patch),
                        ) {
                            // 标题 / 置顶覆盖层写不进去时不能报成功：清掉刚写入的目标文件，
                            // 避免「来源已进回收站、目标标题 / 置顶丢失」的半截迁移。
                            for p in &w.paths {
                                if p.is_dir() {
                                    let _ = fs::remove_dir_all(p);
                                } else {
                                    let _ = fs::remove_file(p);
                                }
                            }
                            if target == "codex" {
                                let _ = agent_sessions::remove_codex_title_index(
                                    &env.codex.join("session_index.jsonl"),
                                    &w.sid,
                                );
                            }
                            failed.push(json!({
                                "title": meta.title,
                                "error": format!("写入目标标题 / 置顶状态失败：{e}"),
                            }));
                            continue;
                        }
                    }
                }
                let target_paths: Vec<String> = w
                    .paths
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect();
                links
                    .links
                    .retain(|l| !(l.source == source && l.source_id == meta.id && l.target == target));
                links.links.push(Link {
                    source: source.clone(),
                    source_id: meta.id.clone(),
                    target: target.clone(),
                    target_id: w.sid.clone(),
                    target_paths,
                    at: now,
                });
                migrated += 1;
                migrated_source_ids.push(meta.id.clone());
                created.push(json!({
                    "sourceId": meta.id,
                    "targetId": w.sid,
                    "title": title,
                }));
            }
            Err(e) => failed.push(json!({ "title": meta.title, "error": e })),
        }
    }
    drop(wb_conn);
    save_links(links_path, &links)?;

    // 迁移语义：写入成功的来源会话一律移入来源平台回收站（之后可在来源平台回收站恢复）
    let mut source_trashed = 0usize;
    let mut trash_failed = 0usize;
    let mut trash_error: Option<String> = None;
    if !migrated_source_ids.is_empty() {
        match trash_source(env, &source, input.source_variant.as_deref(), &migrated_source_ids) {
            Ok((changed, failed_n)) => {
                source_trashed = changed;
                trash_failed = failed_n;
            }
            Err(e) => {
                trash_failed = migrated_source_ids.len();
                trash_error = Some(e);
            }
        }
    }

    if let Some(dir) = &backup_dir {
        let manifest = json!({
            "source": source,
            "target": target,
            "targetName": platform_name(&target),
            "selected": metas.len(),
            "migrated": migrated,
            "skipped": skipped,
            "sourceTrashed": source_trashed,
            "trashFailed": trash_failed,
            "trashError": trash_error,
            "withGroups": input.with_groups,
            "created": created,
            "failed": failed,
            "at": chrono::Local::now().to_rfc3339(),
        });
        let text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
        let _ = fsutil::durable_write_str(&dir.join("manifest.json"), &text);
    }

    let target_name = platform_name(&target);
    Ok(json!({
        "ok": failed.is_empty() && trash_failed == 0,
        "source": source,
        "target": target,
        "targetName": target_name,
        "migrated": migrated,
        "skipped": skipped,
        "failed": failed,
        "groups": groups_touched.len(),
        "sourceTrashed": source_trashed,
        "trashFailed": trash_failed,
        "trashError": trash_error,
        "backup": backup_dir.map(|p| p.to_string_lossy().to_string()),
        "created": created,
    }))
}

/// 执行跨平台迁移（迁移语义：写入目标平台后，来源会话移入来源平台回收站）。
pub fn run(input: RunInput) -> Result<Value, String> {
    let env = AgentEnv::real();
    let backup_base = settings::backups_dir().join("cross-migrate");
    let spaces_path = tool_spaces_file();
    run_core(
        input,
        &env,
        &links_file(),
        &spaces_path,
        &backup_base,
        settings::backup_enabled(),
    )
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Temp {
        path: PathBuf,
    }

    impl Temp {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "nexum-cross-migrate-{tag}-{}-{}-{n}",
                std::process::id(),
                db::now_ms()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    const SAMPLE_BASE: i64 = 1_767_225_600_000;

    fn sample(title: &str, cwd: &str, msgs: &[(&str, &str)]) -> FullSession {
        let base = SAMPLE_BASE;
        FullSession {
            title: title.to_string(),
            cwd: Some(cwd.to_string()),
            space_name: basename(cwd),
            created_at: base,
            // 会话级最后活跃时间晚于末条消息时间，用来验证时间字段真的来自会话元数据
            updated_at: base + msgs.len() as i64 * 1000 + 5000,
            pinned: false,
            pinned_at: None,
            model: Some("demo-model".to_string()),
            messages: msgs
                .iter()
                .enumerate()
                .map(|(i, (role, text))| Message {
                    role: role.to_string(),
                    text: text.to_string(),
                    timestamp: base + i as i64 * 1000,
                })
                .collect(),
        }
    }

    const WB_SCHEMA: &str = "
        CREATE TABLE spaces (
            id TEXT PRIMARY KEY,
            user_id TEXT NOT NULL,
            device_id TEXT NOT NULL,
            name TEXT NOT NULL,
            primary_folder_path TEXT,
            create_folder_path TEXT,
            pinned INTEGER NOT NULL DEFAULT 0,
            sort_order INTEGER,
            status TEXT NOT NULL DEFAULT 'active',
            transport TEXT NOT NULL DEFAULT 'local',
            deleted_at INTEGER NOT NULL DEFAULT -1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            source_kind TEXT
        );
        CREATE TABLE space_folders (
            space_id TEXT NOT NULL,
            path TEXT NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            type TEXT NOT NULL DEFAULT 'local',
            display_name TEXT,
            PRIMARY KEY (space_id, path)
        );
        CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            cwd TEXT NOT NULL,
            user_id TEXT NOT NULL,
            title TEXT,
            custom_title TEXT,
            model TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            last_activity_at INTEGER,
            deleted_at INTEGER,
            is_playground INTEGER NOT NULL DEFAULT 0,
            transport TEXT NOT NULL DEFAULT 'local',
            group_id TEXT,
            group_title TEXT,
            space_id TEXT,
            pin_order INTEGER NOT NULL DEFAULT 0
        );
    ";

    fn apply_overlay(env: &AgentEnv, target: &str, sid: &str, session: &FullSession, written: &Written) {
        if !written.title_native || session.pinned {
            let mut patch = serde_json::Map::new();
            if !written.title_native {
                patch.insert("title".to_string(), json!(session.title));
            }
            if session.pinned {
                patch.insert("pin".to_string(), json!(true));
                if let Some(ts) = session.pinned_at {
                    patch.insert("pinnedAt".to_string(), json!(ts));
                }
            }
            if !patch.is_empty() {
                agent_sessions::update_with_env(env, target, sid, &Value::Object(patch)).unwrap();
            }
        }
    }

    #[test]
    fn every_file_target_roundtrips_through_its_reader() {
        let targets = [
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
        for target in targets {
            let tmp = Temp::new(target);
            let env = AgentEnv::at(&tmp.path);
            let mut session = sample(
                "跨平台迁移测试",
                "E:/proj/migrate-demo",
                &[
                    ("user", "你好，帮我迁移"),
                    ("assistant", "已收到，开始迁移"),
                    ("user", "继续"),
                    ("assistant", "完成"),
                ],
            );
            session.pinned = true;
            session.pinned_at = Some(SAMPLE_BASE + 1234);
            let sid = format!("mig-{}", target.replace('-', ""));
            let written = write_agent_target(&env, target, &sid, &session)
                .unwrap_or_else(|e| panic!("{target} 写入失败：{e}"));
            // 部分目标会改写 sid（如 dsh 迁入后目录与头部 id 带 session- 前缀），后续查找一律用回写值
            let sid = written.sid.clone();
            apply_overlay(&env, target, &sid, &session, &written);
            assert!(
                written.paths.iter().any(|p| p.exists()),
                "{target} 写入路径不存在"
            );

            let listed = agent_sessions::list_scoped_with_env(&env, Some(target));
            let items = listed["sessions"].as_array().cloned().unwrap_or_default();
            let item = items
                .iter()
                .find(|s| s["sid"] == sid.as_str())
                .unwrap_or_else(|| panic!("{target} 列表里找不到刚写入的会话：{listed}"));
            assert_eq!(item["title"], "跨平台迁移测试", "{target} 标题");
            if target != "agy" {
                assert_eq!(item["projectDir"], "E:/proj/migrate-demo", "{target} 工作目录");
            }
            assert_eq!(item["pinned"], true, "{target} 置顶");
            assert_eq!(item["pinnedAt"], SAMPLE_BASE + 1234, "{target} 置顶时间");
            assert_eq!(item["createdAt"], SAMPLE_BASE, "{target} 创建时间");
            // 有会话级最后活跃时间字段的平台应写回来源 updated_at（4 条消息 → base + 9000），
            // 没有该字段的平台取末条消息时间（base + 3000）
            let expected_updated = if matches!(target, "gemini-cli" | "copilot-cli" | "kimi" | "grokbuild") {
                SAMPLE_BASE + 9000
            } else {
                SAMPLE_BASE + 3000
            };
            assert_eq!(item["lastActiveAt"], expected_updated, "{target} 最后活跃时间");

            // 来源暴露的模型标识写进有对应字段的原生格式（Claude / Qoder 助手消息的 model）
            if matches!(target, "claude-code" | "qoder-cli") {
                let raw = fs::read_to_string(&written.paths[0]).unwrap();
                assert!(raw.contains("\"model\":\"demo-model\""), "{target} 应写入来源模型：{raw}");
            }
            // Kimi state.json 的 lastPrompt 取最后一条用户消息
            if target == "kimi" {
                let state = fs::read_to_string(env.kimi.join("sessions").join(dir_slug("E:/proj/migrate-demo")).join(&sid).join("state.json")).unwrap();
                assert!(state.contains("\"lastPrompt\": \"继续\""), "Kimi lastPrompt 应为最后一条用户消息：{state}");
            }
            // DSH 必须写原生 v4 压缩工件：项目目录用 dsh projectKey（首尾 --）、带 session- 前缀、
            // 文件名 session.v4.jsonl.zstd、逐行独立 zstd 帧（首帧仅含头部一行）
            if target == "dsh" {
                let sdir = env.dsh.join("sessions").join(dsh_project_key("E:/proj/migrate-demo")).join(&sid);
                assert!(sid.starts_with("session-"), "dsh 迁入 sid 应为原生 id：{sid}");
                assert_eq!(
                    sdir.parent().unwrap().file_name().unwrap().to_str().unwrap(),
                    "--E-proj-migrate-demo--",
                    "dsh 项目目录名必须与 projectKey 同构"
                );
                let artifact = sdir.join("session.v4.jsonl.zstd");
                assert!(artifact.exists(), "dsh 应写入 session.v4.jsonl.zstd：{:?}", sdir);
                let raw = fs::read(&artifact).unwrap();
                let magic = [0x28, 0xb5, 0x2f, 0xfd];
                assert_eq!(&raw[..4], &magic, "dsh 工件应为 zstd 压缩");
                // 首帧解压后必须恰好只有头部一行（dsh assertZstdHeaderFrame）
                let second_frame = raw[4..]
                    .windows(4)
                    .position(|w| w == magic)
                    .map(|i| i + 4)
                    .unwrap_or(raw.len());
                let first_frame = String::from_utf8(
                    zstd::stream::decode_all(&raw[..second_frame]).unwrap()
                ).unwrap();
                assert_eq!(first_frame.lines().count(), 1, "dsh zstd 首帧必须恰好只有头部一行");
                let text = String::from_utf8(zstd::stream::decode_all(raw.as_slice()).unwrap()).unwrap();
                let mut lines = text.lines();
                let header: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
                for key in ["type", "version", "id", "createdAt", "isSeeded", "delegationDepth"] {
                    assert!(header.get(key).is_some(), "dsh 头部缺少必填字段 {key}：{header}");
                }
                assert_eq!(header["type"], "session");
                assert_eq!(header["version"], 4);
                assert_eq!(header["id"], sid, "dsh 头部 id 必须与目录名一致");
                assert_eq!(header["cwd"], "E:/proj/migrate-demo");
                let first: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
                assert_eq!(first["type"], "turn/start", "dsh v4 须先开启 turn");
                assert_eq!(first["seq"], 0, "dsh v4 事件行必须带从 0 开始递增的 seq");
                let mut user_checked = false;
                for (i, line) in text.lines().skip(1).enumerate() {
                    let rec: Value = serde_json::from_str(line).unwrap();
                    assert_eq!(rec["seq"], i as u64, "dsh v4 事件 seq 必须逐行连续递增");
                    if rec["type"] == "user/message" {
                        if !user_checked {
                            assert_eq!(rec["surfaceOp"], "append");
                            assert_eq!(rec["data"]["content"][0]["type"], "text");
                            assert_eq!(rec["data"]["source"]["kind"], "user");
                            user_checked = true;
                        }
                    } else if rec["type"] == "assistant/message" {
                        assert_eq!(rec["data"]["message"]["source"]["kind"], "model");
                        assert!(
                            rec["data"]["message"]["source"]["provider"]
                                .as_str()
                                .is_some_and(|s| !s.is_empty())
                                && rec["data"]["message"]["source"]["model"]
                                    .as_str()
                                    .is_some_and(|s| !s.is_empty()),
                            "dsh assistant/message 必须带非空 provider/model：{rec}"
                        );
                        assert!(rec["data"]["stream"].is_array(), "dsh assistant/message 必须带 stream 数组");
                    }
                }
                assert!(user_checked, "dsh 应包含 user/message");
                assert!(text.contains("\"type\":\"turn/end\""), "dsh 须闭合 turn");
                assert!(text.contains("\"reason\":{\"kind\":\"completed\"}"), "dsh turn/end 须带 reason.kind");
                assert!(text.contains("\"type\":\"step/end\""), "dsh 须闭合 step");
                let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
                assert_eq!(last["type"], "session/title", "dsh 须写 session/title 事件供 dsh web 显示标题");
                assert_eq!(last["data"]["title"], "跨平台迁移测试");
                assert_eq!(last["data"]["source"]["kind"], "user");
            }

            let tr = agent_sessions::transcript_with_env(&env, target, &sid, None, Some(50)).unwrap();
            assert_eq!(tr["totalMessages"], 4, "{target} 消息数：{tr}");
            let texts: Vec<String> = tr["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["text"].as_str().unwrap_or("").to_string())
                .collect();
            assert_eq!(
                texts,
                vec!["你好，帮我迁移", "已收到，开始迁移", "继续", "完成"],
                "{target} 正文"
            );
            let mut prev = 0i64;
            for m in tr["messages"].as_array().unwrap() {
                let ts = m["timestamp"].as_i64().unwrap_or(0);
                assert!(ts > prev, "{target} 时间戳应单调递增：{tr}");
                prev = ts;
            }
        }
    }

    #[test]
    fn dsh_migration_registers_session_into_workspace_registry() {
        // env.dsh = <home>/.dsh，registry 在 .dsh/storages 下
        let registry_path = |root: &Path| root.join(".dsh").join("storages").join("workspace.json");
        let workspace_registry = |root: &Path, body: Value| {
            let dir = root.join(".dsh").join("storages");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("workspace.json"),
                serde_json::to_string_pretty(&body).unwrap(),
            )
            .unwrap();
        };
        // main_dir：已有工作区的主目录；传与会话 cwd 一致的值测「匹配」场景
        let registry_body = |main_dir: &str| {
            json!({
                "unit": { "name": "workspace", "version": 3 },
                "global": {
                    "initialized": true,
                    "workspaceIds": ["11111111-1111-1111-1111-111111111111"],
                    "archivedSessionIds": [],
                    "pinnedSessionIds": []
                },
                "tables": {
                    "workspaces": {
                        "11111111-1111-1111-1111-111111111111": {
                            "title": "dsh-main",
                            "defaultEnvironmentId": "22222222-2222-2222-2222-222222222222",
                            "sessionIds": ["session-native-one"],
                            "createdAt": "2027-01-01T00:00:00.000Z",
                            "updatedAt": "2027-01-01T00:00:00.000Z"
                        }
                    },
                    "environments": {
                        "22222222-2222-2222-2222-222222222222": {
                            "resources": [{ "kind": "dir", "path": main_dir }],
                            "createdAt": "2027-01-01T00:00:00.000Z",
                            "updatedAt": "2027-01-01T00:00:00.000Z"
                        }
                    }
                }
            })
        };

        let migrate = |root: &Path| {
            let env = AgentEnv::at(root);
            let session = sample("注册工作区", "E:/proj/migrate-demo", &[("user", "你好")]);
            write_agent_target(&env, "dsh", "reg-1", &session).unwrap()
        };

        // 场景 1：registry 已有匹配 cwd 的工作区 → sessionIds 前插，不新建
        let tmp = Temp::new("dsh-reg-match");
        workspace_registry(&tmp.path, registry_body("E:/proj/migrate-demo"));
        let written = migrate(&tmp.path);
        let reg: Value =
            serde_json::from_str(&fs::read_to_string(registry_path(&tmp.path)).unwrap()).unwrap();
        let ws = &reg["tables"]["workspaces"]["11111111-1111-1111-1111-111111111111"];
        assert_eq!(
            ws["sessionIds"],
            json!([written.sid, "session-native-one"]),
            "匹配工作区应前插会话 id"
        );
        assert_eq!(reg["tables"]["workspaces"].as_object().unwrap().len(), 1, "不应新建工作区");
        assert_eq!(reg["global"]["workspaceIds"].as_array().unwrap().len(), 1);

        // 场景 2：无匹配 cwd → 新建「目录名」工作区 + 环境，前插注册表顺序
        let tmp = Temp::new("dsh-reg-new");
        workspace_registry(&tmp.path, registry_body("E:////proj////other"));
        let written = migrate(&tmp.path);
        let reg: Value =
            serde_json::from_str(&fs::read_to_string(registry_path(&tmp.path)).unwrap()).unwrap();
        let workspaces = reg["tables"]["workspaces"].as_object().unwrap();
        assert_eq!(workspaces.len(), 2, "应新建一个工作区");
        let new_id = reg["global"]["workspaceIds"][0].as_str().unwrap();
        let new_ws = &workspaces[new_id];
        assert_eq!(new_ws["title"], "migrate-demo", "新工作区标题取目录名");
        assert_eq!(
            new_ws["sessionIds"],
            json!([written.sid]),
            "新工作区应登记迁移会话"
        );
        let env_rec = &reg["tables"]["environments"][new_ws["defaultEnvironmentId"].as_str().unwrap()];
        assert_eq!(env_rec["resources"][0]["path"], "E:/proj/migrate-demo");
        // 既有工作区不受影响
        assert_eq!(
            workspaces["11111111-1111-1111-1111-111111111111"]["sessionIds"],
            json!(["session-native-one"])
        );

        // 场景 3：registry 不存在（dsh 从未启动过 web）→ 跳过登记，迁移照常成功
        let tmp = Temp::new("dsh-reg-absent");
        let written = migrate(&tmp.path);
        assert!(written.paths[0].exists(), "registry 缺失时工件应照常写入");
        assert!(!tmp.path.join(".dsh").join("storages").exists(), "不应凭空创建 registry");

        // 场景 4：registry 未初始化 → 同样跳过
        let tmp = Temp::new("dsh-reg-uninit");
        let mut body = registry_body("E:////proj////other");
        body["global"]["initialized"] = json!(false);
        workspace_registry(&tmp.path, body);
        migrate(&tmp.path);
        let reg: Value =
            serde_json::from_str(&fs::read_to_string(registry_path(&tmp.path)).unwrap()).unwrap();
        assert_eq!(reg["tables"]["workspaces"].as_object().unwrap().len(), 1, "未初始化不应改动");
    }

    #[test]
    fn workbuddy_target_inserts_row_body_and_space() {
        let tmp = Temp::new("wb-target");
        let db_path = tmp.path.join("workbuddy.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(WB_SCHEMA).unwrap();
        let projects = tmp.path.join("projects");
        let now = 1_767_225_699_000i64;

        let session = sample(
            "来自 Claude 的会话",
            "E:/work/wb-demo",
            &[("user", "问题"), ("assistant", "回答")],
        );
        let w = write_workbuddy_session(
            &conn,
            Variant::Cn,
            &projects,
            "u1",
            "sid-1",
            &session,
            true,
            now,
        )
        .unwrap();
        // 正文文件可被 WorkBuddy 正文解析器读回
        let body = fs::File::open(&w.paths[0]).unwrap();
        let msgs = sessions::parse_transcript(std::io::BufReader::new(body));
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["text"], "问题");
        assert_eq!(msgs[1]["text"], "回答");

        let (cwd, title, uid, space): (String, String, String, Option<String>) = conn
            .query_row(
                "SELECT cwd, COALESCE(NULLIF(TRIM(custom_title), ''), title), user_id, space_id \
                 FROM sessions WHERE id = 'sid-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(cwd, "E:/work/wb-demo");
        assert_eq!(title, "来自 Claude 的会话");
        assert_eq!(uid, "u1");
        let (created_at, updated_at, model): (i64, i64, Option<String>) = conn
            .query_row(
                "SELECT created_at, updated_at, model FROM sessions WHERE id = 'sid-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(created_at, SAMPLE_BASE, "创建时间应取来源会话级时间");
        assert_eq!(updated_at, SAMPLE_BASE + 7000, "最后活跃时间应取来源会话级时间");
        assert_eq!(model.as_deref(), Some("demo-model"), "模型应写回 sessions.model");
        let space = space.expect("应归入一个空间");
        let (name, folder): (String, String) = conn
            .query_row(
                "SELECT s.name, f.path FROM spaces s JOIN space_folders f ON f.space_id = s.id WHERE s.id = ?1",
                [&space],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(name, "wb-demo");
        assert_eq!(folder, "E:/work/wb-demo");

        // 同一目录的第二个会话复用同一个空间，不重复建
        let second = sample("第二个会话", "E:/work/wb-demo", &[("user", "再问")]);
        write_workbuddy_session(&conn, Variant::Cn, &projects, "u1", "sid-2", &second, true, now)
            .unwrap();
        let space2: String = conn
            .query_row("SELECT space_id FROM sessions WHERE id = 'sid-2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(space, space2);
        let space_count: i64 = conn.query_row("SELECT COUNT(*) FROM spaces", [], |r| r.get(0)).unwrap();
        assert_eq!(space_count, 1);

        // with_groups=false 时不建空间
        let third = sample("第三个会话", "E:/work/other", &[("user", "x")]);
        write_workbuddy_session(&conn, Variant::Cn, &projects, "u1", "sid-3", &third, false, now)
            .unwrap();
        let space3: Option<String> = conn
            .query_row("SELECT space_id FROM sessions WHERE id = 'sid-3'", [], |r| r.get(0))
            .unwrap();
        assert!(space3.is_none());

        // 同来源空间名的另一个目录 → 并入同一空间，两个目录都登记（不丢来源多目录分组）
        let mut fourth = sample("第四个会话", "E:/work/wb-extra", &[("user", "y")]);
        fourth.space_name = Some("wb-demo".to_string());
        write_workbuddy_session(&conn, Variant::Cn, &projects, "u1", "sid-4", &fourth, true, now)
            .unwrap();
        let space4: String = conn
            .query_row("SELECT space_id FROM sessions WHERE id = 'sid-4'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(space, space4);
        let space_count2: i64 = conn.query_row("SELECT COUNT(*) FROM spaces", [], |r| r.get(0)).unwrap();
        assert_eq!(space_count2, 1);
        let folder_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM space_folders WHERE space_id = ?1", [&space], |r| r.get(0))
            .unwrap();
        assert_eq!(folder_count, 2);

        // 来源侧枚举能列出并带上空间名
        let metas = workbuddy_metas(&db_path, &projects, "u1").unwrap();
        let meta = metas.iter().find(|m| m.id == "sid-1").expect("列不出 sid-1");
        assert_eq!(meta.title, "来自 Claude 的会话");
        assert_eq!(meta.cwd.as_deref(), Some("E:/work/wb-demo"));
        assert_eq!(meta.space_name.as_deref(), Some("wb-demo"));
        assert_eq!(meta.model.as_deref(), Some("demo-model"));
        assert_eq!(meta.created_at, SAMPLE_BASE);
        assert_eq!(meta.updated_at, SAMPLE_BASE + 7000);
    }

    #[test]
    fn run_core_moves_skips_duplicates_and_uses_source_space_names() {
        let tmp = Temp::new("run");
        let env = AgentEnv::at(&tmp.path);
        let links = tmp.path.join("links.json");
        let spaces = tmp.path.join("tool-spaces.json");
        let backups = tmp.path.join("backups");

        let mut source_session = sample(
            "源会话标题",
            "E:/work/demo",
            &[("user", "源问题"), ("assistant", "源回答")],
        );
        source_session.pinned = true;
        source_session.pinned_at = Some(SAMPLE_BASE + 500);
        let source_written =
            write_agent_target(&env, "claude-code", "src-1", &source_session).unwrap();
        apply_overlay(&env, "claude-code", "src-1", &source_session, &source_written);
        // 来源平台在 Nexum 空间定义里已有自定义空间名，迁移时应沿用为分组 / 目标空间名
        tool_spaces::ensure_space_for_folder_at(&spaces, "claude-code", "我的项目", "E:/work/demo", 1)
            .unwrap();

        let input = RunInput {
            source: "claude-code".to_string(),
            target: "codex".to_string(),
            ids: vec!["src-1".to_string()],
            source_variant: None,
            target_variant: None,
            with_groups: true,
        };
        let r = run_core(input.clone(), &env, &links, &spaces, &backups, true).unwrap();
        assert_eq!(r["migrated"], 1, "{r}");
        assert_eq!(r["skipped"], 0, "{r}");
        assert_eq!(r["failed"].as_array().unwrap().len(), 0, "{r}");
        assert_eq!(r["sourceTrashed"], 1, "{r}");
        assert_eq!(r["trashFailed"], 0, "{r}");
        assert_eq!(r["groups"], 1, "{r}");
        let backup_dir = r["backup"].as_str().expect("开启备份时应返回备份目录").to_string();
        assert!(Path::new(&backup_dir).join("manifest.json").is_file());
        assert!(Path::new(&backup_dir).join("tool-spaces.json").is_file());

        // 目标平台能列出且字段一致
        let codex_list = agent_sessions::list_scoped_with_env(&env, Some("codex"));
        let codex_items = codex_list["sessions"].as_array().cloned().unwrap_or_default();
        assert_eq!(codex_items.len(), 1, "{codex_list}");
        assert_eq!(codex_items[0]["title"], "源会话标题");
        assert_eq!(codex_items[0]["projectDir"], "E:/work/demo");
        assert_eq!(codex_items[0]["pinned"], true);
        assert_eq!(codex_items[0]["pinnedAt"], SAMPLE_BASE + 500);
        assert_eq!(codex_items[0]["createdAt"], SAMPLE_BASE);
        assert_eq!(codex_items[0]["lastActiveAt"], SAMPLE_BASE + 1000);
        let target_sid = codex_items[0]["sid"].as_str().unwrap().to_string();
        let tr = agent_sessions::transcript_with_env(&env, "codex", &target_sid, None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2, "{tr}");

        // 目标平台空间名沿用来源空间名
        assert_eq!(
            tool_spaces::space_name_for_folder_at(&spaces, "codex", "E:/work/demo").as_deref(),
            Some("我的项目")
        );

        // 迁移语义：来源会话已移入回收站，活跃列表不再保留副本（回收站里仍可恢复）
        let claude_list = agent_sessions::list_scoped_with_env(&env, Some("claude-code"));
        let claude_items = claude_list["sessions"].as_array().unwrap();
        assert_eq!(
            claude_items.iter().filter(|s| s["deletedAt"].is_null()).count(),
            0,
            "来源会话应已移入回收站：{claude_list}"
        );
        assert_eq!(claude_items.len(), 1, "回收站里应保留可恢复副本：{claude_list}");

        // 恢复来源后再次迁移：已有迁移记录且目标文件仍在 → 跳过，不新增目标会话
        agent_sessions::restore_with_env(&env, &["claude-code|src-1".to_string()]).unwrap();
        let again = run_core(input.clone(), &env, &links, &spaces, &backups, true).unwrap();
        assert_eq!(again["migrated"], 0, "{again}");
        assert_eq!(again["skipped"], 1, "{again}");
        assert_eq!(again["sourceTrashed"], 0, "{again}");
        let codex_again = agent_sessions::list_scoped_with_env(&env, Some("codex"));
        assert_eq!(codex_again["sessions"].as_array().unwrap().len(), 1);

        // 关闭备份：不创建备份目录、返回 backup = null
        let no_backup = run_core(
            RunInput {
                source: "claude-code".to_string(),
                target: "gemini-cli".to_string(),
                ids: vec!["src-1".to_string()],
                ..input.clone()
            },
            &env,
            &links,
            &spaces,
            &backups,
            false,
        )
        .unwrap();
        assert!(no_backup["backup"].is_null(), "{no_backup}");
        assert_eq!(no_backup["migrated"], 1, "{no_backup}");
        assert_eq!(no_backup["sourceTrashed"], 1, "{no_backup}");
        // 标题进覆盖层，列表显示原题名
        let gemini = agent_sessions::list_scoped_with_env(&env, Some("gemini-cli"));
        assert_eq!(gemini["sessions"][0]["title"], "源会话标题");
        let claude_after = agent_sessions::list_scoped_with_env(&env, Some("claude-code"));
        let claude_items = claude_after["sessions"].as_array().unwrap();
        assert_eq!(
            claude_items.iter().filter(|s| s["deletedAt"].is_null()).count(),
            0,
            "来源会话应再次进入回收站：{claude_after}"
        );
        assert_eq!(claude_items.len(), 1, "回收站里仍保留一份来源会话：{claude_after}");
    }

    #[test]
    fn rejects_non_target_and_same_platform() {
        let tmp = Temp::new("reject");
        let env = AgentEnv::at(&tmp.path);
        let links = tmp.path.join("links.json");
        let spaces = tmp.path.join("tool-spaces.json");
        let backups = tmp.path.join("backups");
        let base = RunInput {
            source: "claude-code".to_string(),
            target: "opencode".to_string(),
            ids: vec!["x".to_string()],
            source_variant: None,
            target_variant: None,
            with_groups: true,
        };
        let err = run_core(base.clone(), &env, &links, &spaces, &backups, false).unwrap_err();
        assert!(err.contains("暂不支持作为迁移接收方"), "{err}");
        let err = run_core(
            RunInput {
                target: "claude-code".to_string(),
                ..base
            },
            &env,
            &links,
            &spaces,
            &backups,
            false,
        )
        .unwrap_err();
        assert!(err.contains("不能是同一个平台"), "{err}");
        // 文件型目标里未支持的平台明确拒绝
        let err = write_agent_target(&env, "opencode", "sid", &sample("t", "E:/p", &[("user", "x")])).unwrap_err();
        assert!(err.contains("暂不支持作为迁移接收方"), "{err}");
    }

    #[test]
    fn target_support_matrix_is_explicit() {
        for id in [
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
        ] {
            assert!(supports_target(id), "{id} 应支持作为迁入目标");
        }
        for id in ["opencode", "openclaw", "hermes", "mcode", "zcode", "codebuddy-ide", "codebuddy-cli", "vscode-codebuddy", "cursor"] {
            assert!(!supports_target(id), "{id} 不应声明为迁入目标");
        }
    }
}
