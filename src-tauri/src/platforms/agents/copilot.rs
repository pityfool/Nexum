//! GitHub Copilot CLI 平台切片：`~/.copilot/session-state/<sid>/`。
//!
//! 会话目录内 `workspace.yaml` 保存 `id` / `cwd` / `name` / `created_at` / `updated_at`，
//! `events.jsonl` 保存 `session.start`、`user.message`、`assistant.message` 等事件。

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use super::core::*;
use crate::infrastructure::fs::durable_write_str;
use crate::domain::transcript::clean_user_text;

fn read_simple_yaml(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(text) = fs::read_to_string(path) else {
        return map;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let mut value = v.trim().to_string();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = value[1..value.len() - 1].to_string();
        }
        if !key.is_empty() {
            map.insert(key.to_string(), value);
        }
    }
    map
}

fn parse_copilot_session(dir: &Path, events_path: &Path) -> Option<Scanned> {
    let ws = read_simple_yaml(&dir.join("workspace.yaml"));
    let ws_nonempty = |key: &str| -> Option<String> {
        ws.get(key).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    };
    let ws_time = |key: &str| -> Option<i64> { ws.get(key).and_then(|v| ts_ms(&Value::String(v.clone()))) };

    let (head, tail) = read_head_tail(events_path, 64, 8).ok()?;
    let mut sid = ws_nonempty("id");
    let mut cwd = ws_nonempty("cwd");
    let mut created_at = ws_time("created_at");
    let mut first_prompt: Option<String> = None;

    for line in &head {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v.get("type").and_then(Value::as_str) {
            Some("session.start") => {
                if let Some(data) = v.get("data") {
                    if sid.is_none() {
                        sid = data
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    if cwd.is_none() {
                        cwd = data
                            .pointer("/context/cwd")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    if created_at.is_none() {
                        created_at = data.get("startTime").and_then(ts_ms);
                    }
                }
            }
            Some("user.message")
                if first_prompt.is_none() && v.pointer("/data/parentToolCallId").is_none() =>
            {
                let text = v
                    .get("data")
                    .and_then(|d| d.get("content"))
                    .map(text_of)
                    .unwrap_or_default();
                if !is_ignored_user_text(&text) {
                    first_prompt = Some(truncate_title(&text));
                }
            }
            _ => {}
        }
    }

    let last_event_at = tail.iter().rev().find_map(|line| {
        let v: Value = serde_json::from_str(line).ok()?;
        v.get("timestamp").and_then(ts_ms)
    });
    let sid = sid.or_else(|| file_stem_string(dir))?;
    let raw_title = ws_nonempty("name")
        .or(first_prompt)
        .unwrap_or_else(|| "未命名会话".to_string());
    let last_active_at = last_event_at
        .max(ws_time("updated_at"))
        .or(created_at)
        .unwrap_or_else(|| mtime_ms(events_path));
    let created_at = created_at.unwrap_or(last_active_at);

    Some(Scanned {
        tool: "copilot-cli",
        sid: sid.clone(),
        raw_title: truncate_title(&raw_title),
        project_dir: cwd,
        created_at,
        last_active_at,
        resume_command: Some(format!("copilot --resume={sid}")),
        read_path: events_path.to_path_buf(),
        move_paths: vec![dir.to_path_buf()],
    })
}

/// 扫描 `~/.copilot/session-state/<sid>/`（必须存在 `events.jsonl`）。
pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let root = env.copilot.join("session-state");
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let events = dir.join("events.jsonl");
        if !events.is_file() {
            continue;
        }
        if let Some(s) = parse_copilot_session(&dir, &events) {
            out.push(s);
        }
    }
}

