//! ZCode SQLite 平台切片：会话发现、正文、标题、工作目录与原生行删除。

use serde_json::Value;
use std::path::Path;

use super::core::*;

pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let db = env.zcode.join("cli").join("db").join("db.sqlite");
    if !db.is_file() {
        return;
    }
    let Ok(conn) = open_sqlite_ro(&db) else {
        return;
    };
    if !sqlite_has_table(&conn, "session") {
        return;
    }
    let rows = query_json_rows(
        &conn,
        "SELECT id, title, directory, time_created, time_updated, parent_id FROM session \
         WHERE time_deleted IS NULL \
         AND ((parent_id IS NULL AND task_type = 'interactive') \
              OR task_type IN ('fork', 'workflow_parent')) \
         ORDER BY time_updated DESC",
        (),
    );
    for row in rows {
        let Some(sid) = row.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let dir = row
            .get("directory")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let title = row
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let raw_title = title
            .or_else(|| dir.as_deref().and_then(path_basename))
            .unwrap_or_else(|| sid.to_string());
        let created = row
            .get("time_created")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(0);
        let updated = row
            .get("time_updated")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(created);
        out.push(Scanned {
            tool: "zcode",
            sid: sid.to_string(),
            raw_title,
            project_dir: dir,
            created_at: created,
            last_active_at: updated.max(created),
            resume_command: None,
            read_path: db.clone(),
            move_paths: Vec::new(),
        });
    }
}

pub(crate) fn load_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    let conn = open_sqlite_ro(path)?;
    if !sqlite_has_table(&conn, "message") {
        return Ok(Vec::new());
    }
    let rows = query_json_rows(
        &conn,
        "SELECT id, sequence, data FROM message WHERE session_id = ?1 \
         AND json_valid(data) AND json_extract(data, '$.role') IN ('user', 'assistant') \
         ORDER BY sequence",
        rusqlite::params![sid],
    );
    let has_parts = sqlite_has_table(&conn, "part");
    let mut out = Vec::new();
    for row in rows {
        let Some(message_id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        let data = row.get("data").and_then(Value::as_str).unwrap_or("");
        let Ok(info) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        let role = info.get("role").and_then(Value::as_str).unwrap_or("user").to_string();
        let ts = info
            .pointer("/time/created")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(0);
        let parts = if has_parts {
            query_json_rows(
                &conn,
                "SELECT data FROM part WHERE message_id = ?1 AND session_id = ?2 ORDER BY sequence",
                rusqlite::params![message_id, sid],
            )
            .into_iter()
            .filter_map(|p| {
                p.get("data")
                    .and_then(Value::as_str)
                    .and_then(|d| serde_json::from_str::<Value>(d).ok())
            })
            .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let text = opencode_parts_text(&parts);
        push_dialog(&mut out, &role, &text, ts);
    }
    Ok(out)
}

pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let ok = sqlite_set_column(
        &s.read_path,
        "session",
        "title",
        "id",
        &s.sid,
        title.unwrap_or(""),
    )?;
    if !ok {
        return match title {
            Some(_) => Err("未能更新 ZCode 的 session.title（列不存在或未找到该会话记录）".to_string()),
            None => Ok(vec!["没有找到 ZCode 原生标题记录，保持默认标题".to_string()]),
        };
    }
    Ok(vec![match title {
        Some(_) => "已更新 session.title".to_string(),
        None => "已清除 session.title".to_string(),
    }])
}

pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let ok = sqlite_set_column(&s.read_path, "session", "directory", "id", &s.sid, new_dir)?;
    if !ok {
        return Err(
            "未能更新 ZCode 的 session.directory（表或列不存在，或未找到该会话记录）".to_string(),
        );
    }
    Ok(vec!["已更新 session.directory".to_string()])
}

fn delete_rows_where_session(path: &Path, sid: &str, specs: &[(&str, &str)]) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let conn = rusqlite::Connection::open(path).map_err(|e| format!("打开数据库失败：{e}"))?;
    for (sql, table) in specs {
        if sqlite_has_table(&conn, table) {
            let _ = conn.execute(sql, [sid]);
        }
    }
    Ok(())
}

pub(crate) fn delete_native(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(
        path,
        sid,
        &[
            ("DELETE FROM part WHERE session_id = ?1", "part"),
            ("DELETE FROM message WHERE session_id = ?1", "message"),
            ("DELETE FROM session WHERE id = ?1", "session"),
        ],
    )
}
