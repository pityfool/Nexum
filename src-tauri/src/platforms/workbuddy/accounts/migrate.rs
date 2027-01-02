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

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::platforms::workbuddy::accounts;
use crate::platforms::workbuddy::accounts::auth;
use crate::infrastructure::sqlite as db;
use crate::infrastructure::sqlite::{column_exists, table_exists};
use crate::platforms::workbuddy::dedup;
use crate::fsutil;
use crate::infrastructure::links;
use crate::platforms::workbuddy::paths::{self, Variant};
use crate::infrastructure::system::process;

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

/// 除目标账号外，本机数据库里还留有数据的账号 uid（按记录数降序、uid 字典序）。
///
/// 同一个 SQLite 库里 `user_id` 只是归属标记，不是隔离库；「切换」默认把本机**所有**账号的
/// 本地数据都归并到目标账号，侧栏才是一个完整的会话库，而不是切一次少一批。
fn merge_owners(conn: &Connection, target_uid: &str) -> Vec<String> {
    let mut counts: HashMap<String, i64> = HashMap::new();
    for table in ["sessions", "spaces", "session_model_switch_events"] {
        if !table_exists(conn, table) || !column_exists(conn, table, "user_id") {
            continue;
        }
        // 只统计**会被搬走的行**：云端会话本就不迁移，只有云端会话的账号不算待合并账号。
        let skip_cloud = table == "sessions" && column_exists(conn, "sessions", "transport");
        let cloud_filter = if skip_cloud {
            " AND (transport IS NULL OR transport <> 'cloud')"
        } else {
            ""
        };
        let Ok(mut stmt) = conn.prepare(&format!(
            "SELECT user_id FROM {table} WHERE user_id IS NOT NULL AND user_id <> '' AND user_id <> ?1{cloud_filter}"
        )) else {
            continue;
        };
        let Ok(rows) = stmt.query_map([target_uid], |r| r.get::<_, String>(0)) else {
            continue;
        };
        for uid in rows.flatten() {
            *counts.entry(uid).or_insert(0) += 1;
        }
    }
    let mut owners: Vec<(i64, String)> = counts.into_iter().map(|(uid, n)| (n, uid)).collect();
    owners.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    owners.into_iter().map(|(_, uid)| uid).collect()
}

fn account_scope_entry(
    conn: &Connection,
    uid: &str,
    is_target: bool,
    current_uid: Option<&str>,
) -> Value {
    let (local, cloud, spaces) = db::account_counts_conn(conn, uid);
    json!({
        "uid": uid,
        "short": short(uid),
        "name": display_name(uid),
        "known": accounts::find_by_uid(uid).is_some(),
        "isTarget": is_target,
        "isCurrent": current_uid == Some(uid),
        "localSessions": local,
        "cloudSessions": cloud,
        "spaces": spaces,
    })
}

/// 合并范围预览：目标账号（首位）+ 本机数据库里所有其它账号（将被并入目标）。
/// 供账号管理的切换确认弹窗与迁移预检共用。
pub fn scope_payload(variant: &str, target_uid: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let target_uid = target_uid.trim().to_string();
    if target_uid.is_empty() {
        return Err("请选择目标账号".to_string());
    }
    let db = db::workbuddy_db(v)?;
    let conn = db::open_ro(&db)?;
    let current_uid = auth::current_uid(v);
    let owners = merge_owners(&conn, &target_uid);

    let mut accounts: Vec<Value> = vec![account_scope_entry(&conn, &target_uid, true, current_uid.as_deref())];
    let (mut merge_accounts, mut merge_sessions, mut merge_spaces, mut merge_cloud) = (0usize, 0usize, 0usize, 0usize);
    for uid in &owners {
        accounts.push(account_scope_entry(&conn, uid, false, current_uid.as_deref()));
        let (local, cloud, spaces) = db::account_counts_conn(&conn, uid);
        merge_accounts += 1;
        merge_sessions += local.max(0) as usize;
        merge_spaces += spaces.max(0) as usize;
        merge_cloud += cloud.max(0) as usize;
    }
    let (target_local, target_cloud, target_spaces) = db::account_counts_conn(&conn, &target_uid);

    Ok(json!({
        "variant": v.as_str(),
        "targetUid": target_uid,
        "targetName": display_name(&target_uid),
        "targetShort": short(&target_uid),
        "currentUid": current_uid,
        "accounts": accounts,
        "mergeAccounts": merge_accounts,
        "localSessions": merge_sessions,
        "spaces": merge_spaces,
        "cloudSessions": merge_cloud,
        "targetLocalSessions": target_local,
        "targetSpaces": target_spaces,
        "targetCloudSessions": target_cloud,
    }))
}

