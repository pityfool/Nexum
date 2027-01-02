//! 扩展历史工作区索引的读写与目录搬移辅助。

use std::collections::HashSet;
use std::path::Path;

use serde_json::{json, Value};

use crate::infrastructure::fs_store::move_path;

use super::legacy::read_json;
use super::paths::{ext_index_path, ext_segment, ExtKey};

pub(crate) fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let tmp = path.with_extension("json.nexum-tmp");
    let text = serde_json::to_string(value).map_err(|e| format!("序列化索引失败：{e}"))?;
    std::fs::write(&tmp, text).map_err(|e| format!("写入索引失败：{e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换索引文件失败：{e}")
    })
}

/// 把一个 ws 的 `index.json` 里的会话条目取出（`want` 为空表示全部取出）。
///
/// 返回 `(被取出的条目, 该条目原本是否为 current, 取出后剩余的索引文档)`。
/// 只读，不改动原文件——调用方负责把剩余文档写回源索引（写回前先维护 `current`）。
/// 必须写回这里返回的剩余文档，不能重新读取原文件，否则被取出的条目会被原样写回。
pub(crate) fn take_ext_index_entries(
    index: &Path,
    want: &HashSet<String>,
) -> (Vec<Value>, bool, Option<Value>) {
    let Some(mut doc) = read_json(index) else {
        return (Vec::new(), false, None);
    };
    let current = doc
        .get("current")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut taken: Vec<Value> = Vec::new();
    let mut current_taken = false;
    if let Some(convs) = doc.get_mut("conversations").and_then(Value::as_array_mut) {
        let mut keep: Vec<Value> = Vec::with_capacity(convs.len());
        for c in convs.drain(..) {
            let id = c.get("id").and_then(Value::as_str).unwrap_or("");
            let hit = want.is_empty() || want.contains(id);
            if hit {
                if id == current {
                    current_taken = true;
                }
                taken.push(c);
            } else {
                keep.push(c);
            }
        }
        *convs = keep;
    }
    (taken, current_taken, Some(doc))
}

/// 从某个 ws 的 `index.json` 里移除一条会话（并维护 `current`）。返回是否真的移除了。
pub(crate) fn remove_ext_index_entry(index: &Path, conv_id: &str) -> Result<bool, String> {
    if !index.is_file() {
        return Ok(false);
    }
    let want: HashSet<String> = HashSet::from([conv_id.to_string()]);
    let (taken, current_taken, doc) = take_ext_index_entries(index, &want);
    if taken.is_empty() {
        return Ok(false);
    }
    let Some(mut doc) = doc else {
        return Ok(false);
    };
    if current_taken {
        let next = doc
            .get("conversations")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|c| c.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();
        if let Some(obj) = doc.as_object_mut() {
            obj.insert("current".to_string(), Value::String(next));
        }
    }
    write_json_atomic(index, &doc)?;
    Ok(true)
}

/// 从 `<ws>/index.json` 摘除指定会话条目并返回原条目；`current` 指向它时顺延到剩余第一条。
pub(crate) fn remove_conv_entry_from_index(
    root: &Path,
    source: &str,
    key: &ExtKey,
) -> Result<Option<Value>, String> {
    let index_path = ext_index_path(root, source, key)?;
    let Some(mut index) = read_json(&index_path) else {
        return Ok(None);
    };
    let Some(convs) = index
        .get_mut("conversations")
        .and_then(|v| v.as_array_mut())
    else {
        return Ok(None);
    };
    let Some(pos) = convs
        .iter()
        .position(|c| c.get("id").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()))
    else {
        return Ok(None);
    };
    let removed = convs.remove(pos);
    let next_current = convs
        .first()
        .and_then(|c| c.get("id"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if index.get("current").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()) {
        let replacement = next_current.unwrap_or_default();
        if let Some(obj) = index.as_object_mut() {
            obj.insert("current".to_string(), Value::String(replacement));
        }
    }
    write_json_atomic(&index_path, &index)?;
    Ok(Some(removed))
}

pub(crate) fn remove_conv_from_index(
    root: &Path,
    source: &str,
    key: &ExtKey,
) -> Result<bool, String> {
    Ok(remove_conv_entry_from_index(root, source, key)?.is_some())
}

/// 列出某 uid 下所有「出现过该会话」的 ws 目录：正文目录在、或索引里登记了它。
pub(crate) fn find_ext_ws_dirs_with_conv(
    root: &Path,
    source: &str,
    uid: &str,
    conv_id: &str,
) -> Vec<std::path::PathBuf> {
    let Some(seg) = ext_segment(source) else {
        return Vec::new();
    };
    let uid_dir = root.join(uid).join(seg);
    let mut out: Vec<std::path::PathBuf> = Vec::new();
    let Ok(ns_entries) = std::fs::read_dir(&uid_dir) else {
        return out;
    };
    for ns_entry in ns_entries.flatten() {
        let history = ns_entry.path().join("history");
        if !history.is_dir() {
            continue;
        }
        let Ok(ws_entries) = std::fs::read_dir(&history) else {
            continue;
        };
        for ws_entry in ws_entries.flatten() {
            let ws_dir = ws_entry.path();
            if !ws_dir.is_dir() {
                continue;
            }
            let has_dir = ws_dir.join(conv_id).is_dir();
            let in_index = read_json(&ws_dir.join("index.json"))
                .as_ref()
                .and_then(|v| v.get("conversations"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .any(|c| c.get("id").and_then(Value::as_str) == Some(conv_id))
                })
                .unwrap_or(false);
            if has_dir || in_index {
                out.push(ws_dir);
            }
        }
    }
    out.sort();
    out
}

