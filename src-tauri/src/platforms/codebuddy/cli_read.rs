//! CodeBuddy CLI 会话的列表 / 扫描 / 正文读取。
//!
//! 只读：扫描 `~/.codebuddy/projects/<proj>/<sid>.jsonl`，解析
//! `session-meta` / `ai-title` / `custom-title` / `message` 行；正文复用
//! `crate::transcript` 的解析与分页。回收站里的会话由本地状态 `cliTrash` 快照展示。

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::domain::transcript::{
    clean_user_text, content_text, paginate_transcript, parse_transcript, question_index,
};

use super::cli_ops::{CliOpsEnv, SOURCE_CODEBUDDY_CLI};
use super::ext_ops::{composite_key, source_label};
use super::legacy::{parse_ts, truncate_chars};
use super::state::load_local_state;

/// 单个 CLI 会话 jsonl 的扫描结果。
pub(crate) struct CliInfo {
    pub(crate) title: Option<String>,
    pub(crate) custom_title: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) last_ts: i64,
    pub(crate) message_count: usize,
    pub(crate) first_user_text: Option<String>,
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

/// 扫描单个 CLI 会话 jsonl：只解析 `session-meta` / `ai-title` / `custom-title` / `message` 行。
pub(crate) fn scan_cli_session(path: &Path) -> CliInfo {
    let mut info = CliInfo {
        title: None,
        custom_title: None,
        cwd: None,
        created_at: 0,
        last_ts: 0,
        message_count: 0,
        first_user_text: None,
    };
    let Ok(file) = File::open(path) else {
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

/// CLI 会话的自动标题：`ai-title` → 首条用户消息 → 未命名会话。
pub(crate) fn cli_auto_title(info: &CliInfo) -> String {
    info.title
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| {
            info.first_user_text
                .as_deref()
                .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                .filter(|t| !t.is_empty())
        })
        .unwrap_or_else(|| "未命名会话".to_string())
}

/// 列出 CodeBuddy CLI 会话（置顶优先、最近消息时间倒序），含回收站快照。
pub(crate) fn list_cli(env: &CliOpsEnv) -> Result<Value, String> {
    let root = &env.cli_projects;
    let state = load_local_state(&env.state_path);
    let sessions_state = state.get("sessions").and_then(|v| v.as_object());
    let mut sessions: Vec<Value> = Vec::new();
    if root.is_dir() {
        let mut proj_dirs: Vec<PathBuf> = std::fs::read_dir(root)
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
                if info.message_count == 0
                    && info.title.is_none()
                    && info.custom_title.is_none()
                {
                    continue;
                }
                let cwd_label = info.cwd.as_deref().map(last_segment);
                let auto_title = cli_auto_title(&info);
                let custom_title = info.custom_title.clone().filter(|t| !t.is_empty());
                let title = custom_title
                    .clone()
                    .unwrap_or_else(|| auto_title.clone());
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
                let key = composite_key(SOURCE_CODEBUDDY_CLI, "", &proj, "", sid);
                let ov = sessions_state.and_then(|m| m.get(&key));
                let pinned = ov
                    .and_then(|v| v.get("pinned"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let pinned_at = ov.and_then(|v| v.get("pinnedAt")).and_then(|v| v.as_i64());
                sessions.push(json!({
                    "id": key,
                    "convId": sid,
                    "source": SOURCE_CODEBUDDY_CLI,
                    "uid": "",
                    "accountLabel": "本机",
                    "title": title,
                    "rawTitle": auto_title,
                    "customTitle": custom_title,
                    "workspace": info.cwd,
                    "cwdLabel": cwd_label,
                    "workspaceHash": proj,
                    "createdAt": created_at,
                    "lastMessageAt": last_message_at,
                    "messageCount": info.message_count,
                    "type": "craft",
                    "model": null,
                    "pinned": pinned,
                    "pinnedAt": pinned_at,
                    "deletedAt": null,
                    "archived": false,
                    "dbBacked": false,
                    "canEdit": true,
                }));
            }
        }
    }
    // 回收站里的 CLI 会话（文件已移入 Nexum 回收站目录，列表里用快照展示）
    if let Some(trash) = state.get("cliTrash").and_then(|v| v.as_object()) {
        for (key, t) in trash {
            let Some(sid) = t.get("sid").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(proj) = t.get("proj").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
            else {
                continue;
            };
            let custom_title = t
                .get("customTitle")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let raw_title = t
                .get("rawTitle")
                .and_then(|v| v.as_str())
                .unwrap_or("未命名会话")
                .to_string();
            let title = custom_title.clone().unwrap_or_else(|| raw_title.clone());
            let ov = sessions_state.and_then(|m| m.get(key));
            let workspace = t.get("workspace").and_then(|v| v.as_str());
            sessions.push(json!({
                "id": key,
                "convId": sid,
                "source": SOURCE_CODEBUDDY_CLI,
                "uid": "",
                "accountLabel": "本机",
                "title": title,
                "rawTitle": raw_title,
                "customTitle": custom_title,
                "workspace": workspace,
                "cwdLabel": workspace.map(last_segment),
                "workspaceHash": proj,
                "createdAt": t.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(0),
                "lastMessageAt": t.get("lastMessageAt").and_then(|v| v.as_i64()).unwrap_or(0),
                "messageCount": t.get("messageCount").and_then(|v| v.as_u64()).unwrap_or(0),
                "type": t.get("type").and_then(|v| v.as_str()).unwrap_or("craft"),
                "model": null,
                "pinned": ov.and_then(|v| v.get("pinned")).and_then(|v| v.as_bool()).unwrap_or(false),
                "pinnedAt": ov.and_then(|v| v.get("pinnedAt")).and_then(|v| v.as_i64()),
                "deletedAt": t.get("deletedAt").and_then(|v| v.as_i64()),
                "archived": false,
                "dbBacked": false,
                "canEdit": true,
            }));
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
        "source": SOURCE_CODEBUDDY_CLI,
        "sourceLabel": source_label(SOURCE_CODEBUDDY_CLI),
        "found": !sessions.is_empty(),
        "root": root.to_string_lossy().to_string(),
        "total": sessions.len(),
        "sessions": sessions,
    }))
}

