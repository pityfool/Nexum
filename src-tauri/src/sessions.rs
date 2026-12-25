//! 会话管理 CRUD（WorkBuddy 的 `sessions` 表）。
//!
//! 覆盖「真正的增删改查」：
//! - 查：按账号列出会话，支持关键词搜索、按空间 / 任务分组筛选、查看回收站；
//! - 改：重命名（`custom_title`，不动原始 `title`）、置顶（`pin_order`）、
//!   改归属空间（`space_id`）、加入 / 移出任务分组（`group_id` / `group_title`）；
//! - 删：软删除（`deleted_at`，可在回收站恢复）、彻底删除（清理关联记录，删除前备份整库）；
//! - 恢复：从回收站还原。
//!
//! 约束：只改本机 SQLite 里的元数据，不动会话正文文件（与去重隐藏保持同一口径）。

use std::collections::HashMap;

use rusqlite::types::Value as Sql;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::db::{self, col_or_null, column_exists, table_exists};
use crate::dedup;
use crate::paths::Variant;
use crate::spaces;

struct SessionRow {
    id: String,
    title: Option<String>,
    custom_title: Option<String>,
    cwd: Option<String>,
    space_id: Option<String>,
    group_id: Option<String>,
    group_title: Option<String>,
    model: Option<String>,
    created_at: i64,
    updated_at: i64,
    last_activity_at: Option<i64>,
    deleted_at: Option<i64>,
    pin_order: i64,
    transport: Option<String>,
    is_playground: i64,
}

fn nonempty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// 取路径最后一段作为展示名（避免界面暴露完整路径）。
fn cwd_label(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if last.is_empty() {
        trimmed.to_string()
    } else {
        last.to_string()
    }
}

