//! OpenCode 旧版 JSON storage：`storage/session/**/*.json`、`storage/message/<sid>/`
//! 与 `storage/part/<message_id>/`。

use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

use super::super::core::*;
use crate::infrastructure::fs::durable_write_str;

/// 扫描 `storage/session` 下的会话 JSON，跳过 SQLite 已登记的 sid。
pub(super) fn scan(storage: &Path, seen: &mut HashSet<String>, out: &mut Vec<Scanned>) {
    let mut files = Vec::new();
    collect_files_with_ext(&storage.join("session"), "json", &mut files);
    for path in files {
        let Some(v) = read_json_file(&path) else {
            continue;
        };
        let Some(sid) = v
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if seen.contains(sid) {
            continue;
        }
        let directory = v
            .get("directory")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let title = v
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let raw_title = if title.is_empty() {
            path_basename(&directory).unwrap_or_else(|| sid.to_string())
        } else {
            title
        };
        let created = v.pointer("/time/created").and_then(ts_ms).unwrap_or(0);
        let updated = v
            .pointer("/time/updated")
            .and_then(ts_ms)
            .filter(|t| *t > 0)
            .unwrap_or(created);
        let message_dir = storage.join("message").join(sid);
        let mut move_paths = vec![path.clone()];
        let read_path = if message_dir.is_dir() {
            move_paths.push(message_dir.clone());
            if let Ok(rd) = fs::read_dir(&message_dir) {
                for entry in rd.flatten() {
                    if let Some(stem) = entry.path().file_stem().and_then(|s| s.to_str()) {
                        let part_dir = storage.join("part").join(stem);
                        if part_dir.is_dir() {
                            move_paths.push(part_dir);
                        }
                    }
                }
            }
            message_dir
        } else {
            path
        };
        seen.insert(sid.to_string());
        out.push(Scanned {
            tool: "opencode",
            sid: sid.to_string(),
            raw_title,
            project_dir: (!directory.trim().is_empty()).then_some(directory),
            created_at: created,
            last_active_at: updated,
            resume_command: Some(format!("opencode -s {sid}")),
            read_path,
            move_paths,
        });
    }
}

/// 读取旧版 JSON 正文：消息按 `(time.created, id)` 排序，part 取 `storage/part/<消息 id>/`
/// （回收站内则回退到消息目录的同级同名目录）。
pub(super) fn load_messages(msg_dir: &Path) -> Result<Vec<Value>, String> {
    let storage = msg_dir
        .parent()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf);
    let mut files = Vec::new();
    collect_files_with_ext(msg_dir, "json", &mut files);
    // (ts, msg_id, role, parts)
    let mut entries: Vec<(i64, String, String, Vec<Value>)> = Vec::new();
    for file in files {
        let Some(v) = read_json_file(&file) else {
            continue;
        };
        let Some(id) = v.get("id").and_then(Value::as_str) else {
            continue;
        };
        let role = v
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let ts = v.pointer("/time/created").and_then(ts_ms).unwrap_or(0);
        let mut part_files = Vec::new();
        if let Some(storage) = &storage {
            collect_files_with_ext(&storage.join("part").join(id), "json", &mut part_files);
        }
        if part_files.is_empty() {
            // 回收站内消息目录与 part 目录被平铺到同一层（目录名为消息 id）。
            if let Some(sibling) = msg_dir.parent().map(|p| p.join(id)) {
                collect_files_with_ext(&sibling, "json", &mut part_files);
            }
        }
        part_files.sort();
        let parts: Vec<Value> = part_files
            .iter()
            .filter_map(|p| read_json_file(p))
            .collect();
        entries.push((ts, id.to_string(), role, parts));
    }
    entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut out = Vec::new();
    for (ts, _id, role, parts) in entries {
        let text = opencode_parts_text(&parts);
        push_dialog(&mut out, &role, &text, ts);
    }
    Ok(out)
}

/// 旧版 JSON 会话文件的标题写回（`title` 为空串时移除该字段）。
pub(super) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let file = s
        .move_paths
        .iter()
        .find(|p| p.is_file())
        .ok_or_else(|| "未找到 OpenCode 会话 JSON 文件".to_string())?;
    let mut v = read_json_file(file).ok_or_else(|| "读取会话 JSON 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("OpenCode 会话 JSON 不是对象".to_string());
    };
    let changed = match title {
        Some(t) => {
            let old = obj
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            obj.insert("title".to_string(), Value::String(t.to_string()));
            old != t
        }
        None => obj
            .remove("title")
            .is_some_and(|old| old.as_str().is_some_and(|s| !s.trim().is_empty())),
    };
    if !changed {
        return Ok(vec!["OpenCode 会话 JSON 的标题已是目标值".to_string()]);
    }
    durable_write_str(file, &serde_json::to_string(&v).map_err(|e| e.to_string())?)
        .map_err(|e| format!("写入会话 JSON 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => "已更新会话 JSON 的 title".to_string(),
        None => "已清除会话 JSON 的 title".to_string(),
    }])
}

/// 旧版 JSON 会话文件的工作目录写回；缺少字符串型 `directory` 字段时报错不改写。
pub(super) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let file = s
        .move_paths
        .iter()
        .find(|p| p.is_file())
        .ok_or_else(|| "未找到 OpenCode 会话 JSON 文件".to_string())?;
    let mut v = read_json_file(file).ok_or_else(|| "读取会话 JSON 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("OpenCode 会话 JSON 不是对象".to_string());
    };
    if !obj.get("directory").is_some_and(Value::is_string) {
        return Err("OpenCode 会话 JSON 缺少 directory 字段，未改写".to_string());
    }
    obj.insert("directory".to_string(), Value::String(new_dir.to_string()));
    durable_write_str(file, &serde_json::to_string(&v).map_err(|e| e.to_string())?)
        .map_err(|e| format!("写入会话 JSON 失败：{e}"))?;
    Ok(vec!["已更新会话 JSON 的 directory".to_string()])
}