/// 把 `entries` 合并进目标 `index.json`（去重；必要时维护 `current`）。
pub(crate) fn put_ext_index_entries(
    index: &Path,
    entries: &[Value],
    set_current: Option<&str>,
) -> Result<(), String> {
    if let Some(parent) = index.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目标 ws 目录失败：{e}"))?;
    }
    let mut doc = read_json(index)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({ "conversations": [], "current": "" }));
    if !doc
        .get("conversations")
        .map(Value::is_array)
        .unwrap_or(false)
    {
        doc["conversations"] = json!([]);
    }
    if !entries.is_empty() {
        let convs = doc["conversations"].as_array_mut().unwrap();
        for e in entries {
            let id = e.get("id").and_then(Value::as_str).unwrap_or("");
            if id.is_empty() {
                continue;
            }
            if !convs
                .iter()
                .any(|c| c.get("id").and_then(Value::as_str) == Some(id))
            {
                convs.push(e.clone());
            }
        }
        if doc
            .get("current")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
        {
            if let Some(cur) = set_current.or_else(|| {
                entries
                    .first()
                    .and_then(|e| e.get("id"))
                    .and_then(Value::as_str)
            }) {
                doc["current"] = Value::String(cur.to_string());
            }
        }
    }
    write_json_atomic(index, &doc)
}

/// 把**单条会话**从源 ws 目录迁到目标 ws 目录（只搬这一条，不动同工作区的其他会话）。
///
/// - 正文目录：源有、目标无 → 搬；目标已有 → 保留（不覆盖）；源也没有 → 跳过。
/// - 索引：把该会话条目从源 index 取出并入目标 index（去重、维护 current），
///   源 index 里的这一条被移除，其余会话原样保留。
///
/// 全程不删除源工作区目录、不覆盖目标已有数据。
/// 返回 `(是否真的搬了正文目录, 是否改动了索引)`。
pub(crate) fn move_ext_dir(
    old_ws_dir: &Path,
    new_ws_dir: &Path,
    conv_id: &str,
    _new_hash: &str,
) -> Result<(bool, bool), String> {
    if old_ws_dir == new_ws_dir {
        return Ok((false, false));
    }
    std::fs::create_dir_all(new_ws_dir).map_err(|e| format!("创建目标 ws 目录失败：{e}"))?;

    // 1) 正文目录
    let old_conv = old_ws_dir.join(conv_id);
    let new_conv = new_ws_dir.join(conv_id);
    let mut moved = false;
    if old_conv.is_dir() && !new_conv.exists() {
        move_path(&old_conv, &new_conv)?;
        moved = true;
    }

    // 2) 索引条目：从源取出该会话，并入目标
    let src_index = old_ws_dir.join("index.json");
    let dst_index = new_ws_dir.join("index.json");
    let want: HashSet<String> = HashSet::from([conv_id.to_string()]);
    let (src_entry, src_current_taken, src_doc) = take_ext_index_entries(&src_index, &want);
    let mut index_changed = src_current_taken || !src_entry.is_empty();

    // 源 index 里这一条已被 take 移除：回写「剩余文档」（保留其余会话）。
    if let Some(mut doc) = src_doc {
        if src_current_taken {
            let next = doc
                .get("conversations")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|c| c.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_default();
            if let Some(obj) = doc.as_object_mut() {
                obj.insert("current".to_string(), Value::String(next));
            }
        }
        write_json_atomic(&src_index, &doc)?;
    }

    // 目标 index：登记该会话（无条目则确保文件存在）
    let registered_before = read_json(&dst_index)
        .as_ref()
        .and_then(|v| v.get("conversations"))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .any(|c| c.get("id").and_then(Value::as_str) == Some(conv_id))
        })
        .unwrap_or(false);
    let set_current = Some(conv_id);
    put_ext_index_entries(&dst_index, &src_entry, set_current)?;
    if !registered_before && !src_entry.is_empty() {
        index_changed = true;
    }

    // 兜底：目标有该会话目录但索引仍没登记（例如数据早已在目标、源索引也是空的）
    if new_conv.is_dir() {
        let registered = read_json(&dst_index)
            .as_ref()
            .and_then(|v| v.get("conversations"))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .any(|c| c.get("id").and_then(Value::as_str) == Some(conv_id))
            })
            .unwrap_or(false);
        if !registered {
            let minimal = json!({ "id": conv_id, "type": "craft" });
            let _ = put_ext_index_entries(&dst_index, &[minimal], Some(conv_id));
            index_changed = true;
        }
    }
    Ok((moved, index_changed))
}