/// 读取 Copilot CLI 的 `events.jsonl` 正文（只取用户 / 助手消息，跳过子工具调用产生的 user.message）。
pub(crate) fn load_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out: Vec<Value> = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let data = v.get("data");
        let (role, mut text) = match v.get("type").and_then(Value::as_str) {
            Some("user.message") => {
                if data.and_then(|d| d.get("parentToolCallId")).is_some_and(|p| !p.is_null()) {
                    continue;
                }
                ("user", data.and_then(|d| d.get("content")).map(text_of).unwrap_or_default())
            }
            Some("assistant.message") => {
                ("assistant", data.and_then(|d| d.get("content")).map(text_of).unwrap_or_default())
            }
            _ => continue,
        };
        if role == "user" {
            text = clean_user_text(&text);
            if text.trim().is_empty() || is_ignored_user_text(&text) {
                continue;
            }
        }
        if text.trim().is_empty() {
            continue;
        }
        let ts = v
            .get("timestamp")
            .and_then(ts_ms)
            .or_else(|| data.and_then(|d| d.get("timestamp")).and_then(ts_ms))
            .unwrap_or(0);
        out.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    Ok(out)
}

/// GitHub Copilot CLI 原生标题：写回会话目录内 `workspace.yaml` 的 `name:` 行。
pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Option<Vec<String>>, String> {
    apply_copilot_title(s, title).map(Some)
}

/// GitHub Copilot CLI：会话目录内 `workspace.yaml` 的 `name:` 行。
fn apply_copilot_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let dir = s
        .move_paths
        .first()
        .cloned()
        .or_else(|| s.read_path.parent().map(Path::to_path_buf))
        .ok_or_else(|| "无法定位 Copilot CLI 会话目录".to_string())?;
    let ws = dir.join("workspace.yaml");
    if !ws.is_file() {
        return match title {
            Some(_) => Err("未找到 Copilot CLI 的 workspace.yaml，无法写回标题".to_string()),
            None => Ok(vec!["未找到 workspace.yaml，保持默认标题".to_string()]),
        };
    }
    let text = read_text(&ws)?;
    let mut lines: Vec<String> = Vec::new();
    let mut found = false;
    for line in text.lines() {
        if line.trim_start().starts_with("name:") {
            found = true;
            if let Some(t) = title {
                lines.push(format!("name: {t}"));
            }
        } else {
            lines.push(line.to_string());
        }
    }
    if title.is_none() && !found {
        return Ok(vec!["workspace.yaml 里没有自定义标题，保持默认标题".to_string()]);
    }
    if let Some(t) = title {
        if !found {
            lines.push(format!("name: {t}"));
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    durable_write_str(&ws, &out).map_err(|e| format!("写入 workspace.yaml 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => "已更新 workspace.yaml 的 name".to_string(),
        None => "已移除 workspace.yaml 的 name".to_string(),
    }])
}

/// Copilot CLI：改写 workspace.yaml 的 cwd 与 events.jsonl 的 session.start.context.cwd。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    let Some(dir) = s.read_path.parent() else {
        return Err("无法定位会话目录".to_string());
    };
    let mut touched = false;
    let ws = dir.join("workspace.yaml");
    if ws.is_file() {
        let text = read_text(&ws)?;
        let mut found = false;
        let mut lines: Vec<String> = Vec::new();
        for line in text.lines() {
            if line.trim_start().starts_with("cwd:") {
                lines.push(format!("cwd: {new_dir}"));
                found = true;
            } else {
                lines.push(line.to_string());
            }
        }
        if !found {
            lines.push(format!("cwd: {new_dir}"));
        }
        let mut out = lines.join("\n");
        out.push('\n');
        durable_write_str(&ws, &out).map_err(|e| format!("写入 workspace.yaml 失败：{e}"))?;
        notes.push("已更新 workspace.yaml 的 cwd".to_string());
        touched = true;
    }
    let n = rewrite_jsonl_lines(&s.read_path, |obj| {
        if obj.get("type").and_then(Value::as_str) != Some("session.start") {
            return false;
        }
        let Some(ctx) = obj
            .get_mut("data")
            .and_then(|d| d.get_mut("context"))
            .and_then(Value::as_object_mut)
        else {
            return false;
        };
        if ctx.get("cwd").is_some_and(Value::is_string) {
            ctx.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            return true;
        }
        false
    })?;
    if n > 0 {
        notes.push(format!("已改写 {n} 条 session.start 的 context.cwd"));
        touched = true;
    }
    if !touched {
        return Err(
            "未找到可改写的 Copilot CLI 工作目录字段（workspace.yaml 与 events.jsonl 均无 cwd）"
                .to_string(),
        );
    }
    Ok(notes)
}
