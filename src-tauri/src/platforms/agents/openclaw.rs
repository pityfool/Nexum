//! OpenClaw 平台切片：SQLite 会话库与旧版 JSONL 的发现、正文、标题、工作目录和原生删除。

use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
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

fn decode_stored_event(json: Option<String>, zstd: Option<Vec<u8>>) -> Option<Value> {
    if let Some(j) = json.filter(|j| !j.trim().is_empty()) {
        return serde_json::from_str::<Value>(&j).ok();
    }
    let bytes = zstd?;
    let decoded = zstd_decode(&bytes).ok()?;
    serde_json::from_slice::<Value>(&decoded).ok()
}

fn pi_like_dialog(value: &Value) -> Option<(String, String)> {
    if value.get("type").and_then(Value::as_str) != Some("message") {
        return None;
    }
    let msg = value.get("message")?;
    let role = msg.get("role").and_then(Value::as_str)?;
    if role != "user" && role != "assistant" {
        return None;
    }
    let text = dialog_text_of(msg.get("content").unwrap_or(&Value::Null));
    if text.trim().is_empty() {
        return None;
    }
    Some((role.to_string(), text))
}

fn scan_db(conn: &Connection, db: &Path) -> Vec<Scanned> {
    if !sqlite_has_table(conn, "transcript_events") || !sqlite_has_table(conn, "session_windows") {
        return Vec::new();
    }
    let rows = query_json_rows(
        conn,
        "SELECT w.session_id AS session_id, \
         CASE WHEN n.current_session_id = w.session_id \
              THEN COALESCE(NULLIF(TRIM(n.label), ''), NULLIF(TRIM(n.display_name), '')) END AS title, \
         NULLIF(TRIM(w.display_name), '') AS window_name, \
         CASE WHEN n.current_session_id = w.session_id THEN n.last_activity_at END AS last_activity_at, \
         w.created_at AS created_at, w.updated_at AS updated_at \
         FROM session_windows w LEFT JOIN session_nodes n ON n.session_key = w.session_key \
         WHERE EXISTS (SELECT 1 FROM transcript_events e WHERE e.session_id = w.session_id)",
        (),
    );
    let mut out = Vec::new();
    for row in rows {
        let Some(sid) = row
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut name = row
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| row.get("window_name").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut cwd: Option<String> = None;
        let mut first_user: Option<String> = None;
        if let Ok(mut stmt) = conn.prepare(
            "SELECT event_json, event_zstd FROM transcript_events WHERE session_id = ?1 ORDER BY seq LIMIT 12",
        ) {
            if let Ok(events) = stmt.query_map([sid], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<Vec<u8>>>(1)?,
                ))
            }) {
                for (j, z) in events.flatten() {
                    let Some(v) = decode_stored_event(j, z) else {
                        continue;
                    };
                    if cwd.is_none()
                        && v.get("type").and_then(Value::as_str) == Some("session")
                    {
                        cwd = v
                            .get("cwd")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string);
                    }
                    if first_user.is_none() {
                        if let Some((role, text)) = pi_like_dialog(&v) {
                            if role == "user" {
                                first_user = Some(text);
                            }
                        }
                    }
                }
            }
        }
        if name.is_none() {
            name = first_user.as_deref().and_then(clean_user_title);
        }
        let raw_title = name
            .or_else(|| cwd.as_deref().and_then(path_basename))
            .unwrap_or_else(|| sid.to_string());
        let created = row
            .get("created_at")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(0);
        let updated = row
            .get("last_activity_at")
            .and_then(Value::as_i64)
            .or_else(|| row.get("updated_at").and_then(Value::as_i64))
            .or_else(|| row.get("created_at").and_then(Value::as_i64))
            .map(normalize_ts)
            .unwrap_or(created);
        out.push(Scanned {
            tool: "openclaw",
            sid: sid.to_string(),
            raw_title,
            project_dir: cwd,
            created_at: created,
            last_active_at: updated,
            resume_command: None,
            read_path: db.to_path_buf(),
            move_paths: Vec::new(),
        });
    }
    out
}

