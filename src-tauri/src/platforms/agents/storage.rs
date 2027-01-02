//! Agent 公共存储辅助：只读 SQLite、动态行映射、Zstd 解压与限深文件收集。

use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub(crate) fn open_sqlite_ro(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("打开数据库失败（{}）：{e}", path.display()))
}

pub(crate) fn sqlite_has_table(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

pub(crate) fn sqlite_table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

pub(crate) fn sqlite_has_column(conn: &Connection, table: &str, col: &str) -> bool {
    sqlite_table_columns(conn, table)
        .iter()
        .any(|c| c.eq_ignore_ascii_case(col))
}

/// 在第三方 SQLite 里更新某表某一列（表 / 列不存在时跳过，返回是否更新到行）。
pub(crate) fn sqlite_set_column(
    path: &Path,
    table: &str,
    col: &str,
    id_col: &str,
    id: &str,
    value: &str,
) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let conn = Connection::open(path).map_err(|e| format!("打开数据库失败：{e}"))?;
    if !sqlite_has_table(&conn, table) || !sqlite_has_column(&conn, table, col) {
        return Ok(false);
    }
    let n = conn
        .execute(
            &format!("UPDATE {table} SET {col} = ?1 WHERE {id_col} = ?2"),
            rusqlite::params![value, id],
        )
        .map_err(|e| format!("更新 {table}.{col} 失败：{e}"))?;
    Ok(n > 0)
}

/// 对 `specs` 里每条 `(SQL, table)` 执行按 sid 删除；表不存在则跳过。
pub(crate) fn delete_rows_where_session(
    path: &Path,
    sid: &str,
    specs: &[(&str, &str)],
) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let conn = Connection::open(path).map_err(|e| format!("打开数据库失败：{e}"))?;
    for (sql, table) in specs {
        if sqlite_has_table(&conn, table) {
            let _ = conn.execute(sql, [sid]);
        }
    }
    Ok(())
}

pub(crate) fn read_json_file(path: &Path) -> Option<Value> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
}

pub(crate) fn is_db_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("db" | "sqlite" | "sqlite3")
    )
}

/// 把查询结果转成 JSON 对象数组（SQLite 动态列）。
pub(crate) fn query_json_rows<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
) -> Vec<Value> {
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let cols: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let mapped = stmt.query_map(params, |row| {
        let mut map = serde_json::Map::new();
        for (i, name) in cols.iter().enumerate() {
            let value = match row.get_ref(i) {
                Ok(rusqlite::types::ValueRef::Null) => Value::Null,
                Ok(rusqlite::types::ValueRef::Integer(n)) => json!(n),
                Ok(rusqlite::types::ValueRef::Real(f)) => json!(f),
                Ok(rusqlite::types::ValueRef::Text(b)) => {
                    Value::String(String::from_utf8_lossy(b).into_owned())
                }
                Ok(rusqlite::types::ValueRef::Blob(_)) | Err(_) => Value::Null,
            };
            map.insert(name.clone(), value);
        }
        Ok(Value::Object(map))
    });
    match mapped {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => Vec::new(),
    }
}

/// 解压 zstd（支持多个串联 frame，供 DSH / OpenClaw 会话使用）。
pub(crate) fn zstd_decode(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        let frame = &bytes[offset..];
        let size = match zstd::zstd_safe::find_frame_compressed_size(frame) {
            Ok(size) => size,
            Err(_) if frame.len() < 4 || frame.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) => break,
            Err(_) => return Err("无效的 zstd 数据帧".to_string()),
        };
        if size == 0 || offset + size > bytes.len() {
            break;
        }
        let mut decoder =
            zstd::stream::read::Decoder::new(&frame[..size]).map_err(|e| e.to_string())?;
        decoder.read_to_end(&mut output).map_err(|e| e.to_string())?;
        offset += size;
    }
    Ok(output)
}

/// 递归收集指定文件名（限制深度）。
pub(crate) fn collect_files_named(
    dir: &Path,
    name: &str,
    depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_named(&path, name, depth - 1, out);
        } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
            out.push(path);
        }
    }
}
