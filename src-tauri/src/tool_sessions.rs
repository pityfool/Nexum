//! 其它工具平台（VS Code CodeBuddy 扩展 / CodeBuddy CLI / CodeBuddy IDE）的会话管理。
//!
//! 数据布局：
//! - VS Code 插件与 CodeBuddy IDE：`%LOCALAPPDATA%\CodeBuddyExtension\Data\<uid>\<VSCode|CodeBuddyIDE>\<ns>\history\<wsHash>\...`
//!   - 列表：`<wsHash>/index.json` 的 `conversations`（id / name / type / createdAt / lastMessageAt）
//!   - 扩展自己的会话目录：`<uid>/<VSCode|CodeBuddyIDE>/codebuddy.db` 的 `conversations` 表
//!     （`custom_title` 重命名、`pinned` 置顶、`deleted_at` 软删、`revision` 乐观锁、`updated_by` 写入方）
//!   - 版本号：`catalog_metadata.head_revision`（每次写入前 `+1`，`conversations.revision` 写同一值）
//!   - 消息数：`<wsHash>/<convId>/index.json` 的 `messages`（跳过 `tool` 角色）
//!   - 正文：`<wsHash>/<convId>/messages/<msgId>.json`（`message` 为字符串化 JSON，`extra.isHelperMessage` 过滤辅助消息）
//! - CodeBuddy CLI：`~/.codebuddy/projects/<编码 cwd>/<sessionId>.jsonl`（`type == "message"` 行，只读）
//!
//! 写入策略：与扩展自身的 catalog 命令保持一致（先递增 `head_revision`、按旧 `revision` 做条件更新、
//! 写 `updated_by`）；旧版只在历史索引里出现的会话在首次写入时按扩展导入格式补一条目录记录。
//! 列表按置顶优先、最近消息时间倒序。

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose, Engine as _};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::db;
use crate::paths;
use crate::sessions::{
    clean_user_text, content_text, parse_transcript, strip_blocks, TRANSCRIPT_MAX_CHARS,
    TRANSCRIPT_MAX_MESSAGES,
};

pub const SOURCE_VSCODE_EXT: &str = "vscode-ext";
pub const SOURCE_CODEBUDDY_IDE: &str = "codebuddy-ide";
pub const SOURCE_CODEBUDDY_CLI: &str = "codebuddy-cli";

fn source_label(source: &str) -> &'static str {
    match source {
        SOURCE_VSCODE_EXT => "VS Code CodeBuddy 插件",
        SOURCE_CODEBUDDY_IDE => "CodeBuddy IDE",
        SOURCE_CODEBUDDY_CLI => "CodeBuddy CLI",
        _ => "工具会话",
    }
}

/// 扩展数据根：Windows `%LOCALAPPDATA%\CodeBuddyExtension\Data`，
/// macOS `~/Library/Application Support/CodeBuddyExtension/Data`，Linux `~/.local/share/CodeBuddyExtension/Data`。
fn ext_data_root() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("CodeBuddyExtension").join("Data"))
}

fn cli_projects_root() -> PathBuf {
    paths::home_dir().join(".codebuddy").join("projects")
}

fn ext_segment(source: &str) -> Option<&'static str> {
    match source {
        SOURCE_VSCODE_EXT => Some("VSCode"),
        SOURCE_CODEBUDDY_IDE => Some("CodeBuddyIDE"),
        _ => None,
    }
}

fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 取路径最后一段作为展示名（避免界面暴露完整路径）。
fn last_segment(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if last.is_empty() {
        trimmed.to_string()
    } else {
        last.to_string()
    }
}

/// 统一时间戳：兼容毫秒整数、数字字符串与 ISO 8601 字符串。
fn parse_ts(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => {
            let t = s.trim();
            if let Ok(n) = t.parse::<i64>() {
                n
            } else {
                chrono::DateTime::parse_from_rfc3339(t)
                    .map(|d| d.timestamp_millis())
                    .unwrap_or(0)
            }
        }
        _ => 0,
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// 账号（uid）展示名：`default` 是扩展未登录时的默认命名空间。
fn uid_label(uid: &str) -> String {
    if uid.eq_ignore_ascii_case("default") {
        "默认（未登录）".to_string()
    } else if uid.eq_ignore_ascii_case("Public") {
        "公共".to_string()
    } else {
        uid.to_string()
    }
}

/// 扩展的命名空间有时是 base64 编码的工作区路径（如 `default` 账号）。
fn decode_ns_workspace(ns: &str) -> Option<String> {
    if ns.is_empty() || ns.len() > 512 {
        return None;
    }
    let bytes = general_purpose::STANDARD
        .decode(ns)
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(ns))
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let text = text.trim().to_string();
    let looks_like_path = !text.is_empty()
        && text.len() < 400
        && !text.chars().any(|c| c.is_control())
        && (text.contains('/') || text.contains('\\') || text.contains(':'));
    looks_like_path.then_some(text)
}

/// 从扩展用户消息里提取 `Workspace Folder:` 提示（工作区路径缺失时兜底）。
fn extract_workspace_hint(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("Workspace Folder:") {
            let p = rest.trim();
            if !p.is_empty() {
                return Some(p.to_string());
            }
        }
    }
    None
}

/// 清洗扩展用户消息：去掉客户端注入的上下文块，优先取 `<user_query>` 里的真实提问。
fn clean_ext_user_text(raw: &str) -> String {
    let mut s = raw.to_string();
    for (open, close) in [
        ("<user_info>", "</user_info>"),
        ("<project_context>", "</project_context>"),
        ("<additional_data>", "</additional_data>"),
        ("<cb_summary>", "</cb_summary>"),
        (
            "<conversation_history_summary>",
            "</conversation_history_summary>",
        ),
        ("<previous_tool_call>", "</previous_tool_call>"),
        (
            "<previous_assistant_message>",
            "</previous_assistant_message>",
        ),
        ("<previous_user_message>", "</previous_user_message>"),
    ] {
        s = strip_blocks(&s, open, close);
    }
    clean_user_text(&s).trim().to_string()
}

/// 扩展 `codebuddy.db` 中一条会话的目录元数据。
#[derive(Clone)]
struct ExtDbMeta {
    workspace: Option<String>,
    #[allow(dead_code)]
    display_name: Option<String>,
    title: Option<String>,
    custom_title: Option<String>,
    pinned: bool,
    pinned_at: Option<i64>,
    deleted_at: Option<i64>,
    archived_at: Option<i64>,
    revision: i64,
}

/// 读取扩展 `codebuddy.db` 的会话元数据：`convId -> ExtDbMeta`。
/// 只读打开；数据库不存在 / 被占用 / 结构不同时静默返回空表。
fn load_ext_db_meta(db: &Path) -> HashMap<String, ExtDbMeta> {
    let mut out = HashMap::new();
    if !db.is_file() {
        return out;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db, flags) else {
        return out;
    };
    let full = conn.prepare(
        "SELECT id, workspace, workspace_display_name, title, custom_title, pinned, pinned_at, \
         deleted_at, archived_at, revision FROM conversations",
    );
    if let Ok(mut stmt) = full {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                ExtDbMeta {
                    workspace: r.get::<_, Option<String>>(1)?,
                    display_name: r.get::<_, Option<String>>(2)?,
                    title: r.get::<_, Option<String>>(3)?,
                    custom_title: r.get::<_, Option<String>>(4)?,
                    pinned: r.get::<_, i64>(5)? != 0,
                    pinned_at: r.get::<_, Option<i64>>(6)?,
                    deleted_at: r.get::<_, Option<i64>>(7)?,
                    archived_at: r.get::<_, Option<i64>>(8)?,
                    revision: r.get::<_, i64>(9)?,
                },
            ))
        }) {
            for (id, meta) in rows.flatten() {
                out.insert(id, meta);
            }
        }
        return out;
    }
    // 旧版本数据库可能没有这些列，退回最小字段
    if let Ok(mut stmt) = conn.prepare("SELECT id, workspace FROM conversations") {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        }) {
            for (id, workspace) in rows.flatten() {
                out.insert(
                    id,
                    ExtDbMeta {
                        workspace,
                        display_name: None,
                        title: None,
                        custom_title: None,
                        pinned: false,
                        pinned_at: None,
                        deleted_at: None,
                        archived_at: None,
                        revision: 0,
                    },
                );
            }
        }
    }
    out
}

/// 扩展单条消息文件解析结果。
struct ExtMessage {
    role: String,
    text: String,
    timestamp: i64,
    helper: bool,
}

