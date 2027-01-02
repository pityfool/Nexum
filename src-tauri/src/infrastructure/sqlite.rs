//! SQLite 公共辅助：连接、表结构探测、备份目录。
//!
//! 会话管理 / 空间管理 / 迁移共用同一套读写约定：
//! - 软删除统一用 `deleted_at`：`NULL` 或 `< 0`（WorkBuddy 的 spaces 表默认 `-1`）表示未删除，
//!   `>= 0` 表示已删除（时间戳，毫秒）；
//! - 写操作先开事务、失败回滚；连接设置 `busy_timeout`，兼容 WorkBuddy 运行中写入。

use std::path::{Path, PathBuf};

use rusqlite::{backup::Backup, Connection, OpenFlags};

use crate::platforms::workbuddy::paths;

/// 当前毫秒时间戳（与 WorkBuddy 时间列口径一致）。
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
        == 1
}

pub fn column_exists(conn: &Connection, table: &str, col: &str) -> bool {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return false;
    };
    let Ok(iter) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return false;
    };
    let names: Vec<String> = iter.flatten().collect();
    names.iter().any(|n| n == col)
}

/// 若列存在则返回列名，否则返回 `NULL` 占位（用于兼容不同版本的库结构）。
pub fn col_or_null(conn: &Connection, table: &str, col: &str) -> String {
    if column_exists(conn, table, col) {
        col.to_string()
    } else {
        "NULL".to_string()
    }
}

pub fn open_ro(db: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("会话数据库无法打开：{e}"))
}

