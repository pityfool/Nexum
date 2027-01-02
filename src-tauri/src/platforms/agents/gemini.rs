//! Gemini CLI 平台切片：`~/.gemini/tmp/<project>/chats/session-*.json(.jsonl)`。
//!
//! 旧版 `.json` 本身就是 `{sessionId, startTime, lastUpdated, messages: [...]}` 对象；
//! 新版 `.jsonl` 按 Gemini CLI 的回放语义还原（带 `id` 的行原位覆盖同 id 消息；
//! `$set` 合并元数据 / 整体替换消息；`$rewindTo` 截断）。

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::core::*;
use crate::infrastructure::fs::durable_write_str;
use crate::domain::transcript::clean_user_text;

/// 把 Gemini 会话文件还原成 `{sessionId, startTime, lastUpdated, messages: [...]}`：
/// 旧版 `.json` 本身就是该对象；新版 `.jsonl` 按 Gemini CLI 的回放语义还原
/// （带 `id` 的行原位覆盖同 id 消息；`$set` 合并元数据 / 整体替换消息；`$rewindTo` 截断）。
pub(crate) fn parse_gemini_doc(data: &str) -> Option<Value> {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(trimmed) {
        map.entry("messages".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        return Some(Value::Object(map));
    }

    let mut metadata = serde_json::Map::new();
    let mut messages: Vec<Value> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut seen = false;
    for line in data.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(Value::Object(mut record)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        seen = true;
        if let Some(rewind) = record.get("$rewindTo").and_then(Value::as_str) {
            let len = index.get(rewind).copied().unwrap_or(0);
            messages.truncate(len);
            index.retain(|_, i| *i < len);
        } else if record.get("id").is_some_and(Value::is_string) {
            upsert_gemini_message(&mut messages, &mut index, Value::Object(record));
        } else if let Some(Value::Object(mut set)) = record.remove("$set") {
            if let Some(Value::Array(list)) = set.remove("messages") {
                messages.clear();
                index.clear();
                for m in list {
                    upsert_gemini_message(&mut messages, &mut index, m);
                }
            }
            metadata.extend(set);
        } else if record.get("sessionId").is_some_and(Value::is_string) {
            if let Some(Value::Array(list)) = record.remove("messages") {
                for m in list {
                    upsert_gemini_message(&mut messages, &mut index, m);
                }
            }
            metadata.extend(record);
        }
    }
    if !seen {
        return None;
    }
    metadata.insert("messages".to_string(), Value::Array(messages));
    Some(Value::Object(metadata))
}

fn upsert_gemini_message(messages: &mut Vec<Value>, index: &mut HashMap<String, usize>, msg: Value) {
    let Some(id) = msg.get("id").and_then(Value::as_str).map(str::to_string) else {
        return;
    };
    match index.get(&id).copied() {
        Some(i) => messages[i] = msg,
        None => {
            index.insert(id, messages.len());
            messages.push(msg);
        }
    }
}

fn parse_gemini_file(path: &Path, project_root: Option<String>) -> Option<Scanned> {
    let text = read_text(path).ok()?;
    let doc = parse_gemini_doc(&text)?;
    let sid = doc
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)?;
    let created_at = doc.get("startTime").and_then(ts_ms);
    let last_active_at = doc.get("lastUpdated").and_then(ts_ms).or(created_at);

    let first_user = doc
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|msgs| {
            msgs.iter()
                .filter(|m| m.get("type").and_then(Value::as_str) == Some("user"))
                .map(|m| m.get("content").map(text_of).unwrap_or_default())
                .find(|t| !is_ignored_user_text(t))
                .map(|t| truncate_title(&t))
        });

    let raw_title = first_user
        .or_else(|| project_root.as_deref().and_then(path_basename))
        .unwrap_or_else(|| "未命名会话".to_string());

    let mut move_paths = vec![path.to_path_buf()];
    for ext in ["json", "jsonl"] {
        let alt = path.with_extension(ext);
        if alt != path && alt.is_file() && !move_paths.contains(&alt) {
            move_paths.push(alt);
        }
    }

    Some(Scanned {
        tool: "gemini-cli",
        sid: sid.clone(),
        raw_title,
        project_dir: project_root,
        created_at: created_at.unwrap_or_else(|| mtime_ms(path)),
        last_active_at: last_active_at.unwrap_or_else(|| mtime_ms(path)),
        resume_command: Some(format!("gemini --resume {sid}")),
        read_path: path.to_path_buf(),
        move_paths,
    })
}