/// 解析 `messages/<id>.json`：外层 JSON 的 `message` 是字符串化 JSON，需要二次解析。
fn read_ext_message(conv_dir: &Path, msg_id: &str) -> Option<ExtMessage> {
    let path = conv_dir.join("messages").join(format!("{msg_id}.json"));
    let outer = read_json(&path)?;
    let extra = match outer.get("extra") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok(),
        Some(v @ Value::Object(_)) => Some(v.clone()),
        _ => None,
    };
    let helper = extra
        .as_ref()
        .and_then(|e| e.get("isHelperMessage"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let outer_role = outer
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let inner = match outer.get("message") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok()?,
        Some(v @ Value::Object(_)) => v.clone(),
        _ => return None,
    };
    let role = inner
        .get("role")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or(outer_role);
    let text = match inner.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => {
            let mut parts: Vec<String> = Vec::new();
            for b in blocks {
                let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match ty {
                    "text" | "input_text" | "output_text" => {
                        if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                            if !t.trim().is_empty() {
                                parts.push(t.to_string());
                            }
                        }
                    }
                    "image" | "input_image" => parts.push("[图片]".to_string()),
                    // reasoning / tool-call / tool-result 等不进入只读对话视图
                    _ => {}
                }
            }
            parts.join("\n\n")
        }
        _ => String::new(),
    };
    Some(ExtMessage {
        role,
        text,
        timestamp: parse_ts(outer.get("createdAt")),
        helper,
    })
}

/// 会话 `index.json` 摘要：`(消息条数, 首条用户消息 id)`。
fn read_conv_index(conv_dir: &Path) -> (usize, Option<String>) {
    let Some(index) = read_json(&conv_dir.join("index.json")) else {
        return (0, None);
    };
    let Some(msgs) = index.get("messages").and_then(|v| v.as_array()) else {
        return (0, None);
    };
    let mut count = 0usize;
    let mut first_user: Option<String> = None;
    for m in msgs {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("");
        if role == "user" || role == "assistant" {
            count += 1;
        }
        if role == "user" && first_user.is_none() {
            if let Some(id) = m.get("id").and_then(|v| v.as_str()) {
                if !id.is_empty() {
                    first_user = Some(id.to_string());
                }
            }
        }
    }
    (count, first_user)
}

fn composite_key(source: &str, uid: &str, ns: &str, ws: &str, conv_id: &str) -> String {
    format!("{source}|{uid}|{ns}|{ws}|{conv_id}")
}

fn list_ext(source: &str) -> Result<Value, String> {
    let Some(root) = ext_data_root() else {
        return Ok(json!({
            "source": source,
            "sourceLabel": source_label(source),
            "found": false,
            "root": null,
            "total": 0,
            "sessions": [],
        }));
    };
    list_ext_at(source, &root)
}

fn list_ext_at(source: &str, root: &Path) -> Result<Value, String> {
    let segment = ext_segment(source).unwrap_or("VSCode");
    let mut sessions: Vec<Value> = Vec::new();
    let mut total_convs = 0usize;

    if root.is_dir() {
        let mut uid_dirs: Vec<PathBuf> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        uid_dirs.sort();
        for uid_dir in uid_dirs {
            let uid = uid_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if uid.is_empty() || uid.eq_ignore_ascii_case("Public") {
                continue;
            }
            let seg_dir = uid_dir.join(segment);
            if !seg_dir.is_dir() {
                continue;
            }
            let db_meta = load_ext_db_meta(&seg_dir.join("codebuddy.db"));
            let mut ns_dirs: Vec<PathBuf> = std::fs::read_dir(&seg_dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            ns_dirs.sort();
            for ns_dir in ns_dirs {
                let ns = ns_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let history = ns_dir.join("history");
                if !history.is_dir() {
                    continue;
                }
                let ns_workspace = decode_ns_workspace(&ns);
                let mut ws_dirs: Vec<PathBuf> = std::fs::read_dir(&history)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                ws_dirs.sort();
                for ws_dir in ws_dirs {
                    let ws = ws_dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    let Some(index) = read_json(&ws_dir.join("index.json")) else {
                        continue;
                    };
                    let Some(convs) = index.get("conversations").and_then(|v| v.as_array()) else {
                        continue;
                    };
                    for conv in convs {
                        let Some(conv_id) = conv
                            .get("id")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        else {
                            continue;
                        };
                        total_convs += 1;
                        let meta = db_meta.get(conv_id);
                        let conv_dir = ws_dir.join(conv_id);
                        let (msg_count, first_user_id) = read_conv_index(&conv_dir);
                        let idx_name = conv
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let db_title = meta
                            .and_then(|m| m.title.as_deref())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let mut workspace = meta
                            .and_then(|m| m.workspace.clone())
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| ns_workspace.clone());
                        let mut first_user_text: Option<String> = None;
                        if (idx_name.is_empty() && db_title.is_none()) || workspace.is_none() {
                            if let Some(mid) = first_user_id.as_deref() {
                                if let Some(msg) = read_ext_message(&conv_dir, mid) {
                                    if workspace.is_none() {
                                        workspace = extract_workspace_hint(&msg.text);
                                    }
                                    let cleaned = clean_ext_user_text(&msg.text);
                                    if !cleaned.is_empty() {
                                        first_user_text = Some(cleaned);
                                    }
                                }
                            }
                        }
                        // 自动标题：历史索引名 → 扩展目录标题 → 首条用户消息
                        let auto_title = if !idx_name.is_empty() {
                            idx_name
                        } else if let Some(t) = db_title {
                            t
                        } else {
                            first_user_text
                                .as_deref()
                                .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                                .filter(|t| !t.is_empty())
                                .unwrap_or_else(|| "未命名会话".to_string())
                        };
                        let custom_title = meta
                            .and_then(|m| m.custom_title.as_deref())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let title = custom_title.clone().unwrap_or_else(|| auto_title.clone());
                        let created_at = parse_ts(conv.get("createdAt"));
                        let mut last_message_at = parse_ts(conv.get("lastMessageAt"));
                        if last_message_at <= 0 {
                            last_message_at = created_at;
                        }
                        let cwd_label = workspace.as_deref().map(last_segment);
                        let model = conv
                            .get("selectedModelId")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string);
                        let kind = conv
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("craft")
                            .to_string();
                        sessions.push(json!({
                            "id": composite_key(source, &uid, &ns, &ws, conv_id),
                            "convId": conv_id,
                            "source": source,
                            "uid": uid,
                            "accountLabel": uid_label(&uid),
                            "title": title,
                            "rawTitle": auto_title,
                            "customTitle": custom_title,
                            "workspace": workspace,
                            "cwdLabel": cwd_label,
                            "workspaceHash": ws,
                            "createdAt": created_at,
                            "lastMessageAt": last_message_at,
                            "messageCount": msg_count,
                            "type": kind,
                            "model": model,
                            "pinned": meta.map(|m| m.pinned).unwrap_or(false),
                            "pinnedAt": meta.and_then(|m| m.pinned_at),
                            "deletedAt": meta.and_then(|m| m.deleted_at),
                            "archived": meta.map(|m| m.archived_at.is_some()).unwrap_or(false),
                            "dbBacked": meta.is_some(),
                            "canEdit": meta.is_some() || workspace.is_some(),
                        }));
                    }
                }
            }
        }
    }

    sessions.sort_by(|a, b| {
        let pa = a["pinned"].as_bool().unwrap_or(false);
        let pb = b["pinned"].as_bool().unwrap_or(false);
        pb.cmp(&pa).then_with(|| {
            let ta = a["lastMessageAt"].as_i64().unwrap_or(0);
            let tb = b["lastMessageAt"].as_i64().unwrap_or(0);
            tb.cmp(&ta)
        })
    });
    Ok(json!({
        "source": source,
        "sourceLabel": source_label(source),
        "found": !sessions.is_empty(),
        "root": root.to_string_lossy().to_string(),
        "total": sessions.len(),
        "conversationDirs": total_convs,
        "sessions": sessions,
    }))
}

struct CliInfo {
    title: Option<String>,
    cwd: Option<String>,
    created_at: i64,
    last_ts: i64,
    message_count: usize,
    first_user_text: Option<String>,
}