fn parse_jsonl(path: &Path) -> Option<Scanned> {
    let text = read_text(path).ok()?;
    let mut sid: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created = 0i64;
    let mut last = 0i64;
    let mut first_user: Option<String> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(ts) = v.get("timestamp").and_then(ts_ms) {
            if created == 0 {
                created = ts;
            }
            last = last.max(ts);
        }
        if v.get("type").and_then(Value::as_str) == Some("session") {
            if sid.is_none() {
                sid = v.get("id").and_then(Value::as_str).map(str::to_string);
            }
            if cwd.is_none() {
                cwd = v
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
            }
            continue;
        }
        if first_user.is_none() {
            if let Some((role, text)) = pi_like_dialog(&v) {
                if role == "user" {
                    first_user = Some(text);
                }
            }
        }
    }
    let sid = sid.or_else(|| file_stem_string(path))?;
    let raw_title = first_user
        .as_deref()
        .and_then(clean_user_title)
        .or_else(|| cwd.as_deref().and_then(path_basename))
        .unwrap_or_else(|| sid.clone());
    Some(Scanned {
        tool: "openclaw",
        sid,
        raw_title,
        project_dir: cwd,
        created_at: created,
        last_active_at: last.max(created),
        resume_command: None,
        read_path: path.to_path_buf(),
        move_paths: vec![path.to_path_buf()],
    })
}

pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let agents = env.openclaw.join("agents");
    let Ok(entries) = fs::read_dir(&agents) else {
        return;
    };
    let mut seen: HashSet<String> = HashSet::new();
    for agent in entries.flatten() {
        let dir = agent.path();
        if !dir.is_dir() {
            continue;
        }
        let db = dir.join("agent").join("openclaw-agent.sqlite");
        if db.is_file() {
            if let Ok(conn) = open_sqlite_ro(&db) {
                for s in scan_db(&conn, &db) {
                    seen.insert(s.sid.clone());
                    out.push(s);
                }
            }
        }
        let sessions_dir = dir.join("sessions");
        let Ok(files) = fs::read_dir(&sessions_dir) else {
            continue;
        };
        for entry in files.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(".jsonl.deleted."))
            {
                continue;
            }
            if let Some(s) = parse_jsonl(&path) {
                if seen.insert(s.sid.clone()) {
                    out.push(s);
                }
            }
        }
    }
}

