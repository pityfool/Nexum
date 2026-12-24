//! 会话数据归属迁移（`user_id` 直接改写 = 「搬家」）。
//!
//! 不复制正文、不新增行：把「来源账号」（= 当前 WorkBuddy 登录账号）名下的本地会话、
//! 空间分组、模型切换记录、云端映射库一次性改判给「目标账号」。
//!
//! 刻意约束：
//! - **不迁移 `transport='cloud'` 会话**：云端会话归属在服务端，本地强改会造成
//!   本地/云端不一致，原地保留并计数提示。
//! - **不处理 automations.\*.owner_user_id**：与云端账号强绑定，风险高，明确不动。
//! - **按关联组去重**：多账号合并时同一逻辑会话会重复（实测 164 条活跃 → 66 个逻辑
//!   会话），迁移前按关联组保留最新一份，其余副本以 `deleted_at` 隐藏（可恢复）。
//!   只作用于「本次合并的两个账号」，绝不隐藏其它账号的行。
//! - **写入前关闭 WorkBuddy**、**先做整库备份**。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{backup::Backup, Connection};
use serde_json::{json, Value};

use crate::accounts;
use crate::auth;
use crate::dedup;
use crate::fsutil;
use crate::links;
use crate::paths::{self, Variant};
use crate::process;

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
        == 1
}

fn column_exists(conn: &Connection, table: &str, col: &str) -> bool {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return false;
    };
    let Ok(iter) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return false;
    };
    let names: Vec<String> = iter.flatten().collect();
    names.iter().any(|n| n == col)
}

fn count_where(conn: &Connection, table: &str, col: &str, uid: &str) -> usize {
    if !table_exists(conn, table) || !column_exists(conn, table, col) {
        return 0;
    }
    conn.query_row(
        &format!("SELECT COUNT(*) FROM {table} WHERE {col} = ?1"),
        [uid],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as usize
}

fn session_counts(conn: &Connection, uid: &str) -> Result<(usize, usize, usize), String> {
    let has_deleted = column_exists(conn, "sessions", "deleted_at");
    let has_transport = column_exists(conn, "sessions", "transport");
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM sessions WHERE user_id = ?1", [uid], |r| r.get(0))
        .unwrap_or(0);
    let active: i64 = if has_deleted {
        conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE user_id = ?1 AND deleted_at IS NULL",
            [uid],
            |r| r.get(0),
        )
        .unwrap_or(0)
    } else {
        total
    };
    let cloud: i64 = if has_transport {
        conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE user_id = ?1 AND transport = 'cloud'",
            [uid],
            |r| r.get(0),
        )
        .unwrap_or(0)
    } else {
        0
    };
    Ok((total as usize, active as usize, cloud as usize))
}

/// 本地活跃会话数（排除 cloud、排除已删）。
fn local_active_count(conn: &Connection, uid: &str) -> usize {
    conn.query_row(
        "SELECT COUNT(*) FROM sessions WHERE user_id = ?1 AND deleted_at IS NULL \
         AND (transport IS NULL OR transport <> 'cloud')",
        [uid],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as usize
}

/// 载入全部会话的最新媒体信息：id -> (updated_at, active_local)。
fn session_latest_map(conn: &Connection) -> HashMap<String, (i64, bool)> {
    let mut map = HashMap::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, COALESCE(last_activity_at, updated_at, created_at, 0), deleted_at, transport FROM sessions",
    ) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        let id: String = r.get(0)?;
        let ts: i64 = r.get(1).unwrap_or(0);
        let deleted: Option<i64> = r.get(2).unwrap_or(None);
        let transport: Option<String> = r.get(3).unwrap_or(None);
        Ok((id, ts, deleted, transport))
    }) else {
        return map;
    };
    for row in rows.flatten() {
        let (id, ts, deleted, transport) = row;
        let active = deleted.is_none();
        let is_cloud = transport.as_deref() == Some("cloud");
        map.insert(id, (ts, active && !is_cloud));
    }
    map
}

