//! OpenCode 平台切片：旧版 JSON storage 与 SQLite v1 / v2 的会话发现、正文、标题、
//! 工作目录与原生行删除。

mod json;
mod v1;
mod v2;

use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

use super::core::*;

/// 把 SQLite 行（`session` / `session_v2` 查询结果）转成扫描项。
fn db_scanned(row: &Value, db: &Path) -> Option<Scanned> {
    let sid = row
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?
        .to_string();
    let dir = row
        .get("directory")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let title = row
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let raw_title = if title.is_empty() {
        path_basename(&dir).unwrap_or_else(|| sid.clone())
    } else {
        title
    };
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
    Some(Scanned {
        tool: "opencode",
        sid: sid.clone(),
        raw_title,
        project_dir: (!dir.is_empty()).then_some(dir),
        created_at: created,
        last_active_at: updated,
        resume_command: Some(format!("opencode -s {sid}")),
        read_path: db.to_path_buf(),
        move_paths: Vec::new(),
    })
}

/// 扫描 OpenCode 会话：先读 SQLite（v2 优先，`session` 去重补充），再补旧版 JSON storage。
pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let storage = env.opencode.join("storage");
    let mut seen: HashSet<String> = HashSet::new();
    let db = env.opencode.join("opencode.db");
    if db.is_file() {
        if let Ok(conn) = open_sqlite_ro(&db) {
            let has_v2 =
                sqlite_has_table(&conn, "session_v2") && sqlite_has_table(&conn, "session_message");
            if has_v2 {
                let rows = query_json_rows(
                    &conn,
                    "SELECT s.id AS id, COALESCE(s.title, '') AS title, s.directory AS directory, \
                     s.time_created AS time_created, \
                     MAX(s.time_updated, COALESCE(MAX(m.time_updated), s.time_updated)) AS time_updated \
                     FROM session_v2 s LEFT JOIN session_message m ON m.session_id = s.id \
                     GROUP BY s.id ORDER BY time_updated DESC",
                    (),
                );
                for row in rows {
                    if let Some(s) = db_scanned(&row, &db) {
                        seen.insert(s.sid.clone());
                        out.push(s);
                    }
                }
            }
            if sqlite_has_table(&conn, "session") {
                let rows = query_json_rows(
                    &conn,
                    "SELECT id, COALESCE(title, '') AS title, directory, time_created, time_updated \
                     FROM session ORDER BY time_updated DESC",
                    (),
                );
                for row in rows {
                    if let Some(s) = db_scanned(&row, &db) {
                        if seen.insert(s.sid.clone()) {
                            out.push(s);
                        }
                    }
                }
            }
        }
    }
    json::scan(&storage, &mut seen, out);
}

fn load_db_messages(db: &Path, sid: &str) -> Result<Vec<Value>, String> {
    let conn = open_sqlite_ro(db)?;
    let has_v2 =
        sqlite_has_table(&conn, "session_v2") && sqlite_has_table(&conn, "session_message");
    if has_v2 {
        let in_v2 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_v2 WHERE id = ?1)",
                [sid],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false);
        if in_v2 {
            let msgs = v2::load_messages(&conn, sid)?;
            if !msgs.is_empty() {
                return Ok(msgs);
            }
            if sqlite_has_table(&conn, "message") {
                let msgs = v1::load_messages(&conn, sid)?;
                if !msgs.is_empty() {
                    return Ok(msgs);
                }
            }
            return Ok(msgs);
        }
    }
    if sqlite_has_table(&conn, "message") {
        v1::load_messages(&conn, sid)
    } else if has_v2 {
        v2::load_messages(&conn, sid)
    } else {
        Ok(Vec::new())
    }
}

/// 读取正文：目录按旧版 JSON storage 解析，数据库文件按 v1 / v2 回退解析。
pub(crate) fn load_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    if path.is_dir() {
        json::load_messages(path)
    } else if is_db_file(path) {
        load_db_messages(path, sid)
    } else {
        Ok(Vec::new())
    }
}

/// 标题写回：SQLite 更新 `session.title` / `session_v2.title`，旧版 JSON 更新 `title`。
pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Option<Vec<String>>, String> {
    if !s.move_paths.is_empty() {
        return json::apply_title(s, title).map(Some);
    }
    let value = title.unwrap_or("");
    let mut notes = Vec::new();
    for table in ["session", "session_v2"] {
        if sqlite_set_column(&s.read_path, table, "title", "id", &s.sid, value)? {
            notes.push(format!("已更新数据库 {table}.title"));
        }
    }
    if notes.is_empty() {
        return match title {
            Some(_) => Err(
                "未能更新 OpenCode 的 session.title / session_v2.title（表或列不存在，或未找到该会话记录）"
                    .to_string(),
            ),
            None => Ok(Some(vec!["没有找到 OpenCode 原生标题记录，保持默认标题".to_string()])),
        };
    }
    Ok(Some(notes))
}

/// 工作目录写回：SQLite 更新 `session.directory` / `session_v2.directory`，旧版 JSON 更新 `directory`。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    if !s.move_paths.is_empty() {
        return json::apply_workspace(s, new_dir);
    }
    let mut notes = Vec::new();
    for table in ["session", "session_v2"] {
        if sqlite_set_column(&s.read_path, table, "directory", "id", &s.sid, new_dir)? {
            notes.push(format!("已更新数据库 {table}.directory"));
        }
    }
    if notes.is_empty() {
        return Err(
            "未能更新 OpenCode 的 session.directory / session_v2.directory（表或列不存在，或未找到该会话记录）"
                .to_string(),
        );
    }
    Ok(notes)
}

/// 原生删除：按表存在性依次清理 v1 / v2 的 part、消息与会话行。
pub(crate) fn delete_native(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(
        path,
        sid,
        &[
            ("DELETE FROM part WHERE session_id = ?1", "part"),
            ("DELETE FROM message WHERE session_id = ?1", "message"),
            ("DELETE FROM session WHERE id = ?1", "session"),
            (
                "DELETE FROM session_part WHERE session_id = ?1",
                "session_part",
            ),
            (
                "DELETE FROM session_message WHERE session_id = ?1",
                "session_message",
            ),
            ("DELETE FROM session_v2 WHERE id = ?1", "session_v2"),
        ],
    )
}