/// 扫描 `~/.gemini/tmp/<project>/chats/session-*.json(.jsonl)`。
///
/// resume 迁移后留下的旧版 `.json` 不再单列，只认 `.jsonl`。
pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let root = env.gemini.join("tmp");
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let proj = entry.path();
        if !proj.is_dir() {
            continue;
        }
        let chats = proj.join("chats");
        let Ok(files) = fs::read_dir(&chats) else {
            continue;
        };
        let project_root = fs::read_to_string(proj.join(".project_root"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut paths: Vec<PathBuf> = Vec::new();
        for f in files.flatten() {
            let path = f.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("session-") {
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext != "json" && ext != "jsonl" {
                continue;
            }
            // resume 迁移后留下的旧版 .json 不再单列，只认 .jsonl。
            if ext == "json" && path.with_extension("jsonl").exists() {
                continue;
            }
            paths.push(path);
        }
        for path in paths {
            if let Some(s) = parse_gemini_file(&path, project_root.clone()) {
                out.push(s);
            }
        }
    }
}

/// 读取 Gemini 会话正文（旧版 JSON 对象或新版 JSONL 回放后的完整消息序列）。
pub(crate) fn load_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let Some(doc) = parse_gemini_doc(&text) else {
        return Ok(Vec::new());
    };
    let mut out: Vec<Value> = Vec::new();
    let Some(msgs) = doc.get("messages").and_then(Value::as_array) else {
        return Ok(out);
    };
    for m in msgs {
        let role = match m.get("type").and_then(Value::as_str) {
            Some("user") => "user",
            Some("gemini") => "assistant",
            _ => continue,
        };
        let mut text = m.get("content").map(text_of).unwrap_or_default();
        if role == "user" {
            text = clean_user_text(&text);
            if text.trim().is_empty() || is_ignored_user_text(&text) {
                continue;
            }
        }
        if text.trim().is_empty() {
            continue;
        }
        let ts = m.get("timestamp").and_then(ts_ms).unwrap_or(0);
        out.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    Ok(out)
}

/// Gemini CLI 没有原生标题字段：返回 `Ok(None)`，由调用方写入本地覆盖层
/// （`~/.nexum/agent-sessions-state.json`），保持原有「标题只写覆盖层」语义。
pub(crate) fn apply_title(
    _s: &Scanned,
    _title: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    Ok(None)
}

pub(crate) fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let out = Sha256::digest(text.as_bytes());
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// Gemini CLI：workspace 由 `.project_root` 决定，并把会话聊天文件搬到 sha256(新目录) 对应的桶。
///
/// 先检查全部目标文件是否重名，全部通过后才创建新桶、写 `.project_root` 并搬移；搬移失败时回滚已搬文件。
/// 模块 API 不接收 `AgentEnv`：从 `s.read_path`（`<gemini>/tmp/<project>/chats/session-*`）回溯
/// 最近的 `tmp` 祖先目录，定位 `<gemini>/tmp`。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let tmp_root = s
        .read_path
        .ancestors()
        .find(|a| a.file_name().and_then(|n| n.to_str()) == Some("tmp"))
        .map(Path::to_path_buf)
        .ok_or_else(|| "无法定位 Gemini CLI 会话目录".to_string())?;
    let proj = tmp_root.join(sha256_hex(new_dir));
    let chats = proj.join("chats");
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    for p in &s.move_paths {
        if !p.is_file() {
            continue;
        }
        let dest = chats.join(p.file_name().unwrap_or_default());
        if dest == *p {
            continue;
        }
        if dest.exists() {
            return Err(format!("目标项目目录下已存在同名会话文件：{}", dest.display()));
        }
        moves.push((p.clone(), dest));
    }
    fs::create_dir_all(&chats).map_err(|e| format!("创建目标目录失败：{e}"))?;
    durable_write_str(&proj.join(".project_root"), &format!("{new_dir}\n"))
        .map_err(|e| format!("写入 .project_root 失败：{e}"))?;
    let mut notes = vec![format!("已更新 .project_root → {}", proj.display())];
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (p, dest) in &moves {
        if let Err(e) = move_path(p, dest) {
            for (from, to) in moved.iter().rev() {
                let _ = move_path(to, from);
            }
            return Err(e);
        }
        moved.push((p.clone(), dest.clone()));
        notes.push(format!("会话文件已移至 {}", dest.display()));
    }
    Ok(notes)
}