/// 扫描单个 CLI 会话 jsonl：只解析 `session-meta` / `ai-title` / `message` 行。
fn scan_cli_session(path: &Path) -> CliInfo {
    let mut info = CliInfo {
        title: None,
        cwd: None,
        created_at: 0,
        last_ts: 0,
        message_count: 0,
        first_user_text: None,
    };
    let Ok(file) = std::fs::File::open(path) else {
        return info;
    };
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_meta = trimmed.contains("\"type\":\"session-meta\"");
        let is_title = trimmed.contains("\"type\":\"ai-title\"");
        let is_msg = trimmed.contains("\"type\":\"message\"");
        if !is_meta && !is_title && !is_msg {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if is_meta {
            if info.cwd.is_none() {
                info.cwd = obj
                    .get("cwd")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            continue;
        }
        if is_title {
            if info.title.is_none() {
                let title = obj
                    .get("title")
                    .and_then(|v| v.as_str())
                    .or_else(|| obj.get("aiTitle").and_then(|v| v.as_str()))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                info.title = title;
            }
            if info.cwd.is_none() {
                info.cwd = obj
                    .get("cwd")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            continue;
        }
        // message 行
        let role = obj.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let ts = parse_ts(obj.get("timestamp"));
        if ts > 0 {
            if info.created_at == 0 {
                info.created_at = ts;
            }
            info.last_ts = ts;
        }
        if role == "user" || role == "assistant" {
            info.message_count += 1;
        }
        if role == "user" && info.first_user_text.is_none() {
            let raw = obj.get("content").map(content_text).unwrap_or_default();
            let cleaned = clean_user_text(&raw);
            if !cleaned.trim().is_empty() {
                info.first_user_text = Some(cleaned.trim().to_string());
            }
        }
    }
    info
}

fn list_cli() -> Result<Value, String> {
    let root = cli_projects_root();
    let mut sessions: Vec<Value> = Vec::new();
    if root.is_dir() {
        let mut proj_dirs: Vec<PathBuf> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        proj_dirs.sort();
        for proj_dir in proj_dirs {
            let proj = proj_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let mut files: Vec<PathBuf> = std::fs::read_dir(&proj_dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .filter(|p| {
                    p.extension()
                        .and_then(|s| s.to_str())
                        .map(|e| e.eq_ignore_ascii_case("jsonl"))
                        .unwrap_or(false)
                })
                .filter(|p| {
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    !name.contains("file-rollback")
                })
                .collect();
            files.sort();
            for file in files {
                let Some(sid) = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let info = scan_cli_session(&file);
                if info.message_count == 0 && info.title.is_none() {
                    continue;
                }
                let cwd_label = info.cwd.as_deref().map(last_segment);
                let title = info
                    .title
                    .clone()
                    .filter(|t| !t.is_empty())
                    .or_else(|| {
                        info.first_user_text
                            .as_deref()
                            .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                            .filter(|t| !t.is_empty())
                    })
                    .unwrap_or_else(|| "未命名会话".to_string());
                let created_at = if info.created_at > 0 {
                    info.created_at
                } else {
                    info.last_ts
                };
                let mtime = std::fs::metadata(&file)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let last_message_at = if info.last_ts > 0 {
                    info.last_ts
                } else {
                    mtime
                };
                sessions.push(json!({
                    "id": composite_key(SOURCE_CODEBUDDY_CLI, "", &proj, "", sid),
                    "convId": sid,
                    "source": SOURCE_CODEBUDDY_CLI,
                    "uid": "",
                    "accountLabel": "本机",
                    "title": title,
                    "rawTitle": title,
                    "customTitle": null,
                    "workspace": info.cwd,
                    "cwdLabel": cwd_label,
                    "workspaceHash": proj,
                    "createdAt": created_at,
                    "lastMessageAt": last_message_at,
                    "messageCount": info.message_count,
                    "type": "craft",
                    "model": null,
                    "pinned": false,
                    "pinnedAt": null,
                    "deletedAt": null,
                    "archived": false,
                    "dbBacked": false,
                    "canEdit": false,
                }));
            }
        }
    }
    sessions.sort_by(|a, b| {
        let ta = a["lastMessageAt"].as_i64().unwrap_or(0);
        let tb = b["lastMessageAt"].as_i64().unwrap_or(0);
        tb.cmp(&ta)
    });
    Ok(json!({
        "source": SOURCE_CODEBUDDY_CLI,
        "sourceLabel": source_label(SOURCE_CODEBUDDY_CLI),
        "found": !sessions.is_empty(),
        "root": root.to_string_lossy().to_string(),
        "total": sessions.len(),
        "sessions": sessions,
    }))
}

/// 列出某个工具平台的本地会话（只读）。
pub fn list(source: &str) -> Result<Value, String> {
    match source.trim() {
        SOURCE_VSCODE_EXT | SOURCE_CODEBUDDY_IDE => list_ext(source.trim()),
        SOURCE_CODEBUDDY_CLI => list_cli(),
        other => Err(format!("不支持的会话来源: {other}")),
    }
}

/// 解析扩展会话正文。
fn transcript_ext(source: &str, uid: &str, ns: &str, ws: &str, conv_id: &str) -> Value {
    let segment = ext_segment(source).unwrap_or("VSCode");
    let conv_dir = ext_data_root().map(|root| {
        root.join(uid)
            .join(segment)
            .join(ns)
            .join("history")
            .join(ws)
            .join(conv_id)
    });
    let Some(conv_dir) = conv_dir.filter(|p| p.is_dir()) else {
        return json!({
            "source": source,
            "sessionId": composite_key(source, uid, ns, ws, conv_id),
            "found": false,
            "messages": [],
            "count": 0,
            "totalMessages": 0,
            "truncated": false,
            "maxMessages": TRANSCRIPT_MAX_MESSAGES,
        });
    };
    let index = read_json(&conv_dir.join("index.json"));
    let entries = index
        .as_ref()
        .and_then(|v| v.get("messages"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut messages: Vec<Value> = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    for entry in &entries {
        let role_hint = entry.get("role").and_then(|v| v.as_str()).unwrap_or("");
        if role_hint == "tool" {
            continue;
        }
        let Some(mid) = entry
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(msg) = read_ext_message(&conv_dir, mid) else {
            continue;
        };
        if msg.helper || (msg.role != "user" && msg.role != "assistant") {
            continue;
        }
        let mut text = if msg.role == "user" {
            clean_ext_user_text(&msg.text)
        } else {
            msg.text.trim().to_string()
        };
        if text.is_empty() {
            continue;
        }
        total += 1;
        if messages.len() >= TRANSCRIPT_MAX_MESSAGES {
            truncated = true;
            continue;
        }
        if text.chars().count() > TRANSCRIPT_MAX_CHARS {
            text = text.chars().take(TRANSCRIPT_MAX_CHARS).collect::<String>();
            text.push_str("\n…（内容过长，已截断）");
            truncated = true;
        }
        let ts = (msg.timestamp > 0).then_some(msg.timestamp);
        messages.push(json!({ "role": msg.role, "text": text, "timestamp": ts }));
    }
    json!({
        "source": source,
        "sessionId": composite_key(source, uid, ns, ws, conv_id),
        "found": true,
        "messages": messages,
        "count": messages.len(),
        "totalMessages": total,
        "truncated": truncated,
        "maxMessages": TRANSCRIPT_MAX_MESSAGES,
    })
}

/// 解析 CodeBuddy CLI 会话正文（jsonl，复用 WorkBuddy 的 transcript 解析器）。
fn transcript_cli(proj: &str, sid: &str) -> Value {
    let path = cli_projects_root().join(proj).join(format!("{sid}.jsonl"));
    let (messages, truncated, total) = match std::fs::File::open(&path) {
        Ok(f) => parse_transcript(BufReader::with_capacity(256 * 1024, f)),
        Err(_) => (Vec::new(), false, 0),
    };
    json!({
        "source": SOURCE_CODEBUDDY_CLI,
        "sessionId": composite_key(SOURCE_CODEBUDDY_CLI, "", proj, "", sid),
        "found": path.is_file(),
        "messages": messages,
        "count": messages.len(),
        "totalMessages": total,
        "truncated": truncated,
        "maxMessages": TRANSCRIPT_MAX_MESSAGES,
    })
}

/// 只读查看某个工具平台会话的对话内容。找不到时返回 `found = false`，不报错。
pub fn transcript(source: &str, session_key: &str) -> Result<Value, String> {
    let source = source.trim();
    let key = session_key.trim();
    if key.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != 5 {
        return Err("会话 id 格式无效".to_string());
    }
    let (key_source, uid, ns, ws, conv_id) = (parts[0], parts[1], parts[2], parts[3], parts[4]);
    if !key_source.is_empty() && key_source != source {
        return Err("会话来源与 id 不匹配".to_string());
    }
    match source {
        SOURCE_VSCODE_EXT | SOURCE_CODEBUDDY_IDE => {
            if uid.is_empty() || ns.is_empty() || ws.is_empty() || conv_id.is_empty() {
                return Err("会话 id 缺少定位信息".to_string());
            }
            Ok(transcript_ext(source, uid, ns, ws, conv_id))
        }
        SOURCE_CODEBUDDY_CLI => {
            if ns.is_empty() || conv_id.is_empty() {
                return Err("会话 id 缺少定位信息".to_string());
            }
            Ok(transcript_cli(ns, conv_id))
        }
        other => Err(format!("不支持的会话来源: {other}")),
    }
}

// ---------------------------------------------------------------------------
// 扩展会话写操作：重命名 / 置顶 / 移入回收站 / 恢复 / 彻底删除
//
// 写入扩展自己的会话目录 `codebuddy.db`（与扩展 catalog 命令同一套语义）：
//   - 每次写入先 `catalog_metadata.head_revision + 1`，把新 revision 写入 `conversations.revision`，
//     `updated_by` 标记为 `nexum`；
//   - 更新语句带旧 `revision` 条件，若扩展同时改了同一条会话会返回冲突而不是静默覆盖；
//   - 只在旧版历史索引里出现的会话，首次写入时按扩展导入格式补一条目录记录（需要能确定工作区路径）。
// ---------------------------------------------------------------------------

const EXT_UPDATED_BY: &str = "nexum";
const EXT_IDE_MAIN_RUNTIME_PROVIDER: &str = "codebuddy-ide-4";
const MAX_EXT_TITLE_CHARS: usize = 120;

fn db_err(e: rusqlite::Error) -> String {
    format!("扩展会话库操作失败：{e}")
}

fn is_ext_source(source: &str) -> bool {
    matches!(source, SOURCE_VSCODE_EXT | SOURCE_CODEBUDDY_IDE)
}

fn unsupported_source_error(source: &str) -> String {
    if source == SOURCE_CODEBUDDY_CLI {
        "CodeBuddy CLI 的会话是本地 .jsonl 记录，暂不支持在 Nexum 中修改".to_string()
    } else {
        format!("不支持的会话来源: {source}")
    }
}

/// 校验路径片段（工作区哈希 / 会话 id），避免拼接路径越出扩展数据目录。
fn safe_segment(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 200
        && !trimmed.starts_with('.')
        && !trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '|' | '*' | '?' | '"' | '<' | '>'))
}

struct ExtKey {
    uid: String,
    ns: String,
    ws: String,
    conv_id: String,
}

fn parse_ext_key(source: &str, session_key: &str) -> Result<ExtKey, String> {
    let key = session_key.trim();
    if key.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != 5 {
        return Err("会话 id 格式无效".to_string());
    }
    if !parts[0].is_empty() && parts[0] != source {
        return Err("会话来源与 id 不匹配".to_string());
    }
    let (uid, ns, ws, conv_id) = (parts[1], parts[2], parts[3], parts[4]);
    if uid.is_empty() || ns.is_empty() || ws.is_empty() || conv_id.is_empty() {
        return Err("会话 id 缺少定位信息".to_string());
    }
    if !safe_segment(uid) || !safe_segment(ws) || !safe_segment(conv_id) {
        return Err("会话 id 中的路径片段无效".to_string());
    }
    Ok(ExtKey {
        uid: uid.to_string(),
        ns: ns.to_string(),
        ws: ws.to_string(),
        conv_id: conv_id.to_string(),
    })
}

/// 扩展数据库路径：`<root>/<uid>/<VSCode|CodeBuddyIDE>/codebuddy.db`。
fn ext_db_path(root: &Path, source: &str, uid: &str) -> Result<PathBuf, String> {
    let segment = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;
    Ok(root.join(uid).join(segment).join("codebuddy.db"))
}

/// 历史会话目录：`<root>/<uid>/<seg>/<ns>/history/<ws>/<convId>`。
fn ext_conv_dir(root: &Path, source: &str, key: &ExtKey) -> Result<PathBuf, String> {
    let segment = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;
    Ok(root
        .join(&key.uid)
        .join(segment)
        .join(&key.ns)
        .join("history")
        .join(&key.ws)
        .join(&key.conv_id))
}

fn ext_ws_dir(root: &Path, source: &str, key: &ExtKey) -> Result<PathBuf, String> {
    Ok(ext_conv_dir(root, source, key)?
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default())
}

/// 历史索引与正文里能拿到的会话信息（用于列表兜底与补建目录记录）。
struct ExtConvCtx {
    name: String,
    created_at: i64,
    last_message_at: i64,
    kind: String,
    workspace: Option<String>,
    conv_dir_exists: bool,
}

fn inspect_ext_conv(root: &Path, source: &str, key: &ExtKey) -> Result<ExtConvCtx, String> {
    let ws_dir = ext_ws_dir(root, source, key)?;
    let conv_dir = ws_dir.join(&key.conv_id);
    let ws_index = read_json(&ws_dir.join("index.json"));
    let entry = ws_index
        .as_ref()
        .and_then(|v| v.get("conversations"))
        .and_then(|v| v.as_array())
        .and_then(|convs| {
            convs
                .iter()
                .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()))
        })
        .cloned();
    let conv_dir_exists = conv_dir.is_dir();
    if entry.is_none() && !conv_dir.join("index.json").is_file() {
        return Err("会话不存在：扩展历史目录中没有找到这条会话".to_string());
    }
    let idx_name = entry
        .as_ref()
        .and_then(|c| c.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let created_at = parse_ts(entry.as_ref().and_then(|c| c.get("createdAt")));
    let mut last_message_at = parse_ts(entry.as_ref().and_then(|c| c.get("lastMessageAt")));
    let kind = entry
        .as_ref()
        .and_then(|c| c.get("type"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("craft")
        .to_string();
    let (_msg_count, first_user_id) = read_conv_index(&conv_dir);
    let mut workspace = decode_ns_workspace(&key.ns);
    let mut first_user_text: Option<String> = None;
    if let Some(mid) = first_user_id.as_deref() {
        if let Some(msg) = read_ext_message(&conv_dir, mid) {
            if workspace.is_none() {
                workspace = extract_workspace_hint(&msg.text);
            }
            let cleaned = clean_ext_user_text(&msg.text);
            if !cleaned.is_empty() {
                first_user_text = Some(cleaned);
            }
        }
    }
    let mut name = idx_name;
    if name.is_empty() {
        name = first_user_text
            .as_deref()
            .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
            .filter(|t| !t.is_empty())
            .unwrap_or_default();
    }
    if last_message_at <= 0 {
        last_message_at = created_at;
    }
    Ok(ExtConvCtx {
        name,
        created_at,
        last_message_at,
        kind,
        workspace,
        conv_dir_exists,
    })
}

fn fetch_ext_row(conn: &Connection, uid: &str, conv_id: &str) -> Result<Option<ExtDbMeta>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT workspace, workspace_display_name, title, custom_title, pinned, pinned_at, \
             deleted_at, archived_at, revision FROM conversations \
             WHERE id = ?1 AND user_id = ?2 LIMIT 1",
        )
        .map_err(db_err)?;
    let mut rows = stmt.query(params![conv_id, uid]).map_err(db_err)?;
    match rows.next().map_err(db_err)? {
        Some(r) => Ok(Some(ExtDbMeta {
            workspace: r.get(0).map_err(db_err)?,
            display_name: r.get(1).map_err(db_err)?,
            title: r.get(2).map_err(db_err)?,
            custom_title: r.get(3).map_err(db_err)?,
            pinned: r.get::<_, i64>(4).map_err(db_err)? != 0,
            pinned_at: r.get(5).map_err(db_err)?,
            deleted_at: r.get(6).map_err(db_err)?,
            archived_at: r.get(7).map_err(db_err)?,
            revision: r.get(8).map_err(db_err)?,
        })),
        None => Ok(None),
    }
}

/// 与扩展 `nextRevision` 一致：`head_revision + 1` 并返回新值。
fn next_revision(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "UPDATE catalog_metadata SET head_revision = head_revision + 1 \
         WHERE singleton = 1 RETURNING head_revision",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map_err(|e| format!("无法更新扩展会话目录版本（catalog_metadata）：{e}"))
}

fn percent_encode_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.as_bytes() {
        let c = *b;
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn has_uri_scheme(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !b[0].is_ascii_alphabetic() {
        return false;
    }
    let mut i = 1usize;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'+' | b'-' | b'.')) {
        i += 1;
    }
    b.len() > i + 2 && &b[i..i + 3] == b"://"
}

/// 本地路径 → `file:///` URI（盘符大写、冒号编码为 `%3A`，与扩展 `legacyPathToUri` 一致）。
fn path_to_file_uri(path: &str) -> Result<String, String> {
    let normalized = path.trim().replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("//") {
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        let host = parts.next().ok_or_else(|| "工作区路径无效".to_string())?;
        let segs: Vec<String> = parts.map(percent_encode_segment).collect();
        if segs.is_empty() {
            return Err("工作区路径无效".to_string());
        }
        return Ok(format!("file://{host}/{}", segs.join("/")));
    }
    let bytes = normalized.as_bytes();
    let drive = if normalized.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        Some(bytes[0].to_ascii_uppercase() as char)
    } else {
        None
    };
    if drive.is_none() && !normalized.starts_with('/') {
        return Err("工作区路径必须是绝对路径".to_string());
    }
    let body = if drive.is_some() {
        &normalized[2..]
    } else {
        normalized.as_str()
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(d) = drive {
        parts.push(percent_encode_segment(&format!("{d}:")));
    }
    for seg in body.split('/').filter(|s| !s.is_empty()) {
        parts.push(percent_encode_segment(seg));
    }
    if parts.is_empty() {
        return Err("工作区路径无效".to_string());
    }
    Ok(format!("file:///{}", parts.join("/")))
}

/// 兼容扩展 `resolveCatalogWorkspaceIdentity` 的四个字段：
/// `(workspaceKey, workspaceUri, workspaceAuthority, workspaceDisplayName)`。
fn workspace_identity(workspace: &str) -> Result<(String, String, Option<String>, String), String> {
    let trimmed = workspace.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return Err("工作区路径无效".to_string());
    }
    let uri = if has_uri_scheme(trimmed) {
        trimmed.to_string()
    } else {
        path_to_file_uri(trimmed)?
    };
    let after = uri.split("://").nth(1).unwrap_or("");
    let host = after.split('/').next().unwrap_or("");
    let authority = if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        None
    } else {
        Some(host.to_string())
    };
    let last = uri
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(percent_decode)
        .unwrap_or_else(|| uri.clone());
    let display = if last.is_empty() { uri.clone() } else { last };
    Ok((format!("uri-v1:{uri}"), uri, authority, display))
}

