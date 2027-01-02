//! Codex 附属 `session_index.jsonl`：标题读取、写入、清理与恢复。

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use super::super::core::*;
use crate::infrastructure::fs::durable_write_str;

pub(crate) fn load_titles(index_path: &Path) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    let Ok(text) = fs::read_to_string(index_path) else {
        return titles;
    };
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let id = v.get("id").and_then(Value::as_str).map(str::trim).unwrap_or("");
        let title = v.get("thread_name").and_then(Value::as_str).map(str::trim).unwrap_or("");
        if !id.is_empty() && !title.is_empty() {
            titles.insert(id.to_string(), title.to_string());
        }
    }
    titles
}

pub(crate) fn apply_title(
    env: &AgentEnv,
    s: &Scanned,
    title: Option<&str>,
) -> Result<Vec<String>, String> {
    let index = env.codex.join("session_index.jsonl");
    let text = fs::read_to_string(&index).unwrap_or_default();
    let mut out = String::with_capacity(text.len() + 128);
    let mut updated = 0usize;
    for seg in text.split_inclusive('\n') {
        let line = seg.strip_suffix('\n').unwrap_or(seg);
        let clean = line.strip_suffix('\r').unwrap_or(line);
        let parsed = serde_json::from_str::<Value>(clean).ok();
        if let Some(Value::Object(mut obj)) = parsed {
            if obj.get("id").and_then(Value::as_str) == Some(s.sid.as_str()) {
                let dirty = match title {
                    Some(t) => {
                        obj.insert("thread_name".to_string(), Value::String(t.to_string()));
                        true
                    }
                    None => obj.remove("thread_name").is_some(),
                };
                if dirty {
                    let dumped = serde_json::to_string(&Value::Object(obj))
                        .map_err(|e| format!("序列化 Codex 会话索引失败：{e}"))?;
                    out.push_str(&dumped);
                    if seg.ends_with('\n') {
                        out.push('\n');
                    }
                    updated += 1;
                    continue;
                }
            }
        }
        out.push_str(seg);
    }
    if updated == 0 {
        let Some(t) = title else {
            return Ok(vec!["session_index.jsonl 里没有该会话的标题记录，保持默认标题".to_string()]);
        };
        if let Some(dir) = index.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("创建 Codex 配置目录失败：{e}"))?;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        let record = json!({ "id": s.sid, "thread_name": t });
        out.push_str(&serde_json::to_string(&record).map_err(|e| e.to_string())?);
        out.push('\n');
        durable_write_str(&index, &out).map_err(|e| format!("写入 session_index.jsonl 失败：{e}"))?;
        return Ok(vec!["已追加 session_index.jsonl 的标题记录".to_string()]);
    }
    durable_write_str(&index, &out).map_err(|e| format!("写入 session_index.jsonl 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => format!("已更新 session_index.jsonl 的 {updated} 条标题记录"),
        None => format!("已清除 session_index.jsonl 的 {updated} 条标题记录"),
    }])
}

pub(crate) fn remove_title_index(index: &Path, sid: &str) -> Result<usize, String> {
    remove_jsonl_lines(index, |obj| obj.get("id").and_then(Value::as_str) == Some(sid))
}

pub(crate) fn append_title_index(index: &Path, sid: &str, title: &str) -> Result<(), String> {
    let text = fs::read_to_string(index).unwrap_or_default();
    let exists = text.lines().any(|line| {
        serde_json::from_str::<Value>(line.trim())
            .ok()
            .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_string))
            == Some(sid.to_string())
    });
    if exists {
        return Ok(());
    }
    if let Some(parent) = index.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 Codex 配置目录失败：{e}"))?;
    }
    let mut out = text;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(
        &serde_json::to_string(&json!({ "id": sid, "thread_name": title }))
            .map_err(|e| format!("序列化 Codex 会话索引失败：{e}"))?,
    );
    out.push('\n');
    durable_write_str(index, &out).map_err(|e| format!("写入 session_index.jsonl 失败：{e}"))
}
