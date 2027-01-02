//! CodeBuddy 扩展会话的只读编排：列表与正文。
//!
//! 两代存储同时兼容：
//! - 旧版 `history/<wsHash>/<convId>/messages/*.json`（含只存在于历史索引里的会话）；
//! - 插件 5.1 的 `codebuddy.db.conversations` 目录记录 + `~/.codebuddy/projects/<cwd>/<convId>.jsonl` 正文。

use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::domain::transcript::{
    clean_user_text, content_text, paginate_transcript, parse_transcript, question_index,
};

use super::ext_ops::{composite_key, source_label, ExtOpsEnv};
use super::legacy::{
    clean_ext_user_text, decode_ns_workspace, ext_workspace_of_conv, extract_workspace_hint,
    load_ext_db_meta, parse_ts, read_conv_index, read_ext_message, read_json,
    read_legacy_transcript, truncate_chars,
};
use super::paths::{
    ext_jsonl_path, ext_segment, ext_workspace_hash, resolve_ext_jsonl,
};
use super::state::load_local_state;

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

/// 单个 5.1 JSONL 会话的扫描摘要（与 CLI 侧读取规则一致，仅供扩展列表补录使用）。
struct ExtCliInfo {
    title: Option<String>,
    custom_title: Option<String>,
    cwd: Option<String>,
    created_at: i64,
    last_ts: i64,
    message_count: usize,
    first_user_text: Option<String>,
}