/// 读取已有目录记录；旧版只在历史索引里的会话按扩展导入格式补一条（需要工作区路径）。
fn ensure_ext_row(
    conn: &Connection,
    key: &ExtKey,
    ctx: &ExtConvCtx,
) -> Result<ExtDbMeta, String> {
    if let Some(row) = fetch_ext_row(conn, &key.uid, &key.conv_id)? {
        return Ok(row);
    }
    let workspace = ctx
        .workspace
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            "无法确定这条会话的工作区路径（历史记录里缺少工作区信息），暂时不能写入扩展会话目录".to_string()
        })?;
    let (wkey, wuri, wauth, wdisplay) = workspace_identity(&workspace)?;
    let now = db::now_ms();
    let created = if ctx.created_at > 0 { ctx.created_at } else { now };
    let last = if ctx.last_message_at > 0 {
        ctx.last_message_at
    } else {
        created
    };
    let kind = if ctx.kind.trim().is_empty() {
        "craft"
    } else {
        ctx.kind.trim()
    };
    let name = truncate_chars(ctx.name.trim(), MAX_EXT_TITLE_CHARS);
    let rev = next_revision(conn)?;
    conn.execute(
        "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
         workspace_authority, workspace_display_name, type, title, custom_title, created_at, \
         last_message_at, pinned, pinned_at, status, is_playground, revision, updated_by, \
         runtime_provider, runtime_session_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?11, 0, NULL, 'Pending', 0, ?12, ?13, ?14, ?15)",
        params![
            key.conv_id,
            key.uid,
            workspace.trim(),
            wkey,
            wuri,
            wauth,
            wdisplay,
            kind,
            name,
            created,
            last,
            rev,
            EXT_UPDATED_BY,
            EXT_IDE_MAIN_RUNTIME_PROVIDER,
            key.conv_id,
        ],
    )
    .map_err(db_err)?;
    fetch_ext_row(conn, &key.uid, &key.conv_id)?
        .ok_or_else(|| "写入扩展会话目录后未能读回这条会话".to_string())
}

