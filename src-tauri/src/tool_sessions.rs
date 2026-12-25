//! 其它工具平台（VS Code CodeBuddy 扩展 / CodeBuddy CLI / CodeBuddy IDE）的会话浏览（只读）。
//!
//! - VS Code 插件与 CodeBuddy IDE：`%LOCALAPPDATA%\CodeBuddyExtension\Data\<uid>\<VSCode|CodeBuddyIDE>\<ns>\history\<wsHash>\...`
//!   - 列表：`<wsHash>/index.json` 的 `conversations`（id / name / type / createdAt / lastMessageAt）
//!   - 消息数：`<wsHash>/<convId>/index.json` 的 `messages`（跳过 `tool` 角色）
//!   - 正文：`<wsHash>/<convId>/messages/<msgId>.json`（`message` 为字符串化 JSON，`extra.isHelperMessage` 过滤辅助消息）
//! - CodeBuddy CLI：`~/.codebuddy/projects/<编码 cwd>/<sessionId>.jsonl`（`type == "message"` 行）
//!
//! 约束：只读，不修改任何文件；列表按最近消息时间倒序。

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose, Engine as _};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};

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

/// 读取扩展 `codebuddy.db` 的会话元数据：`convId -> (workspace, displayName)`。
/// 只读打开；数据库不存在 / 被占用 / 结构不同时静默返回空表。
fn load_ext_db_meta(db: &Path) -> HashMap<String, (Option<String>, Option<String>)> {
    let mut out = HashMap::new();
    if !db.is_file() {
        return out;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db, flags) else {
        return out;
    };
    let full = conn.prepare("SELECT id, workspace, workspace_display_name FROM conversations");
    if let Ok(mut stmt) = full {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        }) {
            for (id, workspace, name) in rows.flatten() {
                out.insert(id, (workspace, name));
            }
        }
        return out;
    }
    // 旧版本数据库可能没有 workspace_display_name 列
    if let Ok(mut stmt) = conn.prepare("SELECT id, workspace FROM conversations") {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        }) {
            for (id, workspace) in rows.flatten() {
                out.insert(id, (workspace, None));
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
    let segment = ext_segment(source).unwrap_or("VSCode");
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
    let mut sessions: Vec<Value> = Vec::new();
    let mut total_convs = 0usize;

    if root.is_dir() {
        let mut uid_dirs: Vec<PathBuf> = std::fs::read_dir(&root)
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
                        let conv_dir = ws_dir.join(conv_id);
                        let (msg_count, first_user_id) = read_conv_index(&conv_dir);
                        let mut name = conv
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let mut workspace = db_meta
                            .get(conv_id)
                            .and_then(|(ws_path, _)| ws_path.clone())
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| ns_workspace.clone());
                        let mut first_user_text: Option<String> = None;
                        if name.is_empty() || workspace.is_none() {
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
                        if name.is_empty() {
                            name = first_user_text
                                .as_deref()
                                .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                                .filter(|t| !t.is_empty())
                                .unwrap_or_else(|| "未命名会话".to_string());
                        }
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
                            "title": name,
                            "workspace": workspace,
                            "cwdLabel": cwd_label,
                            "workspaceHash": ws,
                            "createdAt": created_at,
                            "lastMessageAt": last_message_at,
                            "messageCount": msg_count,
                            "type": kind,
                            "model": model,
                        }));
                    }
                }
            }
        }
    }

    sessions.sort_by(|a, b| {
        let ta = a["lastMessageAt"].as_i64().unwrap_or(0);
        let tb = b["lastMessageAt"].as_i64().unwrap_or(0);
        tb.cmp(&ta)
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
                    "workspace": info.cwd,
                    "cwdLabel": cwd_label,
                    "workspaceHash": proj,
                    "createdAt": created_at,
                    "lastMessageAt": last_message_at,
                    "messageCount": info.message_count,
                    "type": "craft",
                    "model": null,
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
}
