//! MiniMax Code 平台切片：SQLite 会话发现、正文、标题、工作目录与原生行删除。

use serde_json::Value;
use std::path::Path;

use super::core::*;

pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let db = env
        .mcode
        .join("v2")
        .join("sqlite")
        .join("runtime-state.sqlite");
    if !db.is_file() {
        return;
    }
    let Ok(conn) = open_sqlite_ro(&db) else {
        return;
    };
    if !sqlite_has_table(&conn, "local_runtime_sessions") {
        return;
    }
    let rows = query_json_rows(
        &conn,
        "SELECT session_id, title, workspace_dir, created_at_ms, updated_at_ms \
         FROM local_runtime_sessions WHERE visibility <> 'hidden' AND archived = 0 \
         AND parent_session_id IS NULL AND session_kind NOT IN ('peek', 'channel', 'cron') \
         ORDER BY updated_at_ms DESC",
        (),
    );
    for row in rows {
        let Some(sid) = row
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = row
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let dir = row
            .get("workspace_dir")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let raw_title = title
            .or_else(|| dir.as_deref().and_then(path_basename))
            .unwrap_or_else(|| sid.to_string());
        let created = row
            .get("created_at_ms")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(0);
        let updated = row
            .get("updated_at_ms")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(created);
        out.push(Scanned {
            tool: "mcode",
            sid: sid.to_string(),
            raw_title,
            project_dir: dir,
            created_at: created,
            last_active_at: updated.max(created),
            resume_command: Some(format!("mcode --session {sid}")),
            read_path: db.clone(),
            move_paths: Vec::new(),
        });
    }
}

pub(crate) fn load_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    let conn = open_sqlite_ro(path)?;
    let rows = if sqlite_has_table(&conn, "local_runtime_message_rows") {
        query_json_rows(
            &conn,
            "SELECT role, data_json, created_at_ms FROM local_runtime_message_rows \
             WHERE session_id = ?1 ORDER BY rowid ASC",
            rusqlite::params![sid],
        )
    } else if sqlite_has_table(&conn, "local_runtime_messages") {
        query_json_rows(
            &conn,
            "SELECT json_extract(message.value, '$.role') AS role, message.value AS data_json, \
             NULL AS created_at_ms FROM local_runtime_messages, json_each(display_messages_json) AS message \
             WHERE session_id = ?1 ORDER BY message.key",
            rusqlite::params![sid],
        )
    } else {
        Vec::new()
    };
    let mut out = Vec::new();
    for row in rows {
        let Some(role) = row.get("role").and_then(Value::as_str) else {
            continue;
        };
        let data = row.get("data_json").and_then(Value::as_str).unwrap_or("");
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        let text = text_of(v.get("msg_content").unwrap_or(&Value::Null));
        let ts = row
            .get("created_at_ms")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .or_else(|| {
                v.get("timestamp")
                    .filter(|t| !t.is_null())
                    .or_else(|| v.get("created_at"))
                    .and_then(ts_ms)
            })
            .unwrap_or(0);
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

/// MiniMax Code：SQLite `local_runtime_sessions.title`。
pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Option<Vec<String>>, String> {
    let ok = sqlite_set_column(
        &s.read_path,
        "local_runtime_sessions",
        "title",
        "session_id",
        &s.sid,
        title.unwrap_or(""),
    )?;
    if !ok {
        return match title {
            Some(_) => Err(
                "未能更新 MiniMax Code 的 local_runtime_sessions.title（列不存在或未找到该会话记录）"
                    .to_string(),
            ),
            None => Ok(Some(vec![
                "没有找到 MiniMax Code 原生标题记录，保持默认标题".to_string(),
            ])),
        };
    }
    Ok(Some(vec![match title {
        Some(_) => "已更新 local_runtime_sessions.title".to_string(),
        None => "已清除 local_runtime_sessions.title".to_string(),
    }]))
}

/// MiniMax Code：SQLite `local_runtime_sessions.workspace_dir`。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let ok = sqlite_set_column(
        &s.read_path,
        "local_runtime_sessions",
        "workspace_dir",
        "session_id",
        &s.sid,
        new_dir,
    )?;
    if !ok {
        return Err(
            "未能更新 MiniMax Code 的 local_runtime_sessions.workspace_dir（表或列不存在，或未找到该会话记录）"
                .to_string(),
        );
    }
    Ok(vec![
        "已更新 local_runtime_sessions.workspace_dir".to_string()
    ])
}

pub(crate) fn delete_native(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(
        path,
        sid,
        &[
            (
                "DELETE FROM local_runtime_message_rows WHERE session_id = ?1",
                "local_runtime_message_rows",
            ),
            (
                "DELETE FROM local_runtime_messages WHERE session_id = ?1",
                "local_runtime_messages",
            ),
            (
                "DELETE FROM local_runtime_message_row_migrations WHERE session_id = ?1",
                "local_runtime_message_row_migrations",
            ),
            (
                "DELETE FROM local_runtime_sessions WHERE session_id = ?1",
                "local_runtime_sessions",
            ),
        ],
    )
}