fn validate_ext_title(title: &str) -> Result<String, String> {
    let trimmed = title.trim();
    if trimmed.chars().count() > MAX_EXT_TITLE_CHARS {
        return Err(format!("标题不能超过 {MAX_EXT_TITLE_CHARS} 个字符"));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("标题不能包含换行或控制字符".to_string());
    }
    Ok(trimmed.to_string())
}

fn require_rw_db(path: &Path) -> Result<Connection, String> {
    if !path.is_file() {
        return Err(format!(
            "未找到扩展会话数据库：{}（该账号还没有生成扩展会话目录记录）",
            path.display()
        ));
    }
    db::open_rw(path)
}

/// 修改扩展会话：`patch` 支持 `title`（留空恢复默认标题）与 `pin`（置顶 / 取消置顶）。
pub fn update(source: &str, session_key: &str, patch: &Value) -> Result<Value, String> {
    let source = source.trim();
    if !is_ext_source(source) {
        return Err(unsupported_source_error(source));
    }
    let root = ext_data_root().ok_or_else(|| "找不到本机数据目录".to_string())?;
    update_at(&root, source, session_key, patch)
}

fn update_at(root: &Path, source: &str, session_key: &str, patch: &Value) -> Result<Value, String> {
    let key = parse_ext_key(source, session_key)?;
    let title_patch: Option<Option<String>> = match patch.get("title") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) => {
            let clean = validate_ext_title(s)?;
            Some((!clean.is_empty()).then_some(clean))
        }
        Some(_) => return Err("标题参数无效".to_string()),
    };
    let pin_patch: Option<bool> = match patch.get("pin") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("置顶参数无效".to_string()),
    };
    if title_patch.is_none() && pin_patch.is_none() {
        return Err("没有可更新的字段".to_string());
    }
    let ctx = inspect_ext_conv(root, source, &key)?;
    let dbp = ext_db_path(root, source, &key.uid)?;
    let conn = require_rw_db(&dbp)?;
    let out = db::in_transaction(&conn, || {
        let mut row = ensure_ext_row(&conn, &key, &ctx)?;
        let mut updated = 0usize;
        let mut custom_title = row.custom_title.clone();
        if let Some(next_title) = &title_patch {
            if row.deleted_at.is_some() {
                return Err("这条会话已在回收站中，请先恢复后再重命名".to_string());
            }
            let rev = next_revision(&conn)?;
            let changes = conn
                .execute(
                    "UPDATE conversations SET custom_title = ?1, discovery_empty = 0, \
                     revision = ?2, updated_by = ?3 \
                     WHERE id = ?4 AND user_id = ?5 AND deleted_at IS NULL AND revision = ?6",
                    params![next_title, rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                )
                .map_err(db_err)?;
            if changes != 1 {
                return Err("会话已被其它程序修改，请刷新后重试".to_string());
            }
            row.revision = rev;
            row.custom_title = next_title.clone();
            custom_title = next_title.clone();
            updated += 1;
        }
        if let Some(pinned) = pin_patch {
            if row.deleted_at.is_some() {
                return Err("这条会话已在回收站中，请先恢复后再置顶".to_string());
            }
            let now = db::now_ms();
            let pinned_at = if pinned {
                Some(row.pinned_at.unwrap_or(now))
            } else {
                None
            };
            let rev = next_revision(&conn)?;
            let changes = conn
                .execute(
                    "UPDATE conversations SET pinned = ?1, pinned_at = ?2, pinned_changed_at = ?3, \
                     revision = ?4, updated_by = ?5 \
                     WHERE id = ?6 AND user_id = ?7 AND deleted_at IS NULL AND revision = ?8",
                    params![
                        i64::from(pinned),
                        pinned_at,
                        now,
                        rev,
                        EXT_UPDATED_BY,
                        key.conv_id,
                        key.uid,
                        row.revision
                    ],
                )
                .map_err(db_err)?;
            if changes != 1 {
                return Err("会话已被其它程序修改，请刷新后重试".to_string());
            }
            row.revision = rev;
            row.pinned = pinned;
            row.pinned_at = pinned_at;
            updated += 1;
        }
        Ok((updated, custom_title, row.pinned, row.revision))
    })?;
    Ok(json!({
        "ok": true,
        "id": composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id),
        "updated": out.0,
        "customTitle": out.1,
        "pinned": out.2,
        "revision": out.3,
    }))
}

fn now_or_epoch() -> i64 {
    db::now_ms()
}

/// 删除扩展会话：`hard = false` 移入回收站（`deleted_at` 软删，可恢复），
/// `hard = true` 先备份数据库，再删目录记录、关联表与本地历史会话目录。
pub fn delete(source: &str, session_keys: &[String], hard: bool) -> Result<Value, String> {
    let source = source.trim();
    if !is_ext_source(source) {
        return Err(unsupported_source_error(source));
    }
    if session_keys.is_empty() {
        return Err("没有选中会话".to_string());
    }
    let root = ext_data_root().ok_or_else(|| "找不到本机数据目录".to_string())?;
    delete_at(&root, source, session_keys, hard)
}

fn delete_at(
    root: &Path,
    source: &str,
    session_keys: &[String],
    hard: bool,
) -> Result<Value, String> {
    let mut keys: Vec<ExtKey> = Vec::with_capacity(session_keys.len());
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_ext_key(source, raw)?;
        if seen.insert(format!("{}|{}|{}|{}", key.uid, key.ns, key.ws, key.conv_id)) {
            keys.push(key);
        }
    }
    if hard {
        let fallback = db::backup_dir("tool-sessions");
        hard_delete_keys(root, source, &keys, &fallback)
    } else {
        soft_delete_keys(root, source, &keys)
    }
}