pub fn open_rw(db: &Path) -> Result<Connection, String> {
    let conn = Connection::open(db).map_err(|e| format!("会话数据库无法打开：{e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(10));
    Ok(conn)
}

/// 运行 WorkBuddy 的数据库路径；不存在时返回中文错误。
pub fn workbuddy_db(v: paths::Variant) -> Result<PathBuf, String> {
    let db = v.workbuddy_db();
    if !db.is_file() {
        return Err(format!("未找到会话数据库：{}", db.display()));
    }
    Ok(db)
}

/// 在事务中执行写操作：失败自动回滚并返回错误信息。
pub fn in_transaction<T>(
    conn: &Connection,
    body: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| format!("无法开启写事务（可能数据库被占用）：{e}"))?;
    match body() {
        Ok(value) => {
            conn.execute_batch("COMMIT").map_err(|e| format!("提交事务失败：{e}"))?;
            Ok(value)
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

/// 用 SQLite 在线备份 API 生成一致快照到 `backup_root/dest_name`。
pub fn backup_sqlite(db: &Path, backup_root: &Path, dest_name: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(backup_root).map_err(|e| format!("备份目录创建失败：{e}"))?;
    let dest = backup_root.join(dest_name);
    let src = open_ro(db).map_err(|e| format!("备份读取失败：{e}"))?;
    let mut dst = Connection::open(&dest).map_err(|e| format!("备份创建失败：{e}"))?;
    Backup::new(&src, &mut dst)
        .and_then(|b| b.run_to_completion(100, std::time::Duration::from_millis(10), None))
        .map_err(|e| format!("数据库备份失败：{e}"))?;
    drop(dst);
    drop(src);
    Ok(dest)
}

/// 受「操作前自动备份」设置控制的 SQLite 快照：关闭时不创建目录、不产生备份。
pub fn backup_sqlite_if_enabled(
    db: &Path,
    backup_root: &Path,
    dest_name: &str,
) -> Result<Option<PathBuf>, String> {
    if !crate::application::settings::backup_enabled() {
        return Ok(None);
    }
    backup_sqlite(db, backup_root, dest_name).map(Some)
}

/// 备份目录：`~/.nexum/backups/<kind>/<YYYYmmdd-HHMMSS>/`
pub fn backup_dir(kind: &str) -> PathBuf {
    paths::home_dir()
        .join(".nexum")
        .join("backups")
        .join(kind)
        .join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string())
}

/// 某账号在给定连接上的数据概况：`(本地可见会话, 云端/体验会话, 有效空间)`。
///
/// 口径与侧栏可见内容一致：本地会话排除 `transport='cloud'` 与 playgroud 体验会话；
/// 空间只统计未软删除且 `status='active'` 的行。缺表缺列的老库返回 0。
pub fn account_counts_conn(conn: &Connection, uid: &str) -> (i64, i64, i64) {
    let uid = uid.trim();
    if uid.is_empty() {
        return (0, 0, 0);
    }
    let mut local = 0i64;
    let mut cloud = 0i64;
    let mut spaces = 0i64;

    // 会话：本地 / 云端分开统计；兼容缺列的老库。
    if table_exists(conn, "sessions") && column_exists(conn, "sessions", "user_id") {
        let live = if column_exists(conn, "sessions", "deleted_at") {
            "(deleted_at IS NULL OR deleted_at < 0)"
        } else {
            "1=1"
        };
        let transport_local = if column_exists(conn, "sessions", "transport") {
            "COALESCE(transport, '') != 'cloud'"
        } else {
            "1=1"
        };
        let not_playground = if column_exists(conn, "sessions", "is_playground") {
            "COALESCE(is_playground, 0) = 0"
        } else {
            "1=1"
        };
        let local_cond = format!("({transport_local} AND {not_playground})");
        let sql = format!(
            "SELECT COALESCE(SUM(CASE WHEN {local_cond} THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN NOT {local_cond} THEN 1 ELSE 0 END), 0)
             FROM sessions WHERE user_id = ?1 AND {live}"
        );
        if let Ok((l, c)) = conn.query_row(&sql, [uid], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        }) {
            local = l;
            cloud = c;
        }
    }

    // 空间：未软删除且状态为 active 的分组。
    if table_exists(conn, "spaces") && column_exists(conn, "spaces", "user_id") {
        let mut conds = vec!["user_id = ?1".to_string()];
        if column_exists(conn, "spaces", "deleted_at") {
            conds.push("(deleted_at IS NULL OR deleted_at < 0)".to_string());
        }
        if column_exists(conn, "spaces", "status") {
            conds.push("LOWER(COALESCE(status, 'active')) = 'active'".to_string());
        }
        let sql = format!("SELECT COUNT(*) FROM spaces WHERE {}", conds.join(" AND "));
        if let Ok(n) = conn.query_row(&sql, [uid], |r| r.get::<_, i64>(0)) {
            spaces = n;
        }
    }
    (local, cloud, spaces)
}

/// 某账号在本机 WorkBuddy 数据库里的数据概况（切换前提示 / 回执用）。
///
/// `sessions` 只统计**本地会话**（`transport != 'cloud'` 且不是 playground 体验会话），
/// 与侧栏实际能看到的会话口径一致；`cloudSessions` 是云端 / 体验会话数量，仅用于说明。
/// 数据库不存在或账号没有数据时都返回 0，不报错。
pub fn account_data_counts(variant: paths::Variant, uid: &str) -> serde_json::Value {
    let mut out = serde_json::json!({ "sessions": 0i64, "spaces": 0i64, "cloudSessions": 0i64 });
    let db = variant.workbuddy_db();
    if uid.trim().is_empty() || !db.is_file() {
        return out;
    }
    let Ok(conn) = open_ro(&db) else {
        return out;
    };
    let (local, cloud, spaces) = account_counts_conn(&conn, uid);
    out["sessions"] = serde_json::json!(local);
    out["cloudSessions"] = serde_json::json!(cloud);
    out["spaces"] = serde_json::json!(spaces);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_tables_and_columns() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (a TEXT, b INTEGER)").unwrap();
        assert!(table_exists(&conn, "t"));
        assert!(!table_exists(&conn, "missing"));
        assert!(column_exists(&conn, "t", "a"));
        assert!(!column_exists(&conn, "t", "zzz"));
        assert!(!column_exists(&conn, "missing", "a"));
        assert_eq!(col_or_null(&conn, "t", "a"), "a");
        assert_eq!(col_or_null(&conn, "t", "zzz"), "NULL");
    }

    #[test]
    fn transaction_rolls_back_on_error() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (a TEXT)").unwrap();
        let failed: Result<(), String> = in_transaction(&conn, || {
            conn.execute("INSERT INTO t (a) VALUES ('x')", []).unwrap();
            Err("boom".to_string())
        });
        assert!(failed.is_err());
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);

        in_transaction(&conn, || {
            conn.execute("INSERT INTO t (a) VALUES ('y')", []).unwrap();
            Ok(())
        })
        .unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn backup_sqlite_if_enabled_respects_setting() {
        let base = std::env::temp_dir().join(format!("nexum-db-backup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let db = base.join("src.db");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch("CREATE TABLE t (a TEXT)").unwrap();
        }
        let root = base.join("bak");
        {
            let _g = crate::application::settings::backup_override(false);
            let out = backup_sqlite_if_enabled(&db, &root, "src.db").unwrap();
            assert!(out.is_none());
            assert!(!root.exists());
        }
        {
            let _g = crate::application::settings::backup_override(true);
            let out = backup_sqlite_if_enabled(&db, &root, "src.db").unwrap();
            assert_eq!(out.as_deref(), Some(root.join("src.db").as_path()));
            assert!(out.unwrap().is_file());
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
