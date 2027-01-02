//! OpenCode SQLite v2 正文：`session_message` 为消息行，`session_part` 为 part 行。

use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashMap;

use super::super::core::*;

pub(super) fn load_messages(conn: &Connection, sid: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT id, type, time_created, data FROM session_message WHERE session_id = ?1 ORDER BY seq ASC, rowid ASC")
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, String, i64, String)> = stmt
        .query_map([sid], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    let mut split: HashMap<String, Vec<Value>> = HashMap::new();
    if sqlite_has_table(conn, "session_part") {
        if let Ok(mut ps) = conn.prepare(
            "SELECT message_id, type, data FROM session_part WHERE session_id = ?1 ORDER BY message_id ASC, ordinal ASC",
        ) {
            if let Ok(prs) = ps.query_map([sid], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            }) {
                for (mid, ty, data) in prs.flatten() {
                    if let Ok(mut v) = serde_json::from_str::<Value>(&data) {
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert("type".to_string(), Value::String(ty));
                        }
                        split.entry(mid).or_default().push(v);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for (id, ty, ts, data) in rows {
        let Ok(v) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let role = match ty.as_str() {
            "user" => "user",
            "assistant" => "assistant",
            _ => continue,
        };
        let parts: Vec<Value> = if role == "assistant" {
            let mut parts = split.remove(&id).unwrap_or_default();
            if parts.is_empty() {
                if let Some(arr) = v.get("content").and_then(Value::as_array) {
                    parts = arr.clone();
                }
            }
            parts
        } else if let Some(t) = v.get("text").and_then(Value::as_str) {
            vec![json!({ "type": "text", "text": t })]
        } else if let Some(arr) = v.get("content").and_then(Value::as_array) {
            arr.clone()
        } else {
            Vec::new()
        };
        let text = opencode_parts_text(&parts);
        push_dialog(&mut out, role, &text, normalize_ts(ts));
    }
    Ok(out)
}