/// 工具会话正文 payload（与宿主 `tool_sessions::tool_transcript_payload` 同形）。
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

/// 解析 CodeBuddy CLI 会话正文（jsonl，复用 WorkBuddy 的 transcript 解析器）。
pub(crate) fn transcript_cli_at(
    projects_root: &Path,
    proj: &str,
    sid: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Value {
    let path = projects_root.join(proj).join(format!("{sid}.jsonl"));
    let all = match File::open(&path) {
        Ok(f) => parse_transcript(BufReader::with_capacity(256 * 1024, f)),
        Err(_) => Vec::new(),
    };
    transcript_payload(
        SOURCE_CODEBUDDY_CLI,
        &composite_key(SOURCE_CODEBUDDY_CLI, "", proj, "", sid),
        path.is_file(),
        all,
        before,
        limit,
    )
}

/// 宿主 `transcript` 适配器入口：校验 5 段复合键的定位段后读取正文。
///
/// 错误文案与宿主 `tool_sessions::transcript` / `transcript_cli_ad` 保持一致；
/// 找不到会话文件时返回 `found = false`，不报错。
pub(crate) fn transcript_cli(
    env: &CliOpsEnv,
    session_key: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    let key = session_key.trim();
    if key.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != 5 {
        return Err("会话 id 格式无效".to_string());
    }
    if !parts[0].is_empty() && parts[0] != SOURCE_CODEBUDDY_CLI {
        return Err("会话来源与 id 不匹配".to_string());
    }
    let (proj, conv_id) = (parts[2], parts[4]);
    if proj.is_empty() || conv_id.is_empty() {
        return Err("会话 id 缺少定位信息".to_string());
    }
    Ok(transcript_cli_at(
        &env.cli_projects,
        proj,
        conv_id,
        before,
        limit,
    ))
}