/// 只读预检：统计将并入目标账号的全部账号的条数 + 按关联组的去重预估。
pub fn preview(target_uid: &str, variant: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let target_uid = target_uid.trim().to_string();
    if target_uid.is_empty() {
        return Err("请选择目标账号".to_string());
    }
    let source_uid = source_uid_for(v)?;
    let db = db::workbuddy_db(v)?;
    let conn = db::open_ro(&db)?;
    let scope = scope_payload(variant, &target_uid)?;

    let owners = merge_owners(&conn, &target_uid);
    let mut scope_uids: Vec<String> = owners.clone();
    scope_uids.push(target_uid.clone());
    let scope_refs: Vec<&str> = scope_uids.iter().map(String::as_str).collect();

    let (mut total, mut active, mut local_active, mut cloud, mut spaces) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for uid in &owners {
        let (t, a, c) = session_counts(&conn, uid)?;
        total += t;
        active += a;
        cloud += c;
        local_active += local_active_count(&conn, uid);
        spaces += count_where(&conn, "spaces", "user_id", uid);
    }
    let target_local_active = local_active_count(&conn, &target_uid);
    let model_switch: usize = owners
        .iter()
        .map(|u| count_where(&conn, "session_model_switch_events", "user_id", u))
        .sum();
    let link_members: usize = owners.iter().map(|u| links::count_members(u)).sum();
    let edge_rows: usize = owners.iter().map(|u| edge_db_count(v, u)).sum();

    // 去重预估（作用域：目标 + 全部将被合并的账号）：关联组 + 正文指纹两路合并
    let map = session_latest_map(&conn);
    let plan = dedup::plan(v.as_str(), &scope_refs, |sid| map.get(sid).copied());
    let content_plan = dedup::content_plan(&conn, v, None);
    let content_hidden: HashSet<String> = content_plan.hide_ids().into_iter().collect();
    let mut hide_all: HashSet<String> = content_hidden.clone();
    for h in &plan.hide {
        hide_all.insert(h.session_id.clone());
    }
    let dedup_hide = hide_all.len();
    let link_extra = plan
        .hide
        .iter()
        .any(|h| !content_hidden.contains(&h.session_id));
    let dedup_groups = content_plan.groups.len() + if link_extra { plan.groups } else { 0 };
    let union_active: usize = scope_refs.iter().map(|u| local_active_count(&conn, u)).sum();
    let estimated_visible = union_active.saturating_sub(dedup_hide);
    // 空间合并预估：全部来源与目标同名（且同目录 / 一方无目录）的空间会重复出现
    let space_merge = crate::platforms::workbuddy::spaces::preview_merge(v, &owners, &target_uid);

    let mut out = scope;
    out["sourceUid"] = json!(source_uid);
    out["sourceName"] = json!(display_name(&source_uid));
    out["sourceShort"] = json!(short(&source_uid));
    out["sameAccount"] = json!(source_uid == target_uid);
    out["sessions"] = json!({
        "total": total,
        "active": active,
        "localActive": local_active,
        "cloud": cloud,
        "targetLocalActive": target_local_active,
    });
    out["spaces"] = json!(spaces);
    out["spaceMerge"] = space_merge;
    out["modelSwitchEvents"] = json!(model_switch);
    out["linkMembers"] = json!(link_members);
    out["edgeMappingRows"] = json!(edge_rows);
    out["dedup"] = json!({
        "groups": dedup_groups,
        "hideCount": dedup_hide,
        "keepCount": union_active.saturating_sub(dedup_hide),
        "unionActive": union_active,
        "estimatedVisible": estimated_visible,
        "contentGroups": content_plan.groups.len(),
        "contentHideCount": content_plan.hidden(),
        "missingContent": content_plan.missing_content,
    });
    Ok(out)
}

/// 事务内的归并结果。
struct MergeOutcome {
    accounts_merged: usize,
    sessions_moved: usize,
    cloud_skipped: usize,
    spaces_moved: usize,
    events_moved: usize,
    hidden: usize,
    consolidate: crate::platforms::workbuddy::spaces::ConsolidateReport,
}