pub(crate) fn load_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    if !is_db_file(path) {
        let text = read_text(path)?;
        let mut out = Vec::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some((role, text)) = pi_like_dialog(&v) {
                let ts = v.get("timestamp").and_then(ts_ms).unwrap_or(0);
                push_dialog(&mut out, &role, &text, ts);
            }
        }
        return Ok(out);
    }
    let conn = open_sqlite_ro(path)?;
    if !sqlite_has_table(&conn, "transcript_events") {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare(
            "SELECT event_json, event_zstd FROM transcript_events WHERE session_id = ?1 ORDER BY seq",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([sid], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<Vec<u8>>>(1)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (j, z) in rows.flatten() {
        let Some(v) = decode_stored_event(j, z) else {
            continue;
        };
        if let Some((role, text)) = pi_like_dialog(&v) {
            let ts = v.get("timestamp").and_then(ts_ms).unwrap_or(0);
            push_dialog(&mut out, &role, &text, ts);
        }
    }
    Ok(out)
}

/// SQLite 的 `session_nodes.label` / `session_windows.display_name` 原生写回；
/// 旧版 JSONL 没有标题字段，返回 `None` 由调用方退回本地覆盖层。
pub(crate) fn apply_title(s: &Scanned, title: Option<&str>) -> Result<Option<Vec<String>>, String> {
    if !s.move_paths.is_empty() {
        return Ok(None);
    }
    let value = title.unwrap_or("");
    let mut notes = Vec::new();
    for (table, col, id_col) in [
        ("session_nodes", "label", "current_session_id"),
        ("session_windows", "display_name", "session_id"),
    ] {
        if sqlite_set_column(&s.read_path, table, col, id_col, &s.sid, value)? {
            notes.push(format!("已更新数据库 {table}.{col}"));
        }
    }
    if notes.is_empty() {
        if title.is_some() {
            return Err(
                "未能更新 OpenClaw 的 session_nodes.label / session_windows.display_name（表或列不存在，或未找到该会话记录）"
                    .to_string(),
            );
        }
        return Ok(Some(vec![
            "没有找到 OpenClaw 原生标题记录，保持默认标题".to_string()
        ]));
    }
    Ok(Some(notes))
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

/// SQLite `transcript_events` 里 session 事件（明文 JSON 或 zstd 压缩）的 cwd，或旧版 JSONL。
pub(crate) fn apply_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    if s.move_paths.is_empty() {
        let conn = Connection::open(&s.read_path).map_err(|e| format!("打开数据库失败：{e}"))?;
        if !sqlite_has_table(&conn, "transcript_events") {
            return Err("OpenClaw 数据库缺少 transcript_events 表，无法改写工作目录".to_string());
        }
        let rows: Vec<(i64, Option<String>, Option<Vec<u8>>)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT rowid, event_json, event_zstd FROM transcript_events WHERE session_id = ?1",
                )
                .map_err(|e| format!("读取 OpenClaw 事件失败：{e}"))?;
            let mapped = stmt
                .query_map([s.sid.as_str()], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<Vec<u8>>>(2)?,
                    ))
                })
                .map_err(|e| format!("读取 OpenClaw 事件失败：{e}"))?;
            mapped.flatten().collect()
        };
        let mut updated_json = 0usize;
        let mut updated_zstd = 0usize;
        for (rowid, j, z) in rows {
            if let Some(text) = j.filter(|t| !t.trim().is_empty()) {
                let Ok(mut v) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if v.get("type").and_then(Value::as_str) == Some("session")
                    && v.get("cwd").is_some_and(Value::is_string)
                {
                    v["cwd"] = Value::String(new_dir.to_string());
                    conn.execute(
                        "UPDATE transcript_events SET event_json = ?1 WHERE rowid = ?2",
                        rusqlite::params![serde_json::to_string(&v).unwrap_or(text), rowid],
                    )
                    .map_err(|e| format!("更新 OpenClaw 事件失败：{e}"))?;
                    updated_json += 1;
                }
            } else if let Some(bytes) = z {
                let Ok(decoded) = zstd_decode(&bytes) else {
                    continue;
                };
                let Ok(mut v) = serde_json::from_slice::<Value>(&decoded) else {
                    continue;
                };
                if v.get("type").and_then(Value::as_str) == Some("session")
                    && v.get("cwd").is_some_and(Value::is_string)
                {
                    v["cwd"] = Value::String(new_dir.to_string());
                    let re = serde_json::to_vec(&v).map_err(|e| e.to_string())?;
                    let packed = zstd::stream::encode_all(re.as_slice(), 1)
                        .map_err(|e| format!("压缩 OpenClaw 事件失败：{e}"))?;
                    conn.execute(
                        "UPDATE transcript_events SET event_zstd = ?1 WHERE rowid = ?2",
                        rusqlite::params![packed, rowid],
                    )
                    .map_err(|e| format!("更新 OpenClaw 事件失败：{e}"))?;
                    updated_zstd += 1;
                }
            }
        }
        if updated_json + updated_zstd == 0 {
            return Err(
                "未找到可改写的 OpenClaw session 事件（可能已被清理，或事件格式已变）".to_string(),
            );
        }
        notes.push(format!(
            "已更新 {updated_json} 条明文 / {updated_zstd} 条压缩 session 事件的 cwd"
        ));
        return Ok(notes);
    }
    let n = rewrite_session_line_cwd(&s.read_path, &["session"], new_dir)?;
    if n == 0 {
        return Err("未找到可改写的 OpenClaw session 记录 cwd".to_string());
    }
    notes.push(format!("已改写 {n} 条 session 记录的 cwd"));
    Ok(notes)
}

pub(crate) fn delete_native(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(
        path,
        sid,
        &[
            (
                "DELETE FROM transcript_events WHERE session_id = ?1",
                "transcript_events",
            ),
            (
                "DELETE FROM session_windows WHERE session_id = ?1",
                "session_windows",
            ),
        ],
    )
}
