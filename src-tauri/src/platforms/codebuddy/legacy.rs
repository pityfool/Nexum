//! 旧版 CodeBuddy 扩展历史（`history/<ws>/<conv>/messages/*.json`）的只读访问。

use std::collections::HashMap;
use std::path::Path;

use base64::{engine::general_purpose, Engine as _};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::domain::transcript::{clean_user_text, strip_blocks};

use super::paths::{ext_conv_dir, ext_db_path, ext_ws_dir, ExtKey};

pub(crate) const EXT_UPDATED_BY: &str = "nexum";
/// 旧版 history 目录会话：插件按此 provider 触发 legacy 转换读取旧目录正文。
pub(crate) const EXT_IDE_MAIN_RUNTIME_PROVIDER: &str = "codebuddy-ide-4";
pub(crate) const MAX_EXT_TITLE_CHARS: usize = 120;

pub(crate) fn db_err(e: rusqlite::Error) -> String {
    format!("扩展会话库操作失败：{e}")
}

pub(crate) fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 统一时间戳：兼容毫秒整数、数字字符串与 ISO 8601 字符串。
pub(crate) fn parse_ts(v: Option<&Value>) -> i64 {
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

pub(crate) fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// 扩展的命名空间有时是 base64 编码的工作区路径（如 `default` 账号）。
pub(crate) fn decode_ns_workspace(ns: &str) -> Option<String> {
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
pub(crate) fn extract_workspace_hint(text: &str) -> Option<String> {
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
pub(crate) fn clean_ext_user_text(raw: &str) -> String {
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
#[derive(Clone, Debug)]
pub(crate) struct ExtDbMeta {
    pub(crate) workspace: Option<String>,
    pub(crate) display_name: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) custom_title: Option<String>,
    pub(crate) pinned: bool,
    pub(crate) pinned_at: Option<i64>,
    pub(crate) deleted_at: Option<i64>,
    pub(crate) archived_at: Option<i64>,
    pub(crate) revision: i64,
    pub(crate) created_at: i64,
    pub(crate) last_message_at: i64,
    pub(crate) runtime_provider: String,
}

/// 读取扩展 `codebuddy.db` 的会话元数据：`convId -> ExtDbMeta`。
/// 只读打开；数据库不存在 / 被占用 / 结构不同时静默返回空表。
pub(crate) fn load_ext_db_meta(db: &Path) -> HashMap<String, ExtDbMeta> {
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
         deleted_at, archived_at, revision, created_at, last_message_at, runtime_provider \
         FROM conversations",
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
                    created_at: r.get::<_, Option<i64>>(10)?.unwrap_or(0),
                    last_message_at: r.get::<_, Option<i64>>(11)?.unwrap_or(0),
                    runtime_provider: r
                        .get::<_, Option<String>>(12)?
                        .unwrap_or_else(|| EXT_IDE_MAIN_RUNTIME_PROVIDER.to_string()),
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
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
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
                        created_at: 0,
                        last_message_at: 0,
                        runtime_provider: EXT_IDE_MAIN_RUNTIME_PROVIDER.to_string(),
                    },
                );
            }
        }
    }
    out
}

/// 扩展单条消息文件解析结果。
#[derive(Clone, Debug)]
pub(crate) struct ExtMessage {
    pub(crate) role: String,
    pub(crate) text: String,
    pub(crate) timestamp: i64,
    pub(crate) helper: bool,
}

