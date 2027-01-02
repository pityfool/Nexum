//! Claude Code / Qoder CLI 共用的 JSONL 会话格式。

use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use super::core::*;
use crate::domain::transcript::clean_user_text;

fn claude_content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                let ty = item.get("type").and_then(Value::as_str).unwrap_or("");
                if matches!(ty, "text" | "input_text" | "output_text") {
                    if let Some(t) = item.get("text").and_then(Value::as_str) {
                        if !t.trim().is_empty() {
                            parts.push(t.to_string());
                        }
                    }
                }
            }
            parts.join("\n\n")
        }
        _ => String::new(),
    }
}

fn claude_assistant_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") | Some("input_text") | Some("output_text") => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                parts.push(t.to_string());
                            }
                        }
                    }
                    Some("tool_use") => {
                        let name = item.get("name").and_then(Value::as_str).unwrap_or("tool");
                        parts.push(format!("[工具调用] {name}"));
                    }
                    _ => {}
                }
            }
            parts.join("\n\n")
        }
        _ => String::new(),
    }
}

fn is_agent_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.starts_with("agent-") || n == "journal.jsonl")
        .unwrap_or(true)
}

fn parse_file(path: &Path, tool: &'static str, cli: &str) -> Option<Scanned> {
    let (head, tail) = read_head_tail(path, HEAD_LINES, TAIL_LINES).ok()?;
    let mut sid: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created_at: Option<i64> = None;
    let mut first_user: Option<String> = None;
    let mut head_custom: Option<String> = None;
    let mut ai_title: Option<String> = None;

    for line in &head {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v.get("type").and_then(Value::as_str) {
            Some("custom-title") => {
                if let Some(t) = clean_title(v.get("customTitle")) {
                    head_custom = Some(t);
                }
            }
            Some("ai-title") => {
                if let Some(t) = clean_title(v.get("aiTitle")) {
                    ai_title = Some(t);
                }
            }
            _ => {}
        }
        if sid.is_none() {
            sid = v
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if cwd.is_none() {
            cwd = v
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if created_at.is_none() {
            created_at = v.get("timestamp").and_then(ts_ms);
        }
        if first_user.is_none() {
            let is_user = v.get("type").and_then(Value::as_str) == Some("user")
                || v.pointer("/message/role").and_then(Value::as_str) == Some("user");
            if is_user && v.get("isMeta").and_then(Value::as_bool) != Some(true) {
                if let Some(content) = v.pointer("/message/content") {
                    let text = claude_content_text(content);
                    if !is_ignored_user_text(&text) {
                        first_user = Some(truncate_title(&text));
                    }
                }
            }
        }
    }

    let mut custom_tail: Option<String> = None;
    let mut last_active: Option<i64> = None;
    let mut relocated: Option<String> = None;
    for line in tail.iter().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if last_active.is_none() {
            last_active = v.get("timestamp").and_then(ts_ms);
        }
        if custom_tail.is_none() && v.get("type").and_then(Value::as_str) == Some("custom-title") {
            custom_tail = clean_title(v.get("customTitle"));
        }
        if relocated.is_none() && v.get("type").and_then(Value::as_str) == Some("relocated") {
            relocated = v
                .get("relocatedCwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if last_active.is_some() && custom_tail.is_some() && relocated.is_some() {
            break;
        }
    }
    if relocated.is_some() {
        cwd = relocated;
    }

    let sid = sid.or_else(|| file_stem_string(path))?;
    let raw_title = custom_tail
        .or(head_custom)
        .or(first_user)
        .or(ai_title)
        .unwrap_or_else(|| {
            cwd.as_deref()
                .and_then(path_basename)
                .unwrap_or_else(|| "未命名会话".to_string())
        });
    let last_active_at = last_active.or(created_at).unwrap_or_else(|| mtime_ms(path));
    let created_at = created_at.unwrap_or(last_active_at);

    let mut move_paths = vec![path.to_path_buf()];
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        if let Some(parent) = path.parent() {
            let side_dir = parent.join(stem);
            if side_dir.is_dir() {
                move_paths.push(side_dir);
            }
        }
    }

    Some(Scanned {
        tool,
        sid: sid.clone(),
        raw_title: truncate_title(&raw_title),
        project_dir: cwd,
        created_at,
        last_active_at,
        resume_command: Some(format!("{cli} --resume {sid}")),
        read_path: path.to_path_buf(),
        move_paths,
    })
}

pub(crate) fn scan_projects(
    root: &Path,
    tool: &'static str,
    cli: &str,
    out: &mut Vec<Scanned>,
) {
    let mut files = Vec::new();
    collect_files_with_ext(root, "jsonl", &mut files);
    for path in files {
        if is_agent_file(&path) {
            continue;
        }
        if let Some(s) = parse_file(&path, tool, cli) {
            out.push(s);
        }
    }
}

pub(crate) fn load_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out: Vec<Value> = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let ty = v.get("type").and_then(Value::as_str);
        let role = match ty {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => match v.pointer("/message/role").and_then(Value::as_str) {
                Some("user") => "user",
                Some("assistant") => "assistant",
                _ => continue,
            },
        };
        let Some(content) = v.pointer("/message/content") else {
            continue;
        };
        let mut text = if role == "user" {
            claude_content_text(content)
        } else {
            claude_assistant_text(content)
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
        let ts = v.get("timestamp").and_then(ts_ms).unwrap_or(0);
        out.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    Ok(out)
}

/// JSONL 的 `custom-title` 记录（追加新记录；清除时移除既有记录）。
pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    match title {
        Some(t) => {
            append_jsonl_value(
                &s.read_path,
                &json!({ "type": "custom-title", "customTitle": t, "sessionId": s.sid }),
            )?;
            Ok(vec!["已追加 custom-title 记录到会话文件".to_string()])
        }
        None => {
            let n = remove_jsonl_lines(&s.read_path, |obj| {
                obj.get("type").and_then(Value::as_str) == Some("custom-title")
            })?;
            if n == 0 {
                Ok(vec!["会话文件里没有自定义标题记录，保持默认标题".to_string()])
            } else {
                Ok(vec![format!("已移除 {n} 条 custom-title 记录")])
            }
        }
    }
}