fn edge_db_count(variant: Variant, uid: &str) -> usize {
    let db = paths::edge_sync_db(&variant.data_root());
    if !db.is_file() {
        return 0;
    }
    let Ok(conn) = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return 0;
    };
    if !table_exists(&conn, "edge_sync_mapping") {
        return 0;
    }
    let channel = format!("convmsg:{uid}");
    conn.query_row(
        "SELECT COUNT(*) FROM edge_sync_mapping WHERE msg_channel = ?1",
        [&channel],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0) as usize
}

fn source_uid_for(variant: Variant) -> Result<String, String> {
    auth::current_uid(variant)
        .ok_or_else(|| "未读取到 WorkBuddy 当前登录账号，无法确定要迁移哪个账号的数据".to_string())
}

fn display_name(uid: &str) -> String {
    accounts::name_for_uid(uid)
}

fn short(uid: &str) -> &str {
    &uid[..uid.len().min(8)]
}

/// 只读预检：统计来源账号名下表条数 + 按关联组的去重预估。
pub fn preview(target_uid: &str, variant: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let target_uid = target_uid.trim().to_string();
    if target_uid.is_empty() {
        return Err("请选择目标账号".to_string());
    }
    let source_uid = source_uid_for(v)?;
    let db = v.workbuddy_db();
    if !db.is_file() {
        return Err(format!("未找到会话数据库：{}", db.display()));
    }
    let conn = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("会话数据库无法打开：{e}"))?;

    let (total, active, cloud) = session_counts(&conn, &source_uid)?;
    let source_local_active = local_active_count(&conn, &source_uid);
    let target_local_active = local_active_count(&conn, &target_uid);
    let spaces = count_where(&conn, "spaces", "user_id", &source_uid);
    let model_switch = count_where(&conn, "session_model_switch_events", "user_id", &source_uid);
    let link_members = links::count_members(&source_uid);
    let edge_rows = edge_db_count(v, &source_uid);

    // 去重预估（作用域：来源 + 目标）
    let map = session_latest_map(&conn);
    let plan = dedup::plan(v.as_str(), &[&source_uid, &target_uid], |sid| map.get(sid).copied());
    let union_active = source_local_active + target_local_active;
    let dedup_hide = plan.hide.len();
    let estimated_visible = union_active.saturating_sub(dedup_hide);

    Ok(json!({
        "sourceUid": source_uid,
        "sourceName": display_name(&source_uid),
        "sourceShort": short(&source_uid),
        "targetUid": target_uid,
        "targetName": display_name(&target_uid),
        "targetShort": short(&target_uid),
        "variant": v.as_str(),
        "sameAccount": source_uid == target_uid,
        "sessions": {
            "total": total,
            "active": active,
            "localActive": source_local_active,
            "cloud": cloud,
            "targetLocalActive": target_local_active,
        },
        "spaces": spaces,
        "modelSwitchEvents": model_switch,
        "linkMembers": link_members,
        "edgeMappingRows": edge_rows,
        "dedup": {
            "groups": plan.groups,
            "hideCount": dedup_hide,
            "keepCount": plan.keep.len(),
            "unionActive": union_active,
            "estimatedVisible": estimated_visible,
        },
    }))
}

fn backup_sqlite(db: &Path, backup_root: &Path, dest_name: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(backup_root).map_err(|e| format!("备份目录创建失败：{e}"))?;
    let dest = backup_root.join(dest_name);
    let src = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("备份读取失败：{e}"))?;
    let mut dst = Connection::open(&dest).map_err(|e| format!("备份创建失败：{e}"))?;
    Backup::new(&src, &mut dst)
        .and_then(|b| b.run_to_completion(100, std::time::Duration::from_millis(10), None))
        .map_err(|e| format!("数据库备份失败：{e}"))?;
    drop(dst);
    drop(src);
    Ok(dest)
}

