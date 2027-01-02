//! Grok Build（`~/.grok/sessions` 与 `~/.grok/archived_sessions`：`summary.json` + `chat_history.jsonl`）。
//!
//! 标题与工作目录都写回会话目录内的 `summary.json`：`generated_title`（清除时一并移除
//! `session_summary`）与 `info.cwd`。

use serde_json::Value;
use std::path::Path;

use super::core::*;
use crate::infrastructure::fs::durable_write_str;

/// 扫描活跃与归档会话目录下的全部 `summary.json`。
pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    for root in [
        env.grok.join("sessions"),
        env.grok.join("archived_sessions"),
    ] {
        let mut summaries = Vec::new();
        collect_files_named(&root, "summary.json", 4, &mut summaries);
        for path in summaries {
            let Some(v) = read_json_file(&path) else {
                continue;
            };
            let Some(sid) = v
                .pointer("/info/id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let cwd = v
                .pointer("/info/cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let title = v
                .get("generated_title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    v.get("session_summary")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .map(str::to_string);
            let raw_title = title
                .or_else(|| cwd.as_deref().and_then(path_basename))
                .unwrap_or_else(|| sid.to_string());
            let created = v.get("created_at").and_then(ts_ms).unwrap_or(0);
            let updated = v
                .get("last_active_at")
                .and_then(ts_ms)
                .or_else(|| v.get("updated_at").and_then(ts_ms))
                .unwrap_or(created);
            let dir = path.parent().unwrap_or(&root).to_path_buf();
            let chat = dir.join("chat_history.jsonl");
            out.push(Scanned {
                tool: "grokbuild",
                sid: sid.to_string(),
                raw_title,
                project_dir: cwd,
                created_at: created,
                last_active_at: updated.max(created),
                resume_command: Some(format!("grok --resume {sid}")),
                read_path: chat,
                move_paths: vec![dir],
            });
        }
    }
}

/// 读取 `chat_history.jsonl`：`user` / `assistant` 行的 `content` 转成对话正文。
pub(crate) fn load_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let role = match v.get("type").and_then(Value::as_str) {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let ts = v
            .get("timestamp")
            .or_else(|| v.get("ts"))
            .and_then(ts_ms)
            .unwrap_or(0);
        let text = dialog_text_of(v.get("content").unwrap_or(&Value::Null));
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

/// Grok Build：会话目录内 `summary.json` 的 `generated_title`。
fn write_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let dir = s
        .move_paths
        .first()
        .cloned()
        .or_else(|| s.read_path.parent().map(Path::to_path_buf))
        .ok_or_else(|| "无法定位 Grok Build 会话目录".to_string())?;
    let summary = dir.join("summary.json");
    if !summary.is_file() {
        return match title {
            Some(_) => Err("未找到 Grok Build 的 summary.json，无法写回标题".to_string()),
            None => Ok(vec!["未找到 summary.json，保持默认标题".to_string()]),
        };
    }
    let mut v = read_json_file(&summary).ok_or_else(|| "解析 summary.json 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("summary.json 不是对象".to_string());
    };
    match title {
        Some(t) => {
            obj.insert("generated_title".to_string(), Value::String(t.to_string()));
        }
        None => {
            let a = obj.remove("generated_title").is_some();
            let b = obj.remove("session_summary").is_some();
            if !a && !b {
                return Ok(vec![
                    "summary.json 里没有自定义标题，保持默认标题".to_string()
                ]);
            }
        }
    }
    durable_write_str(
        &summary,
        &serde_json::to_string(&v).map_err(|e| format!("序列化 summary.json 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 summary.json 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => "已更新 summary.json 的 generated_title".to_string(),
        None => "已清除 summary.json 的标题".to_string(),
    }])
}

/// 原生标题写回 `summary.json.generated_title`；`None` 清除 `generated_title` / `session_summary`。
pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Option<Vec<String>>, String> {
    write_title(s, title).map(Some)
}

/// Grok Build：改写会话目录内 `summary.json` 的 `info.cwd`。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let Some(dir) = s.read_path.parent() else {
        return Err("无法定位会话目录".to_string());
    };
    let summary = dir.join("summary.json");
    if !summary.is_file() {
        return Err("未找到 Grok Build 的 summary.json，无法改写工作目录".to_string());
    }
    let mut v = read_json_file(&summary).ok_or_else(|| "解析 summary.json 失败".to_string())?;
    let Some(info) = v.get_mut("info").and_then(Value::as_object_mut) else {
        return Err("summary.json 缺少 info 对象".to_string());
    };
    info.insert("cwd".to_string(), Value::String(new_dir.to_string()));
    durable_write_str(
        &summary,
        &serde_json::to_string(&v).map_err(|e| format!("序列化 summary.json 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 summary.json 失败：{e}"))?;
    Ok(vec!["已更新 summary.json 的 info.cwd".to_string()])
}
