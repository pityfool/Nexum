//! Pi / Oh My Pi 共用的 JSONL 会话树格式：发现、正文、标题与工作目录。

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::core::*;
use crate::domain::transcript::clean_user_text;

struct PiHeaderInfo {
    id: String,
    cwd: String,
    ts: i64,
    version: u64,
    title: Option<String>,
}

/// 清洗用户提问并截断成标题；注入文本与空文本返回 `None`。
///
/// 与 `agent_sessions::clean_user_title` 同口径；该函数未落在 `core`，切片内保留一份私有实现。
fn clean_user_title(raw: &str) -> Option<String> {
    let cleaned = clean_user_text(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || is_ignored_user_text(trimmed) {
        None
    } else {
        Some(truncate_title(trimmed))
    }
}

/// 解析 Pi 会话文件，返回头部与「活动分支」上的记录（按文件顺序）。
fn parse_pi_entries(path: &Path, omp: bool) -> Option<(PiHeaderInfo, Option<String>, Vec<Value>)> {
    let text = read_text(path).ok()?;
    let mut header: Option<PiHeaderInfo> = None;
    let mut explicit_name: Option<String> = None;
    // (id, parent_id, raw entry)
    let mut entries: Vec<(Option<String>, Option<String>, Value)> = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if header.is_none() {
            match v.get("type").and_then(Value::as_str) {
                Some("title") if omp => {
                    if let Some(t) = v.get("title").and_then(Value::as_str).filter(|t| !t.trim().is_empty()) {
                        explicit_name = Some(t.trim().to_string());
                    }
                    continue;
                }
                Some("session") => {
                    let id = v.get("id").and_then(Value::as_str).filter(|id| !id.is_empty())?;
                    header = Some(PiHeaderInfo {
                        id: id.to_string(),
                        cwd: v.get("cwd").and_then(Value::as_str).unwrap_or("").to_string(),
                        ts: v.get("timestamp").and_then(ts_ms).unwrap_or(0),
                        version: v.get("version").and_then(Value::as_u64).unwrap_or(1),
                        title: v
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|t| !t.trim().is_empty())
                            .map(|t| t.trim().to_string()),
                    });
                    continue;
                }
                _ => {}
            }
        }
        if header.is_none() {
            continue;
        }
        if v.get("type").and_then(Value::as_str) == Some("session_info") {
            if let Some(name) = v.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty()) {
                explicit_name = Some(name.trim().to_string());
            }
        }
        let id = v.get("id").and_then(Value::as_str).map(str::to_string);
        let parent = v.get("parentId").and_then(Value::as_str).map(str::to_string);
        entries.push((id, parent, v));
    }
    let header = header?;
    if explicit_name.is_none() {
        explicit_name = header.title.clone();
    }
    let active_indexes: Vec<usize> = if header.version >= 2 {
        let mut by_id: HashMap<&str, (&Option<String>, usize)> = HashMap::new();
        for (i, (id, parent, _)) in entries.iter().enumerate() {
            if let Some(id) = id.as_deref() {
                by_id.insert(id, (parent, i));
            }
        }
        let mut active = Vec::new();
        let mut visited: HashSet<&str> = HashSet::new();
        let mut cur = entries
            .iter()
            .rev()
            .find_map(|(id, _, _)| id.as_deref());
        while let Some(id) = cur {
            if !visited.insert(id) {
                break;
            }
            let Some((parent, idx)) = by_id.get(id) else {
                break;
            };
            active.push(*idx);
            cur = parent.as_deref();
        }
        active.sort_unstable();
        active
    } else {
        (0..entries.len()).collect()
    };
    let active = active_indexes
        .into_iter()
        .map(|i| entries[i].2.clone())
        .collect();
    Some((header, explicit_name, active))
}

