//! OpenCode SQLite v1 正文：`message.data` 为消息 JSON，`part.data` 为 part JSON。

use rusqlite::Connection;
use serde_json::Value;

use super::super::core::*;

pub(super) fn load_messages(conn: &Connection, sid: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT id, time_created, data FROM message WHERE session_id = ?1 ORDER BY time_created ASC, id ASC")
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, i64, String)> = stmt
        .query_map([sid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    let mut out = Vec::new();
    for (id, ts, data) in rows {
        let Ok(v) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let role = v.get("role").and_then(Value::as_str).unwrap_or("");
        let mut parts = Vec::new();
        if let Ok(mut ps) = conn.prepare(
            "SELECT data FROM part WHERE session_id = ?1 AND message_id = ?2 ORDER BY time_created ASC, id ASC",
        ) {
            if let Ok(prs) = ps.query_map(rusqlite::params![sid, &id], |row| row.get::<_, String>(0)) {
                for d in prs.flatten() {
                    if let Ok(pv) = serde_json::from_str::<Value>(&d) {
                        parts.push(pv);
                    }
                }
            }
        }
        let text = opencode_parts_text(&parts);
        push_dialog(&mut out, role, &text, normalize_ts(ts));
    }
    Ok(out)
}
