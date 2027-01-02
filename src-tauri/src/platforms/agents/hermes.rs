//! Hermes 平台切片：SQLite state.db 与旧版 JSONL 的发现、正文、标题、工作目录和原生删除。

use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

use crate::domain::transcript::clean_user_text;

use super::core::*;

fn clean_user_title(raw: &str) -> Option<String> {
    let cleaned = clean_user_text(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || is_ignored_user_text(trimmed) {
        None
    } else {
        Some(truncate_title(trimmed))
    }
}

fn decode_content(raw: &str) -> String {
    match raw.strip_prefix("\u{0}json:") {
        Some(json) => serde_json::from_str::<Value>(json)
            .map(|v| dialog_text_of(&v))
            .unwrap_or_else(|_| raw.to_string()),
        None => raw.to_string(),
    }
}

fn first_user(conn: &rusqlite::Connection, sid: &str) -> Option<String> {
    let raw = conn
        .query_row(
            "SELECT content FROM messages WHERE session_id = ?1 AND role = 'user' ORDER BY id ASC LIMIT 1",
            [sid],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()?;
    Some(decode_content(&raw))
}

fn parse_jsonl(path: &Path) -> Option<Scanned> {
    let text = read_text(path).ok()?;
    let mut sid: Option<String> = None;
    let mut title: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut first_ts = 0i64;
    let mut last_ts = 0i64;
    let mut first_user: Option<String> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let ts = v
            .get("timestamp")
            .or_else(|| v.get("ts"))
            .and_then(ts_ms)
            .unwrap_or(0);
        if ts > 0 {
            if first_ts == 0 {
                first_ts = ts;
            }
            last_ts = last_ts.max(ts);
        }
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "session" || kind == "init" {
            if sid.is_none() {
                sid = v
                    .get("id")
                    .or_else(|| v.get("sessionId"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            if title.is_none() {
                title = v
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
            }
            if cwd.is_none() {
                cwd = v
                    .get("cwd")
                    .or_else(|| v.get("directory"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
            }
            continue;
        }
        if first_user.is_none() {
            let msg = if kind == "message" {
                v.get("message")
            } else {
                Some(&v)
            };
            if let Some(msg) = msg {
                if msg.get("role").and_then(Value::as_str) == Some("user") {
                    let text = msg.get("content").map(dialog_text_of).unwrap_or_default();
                    if !text.trim().is_empty() {
                        first_user = Some(text);
                    }
                }
            }
        }
    }
    let sid = sid.or_else(|| file_stem_string(path))?;
    let raw_title = title
        .or_else(|| first_user.as_deref().and_then(clean_user_title))
        .or_else(|| cwd.as_deref().and_then(path_basename))
        .unwrap_or_else(|| sid.clone());
    Some(Scanned {
        tool: "hermes",
        sid,
        raw_title,
        project_dir: cwd,
        created_at: first_ts,
        last_active_at: last_ts.max(first_ts),
        resume_command: None,
        read_path: path.to_path_buf(),
        move_paths: vec![path.to_path_buf()],
    })
}

pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let db = env.hermes.join("state.db");
    let mut seen: HashSet<String> = HashSet::new();
    if db.is_file() {
        if let Ok(conn) = open_sqlite_ro(&db) {
            if sqlite_has_table(&conn, "sessions") {
                let rows = query_json_rows(
                    &conn,
                    "SELECT * FROM sessions ORDER BY rowid DESC LIMIT 500",
                    (),
                );
                let has_messages = sqlite_has_table(&conn, "messages");
                for row in rows {
                    let Some(sid) = row
                        .get("id")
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
                    let cwd = row
                        .get("cwd")
                        .and_then(Value::as_str)
                        .or_else(|| row.get("directory").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let created = row
                        .get("started_at")
                        .and_then(ts_ms)
                        .or_else(|| row.get("created_at").and_then(ts_ms))
                        .unwrap_or(0);
                    let updated = row
                        .get("last_activity_at")
                        .filter(|v| !v.is_null())
                        .and_then(ts_ms)
                        .or_else(|| row.get("ended_at").and_then(ts_ms))
                        .or_else(|| row.get("updated_at").and_then(ts_ms))
                        .unwrap_or(created);
                    let first_user = if title.is_none() && has_messages {
                        first_user(&conn, sid)
                    } else {
                        None
                    };
                    let raw_title = title
                        .or_else(|| first_user.as_deref().and_then(clean_user_title))
                        .or_else(|| cwd.as_deref().and_then(path_basename))
                        .unwrap_or_else(|| sid.to_string());
                    seen.insert(sid.to_string());
                    out.push(Scanned {
                        tool: "hermes",
                        sid: sid.to_string(),
                        raw_title,
                        project_dir: cwd,
                        created_at: created,
                        last_active_at: updated.max(created),
                        resume_command: None,
                        read_path: db.clone(),
                        move_paths: Vec::new(),
                    });
                }
            }
        }
    }
    let sessions_dir = env.hermes.join("sessions");
    let mut files = Vec::new();
    collect_files_with_ext(&sessions_dir, "jsonl", &mut files);
    for file in files {
        if let Some(s) = parse_jsonl(&file) {
            if seen.insert(s.sid.clone()) {
                out.push(s);
            }
        }
    }
}

fn load_jsonl(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let (msg, ts) = if v.get("type").and_then(Value::as_str) == Some("message") {
            let Some(msg) = v.get("message") else {
                continue;
            };
            let ts = v
                .get("timestamp")
                .or_else(|| msg.get("ts"))
                .or_else(|| msg.get("timestamp"))
                .and_then(ts_ms)
                .unwrap_or(0);
            (msg, ts)
        } else {
            let ts = v
                .get("timestamp")
                .or_else(|| v.get("ts"))
                .and_then(ts_ms)
                .unwrap_or(0);
            (&v, ts)
        };
        let Some(role) = msg.get("role").and_then(Value::as_str) else {
            continue;
        };
        let text = msg.get("content").map(dialog_text_of).unwrap_or_default();
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

pub(crate) fn load_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    if !is_db_file(path) {
        return load_jsonl(path);
    }
    let conn = open_sqlite_ro(path)?;
    if !sqlite_has_table(&conn, "messages") {
        return Ok(Vec::new());
    }
    let cols = sqlite_table_columns(&conn, "messages");
    let has_active = cols.iter().any(|c| c == "active");
    let has_compacted = cols.iter().any(|c| c == "compacted");
    let rows = query_json_rows(
        &conn,
        "SELECT * FROM messages WHERE session_id = ?1 ORDER BY id ASC",
        rusqlite::params![sid],
    );
    let mut out = Vec::new();
    for row in rows {
        let Some(role) = row.get("role").and_then(Value::as_str) else {
            continue;
        };
        if role != "user" && role != "assistant" {
            continue;
        }
        if has_active {
            let active = row.get("active").and_then(Value::as_i64);
            let compacted = row.get("compacted").and_then(Value::as_i64);
            if active == Some(0) && !(has_compacted && compacted == Some(1)) {
                continue;
            }
        }
        let raw = row.get("content").and_then(Value::as_str).unwrap_or("");
        let text = decode_content(raw);
        let ts = row
            .get("timestamp")
            .and_then(ts_ms)
            .or_else(|| row.get("created_at").and_then(ts_ms))
            .or_else(|| row.get("ts").and_then(ts_ms))
            .unwrap_or(0);
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

/// SQLite `sessions.title`，或旧版 JSONL 的 `session` / `init` 头记录 `title`。
pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Option<Vec<String>>, String> {
    if s.move_paths.is_empty() {
        let ok = sqlite_set_column(
            &s.read_path,
            "sessions",
            "title",
            "id",
            &s.sid,
            title.unwrap_or(""),
        )?;
        if !ok {
            return match title {
                Some(_) => Err(
                    "未能更新 Hermes 的 sessions.title（列不存在或未找到该会话记录）".to_string(),
                ),
                None => Ok(Some(vec![
                    "没有找到 Hermes 原生标题记录，保持默认标题".to_string()
                ])),
            };
        }
        return Ok(Some(vec![match title {
            Some(_) => "已更新数据库 sessions.title".to_string(),
            None => "已清除数据库 sessions.title".to_string(),
        }]));
    }
    let n = rewrite_jsonl_lines(&s.read_path, |obj| {
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "session" && kind != "init" {
            return false;
        }
        let id_ok = match obj
            .get("id")
            .or_else(|| obj.get("sessionId"))
            .and_then(Value::as_str)
        {
            Some(id) => id == s.sid,
            None => true,
        };
        if !id_ok {
            return false;
        }
        match title {
            Some(t) => {
                obj.insert("title".to_string(), Value::String(t.to_string()));
                true
            }
            None => obj.remove("title").is_some(),
        }
    })?;
    if n == 0 {
        return match title {
            Some(_) => Err("未找到可写回标题的 Hermes session / init 记录".to_string()),
            None => Ok(Some(vec![
                "会话文件里没有自定义标题记录，保持默认标题".to_string()
            ])),
        };
    }
    Ok(Some(vec![format!(
        "已改写 {n} 条 Hermes session 记录的 title"
    )]))
}

fn rewrite_session_line_cwd(path: &Path, kinds: &[&str], new_dir: &str) -> Result<usize, String> {
    rewrite_jsonl_lines(path, |obj| {
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if !kinds.contains(&kind) {
            return false;
        }
        let mut dirty = false;
        for key in ["cwd", "directory"] {
            if obj.get(key).is_some_and(Value::is_string) {
                obj.insert(key.to_string(), Value::String(new_dir.to_string()));
                dirty = true;
            }
        }
        dirty
    })
}

/// SQLite `sessions` 表的 cwd / directory 列，或旧版 JSONL 的 session / init 行。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    if s.move_paths.is_empty() {
        let mut touched = false;
        for col in ["cwd", "directory"] {
            if sqlite_set_column(&s.read_path, "sessions", col, "id", &s.sid, new_dir)? {
                notes.push(format!("已更新数据库 sessions.{col}"));
                touched = true;
            }
        }
        if !touched {
            return Err(
                "未能更新 Hermes 的 sessions.cwd / directory（列不存在或未找到该会话记录）"
                    .to_string(),
            );
        }
        return Ok(notes);
    }
    let n = rewrite_session_line_cwd(&s.read_path, &["session", "init"], new_dir)?;
    if n == 0 {
        return Err("未找到可改写的 Hermes session 记录 cwd".to_string());
    }
    notes.push(format!("已改写 {n} 条 session 记录的 cwd"));
    Ok(notes)
}

pub(crate) fn delete_native(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(
        path,
        sid,
        &[
            ("DELETE FROM messages WHERE session_id = ?1", "messages"),
            ("DELETE FROM sessions WHERE id = ?1", "sessions"),
        ],
    )
}