pub(crate) fn project_slug(dir: &str) -> String {
    dir.trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

type MovePlan = (PathBuf, PathBuf, Option<(PathBuf, PathBuf)>);

/// 改写 cwd / relocatedCwd，并把会话文件及同名侧目录移到新工作目录对应的桶。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    let src = &s.read_path;
    let mut move_plan: Option<MovePlan> = None;
    if let Some(root) = src
        .ancestors()
        .find(|a| a.file_name().and_then(|n| n.to_str()) == Some("projects"))
        .map(Path::to_path_buf)
    {
        let dest_dir = root.join(project_slug(new_dir));
        let dest = dest_dir.join(src.file_name().unwrap_or_default());
        if dest != *src {
            if dest.exists() {
                return Err(format!("目标目录下已存在同名会话文件：{}", dest.display()));
            }
            let mut side_plan: Option<(PathBuf, PathBuf)> = None;
            if let Some(stem) = src.file_stem().and_then(|x| x.to_str()) {
                if let Some(side_src) = src.parent().map(|p| p.join(stem)).filter(|p| p.is_dir()) {
                    let side_dest = dest_dir.join(stem);
                    if side_dest.exists() {
                        return Err(format!(
                            "目标目录下已存在同名会话侧目录：{}",
                            side_dest.display()
                        ));
                    }
                    side_plan = Some((side_src, side_dest));
                }
            }
            move_plan = Some((dest_dir, dest, side_plan));
        }
    }

    let n = rewrite_jsonl_lines(src, |obj| {
        let mut dirty = false;
        if obj.get("cwd").is_some_and(Value::is_string) {
            obj.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
        if obj.get("relocatedCwd").is_some_and(Value::is_string) {
            obj.insert("relocatedCwd".to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
        dirty
    })?;
    if n == 0 {
        return Err("会话记录里没有可更新的 cwd / relocatedCwd 字段".to_string());
    }
    notes.push(format!("已改写 {n} 条记录的 cwd"));

    if let Some((dest_dir, dest, side_plan)) = move_plan {
        fs::create_dir_all(&dest_dir).map_err(|e| format!("创建目标目录失败：{e}"))?;
        move_path(src, &dest)?;
        notes.push(format!("会话文件已移至 {}", dest.display()));
        if let Some((side_src, side_dest)) = side_plan {
            if let Err(e) = move_path(&side_src, &side_dest) {
                let _ = move_path(&dest, src);
                return Err(e);
            }
            notes.push(format!("会话侧目录已移至 {}", side_dest.display()));
        }
    }
    Ok(notes)
}