fn scan_pi_dir(root: &Path, tool: &'static str, omp: bool, out: &mut Vec<Scanned>) {
    let mut files = Vec::new();
    collect_files_with_ext(root, "jsonl", &mut files);
    for path in files {
        let Some((header, explicit_name, active)) = parse_pi_entries(&path, omp) else {
            continue;
        };
        let mut first_user: Option<String> = None;
        let mut last_ts = header.ts;
        for entry in &active {
            if let Some(ts) = entry.get("timestamp").and_then(ts_ms) {
                last_ts = last_ts.max(ts);
            }
            if entry.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            let Some(msg) = entry.get("message") else {
                continue;
            };
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
            if role != "user" && role != "assistant" {
                continue;
            }
            if let Some(ts) = msg.get("timestamp").and_then(ts_ms) {
                last_ts = last_ts.max(ts);
            }
            let text = dialog_text_of(msg.get("content").unwrap_or(&Value::Null));
            if role == "user"
                && first_user.is_none()
                && !text.trim().is_empty()
                && !is_ignored_user_text(&clean_user_text(&text))
            {
                first_user = Some(text);
            }
        }
        let raw_title = explicit_name
            .filter(|t| !t.trim().is_empty())
            .or_else(|| first_user.as_deref().and_then(clean_user_title))
            .or_else(|| path_basename(&header.cwd))
            .or_else(|| file_stem_string(&path))
            .unwrap_or_else(|| header.id.clone());
        let mut move_paths = vec![path.clone()];
        if omp {
            let artifacts = path.with_extension("");
            if artifacts.exists() {
                move_paths.push(artifacts);
            }
        }
        let resume = if omp {
            format!("omp --resume {}", path.display())
        } else {
            format!("pi --session {}", path.display())
        };
        out.push(Scanned {
            tool,
            sid: header.id.clone(),
            raw_title,
            project_dir: (!header.cwd.trim().is_empty()).then_some(header.cwd.clone()),
            created_at: header.ts,
            last_active_at: last_ts.max(header.ts),
            resume_command: Some(resume),
            read_path: path,
            move_paths,
        });
    }
}

/// 扫描 Pi 会话（`<pi>/sessions`）。
pub(crate) fn scan_pi(env: &AgentEnv, out: &mut Vec<Scanned>) {
    scan_pi_dir(&env.pi.join("sessions"), "pi", false, out);
}

/// 扫描 Oh My Pi 会话（`<omp>/sessions`）。
pub(crate) fn scan_omp(env: &AgentEnv, out: &mut Vec<Scanned>) {
    scan_pi_dir(&env.omp.join("sessions"), "omp", true, out);
}

/// 读取活动分支上的对话消息。文件缺失或头部无效时返回空列表。
pub(crate) fn load_messages(path: &Path, omp: bool) -> Result<Vec<Value>, String> {
    let Some((_header, _name, active)) = parse_pi_entries(path, omp) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in active {
        if entry.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let Some(msg) = entry.get("message") else {
            continue;
        };
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        if role != "user" && role != "assistant" {
            continue;
        }
        let ts = msg
            .get("timestamp")
            .and_then(ts_ms)
            .or_else(|| entry.get("timestamp").and_then(ts_ms))
            .unwrap_or(0);
        let text = dialog_text_of(msg.get("content").unwrap_or(&Value::Null));
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

/// Pi / Oh My Pi：JSONL 的 `session_info` 记录（Oh My Pi 旧格式的 `title` 记录一并清理）。
pub(crate) fn apply_title(
    s: &Scanned,
    omp: bool,
    title: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    match title {
        Some(t) => {
            append_jsonl_value(&s.read_path, &json!({ "type": "session_info", "name": t }))?;
            Ok(Some(vec!["已追加 session_info 记录到会话文件".to_string()]))
        }
        None => {
            let n = remove_jsonl_lines(&s.read_path, |obj| {
                let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
                kind == "session_info" || (omp && kind == "title")
            })?;
            if n == 0 {
                Ok(Some(vec!["会话文件里没有自定义标题记录，保持默认标题".to_string()]))
            } else {
                Ok(Some(vec![format!("已移除 {n} 条标题记录")]))
            }
        }
    }
}

/// Pi / Oh My Pi：改写 JSONL 头部 `{"type":"session","cwd":…}`（文件位置不变）。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let n = rewrite_jsonl_lines(&s.read_path, |obj| {
        if obj.get("type").and_then(Value::as_str) == Some("session")
            && obj.get("cwd").is_some_and(Value::is_string)
        {
            obj.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            return true;
        }
        false
    })?;
    if n == 0 {
        return Err("Pi 会话头里没有可更新的 cwd 字段".to_string());
    }
    Ok(vec![format!("已改写 {n} 条会话头部的 cwd")])
}