fn list_conn(conn: &Connection, v: Variant, uid: &str, opts: &ListOpts) -> Result<Value, String> {
    let uid = uid.trim();
    if uid.is_empty() {
        return Err("请先选择账号".to_string());
    }
    if !table_exists(conn, "sessions") {
        return Err("当前数据库没有会话表".to_string());
    }
    let title_expr = col_or_null(conn, "sessions", "title");
    let custom_expr = col_or_null(conn, "sessions", "custom_title");
    let cwd_expr = col_or_null(conn, "sessions", "cwd");
    let space_expr = col_or_null(conn, "sessions", "space_id");
    let group_expr = col_or_null(conn, "sessions", "group_id");
    let group_title_expr = col_or_null(conn, "sessions", "group_title");
    let model_expr = col_or_null(conn, "sessions", "model");
    let created_expr = if column_exists(conn, "sessions", "created_at") { "COALESCE(created_at, 0)" } else { "0" };
    let updated_expr = if column_exists(conn, "sessions", "updated_at") { "COALESCE(updated_at, 0)" } else { "0" };
    let activity_expr = if column_exists(conn, "sessions", "last_activity_at") { "last_activity_at" } else { "NULL" };
    let deleted_expr = col_or_null(conn, "sessions", "deleted_at");
    let pin_expr = if column_exists(conn, "sessions", "pin_order") { "COALESCE(pin_order, 0)" } else { "0" };
    let transport_expr = col_or_null(conn, "sessions", "transport");
    let playground_expr = if column_exists(conn, "sessions", "is_playground") { "COALESCE(is_playground, 0)" } else { "0" };
    let active_expr = if column_exists(conn, "sessions", "deleted_at") {
        "(deleted_at IS NULL OR deleted_at < 0)"
    } else {
        "1=1"
    };

    // ---- 过滤条件 ----
    let mut where_sql = String::from("user_id = ?");
    let mut params: Vec<Sql> = vec![Sql::Text(uid.to_string())];
    if !opts.include_deleted {
        where_sql.push_str(&format!(" AND {active_expr}"));
    }
    if let Some(q) = opts.query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let like = format!("%{q}%");
        where_sql.push_str(&format!(
            " AND (COALESCE({custom_expr}, '') LIKE ? OR COALESCE({title_expr}, '') LIKE ? OR COALESCE({cwd_expr}, '') LIKE ?)"
        ));
        for _ in 0..3 {
            params.push(Sql::Text(like.clone()));
        }
    }
    if let Some(filter) = opts.space.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if filter == "__none__" {
            where_sql.push_str(&format!(" AND ({space_expr} IS NULL OR {space_expr} = '')"));
        } else {
            where_sql.push_str(&format!(" AND {space_expr} = ?"));
            params.push(Sql::Text(filter.to_string()));
        }
    }
    if let Some(filter) = opts.group.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if filter == "__none__" {
            where_sql.push_str(&format!(" AND ({group_expr} IS NULL OR {group_expr} = '')"));
        } else {
            where_sql.push_str(&format!(" AND {group_expr} = ?"));
            params.push(Sql::Text(filter.to_string()));
        }
    }

    // 命中总数
    let total: usize = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM sessions WHERE {where_sql}"),
            params_from_iter(params.iter().cloned()),
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as usize;

    // 账号维度统计（不受筛选条件影响）
    let counts = {
        let all: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions WHERE user_id = ?1", [uid], |r| r.get(0))
            .unwrap_or(0);
        let deleted: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sessions WHERE user_id = ?1 AND NOT (deleted_at IS NULL OR deleted_at < 0)",
                [uid],
                |r| r.get(0),
            )
            .or_else(|_| {
                conn.query_row("SELECT 0", [], |r| r.get(0))
            })
            .unwrap_or(0);
        json!({ "all": all, "active": (all - deleted).max(0), "deleted": deleted })
    };

    // ---- 查询会话 ----
    let limit = opts.limit.clamp(1, 2000);
    let sql = format!(
        "SELECT id, {title_expr}, {custom_expr}, {cwd_expr}, {space_expr}, {group_expr}, {group_title_expr}, \
         {model_expr}, {created_expr}, {updated_expr}, {activity_expr}, {deleted_expr}, {pin_expr}, \
         {transport_expr}, {playground_expr} \
         FROM sessions WHERE {where_sql} \
         ORDER BY CASE WHEN {pin_expr} > 0 THEN 0 ELSE 1 END, {pin_expr} DESC, \
         COALESCE({activity_expr}, {updated_expr}, {created_expr}, 0) DESC, id \
         LIMIT ?"
    );
    let mut query_params = params.clone();
    query_params.push(Sql::Integer(limit as i64));
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("查询会话失败：{e}"))?;
    let rows = stmt
        .query_map(params_from_iter(query_params), |r| {
            Ok(SessionRow {
                id: r.get(0)?,
                title: r.get(1)?,
                custom_title: r.get(2)?,
                cwd: r.get(3)?,
                space_id: r.get(4)?,
                group_id: r.get(5)?,
                group_title: r.get(6)?,
                model: r.get(7)?,
                created_at: r.get(8)?,
                updated_at: r.get(9)?,
                last_activity_at: r.get(10)?,
                deleted_at: r.get(11)?,
                pin_order: r.get(12)?,
                transport: r.get(13)?,
                is_playground: r.get(14)?,
            })
        })
        .map_err(|e| format!("查询会话失败：{e}"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("查询会话失败：{e}"))?;

    // ---- 空间与任务分组（用于名称映射与筛选下拉）----
    let mut space_names: HashMap<String, String> = HashMap::new();
    let mut space_active: HashMap<String, bool> = HashMap::new();
    let mut spaces_opts: Vec<Value> = Vec::new();
    if table_exists(conn, "spaces") {
        let deleted_expr_s = if column_exists(conn, "spaces", "deleted_at") { "deleted_at" } else { "-1" };
        let status_expr_s = if column_exists(conn, "spaces", "status") { "COALESCE(status, 'active')" } else { "'active'" };
        let sql_s = format!(
            "SELECT id, COALESCE(name, ''), {deleted_expr_s}, {status_expr_s} FROM spaces WHERE user_id = ?1"
        );
        if let Ok(mut st) = conn.prepare(&sql_s) {
            if let Ok(iter) = st.query_map([uid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                for (id, name, deleted, status) in iter.flatten() {
                    let active = deleted.is_none_or(|v| v < 0) && status.eq_ignore_ascii_case("active");
                    space_names.insert(id.clone(), name.clone());
                    if active {
                        spaces_opts.push(json!({ "id": id, "name": name }));
                    }
                    space_active.insert(id, active);
                }
            }
        }
        spaces_opts.sort_by(|a, b| {
            a["name"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
        });
    }

    let task_groups_opts: Vec<Value> = spaces::task_groups_payload(conn, uid)
        .ok()
        .and_then(|p| p["groups"].as_array().cloned())
        .map(|groups| {
            groups
                .into_iter()
                .map(|g| {
                    json!({
                        "groupId": g["groupId"],
                        "title": g["title"],
                        "count": g["sessionCount"],
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    // ---- 组装行 ----
    let sessions: Vec<Value> = rows
        .iter()
        .map(|s| {
            let raw_title = nonempty(s.title.clone());
            let custom = nonempty(s.custom_title.clone());
            let display_title = custom
                .clone()
                .or_else(|| raw_title.clone())
                .unwrap_or_else(|| "未命名会话".to_string());
            let deleted = s.deleted_at.is_some_and(|v| v >= 0);
            let space_id = nonempty(s.space_id.clone());
            let (space_name, space_missing) = match &space_id {
                Some(sid) => match space_active.get(sid) {
                    Some(true) => (space_names.get(sid).cloned(), false),
                    Some(false) => (space_names.get(sid).cloned(), true),
                    None => (None, true),
                },
                None => (None, false),
            };
            let group_id = nonempty(s.group_id.clone());
            let group_title = nonempty(s.group_title.clone());
            json!({
                "id": s.id,
                "title": display_title,
                "rawTitle": raw_title,
                "customTitle": custom,
                "cwdLabel": s.cwd.as_deref().map(cwd_label).unwrap_or_default(),
                "spaceId": space_id,
                "spaceName": space_name,
                "spaceMissing": space_missing,
                "groupId": group_id,
                "groupTitle": group_title,
                "model": nonempty(s.model.clone()),
                "createdAt": s.created_at,
                "updatedAt": s.updated_at,
                "lastActivityAt": s.last_activity_at,
                "deleted": deleted,
                "pinned": s.pin_order != 0,
                "cloud": s.transport.as_deref() == Some("cloud"),
                "isPlayground": s.is_playground != 0,
            })
        })
        .collect();

    Ok(json!({
        "variant": v.as_str(),
        "uid": uid,
        "sessions": sessions,
        "total": total,
        "truncated": total > sessions.len(),
        "counts": counts,
        "spaces": spaces_opts,
        "taskGroups": task_groups_opts,
    }))
}

/// 会话列表查询参数。
pub struct ListOpts {
    pub query: Option<String>,
    /// `None` / 空 = 全部；`__none__` = 未归入空间；其余为空间 id
    pub space: Option<String>,
    /// `None` / 空 = 全部；`__none__` = 未归入任务分组；其余为 group_id
    pub group: Option<String>,
    pub include_deleted: bool,
    pub limit: usize,
}

pub fn list(
    variant: &str,
    uid: &str,
    query: Option<String>,
    space: Option<String>,
    group: Option<String>,
    include_deleted: bool,
    limit: Option<usize>,
) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db_path = db::workbuddy_db(v)?;
    let conn = db::open_ro(&db_path)?;
    let opts = ListOpts {
        query,
        space,
        group,
        include_deleted,
        limit: limit.unwrap_or(500),
    };
    list_conn(&conn, v, uid, &opts)
}

fn load_session(conn: &Connection, session_id: &str) -> Result<Option<(String, Option<i64>)>, String> {
    conn.query_row(
        "SELECT user_id, deleted_at FROM sessions WHERE id = ?1",
        [session_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(|e| format!("读取会话失败：{e}"))
}

/// 在已开启的事务里更新会话：标题 / 置顶 / 归属空间 / 任务分组（patch 里出现哪个改哪个）。
fn update_conn(conn: &Connection, session_id: &str, patch: &Value, now: i64) -> Result<Value, String> {
    let Some((_uid, deleted_at)) = load_session(conn, session_id)? else {
        return Err("会话不存在或已被彻底删除".to_string());
    };
    let obj = patch
        .as_object()
        .ok_or_else(|| "参数格式不正确".to_string())?;
    let mut title_changed = false;
    let mut pin_changed = false;

    if let Some(value) = obj.get("title") {
        if !column_exists(conn, "sessions", "custom_title") {
            return Err("当前客户端版本不支持自定义标题".to_string());
        }
        let next = value.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        conn.execute(
            "UPDATE sessions SET custom_title = ?1, updated_at = ?2 WHERE id = ?3",
            rusqlite::params![next, now, session_id],
        )
        .map_err(|e| format!("修改会话标题失败：{e}"))?;
        title_changed = true;
    }
    if let Some(value) = obj.get("pin") {
        let pin = value.as_bool().ok_or_else(|| "置顶参数格式不正确".to_string())?;
        if column_exists(conn, "sessions", "pin_order") {
            let order = if pin {
                conn.query_row(
                    "SELECT COALESCE(MAX(pin_order), 0) + 1 FROM sessions WHERE user_id = (SELECT user_id FROM sessions WHERE id = ?1)",
                    [session_id],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(1)
            } else {
                0
            };
            conn.execute(
                "UPDATE sessions SET pin_order = ?1, updated_at = ?2 WHERE id = ?3",
                rusqlite::params![order, now, session_id],
            )
            .map_err(|e| format!("置顶会话失败：{e}"))?;
            pin_changed = true;
        }
    }
    if let Some(value) = obj.get("spaceId") {
        let space = value.as_str().map(|s| s.to_string()).filter(|s| !s.is_empty());
        spaces::assign_space_tx(conn, &[session_id.to_string()], space.as_deref())?;
    }
    if let Some(value) = obj.get("groupId") {
        let group = value.as_str().map(|s| s.to_string()).filter(|s| !s.is_empty());
        spaces::assign_group_tx(conn, &[session_id.to_string()], group.as_deref())?;
    }
    let _ = deleted_at;
    Ok(json!({
        "ok": true,
        "id": session_id,
        "titleChanged": title_changed,
        "pinChanged": pin_changed,
    }))
}

pub fn update(variant: &str, session_id: &str, patch: Value) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db_path = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db_path)?;
    let now = db::now_ms();
    db::in_transaction(&conn, || update_conn(&conn, session_id.trim(), &patch, now))
}

fn id_placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

fn clean_ids(ids: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    ids.iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect()
}

/// 软删除 / 恢复（在已开启的事务里）。
fn set_deleted_conn(conn: &Connection, ids: &[String], restore: bool, now: i64) -> Result<usize, String> {
    let ids = clean_ids(ids);
    if ids.is_empty() {
        return Err("请先选择会话".to_string());
    }
    let placeholders = id_placeholders(ids.len());
    let mut params: Vec<Sql> = Vec::new();
    params.push(Sql::Integer(now));
    params.extend(ids.iter().map(|id| Sql::Text(id.clone())));
    let changed = if restore {
        conn.execute(
            &format!(
                "UPDATE sessions SET deleted_at = NULL, updated_at = ?1 \
                 WHERE (deleted_at IS NOT NULL AND deleted_at >= 0) AND id IN ({placeholders})"
            ),
            params_from_iter(params),
        )
    } else {
        conn.execute(
            &format!(
                "UPDATE sessions SET deleted_at = ?1, updated_at = ?1 \
                 WHERE (deleted_at IS NULL OR deleted_at < 0) AND id IN ({placeholders})"
            ),
            params_from_iter(params),
        )
    }
    .map_err(|e| format!("{}失败：{e}", if restore { "恢复会话" } else { "删除会话" }))?;
    Ok(changed)
}

/// 彻底删除（在已开启的事务里）：清掉依赖记录与会话行。
fn purge_conn(conn: &Connection, ids: &[String]) -> Result<usize, String> {
    let ids = clean_ids(ids);
    if ids.is_empty() {
        return Err("请先选择会话".to_string());
    }
    let placeholders = id_placeholders(ids.len());
    let params: Vec<Sql> = ids.iter().map(|id| Sql::Text(id.clone())).collect();
    // 依赖表：有就清理（外键在部分环境未开启级联）
    let dependents: [(&str, &str); 3] = [
        ("session_usage", "session_id"),
        ("session_model_switch_events", "session_id"),
        ("session_turn_interruptions", "session_id"),
    ];
    for (table, col) in dependents {
        if table_exists(conn, table) && column_exists(conn, table, col) {
            let _ = conn.execute(
                &format!("DELETE FROM {table} WHERE {col} IN ({placeholders})"),
                params_from_iter(params.iter().cloned()),
            );
        }
    }
    let changed = conn
        .execute(
            &format!("DELETE FROM sessions WHERE id IN ({placeholders})"),
            params_from_iter(params.iter().cloned()),
        )
        .map_err(|e| format!("彻底删除会话失败：{e}"))?;
    Ok(changed)
}

/// 软删除会话（可在回收站恢复）。
pub fn delete(variant: &str, ids: Vec<String>, hard: bool) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db_path = db::workbuddy_db(v)?;
    let now = db::now_ms();
    if !hard {
        let conn = db::open_rw(&db_path)?;
        let changed = db::in_transaction(&conn, || set_deleted_conn(&conn, &ids, false, now))?;
        return Ok(json!({ "ok": true, "changed": changed, "hard": false }));
    }
    let backup_root = db::backup_dir("sessions");
    let backup = db::backup_sqlite(&db_path, &backup_root, "workbuddy.db")?;
    let conn = db::open_rw(&db_path)?;
    let changed = db::in_transaction(&conn, || purge_conn(&conn, &ids))?;
    drop(conn);
    if changed > 0 {
        // 关联库（`~/.nexum/session_links.json`）里的成员已无对应会话，顺手移除；
        // 只按 session_id 匹配，不影响其它账号的成员。
        let rows: Vec<dedup::HideRow> = clean_ids(&ids)
            .into_iter()
            .map(|id| dedup::HideRow {
                session_id: id,
                uid: String::new(),
            })
            .collect();
        let _ = dedup::strip_hidden_members(&rows, &backup_root);
    }
    Ok(json!({
        "ok": true,
        "changed": changed,
        "hard": true,
        "backup": backup.to_string_lossy(),
    }))
}

/// 从回收站恢复会话。
pub fn restore(variant: &str, ids: Vec<String>) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db_path = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db_path)?;
    let now = db::now_ms();
    let changed = db::in_transaction(&conn, || set_deleted_conn(&conn, &ids, true, now))?;
    Ok(json!({ "ok": true, "changed": changed }))
}

/// 批量把会话分配到空间（`space_id = None` 表示移出空间）。
pub fn assign_space(variant: &str, ids: Vec<String>, space_id: Option<String>) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db_path = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db_path)?;
    let changed = db::in_transaction(&conn, || {
        spaces::assign_space_tx(&conn, &ids, space_id.as_deref())
    })?;
    Ok(json!({ "ok": true, "changed": changed }))
}

/// 批量把会话加入 / 移出任务分组（`group_id = None` 表示移出）。
pub fn assign_group(variant: &str, ids: Vec<String>, group_id: Option<String>) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db_path = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db_path)?;
    let changed = db::in_transaction(&conn, || {
        spaces::assign_group_tx(&conn, &ids, group_id.as_deref())
    })?;
    Ok(json!({ "ok": true, "changed": changed }))
}

// ---------------------------------------------------------------------------
// 会话去重（按正文指纹识别重复副本）
// ---------------------------------------------------------------------------

fn dedup_member_json(m: &dedup::ContentMember) -> Value {
    json!({
        "id": m.id,
        "title": m.title,
        "updatedAt": m.updated_at,
        "lastActivityAt": if m.activity_at > 0 { Some(m.activity_at) } else { None },
        "createdAt": m.created_at,
        "hasContent": m.has_content,
    })
}

/// 把去重计划序列化为前端展示结构（逐组列出保留项与将被隐藏的副本）。
pub(crate) fn dedup_payload(variant: Variant, uid: &str, plan: &dedup::ContentDupPlan) -> Value {
    let items: Vec<Value> = plan
        .groups
        .iter()
        .map(|g| {
            json!({
                "reason": g.reason,
                "title": if g.title.trim().is_empty() { "未命名会话" } else { g.title.trim() },
                "cwdLabel": dedup::cwd_label(&g.cwd),
                "count": g.hide.len() + 1,
                "keep": dedup_member_json(&g.keep),
                "hide": g.hide.iter().map(dedup_member_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "variant": variant.as_str(),
        "uid": uid,
        "scanned": plan.scanned,
        "withContent": plan.with_content,
        "missingContent": plan.missing_content,
        "groups": plan.groups.len(),
        "duplicates": plan.hidden(),
        "items": items,
    })
}

/// 预览去重：扫描账号下的本地会话正文，列出重复组（不写库）。
pub fn dedup_preview(variant: &str, uid: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let uid = uid.trim();
    if uid.is_empty() {
        return Err("请先选择账号".to_string());
    }
    let db_path = db::workbuddy_db(v)?;
    let conn = db::open_ro(&db_path)?;
    let plan = dedup::content_plan(&conn, v, Some(uid));
    Ok(dedup_payload(v, uid, &plan))
}

/// 执行去重：每组只保留最新活跃的一份，其余副本 `deleted_at` 软隐藏（回收站可恢复）。
/// 执行前备份整库；不修改任何会话正文文件。
pub fn dedup_run(variant: &str, uid: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let uid = uid.trim();
    if uid.is_empty() {
        return Err("请先选择账号".to_string());
    }
    let db_path = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db_path)?;
    let plan = dedup::content_plan(&conn, v, Some(uid));
    let total_hidden = plan.hidden();
    if total_hidden == 0 {
        return Ok(json!({
            "ok": true,
            "scanned": plan.scanned,
            "groups": 0,
            "hidden": 0,
            "backup": Value::Null,
        }));
    }
    let backup_root = db::backup_dir("dedup");
    let backup = db::backup_sqlite(&db_path, &backup_root, "workbuddy.db")?;
    let now = db::now_ms();
    let ids = plan.hide_ids();
    let hidden = db::in_transaction(&conn, || dedup::hide_ids_tx(&conn, &ids, now))?;
    drop(conn);
    // 关联组若残留这些副本成员，一并移除（移除前备份原文件）
    let stripped = dedup::strip_hidden_members(&plan.hide_rows(), &backup_root).unwrap_or(0);
    Ok(json!({
        "ok": true,
        "scanned": plan.scanned,
        "groups": plan.groups.len(),
        "hidden": hidden,
        "linkMembersRemoved": stripped,
        "backup": backup.to_string_lossy().to_string(),
    }))
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = "
        CREATE TABLE spaces (
            id TEXT PRIMARY KEY, user_id TEXT NOT NULL, device_id TEXT NOT NULL, name TEXT NOT NULL,
            primary_folder_path TEXT, create_folder_path TEXT, pinned INTEGER NOT NULL DEFAULT 0,
            sort_order INTEGER, status TEXT NOT NULL DEFAULT 'active', transport TEXT NOT NULL DEFAULT 'local',
            deleted_at INTEGER NOT NULL DEFAULT -1, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
        );
        CREATE TABLE sessions (
            id TEXT PRIMARY KEY, cwd TEXT NOT NULL, user_id TEXT NOT NULL, title TEXT, custom_title TEXT,
            model TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_activity_at INTEGER,
            deleted_at INTEGER, is_playground INTEGER NOT NULL DEFAULT 0, transport TEXT NOT NULL DEFAULT 'local',
            group_id TEXT, group_title TEXT, space_id TEXT, pin_order INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE session_usage (session_id TEXT PRIMARY KEY, used INTEGER NOT NULL);
        CREATE TABLE session_model_switch_events (id TEXT PRIMARY KEY, session_id TEXT NOT NULL);
        CREATE TABLE session_turn_interruptions (session_id TEXT NOT NULL, request_id TEXT NOT NULL, PRIMARY KEY (session_id, request_id));
    ";

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn
    }

    fn seed(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO spaces (id, user_id, device_id, name, created_at, updated_at) VALUES ('sp1', 'u1', 'd', '项目A', 1, 1);
             INSERT INTO spaces (id, user_id, device_id, name, created_at, updated_at) VALUES ('sp2', 'u1', 'd', '项目B', 1, 1);
             INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, last_activity_at, space_id) VALUES
               ('s1', 'E:\\proj\\alpha', 'u1', '第一个会话', 10, 10, 100, 'sp1');
             INSERT INTO sessions (id, cwd, user_id, title, custom_title, created_at, updated_at, last_activity_at, space_id, group_id, group_title) VALUES
               ('s2', 'E:\\proj\\beta', 'u1', '第二个会话', '自定义名', 20, 20, 200, 'sp1', 'g1', '任务甲');
             INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, last_activity_at) VALUES
               ('s3', 'E:\\proj\\gamma', 'u1', '第三个会话', 30, 30, 50);
             INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, deleted_at) VALUES
               ('s4', 'E:\\proj\\delta', 'u1', '已删除会话', 40, 40, 500);
             INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at) VALUES
               ('o1', 'C:\\other', 'u2', '别人的会话', 1, 1);",
        )
        .unwrap();
    }

    fn opts() -> ListOpts {
        ListOpts { query: None, space: None, group: None, include_deleted: false, limit: 100 }
    }

    #[test]
    fn list_returns_active_only_by_default_and_hides_deleted() {
        let conn = mem();
        seed(&conn);
        let payload = list_conn(&conn, Variant::Cn, "u1", &opts()).unwrap();
        let ids: Vec<&str> = payload["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        // 按最近活动倒序：s2(200) > s1(100) > s3(50)
        assert_eq!(ids, vec!["s2", "s1", "s3"]);
        assert_eq!(payload["total"], 3);
        assert_eq!(payload["counts"]["all"], 4);
        assert_eq!(payload["counts"]["active"], 3);
        assert_eq!(payload["counts"]["deleted"], 1);
        // 展示字段：自定义标题优先、原始标题保留、空间名映射
        let s2 = &payload["sessions"][0];
        assert_eq!(s2["title"], "自定义名");
        assert_eq!(s2["rawTitle"], "第二个会话");
        assert_eq!(s2["spaceName"], "项目A");
        assert_eq!(s2["cwdLabel"], "beta");
        let s3 = &payload["sessions"][2];
        assert!(s3["spaceId"].is_null());
        assert_eq!(s3["spaceMissing"], false);
        // 筛选下拉
        assert_eq!(payload["spaces"].as_array().unwrap().len(), 2);
        assert_eq!(payload["taskGroups"][0]["title"], "任务甲");

        // 包含回收站
        let mut o = opts();
        o.include_deleted = true;
        let all = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(all["total"], 4);
        assert!(all["sessions"].as_array().unwrap().iter().any(|s| s["id"] == "s4" && s["deleted"] == true));
    }

    #[test]
    fn list_filters_by_query_space_and_group() {
        let conn = mem();
        seed(&conn);
        // 关键词：匹配自定义标题
        let mut o = opts();
        o.query = Some("自定义".to_string());
        let r = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(r["total"], 1);
        assert_eq!(r["sessions"][0]["id"], "s2");

        // 关键词：匹配 cwd
        let mut o = opts();
        o.query = Some("gamma".to_string());
        let r = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(r["sessions"][0]["id"], "s3");

        // 未归入空间
        let mut o = opts();
        o.space = Some("__none__".to_string());
        let r = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(r["total"], 1);
        assert_eq!(r["sessions"][0]["id"], "s3");

        // 指定空间
        let mut o = opts();
        o.space = Some("sp1".to_string());
        let r = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(r["total"], 2);

        // 指定任务分组 / 未分组
        let mut o = opts();
        o.group = Some("g1".to_string());
        let r = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(r["total"], 1);
        assert_eq!(r["sessions"][0]["groupTitle"], "任务甲");
        let mut o = opts();
        o.group = Some("__none__".to_string());
        let r = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(r["total"], 2);

        // 截断标记
        let mut o = opts();
        o.limit = 1;
        let r = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(r["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(r["truncated"], true);
    }

    #[test]
    fn update_title_pin_space_and_group() {
        let conn = mem();
        seed(&conn);
        // 改名
        let r = db::in_transaction(&conn, || {
            update_conn(&conn, "s1", &json!({ "title": "  新名字  " }), 1000)
        })
        .unwrap();
        assert_eq!(r["titleChanged"], true);
        let ct: Option<String> = conn
            .query_row("SELECT custom_title FROM sessions WHERE id='s1'", [], |x| x.get(0))
            .unwrap();
        assert_eq!(ct.as_deref(), Some("新名字"));
        // 原 title 不变
        let raw: String = conn
            .query_row("SELECT title FROM sessions WHERE id='s1'", [], |x| x.get(0))
            .unwrap();
        assert_eq!(raw, "第一个会话");
        // 清空自定义标题 → NULL
        db::in_transaction(&conn, || update_conn(&conn, "s1", &json!({ "title": "" }), 1001)).unwrap();
        let ct: Option<String> = conn
            .query_row("SELECT custom_title FROM sessions WHERE id='s1'", [], |x| x.get(0))
            .unwrap();
        assert!(ct.is_none());

        // 置顶 / 取消置顶
        db::in_transaction(&conn, || update_conn(&conn, "s1", &json!({ "pin": true }), 1002)).unwrap();
        let order: i64 = conn
            .query_row("SELECT pin_order FROM sessions WHERE id='s1'", [], |x| x.get(0))
            .unwrap();
        assert!(order > 0);
        let payload = list_conn(&conn, Variant::Cn, "u1", &opts()).unwrap();
        assert_eq!(payload["sessions"][0]["id"], "s1"); // 置顶排最前
        assert_eq!(payload["sessions"][0]["pinned"], true);
        db::in_transaction(&conn, || update_conn(&conn, "s1", &json!({ "pin": false }), 1003)).unwrap();
        let payload = list_conn(&conn, Variant::Cn, "u1", &opts()).unwrap();
        assert_eq!(payload["sessions"][0]["id"], "s2"); // 取消后回到时间序

        // 换空间 + 加入任务分组
        db::in_transaction(&conn, || {
            update_conn(&conn, "s3", &json!({ "spaceId": "sp2", "groupId": "g1" }), 1004)
        })
        .unwrap();
        let (sid, gid, gtitle): (String, String, String) = conn
            .query_row(
                "SELECT space_id, group_id, group_title FROM sessions WHERE id='s3'",
                [],
                |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?)),
            )
            .unwrap();
        assert_eq!((sid.as_str(), gid.as_str(), gtitle.as_str()), ("sp2", "g1", "任务甲"));

        // 移出空间 / 移出分组
        db::in_transaction(&conn, || {
            update_conn(&conn, "s3", &json!({ "spaceId": null, "groupId": null }), 1005)
        })
        .unwrap();
        let (sid, gid): (Option<String>, Option<String>) = conn
            .query_row("SELECT space_id, group_id FROM sessions WHERE id='s3'", [], |x| {
                Ok((x.get(0)?, x.get(1)?))
            })
            .unwrap();
        assert!(sid.is_none() && gid.is_none());

        // 改不存在的会话 / 跨账号分配都应失败
        let missing = db::in_transaction(&conn, || update_conn(&conn, "nope", &json!({ "title": "x" }), 1));
        assert!(missing.is_err());
        let foreign = db::in_transaction(&conn, || {
            // o1 属于 u2，不能归到 u1 的 sp1
            update_conn(&conn, "o1", &json!({ "spaceId": "sp1" }), 1)
        });
        assert!(foreign.is_err());
    }

    #[test]
    fn soft_delete_restore_and_hard_purge() {
        let conn = mem();
        seed(&conn);
        conn.execute_batch(
            "INSERT INTO session_usage (session_id, used) VALUES ('s1', 3);
             INSERT INTO session_model_switch_events (id, session_id) VALUES ('e1', 's1');
             INSERT INTO session_turn_interruptions (session_id, request_id) VALUES ('s1', 'r1');",
        )
        .unwrap();

        // 软删除
        let changed = db::in_transaction(&conn, || set_deleted_conn(&conn, &["s1".into()], false, 900)).unwrap();
        assert_eq!(changed, 1);
        let payload = list_conn(&conn, Variant::Cn, "u1", &opts()).unwrap();
        assert_eq!(payload["total"], 2);
        // 重复软删除不会重复计数
        let again = db::in_transaction(&conn, || set_deleted_conn(&conn, &["s1".into()], false, 901)).unwrap();
        assert_eq!(again, 0);

        // 恢复
        let restored = db::in_transaction(&conn, || set_deleted_conn(&conn, &["s1".into()], true, 902)).unwrap();
        assert_eq!(restored, 1);
        let payload = list_conn(&conn, Variant::Cn, "u1", &opts()).unwrap();
        assert_eq!(payload["total"], 3);

        // 彻底删除：会话行 + 依赖行都清掉，其他会话不受影响
        let purged = db::in_transaction(&conn, || purge_conn(&conn, &["s1".into(), "s4".into()])).unwrap();
        assert_eq!(purged, 2);
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM sessions WHERE id IN ('s1','s4')", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        let deps: i64 = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM session_usage) + (SELECT COUNT(*) FROM session_model_switch_events) + (SELECT COUNT(*) FROM session_turn_interruptions)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(deps, 0);
        let others: i64 = conn.query_row("SELECT COUNT(*) FROM sessions WHERE user_id='u1'", [], |r| r.get(0)).unwrap();
        assert_eq!(others, 2);
    }
}