/// 执行迁移（假定 WorkBuddy 已关闭）：备份 → 事务内改写 + 去重隐藏 → 映射库 / 关联组收尾。
/// 返回统计 JSON（含 backup 路径），供 `run`（纯迁移）与 `switch`（切换+迁移）共用。
pub(crate) fn execute(
    v: Variant,
    source_uid: &str,
    target_uid: &str,
    backup_dir: &Path,
) -> Result<Value, String> {
    let db = v.workbuddy_db();
    if !db.is_file() {
        return Err(format!("未找到会话数据库：{}", db.display()));
    }
    let db_backup = backup_sqlite(&db, backup_dir, "workbuddy.db")?;
    let edge_db = paths::edge_sync_db(&v.data_root());
    let edge_backup = if edge_db.is_file() {
        backup_sqlite(&edge_db, backup_dir, "edge-sync-mapping.db").ok()
    } else {
        None
    };

    let conn = Connection::open(&db).map_err(|e| format!("会话数据库无法打开：{e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(10));

    // 去重计划在改写前算（依据来源+目标当前最新时间）。
    let map = session_latest_map(&conn);
    let plan = dedup::plan(v.as_str(), &[source_uid, target_uid], |sid| map.get(sid).copied());
    let hide_ids: Vec<String> = plan.hide.iter().map(|h| h.session_id.clone()).collect();
    let now_ts = chrono::Utc::now().timestamp_millis();

    let tx: Result<(usize, usize, usize, usize, usize), String> = (|| {
        conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
        let outcome = (|| -> Result<(usize, usize, usize, usize, usize), String> {
            let (_total, _active, cloud) = session_counts(&conn, source_uid)?;
            // 1) 迁移归属（排除 cloud）
            let moved = conn
                .execute(
                    "UPDATE sessions SET user_id = ?1 WHERE user_id = ?2 \
                     AND (transport IS NULL OR transport <> 'cloud')",
                    [target_uid, source_uid],
                )
                .map_err(|e| format!("迁移会话失败：{e}"))?;
            // 2) 去重：同组非最新副本隐藏（deleted_at 置当前时间，可恢复）
            let mut hidden = 0usize;
            for chunk in hide_ids.chunks(200) {
                let placeholders = std::iter::repeat_n("?", chunk.len())
                    .collect::<Vec<_>>()
                    .join(",");
                let sql = format!(
                    "UPDATE sessions SET deleted_at = ?1 WHERE deleted_at IS NULL AND id IN ({placeholders})"
                );
                let mut params: Vec<&dyn rusqlite::ToSql> = vec![&now_ts];
                for id in chunk {
                    params.push(id);
                }
                hidden += conn
                    .execute(&sql, params.as_slice())
                    .map_err(|e| format!("去重隐藏失败：{e}"))?;
            }
            // 3) 空间分组
            let spaces = conn
                .execute(
                    "UPDATE spaces SET user_id = ?1 WHERE user_id = ?2",
                    [target_uid, source_uid],
                )
                .map_err(|e| format!("迁移空间分组失败：{e}"))?;
            // 4) 模型切换记录
            let events = if table_exists(&conn, "session_model_switch_events") {
                conn.execute(
                    "UPDATE session_model_switch_events SET user_id = ?1 WHERE user_id = ?2",
                    [target_uid, source_uid],
                )
                .map_err(|e| format!("迁移模型切换记录失败：{e}"))?
            } else {
                0
            };
            Ok((moved, cloud, spaces, events, hidden))
        })();
        match &outcome {
            Ok(_) => conn.execute_batch("COMMIT").map_err(|e| e.to_string())?,
            Err(_) => {
                let _ = conn.execute_batch("ROLLBACK");
            }
        }
        outcome
    })();

    let (sessions_moved, cloud_skipped, spaces_moved, events_moved, hidden_count) = tx?;
    drop(conn);

    // 映射库：msg_channel 记录会话归属（convmsg:<uid>），改为目标 uid。
    let mut edge_moved = 0usize;
    if edge_db.is_file() {
        if let Ok(econn) = Connection::open(&edge_db) {
            if table_exists(&econn, "edge_sync_mapping") {
                let from = format!("convmsg:{source_uid}");
                let to = format!("convmsg:{target_uid}");
                edge_moved = econn
                    .execute(
                        "UPDATE edge_sync_mapping SET msg_channel = ?1 WHERE msg_channel = ?2",
                        [&to, &from],
                    )
                    .unwrap_or(0);
            }
        }
    }
    // 本工具的关联组：移除来源账号成员（已搬空）。
    let link_stripped = links::strip_members(v.as_str(), source_uid).unwrap_or(0);
    // 关联组：移除被隐藏的副本成员（先备份原文件）。
    let dedup_stripped = dedup::strip_hidden_members(&plan.hide, backup_dir).unwrap_or(0);

    let _ = fsutil::durable_write_str(
        &backup_dir.join("migration-report.json"),
        &serde_json::to_string_pretty(&json!({
            "sourceUid": source_uid,
            "targetUid": target_uid,
            "variant": v.as_str(),
            "sessionsMoved": sessions_moved,
            "cloudSkipped": cloud_skipped,
            "spacesMoved": spaces_moved,
            "modelSwitchEventsMoved": events_moved,
            "edgeMappingMoved": edge_moved,
            "linkMembersRemoved": link_stripped,
            "dedupHidden": hidden_count,
            "dedupLinkMembersRemoved": dedup_stripped,
            "at": chrono::Local::now().to_rfc3339(),
        }))
        .unwrap_or_default(),
    );

    Ok(json!({
        "ok": true,
        "sourceUid": source_uid,
        "sourceShort": short(source_uid),
        "targetUid": target_uid,
        "variant": v.as_str(),
        "sessionsMoved": sessions_moved,
        "cloudSkipped": cloud_skipped,
        "spacesMoved": spaces_moved,
        "modelSwitchEventsMoved": events_moved,
        "edgeMappingMoved": edge_moved,
        "linkMembersRemoved": link_stripped,
        "dedupHidden": hidden_count,
        "dedupLinkMembersRemoved": dedup_stripped,
        "backup": db_backup.to_string_lossy().to_string(),
        "edgeBackup": edge_backup.map(|p| p.to_string_lossy().to_string()),
    }))
}

/// 执行迁移（纯迁移，不切换登录态）：关闭 WorkBuddy → execute → 若原在运行则重启。
pub fn run(target_uid: &str, variant: &str, confirm_uid: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let target_uid = target_uid.trim().to_string();
    if target_uid.is_empty() {
        return Err("请选择目标账号".to_string());
    }
    let source_uid = source_uid_for(v)?;
    if source_uid == target_uid {
        return Err("目标账号已是当前登录账号，无需迁移".to_string());
    }
    if !crate::accounts::confirm_matches(&source_uid, confirm_uid) {
        return Err("确认信息不匹配（请输入来源账号名称，或 uid 前 8 位），已取消迁移".to_string());
    }

    let was_running = process::is_running(v);
    if was_running {
        process::close(v, 20)?;
    }

    let backup_dir = migration_backup_dir("ownership");
    let result = execute(v, &source_uid, &target_uid, &backup_dir);

    let mut value = match result {
        Ok(mut val) => {
            val["appWasRunning"] = json!(was_running);
            val["note"] = json!(format!(
                "迁移完成：{} 条会话归到目标账号，其中隐藏了 {} 条重复副本（同组保留最新版）。WorkBuddy 当前仍登录在来源账号，可点「切换到此账号」完成登录切换。",
                val["sessionsMoved"].as_u64().unwrap_or(0),
                val["dedupHidden"].as_u64().unwrap_or(0),
            ));
            val
        }
        Err(error) => {
            if was_running {
                let _ = process::launch_workbuddy(v);
            }
            return Err(error);
        }
    };
    // 纯迁移不重启 WorkBuddy（提示用户手动切换或点「切换」）。
    value["ok"] = json!(true);
    Ok(value)
}

/// 迁移备份目录：`~/.nexum/backups/<kind>/<YYYYmmdd-HHMMSS>/`
pub(crate) fn migration_backup_dir(kind: &str) -> PathBuf {
    paths::home_dir()
        .join(".nexum")
        .join("backups")
        .join(kind)
        .join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string())
}
