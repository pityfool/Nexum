//! Codex rollout（明文 JSONL / zstd 压缩）的发现、解析、正文与工作目录写回。

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use super::super::core::*;
use super::index::load_titles;
use crate::domain::transcript::clean_user_text;

pub(crate) fn codex_zstd_path(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    name.ends_with(".jsonl.zst") || name.ends_with(".jsonl.zstd")
}

fn is_rollout(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    name.ends_with(".jsonl") || codex_zstd_path(path)
}

fn collect_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = fs::read_dir(root) else {
        return;
    };
    for entry in read.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            collect_files(&path, out);
        } else if ft.is_file() && is_rollout(&path) {
            out.push(path);
        }
    }
}

pub(crate) fn read_rollout_text(path: &Path) -> Result<String, String> {
    if !codex_zstd_path(path) {
        return read_text(path);
    }
    let bytes = fs::read(path).map_err(|e| format!("读取文件失败（{}）：{e}", path.display()))?;
    Ok(String::from_utf8_lossy(&zstd_decode(&bytes)?).into_owned())
}

/// 压缩文件只流式解压前 512KB 取头部，尾时间退回文件 mtime，避免列表扫描全量解压。
fn read_head_tail(path: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    if !codex_zstd_path(path) {
        return crate::platforms::agents::core::read_head_tail(path, HEAD_LINES, TAIL_LINES)
            .map_err(|e| e.to_string());
    }
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let decoder = zstd::stream::read::Decoder::new(file).map_err(|e| e.to_string())?;
    let mut head = Vec::with_capacity(HEAD_LINES);
    for line in BufReader::new(decoder.take(512 * 1024)).lines() {
        let Ok(line) = line else {
            break;
        };
        head.push(line);
        if head.len() >= HEAD_LINES {
            break;
        }
    }
    Ok((head, Vec::new()))
}

fn infer_uuid_from_stem(stem: &str) -> Option<String> {
    if stem.len() < 36 {
        return None;
    }
    let tail: String = stem.chars().rev().take(36).collect::<Vec<_>>().into_iter().rev().collect();
    let bytes = tail.as_bytes();
    let dash_ok = [8usize, 13, 18, 23].iter().all(|&i| bytes.get(i) == Some(&b'-'));
    let hex_ok = bytes
        .iter()
        .enumerate()
        .all(|(i, b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit());
    if dash_ok && hex_ok {
        Some(tail)
    } else {
        None
    }
}

fn is_subagent(payload: &Value) -> bool {
    payload
        .get("source")
        .and_then(Value::as_object)
        .map(|o| o.contains_key("subagent"))
        .unwrap_or(false)
}

fn parse_file(path: &Path, titles: &HashMap<String, String>) -> Option<Scanned> {
    let (head, tail) = read_head_tail(path).ok()?;
    let mut sid: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created_at: Option<i64> = None;
    let mut first_user: Option<String> = None;

    for line in &head {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if created_at.is_none() {
            created_at = v.get("timestamp").and_then(ts_ms);
        }
        let ty = v.get("type").and_then(Value::as_str);
        if ty == Some("session_meta") {
            if let Some(payload) = v.get("payload") {
                if is_subagent(payload) {
                    return None;
                }
                if sid.is_none() {
                    sid = payload
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                if cwd.is_none() {
                    cwd = payload
                        .get("cwd")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                if created_at.is_none() {
                    created_at = payload.get("timestamp").and_then(ts_ms);
                }
            }
        }
        if first_user.is_none() && ty == Some("response_item") {
            if let Some(payload) = v.get("payload") {
                if payload.get("type").and_then(Value::as_str) == Some("message")
                    && payload.get("role").and_then(Value::as_str) == Some("user")
                {
                    let text = payload.get("content").map(text_of).unwrap_or_default();
                    if !is_ignored_user_text(&text) {
                        first_user = Some(truncate_title(&text));
                    }
                }
            }
        }
        if sid.is_some() && cwd.is_some() && created_at.is_some() && first_user.is_some() {
            break;
        }
    }

    let mut last_active: Option<i64> = None;
    for line in tail.iter().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(t) = v.get("timestamp").and_then(ts_ms) {
            last_active = Some(t);
            break;
        }
    }

    let sid = sid
        .or_else(|| file_stem_string(path).and_then(|s| infer_uuid_from_stem(&s)))
        .or_else(|| file_stem_string(path))?;
    let raw_title = titles
        .get(&sid)
        .map(|t| truncate_title(t))
        .or(first_user)
        .unwrap_or_else(|| {
            cwd.as_deref()
                .and_then(path_basename)
                .unwrap_or_else(|| "未命名会话".to_string())
        });
    let last_active_at = last_active.unwrap_or_else(|| mtime_ms(path));
    let created_at = created_at.unwrap_or(last_active_at);

    Some(Scanned {
        tool: "codex",
        sid: sid.clone(),
        raw_title,
        project_dir: cwd,
        created_at,
        last_active_at,
        resume_command: Some(format!("codex resume {sid}")),
        read_path: path.to_path_buf(),
        move_paths: vec![path.to_path_buf()],
    })
}

pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let titles = load_titles(&env.codex.join("session_index.jsonl"));
    let mut files = Vec::new();
    collect_files(&env.codex.join("sessions"), &mut files);
    collect_files(&env.codex.join("archived_sessions"), &mut files);
    for path in files {
        if let Some(s) = parse_file(&path, &titles) {
            out.push(s);
        }
    }
}

pub(crate) fn load_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_rollout_text(path)?;
    let mut out: Vec<Value> = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) != Some("response_item") {
            continue;
        }
        let Some(payload) = v.get("payload") else {
            continue;
        };
        if payload.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let role = match payload.get("role").and_then(Value::as_str) {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let mut text = payload.get("content").map(text_of).unwrap_or_default();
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

fn rewrite_jsonl_lines<F>(path: &Path, f: F) -> Result<usize, String>
where
    F: FnMut(&mut serde_json::Map<String, Value>) -> bool,
{
    let text = read_rollout_text(path)?;
    let (out, changed) = rewrite_jsonl_content(&text, f)?;
    if changed > 0 {
        if codex_zstd_path(path) {
            let compressed = zstd::stream::encode_all(out.as_bytes(), 1)
                .map_err(|e| format!("压缩会话记录失败：{e}"))?;
            durable_write_bytes(path, &compressed)?;
        } else {
            crate::infrastructure::fs::durable_write_str(path, &out)
                .map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
        }
    }
    Ok(changed)
}

pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let n = rewrite_jsonl_lines(&s.read_path, |obj| {
        let mut dirty = false;
        if obj.get("cwd").is_some_and(Value::is_string) {
            obj.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
        if let Some(payload) = obj.get_mut("payload").and_then(Value::as_object_mut) {
            if payload.get("cwd").is_some_and(Value::is_string) {
                payload.insert("cwd".to_string(), Value::String(new_dir.to_string()));
                dirty = true;
            }
        }
        dirty
    })?;
    if n == 0 {
        return Err("Codex 会话记录里没有可更新的 cwd / payload.cwd 字段".to_string());
    }
    Ok(vec![format!("已改写 {n} 条记录的 cwd")])
}