fn soft_delete_keys(root: &Path, source: &str, keys: &[ExtKey]) -> Result<Value, String> {
    let mut changed = 0usize;
    let now = now_or_epoch();
    for key in keys {
        let ctx = inspect_ext_conv(root, source, key)?;
        let dbp = ext_db_path(root, source, &key.uid)?;
        let conn = require_rw_db(&dbp)?;
        let did = db::in_transaction(&conn, || {
            let row = ensure_ext_row(&conn, key, &ctx)?;
            if row.deleted_at.is_some() {
                return Ok(false);
            }
            let rev = next_revision(&conn)?;
            let changes = conn
                .execute(
                    "UPDATE conversations SET deleted_at = ?1, revision = ?2, updated_by = ?3 \
                     WHERE id = ?4 AND user_id = ?5 AND deleted_at IS NULL AND revision = ?6",
                    params![now, rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                )
                .map_err(db_err)?;
            if changes != 1 {
                return Err("会话已被其它程序修改，请刷新后重试".to_string());
            }
            Ok(true)
        })?;
        if did {
            changed += 1;
        }
    }
    Ok(json!({ "ok": true, "changed": changed }))
}

fn backup_ext_db(root: &Path, source: &str, uid: &str, backup_dir: &Path) -> Result<PathBuf, String> {
    let dbp = ext_db_path(root, source, uid)?;
    let name = format!("codebuddy-{uid}.db");
    db::backup_sqlite(&dbp, backup_dir, &name)
}

/// 删除某条会话在各关联表里的记录（`conversation_runtime_sources` /
/// `catalog_applied_events` / 以及任何带 `conversation_id` 列的表）。
fn purge_ext_references(conn: &Connection, uid: &str, conv_id: &str) -> Result<(), String> {
    let mut tables: Vec<String> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(db_err)?;
        for name in rows.flatten() {
            if name != "conversations" {
                tables.push(name);
            }
        }
    }
    for table in tables {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({quoted})")) else {
            continue;
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
            continue;
        };
        let cols: Vec<String> = rows.flatten().collect();
        if !cols.iter().any(|c| c == "conversation_id") {
            continue;
        }
        let sql = if cols.iter().any(|c| c == "user_id") {
            format!("DELETE FROM {quoted} WHERE conversation_id = ?1 AND user_id = ?2")
        } else {
            format!("DELETE FROM {quoted} WHERE conversation_id = ?1")
        };
        if cols.iter().any(|c| c == "user_id") {
            let _ = conn.execute(&sql, params![conv_id, uid]).map_err(db_err)?;
        } else {
            let _ = conn.execute(&sql, params![conv_id]).map_err(db_err)?;
        }
    }
    conn.execute(
        "DELETE FROM conversations WHERE id = ?1 AND user_id = ?2",
        params![conv_id, uid],
    )
    .map_err(db_err)?;
    Ok(())
}

fn hard_delete_keys(
    root: &Path,
    source: &str,
    keys: &[ExtKey],
    backup_dir: &Path,
) -> Result<Value, String> {
    let mut backed_up: HashSet<String> = HashSet::new();
    let mut backup_path: Option<String> = None;
    let mut changed = 0usize;
    let mut files_removed = 0usize;
    let mut warnings: Vec<String> = Vec::new();

    for key in keys {
        let ctx = inspect_ext_conv(root, source, key)?;
        let dbp = ext_db_path(root, source, &key.uid)?;
        if backed_up.insert(key.uid.clone()) {
            let path = backup_ext_db(root, source, &key.uid, backup_dir)?;
            backup_path = Some(path.to_string_lossy().to_string());
        }
        let conn = require_rw_db(&dbp)?;
        let removed = db::in_transaction(&conn, || {
            let existed = fetch_ext_row(&conn, &key.uid, &key.conv_id)?.is_some();
            if existed {
                purge_ext_references(&conn, &key.uid, &key.conv_id)?;
            }
            Ok(existed)
        })?;
        if removed {
            changed += 1;
        }
        // 删除本地历史会话目录与索引条目
        let conv_dir = ext_conv_dir(root, source, key)?;
        if ctx.conv_dir_exists {
            match std::fs::symlink_metadata(&conv_dir) {
                Ok(meta) if meta.file_type().is_dir() && !meta.file_type().is_symlink() => {
                    match std::fs::remove_dir_all(&conv_dir) {
                        Ok(()) => files_removed += 1,
                        Err(e) => warnings.push(format!(
                            "会话 {} 的本地历史目录删除失败：{e}",
                            key.conv_id
                        )),
                    }
                }
                Ok(_) => warnings.push(format!("会话 {} 的本地历史路径不是普通目录，已跳过", key.conv_id)),
                Err(_) => {}
            }
        }
        match remove_conv_from_index(root, source, key) {
            Ok(true) => {}
            Ok(false) => {}
            Err(e) => warnings.push(format!("会话 {} 的索引清理失败：{e}", key.conv_id)),
        }
    }
    Ok(json!({
        "ok": true,
        "changed": changed,
        "filesRemoved": files_removed,
        "backup": backup_path,
        "warnings": warnings,
    }))
}

/// 从 `<ws>/index.json` 的 `conversations` 里移除指定会话；`current` 指向它时顺延到剩余第一条。
fn remove_conv_from_index(root: &Path, source: &str, key: &ExtKey) -> Result<bool, String> {
    let ws_dir = ext_ws_dir(root, source, key)?;
    let index_path = ws_dir.join("index.json");
    let Some(mut index) = read_json(&index_path) else {
        return Ok(false);
    };
    let Some(convs) = index.get_mut("conversations").and_then(|v| v.as_array_mut()) else {
        return Ok(false);
    };
    let before = convs.len();
    convs.retain(|c| c.get("id").and_then(|v| v.as_str()) != Some(key.conv_id.as_str()));
    if convs.len() == before {
        return Ok(false);
    }
    let next_current = convs
        .first()
        .and_then(|c| c.get("id"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if index.get("current").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()) {
        let replacement = next_current.clone().unwrap_or_default();
        if let Some(obj) = index.as_object_mut() {
            obj.insert("current".to_string(), Value::String(replacement));
        }
    }
    write_json_atomic(&index_path, &index)?;
    Ok(true)
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let tmp = path.with_extension("json.nexum-tmp");
    let text = serde_json::to_string(value).map_err(|e| format!("序列化索引失败：{e}"))?;
    std::fs::write(&tmp, text).map_err(|e| format!("写入索引失败：{e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换索引文件失败：{e}")
    })
}

/// 从回收站恢复扩展会话。
pub fn restore(source: &str, session_keys: &[String]) -> Result<Value, String> {
    let source = source.trim();
    if !is_ext_source(source) {
        return Err(unsupported_source_error(source));
    }
    if session_keys.is_empty() {
        return Err("没有选中会话".to_string());
    }
    let root = ext_data_root().ok_or_else(|| "找不到本机数据目录".to_string())?;
    restore_at(&root, source, session_keys)
}

