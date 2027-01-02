//! CodeBuddy 切片内部使用的 SQLite 连接、事务与在线备份。

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags};

pub(crate) fn open_rw(db: &Path) -> Result<Connection, String> {
    let conn = Connection::open(db).map_err(|e| format!("会话数据库无法打开：{e}"))?;
    let _ = conn.busy_timeout(Duration::from_secs(10));
    Ok(conn)
}

/// 在事务中执行写操作：失败自动回滚并返回错误信息。
pub(crate) fn in_transaction<T>(
    conn: &Connection,
    body: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| format!("无法开启写事务（可能数据库被占用）：{e}"))?;
    match body() {
        Ok(value) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| format!("提交事务失败：{e}"))?;
            Ok(value)
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

/// 用 SQLite 在线备份 API 生成一致快照到 `backup_root/dest_name`。
pub(crate) fn backup_sqlite(
    db: &Path,
    backup_root: &Path,
    dest_name: &str,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(backup_root).map_err(|e| format!("备份目录创建失败：{e}"))?;
    let dest = backup_root.join(dest_name);
    let src = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("备份读取失败：{e}"))?;
    let mut dst = Connection::open(&dest).map_err(|e| format!("备份创建失败：{e}"))?;
    Backup::new(&src, &mut dst)
        .and_then(|b| b.run_to_completion(100, Duration::from_millis(10), None))
        .map_err(|e| format!("数据库备份失败：{e}"))?;
    drop(dst);
    drop(src);
    Ok(dest)
}
