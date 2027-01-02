//! Kimi Code 平台切片：会话目录发现、正文、标题与工作目录写回。
//!
//! Kimi 会话本身是文件目录，软删 / 彻底删除由通用生命周期层搬移或移除整目录；
//! 这里没有第三方数据库记录需要额外清理。

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

use super::core::*;
use crate::infrastructure::fs::durable_write_str;
use crate::domain::transcript::clean_user_text;

fn clean_user_title(raw: &str) -> Option<String> {
    let cleaned = clean_user_text(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || is_ignored_user_text(trimmed) {
        None
    } else {
        Some(truncate_title(trimmed))
    }
}

fn find_state_file(dir: &Path) -> Option<PathBuf> {
    ["state.json", "session-meta/state.json"]
        .iter()
        .map(|rel| dir.join(rel))
        .find(|p| p.is_file())
}

pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let root = env.kimi.join("sessions");
    let Ok(workspaces) = fs::read_dir(&root) else {
        return;
    };
    for workspace in workspaces.flatten() {
        let Ok(entries) = fs::read_dir(workspace.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let state = ["state.json", "session-meta/state.json"]
                .iter()
                .find_map(|rel| read_json_file(&dir.join(rel)));
            let Some(state) = state else {
                continue;
            };
            if state.get("archived").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            if state
                .pointer("/custom/session_kind")
                .and_then(Value::as_str)
                == Some("child")
            {
                continue;
            }
            let wire = dir.join("agents").join("main").join("wire.jsonl");
            if !wire.is_file() {
                continue;
            }
            let Some(sid) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            let cwd = state
                .get("cwd")
                .and_then(Value::as_str)
                .or_else(|| state.get("workDir").and_then(Value::as_str))
                .or_else(|| state.pointer("/custom/cwd").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let title = state
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let raw_title = title
                .or_else(|| {
                    state
                        .get("lastPrompt")
                        .and_then(Value::as_str)
                        .and_then(clean_user_title)
                })
                .or_else(|| cwd.as_deref().and_then(path_basename))
                .unwrap_or_else(|| sid.clone());
            let created = state.get("createdAt").and_then(ts_ms).unwrap_or(0);
            let updated = state.get("updatedAt").and_then(ts_ms).unwrap_or(created);
            out.push(Scanned {
                tool: "kimi",
                sid: sid.clone(),
                raw_title,
                project_dir: cwd,
                created_at: created,
                last_active_at: updated.max(created),
                resume_command: Some(format!("kimi --session {sid}")),
                read_path: wire,
                move_paths: vec![dir],
            });
        }
    }
}

pub(crate) fn load_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut records: Vec<Value> = Vec::new();
    for line in text.lines() {
        records.push(serde_json::from_str::<Value>(line).unwrap_or(Value::Null));
    }
    let has_human = records.iter().any(|r| {
        matches!(
            r.get("type").and_then(Value::as_str),
            Some("agent.message.appended" | "human.agent.message.appended")
        )
    });
    let mut out = Vec::new();
    for record in &records {
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        let raw = if has_human
            && matches!(
                kind,
                "agent.message.appended" | "human.agent.message.appended"
            ) {
            record.pointer("/message/message")
        } else if !has_human && kind == "context.append_message" {
            record.get("message")
        } else {
            None
        };
        let Some(raw) = raw else {
            continue;
        };
        let Some(role) = raw.get("role").and_then(Value::as_str) else {
            continue;
        };
        if role != "user" && role != "assistant" {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        if let Some(arr) = raw.get("content").and_then(Value::as_array) {
            for part in arr {
                match part.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                parts.push(t.to_string());
                            }
                        }
                    }
                    Some("toolCall") | Some("tool_call") => {
                        let name = part.get("name").and_then(Value::as_str).unwrap_or("tool");
                        parts.push(format!("[工具调用] {name}"));
                    }
                    _ => {}
                }
            }
        } else if let Some(t) = raw.get("content").and_then(Value::as_str) {
            parts.push(t.to_string());
        }
        let ts = record.get("time").and_then(ts_ms).unwrap_or(0);
        push_dialog(&mut out, role, &parts.join("\n\n"), ts);
    }
    Ok(out)
}

/// Kimi Code：会话目录内 `state.json` 的 `title`。
pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Option<Vec<String>>, String> {
    let dir = s
        .move_paths
        .first()
        .filter(|p| p.is_dir())
        .cloned()
        .or_else(|| {
            s.read_path
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
        })
        .ok_or_else(|| "无法定位 Kimi 会话目录".to_string())?;
    let Some(state_path) = find_state_file(&dir) else {
        return match title {
            Some(_) => Err("未找到 Kimi state.json，无法写回标题".to_string()),
            None => Ok(Some(vec![
                "未找到 Kimi state.json，保持默认标题".to_string()
            ])),
        };
    };
    let mut v =
        read_json_file(&state_path).ok_or_else(|| "解析 Kimi state.json 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("Kimi state.json 不是对象".to_string());
    };
    match title {
        Some(t) => {
            obj.insert("title".to_string(), Value::String(t.to_string()));
        }
        None => {
            let had = obj
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if !had {
                return Ok(Some(vec![
                    "state.json 里没有自定义标题，保持默认标题".to_string()
                ]));
            }
            obj.remove("title");
        }
    }
    durable_write_str(
        &state_path,
        &serde_json::to_string_pretty(&v).map_err(|e| format!("序列化 state.json 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 state.json 失败：{e}"))?;
    Ok(Some(vec![match title {
        Some(_) => "已更新 state.json 的 title".to_string(),
        None => "已清除 state.json 的 title".to_string(),
    }]))
}

/// Kimi Code：改写会话目录内 `state.json` 的 cwd / workDir / custom.cwd（目录位置不变）。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    // Kimi 的 read_path 是 `<会话目录>/agents/main/wire.jsonl`，会话目录本身在 move_paths 里。
    let dir = s
        .move_paths
        .first()
        .filter(|p| p.is_dir())
        .cloned()
        .or_else(|| s.read_path.parent().map(Path::to_path_buf))
        .ok_or_else(|| "无法定位会话目录".to_string())?;
    let state_path = find_state_file(&dir).ok_or_else(|| "未找到 Kimi state.json".to_string())?;
    let mut v =
        read_json_file(&state_path).ok_or_else(|| "解析 Kimi state.json 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("Kimi state.json 不是对象".to_string());
    };
    let mut dirty = false;
    for key in ["cwd", "workDir"] {
        if obj.get(key).is_some_and(Value::is_string) {
            obj.insert(key.to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
    }
    if let Some(custom) = obj.get_mut("custom").and_then(Value::as_object_mut) {
        if custom.get("cwd").is_some_and(Value::is_string) {
            custom.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
    }
    if !dirty {
        obj.insert("cwd".to_string(), Value::String(new_dir.to_string()));
    }
    durable_write_str(
        &state_path,
        &serde_json::to_string_pretty(&v).map_err(|e| format!("序列化 state.json 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 state.json 失败：{e}"))?;
    Ok(vec!["已更新 state.json 的 cwd".to_string()])
}

pub(crate) fn delete_native(_sid: &str, _path: &Path) -> Result<(), String> {
    Ok(())
}