/// 扫描单个 jsonl 会话：只解析 `session-meta` / `ai-title` / `custom-title` / `message` 行。
fn scan_cli_session(path: &Path) -> ExtCliInfo {
    let mut info = ExtCliInfo {
        title: None,
        custom_title: None,
        cwd: None,
        created_at: 0,
        last_ts: 0,
        message_count: 0,
        first_user_text: None,
    };
    let Ok(file) = std::fs::File::open(path) else {
        return info;
    };
    let mut reader = std::io::BufReader::with_capacity(256 * 1024, file);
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
        let maybe_custom = trimmed.contains("custom-title");
        let is_meta = trimmed.contains("\"type\":\"session-meta\"");
        let is_title = trimmed.contains("\"type\":\"ai-title\"");
        let is_msg = trimmed.contains("\"type\":\"message\"");
        if !is_meta && !is_title && !is_msg && !maybe_custom {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match obj.get("type").and_then(|v| v.as_str()) {
            Some("session-meta") => {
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
            Some("custom-title") => {
                // 取最后一条非空的 custom-title（与扩展 / CLI 读取规则一致）
                if let Some(t) = obj
                    .get("customTitle")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    info.custom_title = Some(t.to_string());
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
            Some("ai-title") => {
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
            Some("message") => {}
            _ => continue,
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

/// 扩展会话列表。`ext_root` 缺失时返回 `found = false` 的空列表（与旧宿主一致）。
pub(crate) fn list_ext(env: &ExtOpsEnv, source: &str) -> Result<Value, String> {
    let Some(root) = env.ext_root.as_deref() else {
        return Ok(json!({
            "source": source,
            "sourceLabel": source_label(source),
            "found": false,
            "root": null,
            "total": 0,
            "sessions": [],
        }));
    };
    list_ext_at(source, root, &env.cli_projects, &env.state_path)
}

pub(crate) fn list_ext_at(
    source: &str,
    root: &Path,
    cli_projects: &Path,
    state_path: &Path,
) -> Result<Value, String> {
    let segment = ext_segment(source).unwrap_or("VSCode");
    let state = load_local_state(state_path);
    let sessions_state = state.get("sessions").and_then(|v| v.as_object());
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
            // 该账号下已有的命名空间目录（真实数据里 ns 就是 uid 本身）；db-only 会话复用第一个，
            // 保证 session_key 与后续写操作（编辑 / 删除 / 迁移）在同一套定位规则下。
            // 优先选「非工作区路径编码」的命名空间（如 uid 本身），避免多 ns 并存时
            // db-only 会话挂到 base64 工作区 ns，导致后续迁移重算 ns 出错。
            let ns_default = ns_dirs
                .iter()
                .find_map(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| decode_ns_workspace(s).is_none())
                        .map(str::to_string)
                })
                .or_else(|| {
                    ns_dirs
                        .iter()
                        .find_map(|p| p.file_name().and_then(|s| s.to_str()).map(str::to_string))
                })
                .unwrap_or_else(|| uid.clone());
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
                    let mut conv_list: Vec<Value> = convs.clone();
                    // 追加本地暂存（软删）的旧版索引会话，便于在回收站里查看 / 恢复 / 彻底删除
                    let prefix = format!("{source}|{uid}|{ns}|{ws}|");
                    if let Some(map) = sessions_state {
                        for (k, ov) in map {
                            if !k.starts_with(&prefix) {
                                continue;
                            }
                            let Some(stash) = ov.get("stash").filter(|v| v.is_object()) else {
                                continue;
                            };
                            let stash_id = stash.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            if stash_id.is_empty() {
                                continue;
                            }
                            if conv_list
                                .iter()
                                .any(|c| c.get("id").and_then(|v| v.as_str()) == Some(stash_id))
                            {
                                continue;
                            }
                            conv_list.push(stash.clone());
                        }
                    }
                    for conv in &conv_list {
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
                        let idx_is_custom = conv.get("nameSource").and_then(|v| v.as_str())
                            == Some("user")
                            && !idx_name.is_empty();
                        let mut db_title = meta
                            .and_then(|m| m.title.as_deref())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let mut workspace = meta
                            .and_then(|m| m.workspace.clone())
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| ns_workspace.clone());
                        let session_key = composite_key(source, &uid, &ns, &ws, conv_id);
                        let ov = sessions_state.and_then(|m| m.get(&session_key));
                        let mut first_user_text: Option<String> = None;
                        if (idx_name.is_empty() && db_title.is_none())
                            || workspace.is_none()
                            || idx_is_custom
                        {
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
                        let first_line_title = first_user_text
                            .as_deref()
                            .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                            .filter(|t| !t.is_empty());
                        // 自动（默认）标题：历史索引的自动名 → 扩展目录标题 → 首条用户消息
                        let mut auto_title = if idx_is_custom {
                            None
                        } else if !idx_name.is_empty() {
                            Some(idx_name.clone())
                        } else {
                            db_title.clone()
                        };
                        if auto_title.is_none() {
                            auto_title = ov
                                .and_then(|v| v.get("baseName"))
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                        }
                        if auto_title.is_none() {
                            auto_title = db_title.take().or_else(|| first_line_title.clone());
                        }
                        let auto_title = auto_title.unwrap_or_else(|| "未命名会话".to_string());
                        let db_custom = meta
                            .and_then(|m| m.custom_title.as_deref())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let local_custom = ov
                            .and_then(|v| v.get("customTitle"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        // 目录记录中的 custom_title 优先；旧版仅索引会话使用索引 nameSource=user / 本地记录
                        let custom_title = if meta.is_some() {
                            db_custom
                        } else {
                            local_custom.or_else(|| idx_is_custom.then(|| idx_name.clone()))
                        };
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
                        let (pinned, pinned_at, deleted_at, archived) = match meta {
                            Some(m) => (
                                m.pinned,
                                m.pinned_at,
                                m.deleted_at,
                                m.archived_at.is_some(),
                            ),
                            None => (
                                ov.and_then(|v| v.get("pinned"))
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false),
                                ov.and_then(|v| v.get("pinnedAt")).and_then(|v| v.as_i64()),
                                ov.and_then(|v| v.get("deletedAt")).and_then(|v| v.as_i64()),
                                false,
                            ),
                        };
                        sessions.push(json!({
                            "id": session_key,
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
                            "pinned": pinned,
                            "pinnedAt": pinned_at,
                            "deletedAt": deleted_at,
                            "archived": archived,
                            "dbBacked": meta.is_some(),
                            "dirExists": conv_dir.is_dir(),
                            "canEdit": true,
                        }));
                    }
                }
            }

            // 插件 5.1（catalog 版）会话：目录记录只在 `codebuddy.db`，正文在
            // `~/.codebuddy/projects/<cwd 编码>/<convId>.jsonl`，旧版 `history` 索引里没有条目。
            // 按 db 行补录，保证 5.1 会话在会话管理 / 空间归属 / 去重里统一可见。
            if !db_meta.is_empty() {
                let mut known_ids: HashSet<String> = sessions
                    .iter()
                    .filter(|s| s.get("uid").and_then(Value::as_str) == Some(uid.as_str()))
                    .filter_map(|s| {
                        s.get("convId").and_then(Value::as_str).map(str::to_string)
                    })
                    .collect();
                let mut db_ids: Vec<&String> = db_meta.keys().collect();
                db_ids.sort();
                for conv_id in db_ids {
                    if !known_ids.insert(conv_id.clone()) {
                        continue;
                    }
                    let meta = &db_meta[conv_id];
                    let Some(workspace) = meta
                        .workspace
                        .clone()
                        .map(|w| w.trim().to_string())
                        .filter(|w| !w.is_empty())
                    else {
                        continue;
                    };
                    let ws = ext_workspace_hash(&workspace);
                    let ns = ns_default.clone();
                    let session_key = composite_key(source, &uid, &ns, &ws, conv_id);
                    let jsonl = ext_jsonl_path(cli_projects, &workspace, conv_id);
                    let jsonl_exists = jsonl.is_file();
                    let conv_dir = root
                        .join(&uid)
                        .join(segment)
                        .join(&ns)
                        .join("history")
                        .join(&ws)
                        .join(conv_id);
                    let cli = if jsonl_exists {
                        Some(scan_cli_session(&jsonl))
                    } else {
                        None
                    };
                    let (msg_count, first_line_title) = match &cli {
                        Some(info) => (
                            info.message_count,
                            info.first_user_text
                                .as_deref()
                                .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                                .filter(|t| !t.is_empty()),
                        ),
                        None => {
                            let (count, first_id) = read_conv_index(&conv_dir);
                            let title = first_id
                                .and_then(|mid| read_ext_message(&conv_dir, &mid))
                                .map(|m| clean_ext_user_text(&m.text))
                                .map(|t| {
                                    let first = t.lines().next().unwrap_or(t.as_str()).to_string();
                                    truncate_chars(&first, 60)
                                })
                                .filter(|t| !t.is_empty());
                            (count, title)
                        }
                    };
                    let custom_title = meta
                        .custom_title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let db_title = meta
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let cli_title = cli.as_ref().and_then(|i| i.title.clone());
                    let auto_title = db_title
                        .or(cli_title)
                        .or(first_line_title)
                        .unwrap_or_else(|| "未命名会话".to_string());
                    let title = custom_title.clone().unwrap_or_else(|| auto_title.clone());
                    let mut created_at = meta.created_at;
                    if created_at <= 0 {
                        created_at = cli.as_ref().map(|i| i.created_at).unwrap_or(0);
                    }
                    let mut last_message_at = meta.last_message_at;
                    if last_message_at <= 0 {
                        last_message_at = cli.as_ref().map(|i| i.last_ts).unwrap_or(created_at);
                    }
                    if last_message_at <= 0 {
                        last_message_at = created_at;
                    }
                    sessions.push(json!({
                        "id": session_key,
                        "convId": conv_id,
                        "source": source,
                        "uid": uid,
                        "accountLabel": uid_label(&uid),
                        "title": title,
                        "rawTitle": auto_title,
                        "customTitle": custom_title,
                        "workspace": workspace,
                        "cwdLabel": last_segment(&workspace),
                        "workspaceHash": ws,
                        "createdAt": created_at,
                        "lastMessageAt": last_message_at,
                        "messageCount": msg_count,
                        "type": "craft",
                        "model": Value::Null,
                        "pinned": meta.pinned,
                        "pinnedAt": meta.pinned_at,
                        "deletedAt": meta.deleted_at,
                        "archived": meta.archived_at.is_some(),
                        "dbBacked": true,
                        "dirExists": jsonl_exists || conv_dir.is_dir(),
                        "canEdit": true,
                    }));
                }
            }
        }
    }

    // 同一条会话可能因为历史迁移残留，同时挂在多个哈希目录的索引里（旧的那条往往
    // 读不到正文、也没有工作区）。按 convId 去重：优先保留「正文目录存在 > 有工作区 > 有目录记录」
    // 的那一份，避免列表里出现重复 / 空壳会话。
    fn rank(s: &Value) -> (bool, bool, bool) {
        (
            s.get("dirExists").and_then(Value::as_bool).unwrap_or(false),
            s.get("workspace")
                .and_then(Value::as_str)
                .map(|w| !w.trim().is_empty())
                .unwrap_or(false),
            s.get("dbBacked").and_then(Value::as_bool).unwrap_or(false),
        )
    }
    // P1：去重 key 必须带 uid（与上方按 uid 过滤的 known_ids 同源），避免多账号同 cid 被合并
    let mut best: HashMap<(String, String), Value> = HashMap::new();
    for s in sessions {
        let id = s
            .get("convId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            continue;
        }
        let uid = s
            .get("uid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match best.get(&(uid.clone(), id.clone())) {
            Some(prev) if rank(prev) >= rank(&s) => {}
            _ => {
                best.insert((uid, id), s);
            }
        }
    }
    let mut sessions: Vec<Value> = best.into_values().collect();

    sessions.sort_by(|a, b| {
        let pa = a["pinned"].as_bool().unwrap_or(false);
        let pb = b["pinned"].as_bool().unwrap_or(false);
        pb.cmp(&pa)
            .then_with(|| {
                let ta = a["lastMessageAt"].as_i64().unwrap_or(0);
                let tb = b["lastMessageAt"].as_i64().unwrap_or(0);
                tb.cmp(&ta)
            })
            .then_with(|| {
                a.get("uid")
                    .and_then(Value::as_str)
                    .cmp(&b.get("uid").and_then(Value::as_str))
            })
            .then_with(|| {
                a.get("id")
                    .and_then(Value::as_str)
                    .cmp(&b.get("id").and_then(Value::as_str))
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

fn transcript_payload(
    source: &str,
    session_id: &str,
    found: bool,
    all: Vec<Value>,
    before: Option<usize>,
    limit: Option<usize>,
) -> Value {
    let questions = if before.is_none() {
        question_index(&all)
    } else {
        Vec::new()
    };
    let (messages, total, has_more, next_cursor) = paginate_transcript(all, before, limit);
    json!({
        "source": source,
        "sessionId": session_id,
        "found": found,
        "messages": messages,
        "questions": questions,
        "count": messages.len(),
        "totalMessages": total,
        "hasMore": has_more,
        "nextCursor": next_cursor,
    })
}

/// 解析扩展会话正文（全量有效消息，分页交给 [`transcript_payload`]）。
/// 兼容两代存储：插件 5.1 的 `~/.codebuddy/projects/<cwd>/<convId>.jsonl` 优先；
/// 老格式 `history/<ws>/<convId>/messages/*.json` 作为回退。
///
/// 5.1 正文与旧版正文都按 `uid / workspace` 归属定位，绝不只凭裸 `convId` 全局匹配。
#[allow(clippy::too_many_arguments)]
pub(crate) fn transcript_ext_at(
    env: &ExtOpsEnv,
    source: &str,
    uid: &str,
    ns: &str,
    ws: &str,
    conv_id: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Value {
    let session_id = composite_key(source, uid, ns, ws, conv_id);
    let Some(root) = env.ext_root.as_deref() else {
        return transcript_payload(source, &session_id, false, Vec::new(), before, limit);
    };
    // 5.1：正文已转为 jsonl（与 CLI 同一套解析器）；与 list_ext_at 同源按归属精确命中，
    // 避免同 cid 多份 jsonl（迁移残留 / 跨 uid / CLI 共享）串台。
    let workspace = ext_workspace_of_conv(root, source, uid, ns, ws, conv_id);
    if let Some(jsonl) = resolve_ext_jsonl(&env.cli_projects, workspace.as_deref(), conv_id) {
        let all = match std::fs::File::open(&jsonl) {
            Ok(f) => parse_transcript(std::io::BufReader::with_capacity(256 * 1024, f)),
            Err(_) => Vec::new(),
        };
        return transcript_payload(source, &session_id, true, all, before, limit);
    }
    let segment = ext_segment(source).unwrap_or("VSCode");
    let conv_dir = root
        .join(uid)
        .join(segment)
        .join(ns)
        .join("history")
        .join(ws)
        .join(conv_id);
    if !conv_dir.is_dir() {
        return transcript_payload(source, &session_id, false, Vec::new(), before, limit);
    }
    let all = read_legacy_transcript(&conv_dir);
    transcript_payload(source, &session_id, true, all, before, limit)
}
