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

use std::collections::{HashMap, HashSet};
use std::io::BufRead;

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

/// 数据源筛选参数归一化：`all` / `local` / `cloud`（未知值按「全部」处理）。
fn normalize_source(raw: Option<&str>) -> &'static str {
    match raw.map(str::trim).unwrap_or("") {
        s if s.eq_ignore_ascii_case("local") => "local",
        s if s.eq_ignore_ascii_case("cloud") => "cloud",
        _ => "all",
    }
}

/// 空占位会话 id：本机**本地**、没有任何标题（`title` / `custom_title` 都为空）、
/// 且本机没有非空正文文件的会话。
///
/// WorkBuddy 打开项目时会自动生成 `wbHomeTaskPrewarm` 预热会话（从未发过消息、
/// 正文为空），以及用户点了新建却从未发送消息的空会话。它们没有标题也没有内容，
/// WorkBuddy 自己的侧栏也不展示；这里同样从列表与空间会话数里排除，避免出现
/// 「未命名会话」点开却没有内容。
fn placeholder_ids_with(conn: &Connection, nonempty_body: &HashSet<String>) -> HashSet<String> {
    let mut out = HashSet::new();
    if !table_exists(conn, "sessions") || !column_exists(conn, "sessions", "title") {
        return out;
    }
    let title_expr = col_or_null(conn, "sessions", "title");
    let custom_expr = col_or_null(conn, "sessions", "custom_title");
    let transport_expr = col_or_null(conn, "sessions", "transport");
    let active_expr = if column_exists(conn, "sessions", "deleted_at") {
        "(deleted_at IS NULL OR deleted_at < 0)"
    } else {
        "1=1"
    };
    let sql = format!(
        "SELECT id FROM sessions WHERE {active_expr} \
         AND COALESCE({transport_expr}, '') <> 'cloud' \
         AND TRIM(COALESCE({title_expr}, '')) = '' \
         AND TRIM(COALESCE({custom_expr}, '')) = ''"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return out;
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
        return out;
    };
    for id in rows.flatten() {
        if !nonempty_body.contains(&id) {
            out.insert(id);
        }
    }
    out
}