/// 事务内：把本机所有非目标账号的记录改归目标账号 —— 本地会话、空间、模型切换记录，
/// 再隐藏重复副本、合并同名重复空间。调用方负责开启事务与提交/回滚。
fn merge_tx(
    conn: &Connection,
    target_uid: &str,
    hide_ids: &[String],
    now_ts: i64,
    exclude: &HashSet<String>,
) -> Result<MergeOutcome, String> {
    let owners = merge_owners(conn, target_uid);
    let has_transport = column_exists(conn, "sessions", "transport");

    // 云端 / 体验会话归属在服务端，不搬（强改会造成本地/云端不一致）。
    let cloud_skipped: usize = if has_transport {
        conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE user_id IS NOT NULL AND user_id <> '' \
             AND user_id <> ?1 AND transport = 'cloud'",
            [target_uid],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0) as usize
    } else {
        0
    };

    // 1) 迁移会话归属（排除 cloud）
    let local_filter = "WHERE user_id IS NOT NULL AND user_id <> '' AND user_id <> ?1";
    let moved_sql = if has_transport {
        format!(
            "UPDATE sessions SET user_id = ?1 {local_filter} AND (transport IS NULL OR transport <> 'cloud')"
        )
    } else {
        format!("UPDATE sessions SET user_id = ?1 {local_filter}")
    };
    let sessions_moved = conn
        .execute(&moved_sql, [target_uid])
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
    let spaces_moved = conn
        .execute(
            "UPDATE spaces SET user_id = ?1 WHERE user_id IS NOT NULL AND user_id <> '' AND user_id <> ?1",
            [target_uid],
        )
        .map_err(|e| format!("迁移空间分组失败：{e}"))?;

    // 4) 模型切换记录
    let events_moved = if table_exists(conn, "session_model_switch_events")
        && column_exists(conn, "session_model_switch_events", "user_id")
    {
        conn.execute(
            "UPDATE session_model_switch_events SET user_id = ?1 \
             WHERE user_id IS NOT NULL AND user_id <> '' AND user_id <> ?1",
            [target_uid],
        )
        .map_err(|e| format!("迁移模型切换记录失败：{e}"))?
    } else {
        0
    };

    // 5) 合并重复空间：多个账号的同名（且同目录 / 一方没填目录）空间并排出现时
    //    收敛到规范空间，空壳软删除，避免侧栏出现「同名重复的空分组」。
    let consolidate = crate::platforms::workbuddy::spaces::consolidate_conn(conn, target_uid, now_ts, exclude)?;

    Ok(MergeOutcome {
        accounts_merged: owners.len(),
        sessions_moved,
        cloud_skipped,
        spaces_moved,
        events_moved,
        hidden,
        consolidate,
    })
}

