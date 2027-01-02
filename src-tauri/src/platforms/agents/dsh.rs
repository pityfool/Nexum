//! DeepSeek Harness（`~/.dsh/sessions/<project>/<sid>/session.vN.jsonl[.zstd]`）。
//!
//! 每个会话目录取版本号最高的 `session.vN.jsonl[.zstd]`（早期布局 `session.jsonl[.zstd]` 视为 v0）；
//! 压缩正文可能是多个串联的 zstd frame，统一走 [`zstd_decode`]；`subagent` 会话不进列表。

use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::core::*;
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

fn dsh_generation(name: &str) -> Option<u64> {
    // 早期/发行版布局直接叫 session.jsonl[.zstd]，沿用版本号 0。
    if name == "session.jsonl" || name == "session.jsonl.zstd" {
        return Some(0);
    }
    let rest = name.strip_prefix("session.v")?;
    let num = rest
        .strip_suffix(".jsonl.zstd")
        .or_else(|| rest.strip_suffix(".jsonl"))?;
    num.parse::<u64>().ok()
}

fn read_dsh_session(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取 DSH 会话失败：{e}"))?;
    if path.extension().and_then(|e| e.to_str()) == Some("zstd") {
        zstd_decode(&bytes)
    } else {
        Ok(bytes)
    }
}

fn dsh_parse_messages(data: &[u8]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for line in data.split_inclusive(|byte| *byte == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if record.pointer("/surfaceOp/op").and_then(Value::as_str) == Some("replace") {
            continue;
        }
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        let (raw, role) = match kind {
            "user/message" => (record.get("data").cloned().unwrap_or(Value::Null), "user"),
            "assistant/message" => (
                record
                    .pointer("/data/message")
                    .cloned()
                    .unwrap_or(Value::Null),
                "assistant",
            ),
            _ => continue,
        };
        if let Some(id) = raw.get("id").and_then(Value::as_str) {
            if !seen.insert(id.to_string()) {
                continue;
            }
        }
        if role == "user"
            && raw
                .pointer("/source/kind")
                .and_then(Value::as_str)
                .is_some_and(|k| k != "user")
        {
            continue;
        }
        let text = dialog_text_of(raw.get("content").unwrap_or(&Value::Null));
        let ts = record.get("time").and_then(ts_ms).unwrap_or(0);
        push_dialog(&mut out, role, &text, ts);
    }
    out
}

/// 扫描 `env.dsh/sessions` 下的全部会话目录：取最高版本文件、过滤 subagent 并读取头记录。
pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let root = env.dsh.join("sessions");
    let Ok(projects) = fs::read_dir(&root) else {
        return;
    };
    for project in projects.flatten() {
        let project_dir = project.path();
        if !project_dir.is_dir() {
            continue;
        }
        let Ok(sessions) = fs::read_dir(&project_dir) else {
            continue;
        };
        for session in sessions.flatten() {
            let sdir = session.path();
            if !sdir.is_dir() {
                continue;
            }
            let Ok(files) = fs::read_dir(&sdir) else {
                continue;
            };
            let mut best: Option<(u64, PathBuf)> = None;
            for file in files.flatten() {
                let path = file.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let Some(version) = dsh_generation(name) else {
                    continue;
                };
                if best.as_ref().is_none_or(|(v, _)| version > *v) {
                    best = Some((version, path));
                }
            }
            let Some((_, path)) = best else {
                continue;
            };
            let Ok(data) = read_dsh_session(&path) else {
                continue;
            };
            let Some(first_line) = data.split(|b| *b == b'\n').next() else {
                continue;
            };
            let Ok(header) = serde_json::from_slice::<Value>(first_line) else {
                continue;
            };
            if !matches!(
                header.get("type").and_then(Value::as_str),
                Some("session" | "header")
            ) {
                continue;
            }
            if header.get("origin").and_then(Value::as_str) == Some("subagent")
                || header
                    .get("delegationDepth")
                    .and_then(Value::as_u64)
                    .is_some_and(|d| d > 0)
            {
                continue;
            }
            let Some(sid) = header
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let messages = dsh_parse_messages(&data);
            let first_user = messages
                .iter()
                .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
                .and_then(|m| m.get("text").and_then(Value::as_str))
                .map(str::to_string);
            let cwd = header
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let raw_title = first_user
                .as_deref()
                .and_then(clean_user_title)
                .or_else(|| cwd.as_deref().and_then(path_basename))
                .unwrap_or_else(|| sid.to_string());
            let created = header
                .get("createdAt")
                .and_then(Value::as_i64)
                .map(normalize_ts)
                .unwrap_or(0);
            let last = messages
                .iter()
                .filter_map(|m| m.get("timestamp").and_then(Value::as_i64))
                .max()
                .unwrap_or(created);
            out.push(Scanned {
                tool: "dsh",
                sid: sid.to_string(),
                raw_title,
                project_dir: cwd,
                created_at: created,
                last_active_at: last.max(created),
                resume_command: None,
                read_path: path,
                move_paths: vec![sdir],
            });
        }
    }
}

/// 读取单条会话正文（自动解压 `.zstd`，支持多 frame）。
pub(crate) fn load_messages(path: &Path) -> Result<Vec<Value>, String> {
    let data = read_dsh_session(path)?;
    Ok(dsh_parse_messages(&data))
}

/// DSH 没有原生标题字段，返回 `Ok(None)` 由引擎写本地覆盖层。
pub(crate) fn apply_title(
    _s: &Scanned,
    _title: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    Ok(None)
}

/// 改写会话目录内各版本 `session*.jsonl[.zstd]` 头部记录的 cwd（保留压缩格式）。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let Some(dir) = s.read_path.parent() else {
        return Err("无法定位会话目录".to_string());
    };
    let entries = fs::read_dir(dir).map_err(|e| format!("读取会话目录失败：{e}"))?;
    let mut notes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if dsh_generation(name).is_none() || !path.is_file() {
            continue;
        }
        let data = read_dsh_session(&path)?;
        let (first, rest) = match data.iter().position(|b| *b == b'\n') {
            Some(i) => (&data[..i], &data[i + 1..]),
            None => (&data[..], &[][..]),
        };
        let Ok(mut header) = serde_json::from_slice::<Value>(first) else {
            continue;
        };
        if !header.get("cwd").is_some_and(Value::is_string) {
            continue;
        }
        header["cwd"] = Value::String(new_dir.to_string());
        let mut next = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
        next.push(b'\n');
        next.extend_from_slice(rest);
        let zstd_mode = path.extension().and_then(|e| e.to_str()) == Some("zstd");
        let bytes = if zstd_mode {
            zstd::stream::encode_all(next.as_slice(), 1)
                .map_err(|e| format!("压缩 DSH 会话失败：{e}"))?
        } else {
            next
        };
        durable_write_bytes(&path, &bytes)?;
        notes.push(format!("已更新 {}", name));
    }
    if notes.is_empty() {
        return Err("未找到可改写的 DSH 会话头（session*.jsonl[.zstd] 缺少 cwd 字段）".to_string());
    }
    Ok(notes)
}