/// 读取本机正文索引后计算空占位会话 id（见 [`placeholder_ids_with`]）。
pub fn placeholder_ids(conn: &Connection, v: Variant) -> HashSet<String> {
    let body = dedup::nonempty_body_ids(&v.data_root().join("projects"));
    placeholder_ids_with(conn, &body)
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

    let source = normalize_source(opts.source.as_deref());

    // ---- 过滤条件 ----
    let mut where_sql = String::from("user_id = ?");
    let mut params: Vec<Sql> = vec![Sql::Text(uid.to_string())];
    if !opts.include_deleted {
        where_sql.push_str(&format!(" AND {active_expr}"));
    }
    if !opts.exclude_ids.is_empty() {
        let ids: Vec<String> = opts.exclude_ids.iter().cloned().collect();
        let holes = id_placeholders(ids.len());
        where_sql.push_str(&format!(" AND id NOT IN ({holes})"));
        for id in ids {
            params.push(Sql::Text(id));
        }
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

    // 数据源条件（本地 / 云端）—— 在相同其它筛选条件下统计各自条数
    let local_clause = format!(" AND COALESCE({transport_expr}, '') <> 'cloud'");
    let cloud_clause = format!(" AND COALESCE({transport_expr}, '') = 'cloud'");
    let base_where = where_sql.clone();
    let base_params = params.clone();
    let count_with = |extra: &str| -> usize {
        conn.query_row(
            &format!("SELECT COUNT(*) FROM sessions WHERE {base_where}{extra}"),
            params_from_iter(base_params.iter().cloned()),
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as usize
    };
    let local_count = count_with(&local_clause);
    let cloud_count = count_with(&cloud_clause);

    // 命中总数（当前数据源筛选下）
    let total: usize = match source {
        "local" => local_count,
        "cloud" => cloud_count,
        _ => local_count + cloud_count,
    };
    let source_clause = match source {
        "local" => local_clause.as_str(),
        "cloud" => cloud_clause.as_str(),
        _ => "",
    };

    // 账号维度统计（不受搜索 / 空间 / 数据源筛选影响；同样不含空占位会话）
    let counts = {
        let acc_where = if opts.exclude_ids.is_empty() {
            "user_id = ?1".to_string()
        } else {
            let holes: Vec<String> = (0..opts.exclude_ids.len()).map(|i| format!("?{}", i + 2)).collect();
            format!("user_id = ?1 AND id NOT IN ({})", holes.join(","))
        };
        let mut acc_params: Vec<Sql> = vec![Sql::Text(uid.to_string())];
        for id in &opts.exclude_ids {
            acc_params.push(Sql::Text(id.clone()));
        }
        let all: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM sessions WHERE {acc_where}"),
                params_from_iter(acc_params.iter().cloned()),
                |r| r.get(0),
            )
            .unwrap_or(0);
        let deleted: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM sessions WHERE {acc_where} AND NOT ({active_expr})"),
                params_from_iter(acc_params.iter().cloned()),
                |r| r.get(0),
            )
            .unwrap_or(0);
        json!({ "all": all, "active": (all - deleted).max(0), "deleted": deleted })
    };

    // ---- 查询会话 ----
    let limit = opts.limit.clamp(1, 2000);
    let sql = format!(
        "SELECT id, {title_expr}, {custom_expr}, {cwd_expr}, {space_expr}, {group_expr}, {group_title_expr}, \
         {model_expr}, {created_expr}, {updated_expr}, {activity_expr}, {deleted_expr}, {pin_expr}, \
         {transport_expr}, {playground_expr} \
         FROM sessions WHERE {where_sql}{source_clause} \
         ORDER BY CASE WHEN {pin_expr} > 0 THEN 0 ELSE 1 END, {pin_expr} DESC, \
         COALESCE({activity_expr}, {updated_expr}, {created_expr}, 0) DESC, id \
         LIMIT ?"
    );
    let mut query_params = base_params;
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
                "hasBody": opts.body_ids.contains(s.id.as_str()),
            })
        })
        .collect();

    Ok(json!({
        "variant": v.as_str(),
        "uid": uid,
        "source": source,
        "sessions": sessions,
        "total": total,
        "truncated": total > sessions.len(),
        "counts": counts,
        "sourceCounts": {
            "local": local_count,
            "cloud": cloud_count,
            "all": local_count + cloud_count,
        },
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
    /// 数据源筛选：`None` / `"all"` = 全部；`"local"` = 仅本地；`"cloud"` = 仅云端
    pub source: Option<String>,
    pub include_deleted: bool,
    pub limit: usize,
    /// 不出现在列表与统计里的空占位会话（本机本地、无标题、无正文；见 [`placeholder_ids`]）
    pub exclude_ids: HashSet<String>,
    /// 本机有非空正文文件的会话 id（用于每行的 `hasBody` 标记）
    pub body_ids: HashSet<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn list(
    variant: &str,
    uid: &str,
    query: Option<String>,
    space: Option<String>,
    group: Option<String>,
    source: Option<String>,
    include_deleted: bool,
    limit: Option<usize>,
) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db_path = db::workbuddy_db(v)?;
    let conn = db::open_ro(&db_path)?;
    let body_ids = dedup::nonempty_body_ids(&v.data_root().join("projects"));
    let exclude_ids = placeholder_ids_with(&conn, &body_ids);
    let opts = ListOpts {
        query,
        space,
        group,
        source,
        include_deleted,
        limit: limit.unwrap_or(500),
        exclude_ids,
        body_ids,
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
/// 空间级联彻底删除（`spaces::purge`）复用本函数，确保一致的清理口径。
pub(crate) fn purge_conn(conn: &Connection, ids: &[String]) -> Result<usize, String> {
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
    let backup = db::backup_sqlite_if_enabled(&db_path, &backup_root, "workbuddy.db")?;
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
        "backup": backup.as_deref().map(|p| p.to_string_lossy().to_string()),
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
    let backup = db::backup_sqlite_if_enabled(&db_path, &backup_root, "workbuddy.db")?;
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
        "backup": backup.as_deref().map(|p| p.to_string_lossy().to_string()),
    }))
}

// ---------------------------------------------------------------------------
// 会话正文查看（只读解析 projects/*/<sessionId>.jsonl）
// ---------------------------------------------------------------------------

/// 正文分页默认每页条数（首屏取最新一页）。
pub(crate) const TRANSCRIPT_PAGE_SIZE: usize = 60;
/// 单页最多返回条数（防止一次请求过大）。
pub(crate) const TRANSCRIPT_MAX_PAGE_SIZE: usize = 200;

/// 按「最新优先分页」切分正文：`before` 为截止位置（不含，缺省为末尾），
/// 返回 `(本页消息（时间正序、带 seq）, 消息总数, 是否还有更早消息, 下一页游标)`。
/// 游标就是本页第一条消息的 `seq`，传给下一次的 `before` 即可继续向前取一页。
pub(crate) fn paginate_transcript(
    all: Vec<Value>,
    before: Option<usize>,
    limit: Option<usize>,
) -> (Vec<Value>, usize, bool, Option<usize>) {
    let total = all.len();
    let limit = limit
        .unwrap_or(TRANSCRIPT_PAGE_SIZE)
        .clamp(1, TRANSCRIPT_MAX_PAGE_SIZE);
    let end = before.map(|b| b.min(total)).unwrap_or(total);
    let start = end.saturating_sub(limit);
    let page: Vec<Value> = all
        .into_iter()
        .enumerate()
        .skip(start)
        .take(end.saturating_sub(start))
        .map(|(i, mut msg)| {
            if let Some(obj) = msg.as_object_mut() {
                obj.insert("seq".to_string(), json!(i));
            }
            msg
        })
        .collect();
    let has_more = start > 0;
    let next_cursor = has_more.then_some(start);
    (page, total, has_more, next_cursor)
}

/// 用户提问索引：从全量消息里截取所有 `role == "user"` 的提问（seq 为在全文中的顺序号）。
/// 供「历史提问 / 快速跳转」导航使用。`summary` 为去掉换行后截断的摘要，`text` 为完整原文（可能较大）。
pub(crate) fn question_index(all: &[Value]) -> Vec<Value> {
    all.iter()
        .enumerate()
        .filter_map(|(i, msg)| {
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
            if role != "user" {
                return None;
            }
            let text = msg.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() {
                return None;
            }
            let ts = msg.get("timestamp").and_then(Value::as_i64).filter(|t| *t > 0);
            Some(json!({
                "seq": i,
                "summary": question_summary(text),
                "text": text,
                "timestamp": ts,
            }))
        })
        .collect()
}

/// 生成提问摘要：压缩空白，超长截断到约 60 个字符（按字符而非字节，避免截断多字节）。
pub(crate) fn question_summary(text: &str) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    const MAX: usize = 60;
    if single.chars().count() <= MAX {
        return single;
    }
    let mut out: String = single.chars().take(MAX).collect();
    out.push('…');
    out
}