/// 解析 `messages/<id>.json`：外层 JSON 的 `message` 是字符串化 JSON，需要二次解析。
pub(crate) fn read_ext_message(conv_dir: &Path, msg_id: &str) -> Option<ExtMessage> {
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
pub(crate) fn read_conv_index(conv_dir: &Path) -> (usize, Option<String>) {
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

/// 读取旧版会话正文，返回统一的 `{ role, text, timestamp }` 消息列表。
///
/// 与旧引擎的 `transcript_ext_at` 同口径：跳过 tool 角色、helper 消息与空文本，
/// 用户消息按 CodeBuddy 上下文规则清洗，assistant 文本只做 trim。
pub(crate) fn read_legacy_transcript(conv_dir: &Path) -> Vec<Value> {
    let index = read_json(&conv_dir.join("index.json"));
    let entries = index
        .as_ref()
        .and_then(|v| v.get("messages"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut all: Vec<Value> = Vec::new();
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
        let Some(msg) = read_ext_message(conv_dir, mid) else {
            continue;
        };
        if msg.helper || (msg.role != "user" && msg.role != "assistant") {
            continue;
        }
        let text = if msg.role == "user" {
            clean_ext_user_text(&msg.text)
        } else {
            msg.text.trim().to_string()
        };
        if text.is_empty() {
            continue;
        }
        let ts = (msg.timestamp > 0).then_some(msg.timestamp);
        all.push(json!({ "role": msg.role, "text": text, "timestamp": ts }));
    }
    all
}

/// 与列表 / 写操作 / 迁移同源的工作区判定顺序：
/// db 行 `workspace` → 命名空间解码 → 首条用户消息的 `Workspace Folder:` 提示。
pub(crate) fn ext_workspace_of_conv(
    root: &Path,
    source: &str,
    uid: &str,
    ns: &str,
    ws: &str,
    conv_id: &str,
) -> Option<String> {
    let db_ws = ext_db_path(root, source, uid)
        .ok()
        .filter(|p| p.is_file())
        .and_then(|dbp| {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            Connection::open_with_flags(dbp, flags).ok()
        })
        .and_then(|conn| fetch_ext_row(&conn, uid, conv_id).ok().flatten())
        .and_then(|r| r.workspace);
    db_ws
        .filter(|w| !w.trim().is_empty())
        .or_else(|| decode_ns_workspace(ns))
        .or_else(|| {
            let key = ExtKey {
                uid: uid.to_string(),
                ns: ns.to_string(),
                ws: ws.to_string(),
                conv_id: conv_id.to_string(),
            };
            let conv_dir = ext_conv_dir(root, source, &key).ok()?;
            let (_count, first_id) = read_conv_index(&conv_dir);
            let mid = first_id?;
            let msg = read_ext_message(&conv_dir, &mid)?;
            extract_workspace_hint(&msg.text)
        })
}

/// 历史索引与正文里能拿到的会话信息（用于列表兜底与补建目录记录）。
#[derive(Clone, Debug)]
pub(crate) struct ExtConvCtx {
    pub(crate) name: String,
    pub(crate) created_at: i64,
    pub(crate) last_message_at: i64,
    pub(crate) kind: String,
    pub(crate) workspace: Option<String>,
    pub(crate) conv_dir_exists: bool,
}

pub(crate) fn inspect_ext_conv(
    root: &Path,
    source: &str,
    key: &ExtKey,
) -> Result<ExtConvCtx, String> {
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
        // 插件 5.1（catalog 版）的会话只落在 `codebuddy.db` + 5.1 jsonl，历史目录下没有
        // 索引条目也没有正文目录；这里用目录记录兜底，让写操作照常可用。
        if let Ok(dbp) = ext_db_path(root, source, &key.uid) {
            if dbp.is_file() {
                let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                if let Ok(conn) = Connection::open_with_flags(&dbp, flags) {
                    if let Ok(Some(row)) = fetch_ext_row(&conn, &key.uid, &key.conv_id) {
                        let workspace = row
                            .workspace
                            .clone()
                            .filter(|w| !w.trim().is_empty())
                            .or_else(|| decode_ns_workspace(&key.ns));
                        let name = row
                            .custom_title
                            .clone()
                            .or_else(|| row.title.clone())
                            .unwrap_or_default();
                        let created_at = row.created_at;
                        let mut last_message_at = row.last_message_at;
                        if last_message_at <= 0 {
                            last_message_at = created_at;
                        }
                        return Ok(ExtConvCtx {
                            name,
                            created_at,
                            last_message_at,
                            kind: "craft".to_string(),
                            workspace,
                            conv_dir_exists: false,
                        });
                    }
                }
            }
        }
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

pub(crate) fn fetch_ext_row(
    conn: &Connection,
    uid: &str,
    conv_id: &str,
) -> Result<Option<ExtDbMeta>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT workspace, workspace_display_name, title, custom_title, pinned, pinned_at, \
             deleted_at, archived_at, revision, created_at, last_message_at, runtime_provider \
             FROM conversations \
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
            created_at: r.get::<_, Option<i64>>(9).map_err(db_err)?.unwrap_or(0),
            last_message_at: r.get::<_, Option<i64>>(10).map_err(db_err)?.unwrap_or(0),
            runtime_provider: r
                .get::<_, Option<String>>(11)
                .map_err(db_err)?
                .unwrap_or_else(|| EXT_IDE_MAIN_RUNTIME_PROVIDER.to_string()),
        })),
        None => Ok(None),
    }
}

/// 与扩展 `nextRevision` 一致：`head_revision + 1` 并返回新值。
pub(crate) fn next_revision(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "UPDATE catalog_metadata SET head_revision = head_revision + 1 \
         WHERE singleton = 1 RETURNING head_revision",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map_err(|e| format!("无法更新扩展会话目录版本（catalog_metadata）：{e}"))
}