/// 执行迁移（假定 WorkBuddy 已关闭）：备份 → 事务内把本机所有账号的数据归并到目标账号
/// + 去重隐藏 → 映射库 / 关联组收尾。返回统计 JSON（含 backup 路径）。
pub(crate) fn execute(
    v: Variant,
    source_uid: &str,
    target_uid: &str,
    backup_dir: &Path,
) -> Result<Value, String> {
    let db = db::workbuddy_db(v)?;
    let db_backup = db::backup_sqlite_if_enabled(&db, backup_dir, "workbuddy.db")?;
    let edge_db = paths::edge_sync_db(&v.data_root());
    let edge_backup = if edge_db.is_file() {
        db::backup_sqlite_if_enabled(&edge_db, backup_dir, "edge-sync-mapping.db")
            .ok()
            .flatten()
    } else {
        None
    };

    let conn = db::open_rw(&db)?;

    // 参与合并的账号：目标 + 本机所有有数据的其它账号；去重作用域覆盖全部参与账号。
    let owners = merge_owners(&conn, target_uid);
    let mut scope_uids: Vec<String> = owners.clone();
    scope_uids.push(target_uid.to_string());
    let scope_refs: Vec<&str> = scope_uids.iter().map(String::as_str).collect();

    let map = session_latest_map(&conn);
    let plan = dedup::plan(v.as_str(), &scope_refs, |sid| map.get(sid).copied());
    // 正文指纹去重：跨账号合并后同一段对话常以不同 session id 出现（不在关联组里），
    // 这里按会话正文指纹（忽略自身 session id）识别副本，与关联组结果取并集一起隐藏。
    let content_plan = dedup::content_plan(&conn, v, None);
    let content_hidden = content_plan.hidden();
    let mut hide_set: HashSet<String> = plan.hide.iter().map(|h| h.session_id.clone()).collect();
    for id in content_plan.hide_ids() {
        hide_set.insert(id);
    }
    let mut hide_ids: Vec<String> = hide_set.into_iter().collect();
    hide_ids.sort();
    let now_ts = chrono::Utc::now().timestamp_millis();

    let exclude = crate::platforms::workbuddy::sessions::placeholder_ids(&conn, v);
    let outcome = db::in_transaction(&conn, || {
        merge_tx(&conn, target_uid, &hide_ids, now_ts, &exclude)
    })?;
    drop(conn);

    // 映射库：msg_channel 记录会话归属（convmsg:<uid>），改为目标 uid。
    let mut edge_moved = 0usize;
    if edge_db.is_file() {
        if let Ok(econn) = db::open_rw(&edge_db) {
            if table_exists(&econn, "edge_sync_mapping") {
                let to = format!("convmsg:{target_uid}");
                for owner in &owners {
                    let from = format!("convmsg:{owner}");
                    edge_moved += econn
                        .execute(
                            "UPDATE edge_sync_mapping SET msg_channel = ?1 WHERE msg_channel = ?2",
                            [&to, &from],
                        )
                        .unwrap_or(0);
                }
            }
        }
    }
    // 本工具的关联组：移除被合并账号的成员（已搬空）。
    let mut link_stripped = 0usize;
    let mut strip_uids: Vec<&str> = owners.iter().map(String::as_str).collect();
    if !source_uid.is_empty() && source_uid != target_uid && !strip_uids.contains(&source_uid) {
        strip_uids.push(source_uid);
    }
    for uid in strip_uids {
        link_stripped += links::strip_members(v.as_str(), uid).unwrap_or(0);
    }
    // 关联组：移除被隐藏的副本成员（先备份原文件）。
    let mut all_hide_rows = plan.hide.clone();
    all_hide_rows.extend(content_plan.hide_rows());
    let dedup_stripped = dedup::strip_hidden_members(&all_hide_rows, backup_dir).unwrap_or(0);

    let consolidate = &outcome.consolidate;
    if crate::application::settings::backup_enabled() {
        let _ = fsutil::durable_write_str(
            &backup_dir.join("migration-report.json"),
            &serde_json::to_string_pretty(&json!({
                "sourceUid": source_uid,
                "targetUid": target_uid,
                "variant": v.as_str(),
                "accountsMerged": outcome.accounts_merged,
                "mergedUids": owners,
                "sessionsMoved": outcome.sessions_moved,
                "cloudSkipped": outcome.cloud_skipped,
                "spacesMoved": outcome.spaces_moved,
                "spacesMerged": consolidate.merged_spaces,
                "spacesMergeGroups": consolidate.merged_groups,
                "spacesReassignedSessions": consolidate.moved_sessions,
                "modelSwitchEventsMoved": outcome.events_moved,
                "edgeMappingMoved": edge_moved,
                "linkMembersRemoved": link_stripped,
                "dedupHidden": outcome.hidden,
                "dedupContentHidden": content_hidden,
                "dedupLinkMembersRemoved": dedup_stripped,
                "at": chrono::Local::now().to_rfc3339(),
            }))
            .unwrap_or_default(),
        );
    }

    Ok(json!({
        "ok": true,
        "sourceUid": source_uid,
        "sourceShort": short(source_uid),
        "targetUid": target_uid,
        "variant": v.as_str(),
        "accountsMerged": outcome.accounts_merged,
        "mergedUids": owners,
        "sessionsMoved": outcome.sessions_moved,
        "cloudSkipped": outcome.cloud_skipped,
        "spacesMoved": outcome.spaces_moved,
        "spacesMerged": consolidate.merged_spaces,
        "spacesMergeGroups": consolidate.merged_groups,
        "spacesReassignedSessions": consolidate.moved_sessions,
        "modelSwitchEventsMoved": outcome.events_moved,
        "edgeMappingMoved": edge_moved,
        "linkMembersRemoved": link_stripped,
        "dedupHidden": outcome.hidden,
        "dedupContentHidden": content_hidden,
        "dedupLinkMembersRemoved": dedup_stripped,
        "backup": db_backup.as_deref().map(|p| p.to_string_lossy().to_string()),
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
    if !crate::platforms::workbuddy::accounts::confirm_matches(&source_uid, confirm_uid) {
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
            let merged_spaces = val["spacesMerged"].as_u64().unwrap_or(0);
            let merged_accounts = val["accountsMerged"].as_u64().unwrap_or(0);
            let space_note = if merged_spaces > 0 {
                format!("，合并了 {merged_spaces} 个重复空间分组")
            } else {
                String::new()
            };
            val["note"] = json!(format!(
                "迁移完成：已将本机 {merged_accounts} 个账号的 {} 条会话归到目标账号，隐藏了 {} 条重复副本（同组保留最新版）{}。WorkBuddy 当前仍登录在来源账号，可点「切换到此账号」完成登录切换。",
                val["sessionsMoved"].as_u64().unwrap_or(0),
                val["dedupHidden"].as_u64().unwrap_or(0),
                space_note,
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
    db::backup_dir(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = "
        CREATE TABLE spaces (
            id TEXT PRIMARY KEY,
            user_id TEXT NOT NULL,
            device_id TEXT NOT NULL,
            name TEXT NOT NULL,
            primary_folder_path TEXT,
            create_folder_path TEXT,
            pinned INTEGER NOT NULL DEFAULT 0,
            sort_order INTEGER,
            status TEXT NOT NULL DEFAULT 'active',
            transport TEXT NOT NULL DEFAULT 'local',
            deleted_at INTEGER NOT NULL DEFAULT -1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            source_kind TEXT
        );
        CREATE TABLE space_folders (
            space_id TEXT NOT NULL,
            path TEXT NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            type TEXT NOT NULL DEFAULT 'local',
            display_name TEXT,
            PRIMARY KEY (space_id, path)
        );
        CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            cwd TEXT NOT NULL,
            user_id TEXT NOT NULL,
            title TEXT,
            custom_title TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            last_activity_at INTEGER,
            deleted_at INTEGER,
            transport TEXT NOT NULL DEFAULT 'local',
            group_id TEXT,
            group_title TEXT,
            space_id TEXT,
            pin_order INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE session_model_switch_events (
            id TEXT PRIMARY KEY,
            user_id TEXT NOT NULL
        );
    ";

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn
    }

    fn add_session(conn: &Connection, id: &str, uid: &str, space: Option<&str>, transport: &str, deleted: Option<i64>) {
        conn.execute(
            "INSERT INTO sessions (id, cwd, user_id, created_at, updated_at, deleted_at, transport, space_id) \
             VALUES (?1, 'E:/p', ?2, 1, 1, ?3, ?4, ?5)",
            rusqlite::params![id, uid, deleted, transport, space],
        )
        .unwrap();
    }

    fn add_space(conn: &Connection, id: &str, uid: &str, name: &str, path: &str) {
        conn.execute(
            "INSERT INTO spaces (id, user_id, device_id, name, primary_folder_path, sort_order, deleted_at, created_at, updated_at) \
             VALUES (?1, ?2, 'd', ?3, ?4, 0, -1, 1, 1)",
            rusqlite::params![id, uid, name, path],
        )
        .unwrap();
    }

    fn uid_of(conn: &Connection, sql: &str, id: &str) -> String {
        conn.query_row(sql, [id], |r| r.get(0)).unwrap()
    }

    #[test]
    fn merge_owners_lists_all_other_accounts() {
        let conn = mem();
        add_session(&conn, "s1", "u1", None, "local", None);
        add_session(&conn, "s2", "u1", None, "local", None);
        add_session(&conn, "s3", "u2", None, "local", None);
        add_session(&conn, "s4", "target", None, "local", None);
        add_space(&conn, "sp1", "u2", "proj", "E:/p");
        conn.execute("INSERT INTO session_model_switch_events (id, user_id) VALUES ('e1', 'u3')", [])
            .unwrap();

        let owners = merge_owners(&conn, "target");
        // u1 与 u2 各 2 条，按 uid 字典序；u3 只有 1 条
        assert_eq!(owners, vec!["u1".to_string(), "u2".to_string(), "u3".to_string()]);
        // 目标自身不算待合并账号
        assert!(!owners.contains(&"target".to_string()));
    }

    #[test]
    fn merge_tx_moves_all_accounts_and_merges_duplicate_spaces() {
        let conn = mem();
        // 会话：u1 一条（挂重复空间 sp1）、u2 两条（一条挂重复空间 sp2、一条无空间）+ 一条云端 + u1 一条回收站
        add_session(&conn, "s1", "u1", Some("sp1"), "local", None);
        add_session(&conn, "s2", "u2", Some("sp2"), "local", None);
        add_session(&conn, "s3", "u2", None, "local", None);
        add_session(&conn, "s4", "u2", None, "cloud", None);
        add_session(&conn, "s5", "u1", None, "local", Some(50));
        add_session(&conn, "s6", "target", None, "local", None);
        // 空间：u1 / u2 各有一个同名同目录的 workbuddy-switch；target 另有两个自己的空间
        add_space(&conn, "sp1", "u1", "workbuddy-switch", "E:/a");
        add_space(&conn, "sp2", "u2", "workbuddy-switch", "E:/a");
        add_space(&conn, "sp3", "target", "mine", "E:/m");
        add_space(&conn, "sp4", "target", "Other", "E:/o");
        conn.execute(
            "INSERT INTO session_model_switch_events (id, user_id) VALUES ('e1', 'u1'), ('e2', 'u2')",
            [],
        )
        .unwrap();

        let outcome = merge_tx(&conn, "target", &[], 999, &HashSet::new()).unwrap();
        assert_eq!(outcome.accounts_merged, 2);
        assert_eq!(outcome.sessions_moved, 4); // s1 s2 s3 s5（s4 云端不动、s6 已在目标）
        assert_eq!(outcome.cloud_skipped, 1);
        assert_eq!(outcome.spaces_moved, 2);
        assert_eq!(outcome.events_moved, 2);
        assert_eq!(outcome.hidden, 0);
        assert_eq!(outcome.consolidate.merged_spaces, 1);

        // 本地会话都归到目标；云端会话仍留在原账号
        for sid in ["s1", "s2", "s3", "s5", "s6"] {
            assert_eq!(uid_of(&conn, "SELECT user_id FROM sessions WHERE id = ?1", sid), "target", "{sid}");
        }
        assert_eq!(uid_of(&conn, "SELECT user_id FROM sessions WHERE id = ?1", "s4"), "u2");
        // 空间全部归目标；重复的两个同名空间合并成一个活跃 + 一个软删
        for sp in ["sp1", "sp2", "sp3", "sp4"] {
            assert_eq!(uid_of(&conn, "SELECT user_id FROM spaces WHERE id = ?1", sp), "target", "{sp}");
        }
        let active: i64 = conn
            .query_row("SELECT COUNT(*) FROM spaces WHERE deleted_at < 0", [], |r| r.get(0))
            .unwrap();
        assert_eq!(active, 3);
        let canonical: String = conn
            .query_row("SELECT id FROM spaces WHERE deleted_at < 0 AND name = 'workbuddy-switch'", [], |r| r.get(0))
            .unwrap();
        let s1_space = uid_of(&conn, "SELECT space_id FROM sessions WHERE id = ?1", "s1");
        let s2_space = uid_of(&conn, "SELECT space_id FROM sessions WHERE id = ?1", "s2");
        assert_eq!(s1_space, canonical);
        assert_eq!(s2_space, canonical);
        // 模型切换记录
        let ev: i64 = conn
            .query_row("SELECT COUNT(*) FROM session_model_switch_events WHERE user_id = 'target'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ev, 2);

        // 幂等：再跑一次没有东西可搬
        let again = merge_tx(&conn, "target", &[], 1000, &HashSet::new()).unwrap();
        assert_eq!(again.accounts_merged, 0);
        assert_eq!(again.sessions_moved, 0);
        assert_eq!(again.spaces_moved, 0);
        assert_eq!(again.consolidate.merged_spaces, 0);
    }

    #[test]
    fn merge_tx_hides_duplicate_copies_with_timestamp() {
        let conn = mem();
        add_session(&conn, "s1", "u1", None, "local", None);
        add_session(&conn, "s2", "u2", None, "local", None);
        let outcome = merge_tx(&conn, "target", &["s2".to_string()], 123456, &HashSet::new()).unwrap();
        assert_eq!(outcome.hidden, 1);
        let deleted: Option<i64> = conn
            .query_row("SELECT deleted_at FROM sessions WHERE id = 's2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(deleted, Some(123456));
        let s1_deleted: Option<i64> = conn
            .query_row("SELECT deleted_at FROM sessions WHERE id = 's1'", [], |r| r.get(0))
            .unwrap();
        assert!(s1_deleted.is_none());
    }
}