/// 去掉成对标签块（如 `<system-reminder ...>...</system-reminder>`）及其中的内容。
pub(crate) fn strip_blocks(text: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(open) {
        out.push_str(&rest[..i]);
        let after = &rest[i + open.len()..];
        match after.find(close) {
            Some(j) => rest = &after[j + close.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 清洗用户消息：去掉客户端注入的上下文块，优先取 `<user_query>` 里的真实提问。
pub(crate) fn clean_user_text(raw: &str) -> String {
    let s = strip_blocks(raw, "<system-reminder", "</system-reminder>");
    let s = strip_blocks(&s, "<user-prompt-submit-hook", "</user-prompt-submit-hook>");
    let mut queries: Vec<String> = Vec::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find("<user_query>") {
        let after = &rest[i + "<user_query>".len()..];
        match after.find("</user_query>") {
            Some(j) => {
                let q = after[..j].trim();
                if !q.is_empty() {
                    queries.push(q.to_string());
                }
                rest = &after[j + "</user_query>".len()..];
            }
            None => break,
        }
    }
    if !queries.is_empty() {
        return queries.join("\n\n");
    }
    s.trim().to_string()
}

/// 取出一条消息的文本：兼容 `content` 为字符串或内容块数组。
pub(crate) fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts: Vec<String> = Vec::new();
            for b in items {
                if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                    if !t.trim().is_empty() {
                        parts.push(t.to_string());
                    }
                    continue;
                }
                let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if ty.starts_with("image") {
                    parts.push("[图片]".to_string());
                }
            }
            parts.join("\n\n")
        }
        _ => String::new(),
    }
}

/// 解析 jsonl 正文，返回按时间顺序排列的全部有效消息（不截断条数，也不截断单条内容）。
pub(crate) fn parse_transcript<R: BufRead>(mut reader: R) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if obj.get("type").and_then(|v| v.as_str()) != Some("message") {
            continue;
        }
        let Some(role) = obj.get("role").and_then(|v| v.as_str()) else {
            continue;
        };
        let raw = obj.get("content").map(content_text).unwrap_or_default();
        let text = if role == "user" {
            clean_user_text(&raw)
        } else {
            raw.trim().to_string()
        };
        if text.is_empty() {
            continue;
        }
        let ts = obj
            .get("timestamp")
            .and_then(|v| v.as_i64())
            .filter(|t| *t > 0);
        messages.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    messages
}