fn restore_at(root: &Path, source: &str, session_keys: &[String]) -> Result<Value, String> {
    let mut changed = 0usize;
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_ext_key(source, raw)?;
        if !seen.insert(format!("{}|{}|{}|{}", key.uid, key.ns, key.ws, key.conv_id)) {
            continue;
        }
        let dbp = ext_db_path(root, source, &key.uid)?;
        let conn = require_rw_db(&dbp)?;
        let did = db::in_transaction(&conn, || {
            let Some(row) = fetch_ext_row(&conn, &key.uid, &key.conv_id)? else {
                return Err("扩展会话目录里没有这条会话，无法恢复".to_string());
            };
            if row.deleted_at.is_none() {
                return Ok(false);
            }
            let rev = next_revision(&conn)?;
            let changes = conn
                .execute(
                    "UPDATE conversations SET deleted_at = NULL, archived_at = NULL, revision = ?1, \
                     updated_by = ?2 WHERE id = ?3 AND user_id = ?4 AND deleted_at IS NOT NULL \
                     AND revision = ?5",
                    params![rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                )
                .map_err(db_err)?;
            if changes != 1 {
                return Err("会话已被其它程序修改，请刷新后重试".to_string());
            }
            Ok(true)
        })?;
        if did {
            changed += 1;
        }
    }
    Ok(json!({ "ok": true, "changed": changed }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composite_key_roundtrips_through_split() {
        let key = composite_key("vscode-ext", "uid-1", "ns-1", "ws-1", "conv-1");
        let parts: Vec<&str> = key.split('|').collect();
        assert_eq!(parts, vec!["vscode-ext", "uid-1", "ns-1", "ws-1", "conv-1"]);
        let cli_key = composite_key("codebuddy-cli", "", "proj", "", "sid");
        let parts: Vec<&str> = cli_key.split('|').collect();
        assert_eq!(parts, vec!["codebuddy-cli", "", "proj", "", "sid"]);
    }

    #[test]
    fn clean_ext_user_text_extracts_user_query() {
        let raw = "<user_info>\nOS Version: win32\nWorkspace Folder: e:/project/demo\n</user_info>\n\n<project_context>abc</project_context>\n\n<additional_data>\ncurrent_date: today\n</additional_data>\n\n<user_query>\n这个项目是干嘛的\n</user_query>";
        assert_eq!(clean_ext_user_text(raw), "这个项目是干嘛的");
        assert_eq!(
            extract_workspace_hint(raw).as_deref(),
            Some("e:/project/demo")
        );
    }

    #[test]
    fn decode_ns_workspace_reads_base64_path() {
        let encoded = general_purpose::STANDARD.encode("e:/project/blender-3Dpy");
        assert_eq!(
            decode_ns_workspace(&encoded).as_deref(),
            Some("e:/project/blender-3Dpy")
        );
        // 普通 uid 不应被误解码为路径
        assert!(decode_ns_workspace("ad6457ac-9192-442e-b626-73bf1ca0079d").is_none());
    }

    #[test]
    fn parse_ts_accepts_iso_and_millis() {
        assert_eq!(parse_ts(Some(&json!("1798029010370"))), 1_798_029_010_370);
        assert_eq!(parse_ts(Some(&json!(1798029010370i64))), 1_798_029_010_370);
        let iso = parse_ts(Some(&json!("2026-12-01T14:26:00.155Z")));
        assert!(iso > 1_700_000_000_000);
    }

    #[test]
    fn last_segment_handles_windows_and_unix() {
        assert_eq!(last_segment("e:\\project\\KiCad-PCBpy"), "KiCad-PCBpy");
        assert_eq!(last_segment("e:/project/KiCad-PCBpy/"), "KiCad-PCBpy");
        assert_eq!(last_segment("plain"), "plain");
    }
    // ---- 扩展会话 CRUD（临时数据目录夹具） ----

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct TempRoot(PathBuf);
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct ExtFixture {
        _tmp: Arc<TempRoot>,
        root: PathBuf,
        backup: PathBuf,
        uid: &'static str,
        ns: &'static str,
        ws: &'static str,
        conv_a: &'static str,
        conv_legacy: &'static str,
    }

    impl ExtFixture {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let base = std::env::temp_dir().join(format!(
                "nexum-tool-sessions-{tag}-{}-{}-{n}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&base);
            let root = base.join("data");
            let backup = base.join("backups");
            let fx = Self {
                _tmp: Arc::new(TempRoot(base)),
                root,
                backup,
                uid: "uid-test",
                ns: "ns-test",
                ws: "wshash",
                conv_a: "conva0001",
                conv_legacy: "convlegacy01",
            };
            fx.seed();
            fx
        }

        fn seg_dir(&self) -> PathBuf {
            self.root.join(self.uid).join("VSCode")
        }

        fn db_path(&self) -> PathBuf {
            self.seg_dir().join("codebuddy.db")
        }

        fn ws_dir(&self) -> PathBuf {
            self.seg_dir().join(self.ns).join("history").join(self.ws)
        }

        fn key(&self, conv: &str) -> String {
            format!("vscode-ext|{}|{}|{}|{}", self.uid, self.ns, self.ws, conv)
        }

        fn seed(&self) {
            let ws_dir = self.ws_dir();
            std::fs::create_dir_all(&ws_dir).unwrap();
            for (conv, name) in [(self.conv_a, "原始标题"), (self.conv_legacy, "旧会话")] {
                let conv_dir = ws_dir.join(conv);
                std::fs::create_dir_all(conv_dir.join("messages")).unwrap();
                let msg_text = format!(
                    "<user_info>\nOS Version: win32\nWorkspace Folder: e:/project/demo\n</user_info>\n\n<user_query>\n你好 {conv}\n</user_query>"
                );
                let inner = json!({
                    "role": "user",
                    "content": [{ "type": "text", "text": msg_text }],
                });
                let outer = json!({
                    "createdAt": "2026-12-01T14:26:31.069Z",
                    "extra": "{\"isHelperMessage\":false}",
                    "id": "m1",
                    "message": serde_json::to_string(&inner).unwrap(),
                    "role": "user",
                });
                std::fs::write(
                    conv_dir.join("messages").join("m1.json"),
                    serde_json::to_string(&outer).unwrap(),
                )
                .unwrap();
                let conv_index = json!({
                    "messages": [{ "id": "m1", "role": "user", "isComplete": true, "type": "text" }],
                    "requests": [],
                });
                std::fs::write(
                    conv_dir.join("index.json"),
                    serde_json::to_string(&conv_index).unwrap(),
                )
                .unwrap();
                let _ = name;
            }
            let ws_index = json!({
                "conversations": [
                    {
                        "chatMode": "craft",
                        "createdAt": "2026-12-01T14:26:00.155Z",
                        "id": self.conv_a,
                        "lastMessageAt": "2026-12-01T15:06:44.428Z",
                        "name": "原始标题",
                        "selectedModelId": "default-model",
                        "selectionRevision": 1,
                        "type": "craft",
                    },
                    {
                        "chatMode": "craft",
                        "createdAt": "2026-12-02T10:00:00.000Z",
                        "id": self.conv_legacy,
                        "lastMessageAt": "2026-12-02T11:00:00.000Z",
                        "name": "旧会话",
                        "type": "craft",
                    }
                ],
                "current": self.conv_a,
            });
            std::fs::write(
                ws_dir.join("index.json"),
                serde_json::to_string(&ws_index).unwrap(),
            )
            .unwrap();

            let conn = Connection::open(self.db_path()).unwrap();
            conn.execute_batch(
                "CREATE TABLE conversations (
                    id TEXT PRIMARY KEY, user_id TEXT NOT NULL, workspace TEXT NOT NULL,
                    display_cwd TEXT, workspace_key TEXT, workspace_uri TEXT, workspace_authority TEXT,
                    workspace_display_name TEXT, type TEXT NOT NULL DEFAULT 'craft',
                    title TEXT NOT NULL DEFAULT '', custom_title TEXT,
                    created_at INTEGER NOT NULL, last_message_at INTEGER NOT NULL,
                    pinned INTEGER NOT NULL DEFAULT 0, pinned_at INTEGER, pinned_changed_at INTEGER,
                    deleted_at INTEGER, archived_at INTEGER, status TEXT NOT NULL DEFAULT 'Pending',
                    is_playground INTEGER NOT NULL DEFAULT 0, revision INTEGER NOT NULL DEFAULT 0,
                    updated_by TEXT, runtime_provider TEXT, runtime_session_id TEXT,
                    fork_source_id TEXT, fork_source_request_id TEXT,
                    discovery_empty INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE conversation_runtime_sources (
                    user_id TEXT NOT NULL, authority TEXT NOT NULL, provider TEXT NOT NULL,
                    runtime_session_id TEXT NOT NULL, conversation_id TEXT NOT NULL,
                    registered_at INTEGER NOT NULL,
                    PRIMARY KEY (user_id, authority, provider, runtime_session_id)
                );
                CREATE TABLE catalog_applied_events (
                    user_id TEXT NOT NULL, conversation_id TEXT NOT NULL, event_id TEXT NOT NULL,
                    event_type TEXT NOT NULL, applied_at INTEGER NOT NULL,
                    PRIMARY KEY (user_id, conversation_id, event_id)
                );
                CREATE TABLE catalog_metadata (
                    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                    epoch TEXT NOT NULL, head_revision INTEGER NOT NULL CHECK (head_revision >= 0),
                    schema_version INTEGER NOT NULL CHECK (schema_version >= 1)
                );
                INSERT INTO catalog_metadata (singleton, epoch, head_revision, schema_version)
                    VALUES (1, 'epoch-1', 10, 1);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
                 workspace_display_name, type, title, created_at, last_message_at, status, revision, \
                 updated_by, runtime_provider, runtime_session_id, discovery_empty) \
                 VALUES (?1, ?2, 'e:/project/demo', 'uri-v1:file:///E%3A/project/demo', \
                 'file:///E%3A/project/demo', 'demo', 'craft', '原始标题', 1796135160155, \
                 1796137604428, 'Completed', 2, 'ide', 'cbc', 'runtime-1', 0)",
                params![self.conv_a, self.uid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversation_runtime_sources (user_id, authority, provider, \
                 runtime_session_id, conversation_id, registered_at) \
                 VALUES (?1, '', 'cbc', 'runtime-1', ?2, 1)",
                params![self.uid, self.conv_a],
            )
            .unwrap();
        }

        fn row(&self, conv: &str) -> Option<ExtDbMeta> {
            let conn = Connection::open(self.db_path()).unwrap();
            fetch_ext_row(&conn, self.uid, conv).unwrap()
        }

        fn meta(&self) -> (i64, i64) {
            let conn = Connection::open(self.db_path()).unwrap();
            let head: i64 = conn
                .query_row(
                    "SELECT head_revision FROM catalog_metadata WHERE singleton = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let updated: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM conversations WHERE updated_by = 'nexum'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            (head, updated)
        }

        fn list(&self) -> Value {
            list_ext_at("vscode-ext", &self.root).unwrap()
        }

        fn session(&self, conv: &str) -> Value {
            self.list()
                .get("sessions")
                .and_then(|v| v.as_array())
                .and_then(|a| {
                    a.iter()
                        .find(|s| s.get("convId").and_then(|v| v.as_str()) == Some(conv))
                        .cloned()
                })
                .expect("会话应在列表中")
        }
    }

    #[test]
    fn workspace_identity_matches_extension_format() {
        assert_eq!(
            path_to_file_uri("e:/project/KiCad-PCBpy").unwrap(),
            "file:///E%3A/project/KiCad-PCBpy"
        );
        let (key, uri, auth, display) = workspace_identity("e:/project/KiCad-PCBpy").unwrap();
        assert_eq!(key, "uri-v1:file:///E%3A/project/KiCad-PCBpy");
        assert_eq!(uri, "file:///E%3A/project/KiCad-PCBpy");
        assert!(auth.is_none());
        assert_eq!(display, "KiCad-PCBpy");
        assert_eq!(
            path_to_file_uri("C:/Users/a b/demo").unwrap(),
            "file:///C%3A/Users/a%20b/demo"
        );
        assert!(path_to_file_uri("relative/path").is_err());
    }

    #[test]
    fn ext_rename_and_pin_write_catalog_like_extension() {
        let fx = ExtFixture::new("rename");
        let key = fx.key(fx.conv_a);

        // 重命名
        let r = update_at(&fx.root, "vscode-ext", &key, &json!({ "title": "  新标题  " })).unwrap();
        assert_eq!(r["updated"], 1);
        assert_eq!(r["customTitle"], "新标题");
        let row = fx.row(fx.conv_a).unwrap();
        assert_eq!(row.custom_title.as_deref(), Some("新标题"));
        assert_eq!(row.revision, 11);
        let (head, updated_rows) = fx.meta();
        assert_eq!(head, 11);
        assert_eq!(updated_rows, 1);
        let s = fx.session(fx.conv_a);
        assert_eq!(s["title"], "新标题");
        assert_eq!(s["rawTitle"], "原始标题");
        assert_eq!(s["customTitle"], "新标题");
        assert_eq!(s["dbBacked"], true);

        // 置顶
        update_at(&fx.root, "vscode-ext", &key, &json!({ "pin": true })).unwrap();
        let row = fx.row(fx.conv_a).unwrap();
        assert!(row.pinned);
        assert!(row.pinned_at.is_some());
        assert_eq!(row.revision, 12);
        assert_eq!(fx.meta().0, 12);
        let s = fx.session(fx.conv_a);
        assert_eq!(s["pinned"], true);
        // 置顶会话排在列表最前
        assert_eq!(fx.list()["sessions"][0]["convId"], fx.conv_a);

        // 清空自定义标题 → 恢复默认标题
        update_at(&fx.root, "vscode-ext", &key, &json!({ "title": "   " })).unwrap();
        let row = fx.row(fx.conv_a).unwrap();
        assert!(row.custom_title.is_none());
        assert_eq!(fx.session(fx.conv_a)["title"], "原始标题");

        // 取消置顶
        update_at(&fx.root, "vscode-ext", &key, &json!({ "pin": false })).unwrap();
        let row = fx.row(fx.conv_a).unwrap();
        assert!(!row.pinned);
        assert!(row.pinned_at.is_none());
        assert_eq!(row.revision, 14);
    }

    #[test]
    fn ext_update_rejects_bad_input() {
        let fx = ExtFixture::new("bad");
        let key = fx.key(fx.conv_a);
        assert!(update_at(&fx.root, "vscode-ext", &key, &json!({})).is_err());
        assert!(update_at(&fx.root, "vscode-ext", &key, &json!({ "title": "x".repeat(121) })).is_err());
        assert!(update_at(&fx.root, "vscode-ext", &key, &json!({ "title": "a\nb" })).is_err());
        assert!(update_at(&fx.root, "codebuddy-cli", &fx.key(fx.conv_a), &json!({ "pin": true })).is_err());
        assert!(update_at(&fx.root, "vscode-ext", "bad-key", &json!({ "pin": true })).is_err());
    }

    #[test]
    fn ext_soft_delete_and_restore() {
        let fx = ExtFixture::new("soft");
        let key = fx.key(fx.conv_a);
        let r = delete_at(&fx.root, "vscode-ext", std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        let row = fx.row(fx.conv_a).unwrap();
        assert!(row.deleted_at.is_some());
        assert_eq!(row.revision, 11);
        let s = fx.session(fx.conv_a);
        assert!(s["deletedAt"].is_i64());

        // 重复软删不报错也不重复改版本
        let r = delete_at(&fx.root, "vscode-ext", std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 0);
        assert_eq!(fx.meta().0, 11);

        // 回收站中的会话不能重命名
        assert!(update_at(&fx.root, "vscode-ext", &key, &json!({ "title": "x" })).is_err());

        let r = restore_at(&fx.root, "vscode-ext", std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(fx.row(fx.conv_a).unwrap().deleted_at.is_none());
        let r = restore_at(&fx.root, "vscode-ext", &[key]).unwrap();
        assert_eq!(r["changed"], 0);
        assert!(fx.session(fx.conv_a)["deletedAt"].is_null());
    }

    #[test]
    fn ext_hard_delete_purges_rows_files_and_index_with_backup() {
        let fx = ExtFixture::new("hard");
        let key = fx.key(fx.conv_a);
        let r = hard_delete_keys(&fx.root, "vscode-ext", &[parse_ext_key("vscode-ext", &key).unwrap()], &fx.backup).unwrap();
        assert_eq!(r["changed"], 1);
        assert_eq!(r["filesRemoved"], 1);
        let backup = r["backup"].as_str().unwrap().to_string();
        assert!(Path::new(&backup).is_file(), "应先生成数据库备份");
        assert!(r["warnings"].as_array().unwrap().is_empty());

        // 数据库记录与关联表已清理
        assert!(fx.row(fx.conv_a).is_none());
        let conn = Connection::open(fx.db_path()).unwrap();
        let sources: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1",
                [fx.conv_a],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sources, 0);

        // 历史目录与索引条目已删除，current 顺延
        assert!(!fx.ws_dir().join(fx.conv_a).exists());
        let idx = read_json(&fx.ws_dir().join("index.json")).unwrap();
        let convs = idx["conversations"].as_array().unwrap();
        assert_eq!(convs.len(), 1);
        assert_eq!(convs[0]["id"], fx.conv_legacy);
        assert_eq!(idx["current"], fx.conv_legacy);
        assert!(!fx.list()["sessions"].as_array().unwrap().iter().any(|s| s["convId"] == fx.conv_a));
    }

    #[test]
    fn ext_legacy_index_only_session_is_materialized_on_first_write() {
        let fx = ExtFixture::new("legacy");
        assert!(fx.row(fx.conv_legacy).is_none());
        let s = fx.session(fx.conv_legacy);
        assert_eq!(s["dbBacked"], false);
        assert_eq!(s["canEdit"], true);
        assert_eq!(s["workspace"], "e:/project/demo");

        let key = fx.key(fx.conv_legacy);
        update_at(&fx.root, "vscode-ext", &key, &json!({ "title": "改名了", "pin": true })).unwrap();
        let row = fx.row(fx.conv_legacy).unwrap();
        assert_eq!(row.custom_title.as_deref(), Some("改名了"));
        assert!(row.pinned);
        assert_eq!(row.revision, 13); // 补建记录 +1、改名 +1、置顶 +1（head 从 10 起）
        let conn = Connection::open(fx.db_path()).unwrap();
        let (workspace, wkey, wuri, wdisplay, provider, runtime_id): (
            String,
            String,
            String,
            String,
            String,
            String,
        ) = conn
            .query_row(
                "SELECT workspace, workspace_key, workspace_uri, workspace_display_name, \
                 runtime_provider, runtime_session_id FROM conversations WHERE id = ?1",
                [fx.conv_legacy],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(workspace, "e:/project/demo");
        assert_eq!(wkey, "uri-v1:file:///E%3A/project/demo");
        assert_eq!(wuri, "file:///E%3A/project/demo");
        assert_eq!(wdisplay, "demo");
        assert_eq!(provider, EXT_IDE_MAIN_RUNTIME_PROVIDER);
        assert_eq!(runtime_id, fx.conv_legacy);
        let s = fx.session(fx.conv_legacy);
        assert_eq!(s["title"], "改名了");
        assert_eq!(s["dbBacked"], true);
    }

}