fn transcript_payload(
    variant: Variant,
    session_id: &str,
    found: bool,
    all: Vec<Value>,
    before: Option<usize>,
    limit: Option<usize>,
) -> Value {
    // 仅在首屏（before 为空）附带历史提问索引，翻页时不必重复计算。
    let questions = if before.is_none() { question_index(&all) } else { Vec::new() };
    let (messages, total, has_more, next_cursor) = paginate_transcript(all, before, limit);
    json!({
        "variant": variant.as_str(),
        "sessionId": session_id,
        "found": found,
        "messages": messages,
        "questions": questions,
        "count": messages.len(),
        "totalMessages": total,
        "hasMore": has_more,
        "nextCursor": next_cursor,
    })
}

/// 只读查看某个会话的对话内容（本地正文 jsonl），首屏返回最新一页，通过 `before` 向前翻页。
/// 找不到正文文件时返回 `found = false`，不报错（云端会话 / 已被清理的会话没有本地正文）。
pub fn transcript(
    variant: &str,
    session_id: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let sid = session_id.trim();
    if sid.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let projects = v.data_root().join("projects");
    let index = dedup::jsonl_index(&projects);
    let path = index.get(sid);
    let all = match path {
        Some(p) => match std::fs::File::open(p) {
            Ok(f) => parse_transcript(std::io::BufReader::with_capacity(256 * 1024, f)),
            Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    Ok(transcript_payload(v, sid, path.is_some(), all, before, limit))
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
        ListOpts {
            query: None,
            space: None,
            group: None,
            source: None,
            include_deleted: false,
            limit: 100,
            exclude_ids: HashSet::new(),
            body_ids: HashSet::new(),
        }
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

    #[test]
    fn transcript_parses_messages_and_strips_injected_context() {
        let jsonl = concat!(
            r#"{"type":"session-meta","id":"x"}"#, "\n",
            r#"{"type":"message","role":"user","timestamp":1000,"content":[{"type":"input_text","text":"<system-reminder data-role=\"user-context\">secret ctx</system-reminder>\n<user_query>你好，帮我看看</user_query>"}]}"#, "\n",
            r#"{"type":"message","role":"user","timestamp":1100,"content":[{"type":"input_text","text":"   "}]}"#, "\n",
            r#"{"type":"reasoning","timestamp":1500,"content":[]}"#, "\n",
            r#"{"type":"message","role":"assistant","timestamp":2000,"content":[{"type":"output_text","text":"好的，我先看一下。"}]}"#, "\n",
            r#"{"type":"message","role":"user","timestamp":3000,"content":[{"type":"input_text","text":"之前的工作区"},{"type":"image_blob_ref","mimeType":"image/png"}]}"#, "\n",
            r#"{"type":"message","role":"assistant","timestamp":4000,"content":"纯文本回复"}"#, "\n"
        );
        let msgs = parse_transcript(std::io::Cursor::new(jsonl));
        assert_eq!(msgs.len(), 4);
        // 用户消息：去掉系统注入上下文，只保留 <user_query> 里的内容
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["text"], "你好，帮我看看");
        assert_eq!(msgs[0]["timestamp"], 1000);
        // 助手消息：保留 output_text
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[1]["text"], "好的，我先看一下。");
        // 普通用户消息 + 图片占位
        assert_eq!(msgs[2]["text"], "之前的工作区\n\n[图片]");
        // content 为字符串的兼容
        assert_eq!(msgs[3]["text"], "纯文本回复");
        // 空白消息与非 message 行被忽略
        assert!(msgs.iter().all(|m| !m["text"].as_str().unwrap_or("").trim().is_empty()));
    }

    #[test]
    fn transcript_pagination_prefers_latest_and_keeps_long_messages() {
        let long = "长".repeat(35_000);
        let jsonl = format!(
            concat!(
                r#"{{"type":"session-meta","id":"s"}}"#, "\n",
                r#"{{"type":"message","role":"user","timestamp":1,"content":"{}"}}"#, "\n",
                r#"{{"type":"message","role":"assistant","timestamp":2,"content":"a"}}"#, "\n",
                r#"{{"type":"message","role":"user","timestamp":3,"content":"b"}}"#, "\n",
                r#"{{"type":"message","role":"assistant","timestamp":4,"content":"c"}}"#, "\n",
            ),
            long
        );
        let all = parse_transcript(std::io::Cursor::new(jsonl));
        assert_eq!(all.len(), 4);
        // 超长单条消息不再被截断
        assert_eq!(all[0]["text"].as_str().unwrap().chars().count(), 35_000);

        // 首屏：不传 before 取最后 2 条（最新），按时间正序返回并带 seq
        let (page, total, has_more, cursor) = paginate_transcript(all.clone(), None, Some(2));
        assert_eq!(total, 4);
        assert!(has_more);
        assert_eq!(cursor, Some(2));
        let seqs: Vec<u64> = page.iter().map(|m| m["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, vec![2, 3]);
        assert_eq!(page[0]["text"], "b");
        assert_eq!(page[1]["text"], "c");

        // 再往前翻一页：拿到 seq 0..2，没有更早消息了
        let (page, total, has_more, cursor) = paginate_transcript(all.clone(), cursor, Some(2));
        assert_eq!(total, 4);
        assert!(!has_more);
        assert_eq!(cursor, None);
        let seqs: Vec<u64> = page.iter().map(|m| m["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, vec![0, 1]);
        assert_eq!(page[0]["text"].as_str().unwrap().chars().count(), 35_000);

        // 默认页大小：取最新 60 条
        let many: Vec<Value> = (0..250)
            .map(|i| json!({ "role": "user", "text": format!("m{i}"), "timestamp": i }))
            .collect();
        let (page, total, has_more, cursor) = paginate_transcript(many.clone(), None, None);
        assert_eq!(total, 250);
        assert_eq!(page.len(), TRANSCRIPT_PAGE_SIZE);
        assert!(has_more);
        assert_eq!(cursor, Some(190));
        assert_eq!(page[0]["seq"], 190);
        assert_eq!(page.last().unwrap()["seq"], 249);
        // limit 超上限时收敛到最大页大小
        let (page, _, _, _) = paginate_transcript(many, None, Some(9999));
        assert_eq!(page.len(), TRANSCRIPT_MAX_PAGE_SIZE);
    }

    #[test]
    fn question_index_lists_user_turns_with_summary() {
        let msgs = vec![
            json!({ "role": "user", "text": "第一个提问\n带换行", "timestamp": 1 }),
            json!({ "role": "assistant", "text": "回答", "timestamp": 2 }),
            json!({ "role": "user", "text": "   ", "timestamp": 3 }),
            json!({ "role": "user", "text": "第二个提问", "timestamp": 4 }),
        ];
        let idx = question_index(&msgs);
        assert_eq!(idx.len(), 2, "只收非空用户提问");
        assert_eq!(idx[0]["seq"], 0);
        assert_eq!(idx[0]["summary"], "第一个提问 带换行");
        assert_eq!(idx[0]["text"], "第一个提问\n带换行");
        assert_eq!(idx[1]["seq"], 3);

        // 摘要截断到约 60 字符并追加省略号
        let long = "问".repeat(120);
        let s = question_summary(&long);
        assert!(s.chars().count() <= 61);
        assert!(s.ends_with('…'));
    }

    #[test]
    fn list_filters_by_source_and_excludes_placeholders() {
        let conn = mem();
        seed(&conn);
        conn.execute_batch(
            "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, transport) VALUES
               ('c1', '', 'u1', '云端会话甲', 60, 60, 'cloud'),
               ('c2', '', 'u1', '云端会话乙', 70, 70, 'cloud'),
               ('p1', 'E:\\proj\\alpha', 'u1', NULL, 80, 80, 'local');
             INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, transport, deleted_at) VALUES
               ('c3', '', 'u1', '云端已删除', 90, 90, 'cloud', 500);",
        )
        .unwrap();

        let mut body_ids = HashSet::new();
        body_ids.insert("s1".to_string());
        let exclude_ids = placeholder_ids_with(&conn, &body_ids);
        assert!(exclude_ids.contains("p1"));
        assert_eq!(exclude_ids.len(), 1);

        let mut o = opts();
        o.exclude_ids = exclude_ids.clone();
        o.body_ids = body_ids;

        // 全部：本地 3 + 云端 2，空占位 p1 不出现
        let all = list_conn(&conn, Variant::Cn, "u1", &o).unwrap();
        assert_eq!(all["source"], "all");
        assert_eq!(all["total"], 5);
        assert_eq!(all["sourceCounts"]["local"], 3);
        assert_eq!(all["sourceCounts"]["cloud"], 2);
        assert_eq!(all["sourceCounts"]["all"], 5);
        assert_eq!(all["counts"]["all"], 7);
        assert_eq!(all["counts"]["active"], 5);
        assert_eq!(all["counts"]["deleted"], 2);
        let ids: Vec<&str> = all["sessions"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert!(!ids.contains(&"p1"));
        assert!(ids.contains(&"c1") && ids.contains(&"c2"));

        // 每行 hasBody：只有有非空正文的 s1 为 true，云端为 false
        let by_id = |payload: &Value, id: &str| -> Value {
            payload["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap()
        };
        assert_eq!(by_id(&all, "s1")["hasBody"], true);
        assert_eq!(by_id(&all, "s2")["hasBody"], false);
        assert_eq!(by_id(&all, "c1")["hasBody"], false);
        assert_eq!(by_id(&all, "c1")["cloud"], true);

        // 本地：只剩 3 条本地会话，但数据源统计仍给出本地 / 云端各自数量
        let mut local = opts();
        local.source = Some("local".to_string());
        local.exclude_ids = exclude_ids.clone();
        let r = list_conn(&conn, Variant::Cn, "u1", &local).unwrap();
        assert_eq!(r["source"], "local");
        assert_eq!(r["total"], 3);
        assert!(r["sessions"].as_array().unwrap().iter().all(|s| s["cloud"] == false));
        assert_eq!(r["sourceCounts"]["cloud"], 2);

        // 云端：只剩 2 条云端会话
        let mut cloud = opts();
        cloud.source = Some("cloud".to_string());
        cloud.exclude_ids = exclude_ids.clone();
        let r = list_conn(&conn, Variant::Cn, "u1", &cloud).unwrap();
        assert_eq!(r["source"], "cloud");
        assert_eq!(r["total"], 2);
        assert!(r["sessions"].as_array().unwrap().iter().all(|s| s["cloud"] == true));

        // 未知数据源值按「全部」处理
        let mut weird = opts();
        weird.source = Some("whatever".to_string());
        weird.exclude_ids = exclude_ids;
        let r = list_conn(&conn, Variant::Cn, "u1", &weird).unwrap();
        assert_eq!(r["source"], "all");
        assert_eq!(r["total"], 5);
    }

    #[test]
    fn placeholder_ids_only_flag_untitled_local_sessions_without_body() {
        let conn = mem();
        seed(&conn);
        conn.execute_batch(
            "INSERT INTO sessions (id, cwd, user_id, title, custom_title, created_at, updated_at, transport) VALUES
               ('p1', 'E:\\p', 'u1', NULL, NULL, 1, 1, 'local'),
               ('p2', 'E:\\p', 'u1', '   ', '', 1, 1, 'local'),
               ('p3', 'E:\\p', 'u1', NULL, NULL, 1, 1, 'cloud'),
               ('t1', 'E:\\p', 'u1', '有标题无正文', NULL, 1, 1, 'local'),
               ('u1', 'E:\\p', 'u1', NULL, NULL, 1, 1, 'local');",
        )
        .unwrap();
        let body: HashSet<String> = ["u1".to_string()].into_iter().collect();
        let ph = placeholder_ids_with(&conn, &body);
        assert!(ph.contains("p1"));
        assert!(ph.contains("p2"));
        // 云端会话不按本地占位处理；有标题的保留；有正文的保留
        assert!(!ph.contains("p3"));
        assert!(!ph.contains("t1"));
        assert!(!ph.contains("u1"));
        assert_eq!(ph.len(), 2);
    }

    #[test]
    fn nonempty_body_ids_skips_missing_and_zero_byte_files() {
        let root = std::env::temp_dir().join(format!("nexum-body-{}", std::process::id()));
        let proj = root.join("projects").join("p1");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("a-real.jsonl"), b"{\"type\":\"message\"}\n").unwrap();
        std::fs::write(proj.join("b-empty.jsonl"), b"").unwrap();
        let set = dedup::nonempty_body_ids(&root.join("projects"));
        assert!(set.contains("a-real"));
        assert!(!set.contains("b-empty"));
        // projects 目录不存在时返回空集合
        assert!(dedup::nonempty_body_ids(&root.join("nope")).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
