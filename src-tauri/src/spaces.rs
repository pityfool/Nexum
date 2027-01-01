//! 空间（项目分组）与任务分组（「任务管理」）的读写，以及**重复空间合并**。
//!
//! 背景：WorkBuddy 的侧栏按 `spaces` 表分组展示会话（`sessions.space_id`）。
//! 同一账号下出现多条同名且目录相同的空间行时，侧栏会显示成多个同名分组，
//! 其中往往只有一个是「有会话的」，其余是空壳（迁移后尤其常见：来源账号与
//! 目标账号各有一份同名空间，直接改 `user_id` 后就并排出现了）。
//!
//! 本模块的合并规则（`duplicate_clusters`）：
//! - 只处理同一账号下**有效**（未软删除）的空间；
//! - 按名称（忽略大小写）分组，再按规范化目录分桶：
//!   - 目录相同 → 合并；
//!   - 只有一个目录（其余空间没填目录）→ 一并合并；
//!   - 多个不同目录 → 视为用户有意区分的同名空间，各自保留；没填目录的不强行合并；
//! - 保留规范项优先级：**活跃会话多 > 有目录 > 排序靠前 > 创建更早 > id 字典序**；
//! - 被合并方先迁移会话引用（`sessions.space_id`、`automations.space_id`）、
//!   合并目录列表，再软删除（`deleted_at = now`），可恢复。
//!
//! 任务分组没有独立表：由 `sessions.group_id` + `sessions.group_title` 聚合而成，
//! 因此「新建任务分组」必须至少绑定一条会话才会被 WorkBuddy 识别。

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use chrono::TimeZone;
use rusqlite::types::Value as Sql;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::db::{self, col_or_null, column_exists, table_exists};
use crate::paths::{self, Variant};
use crate::sessions;

// ---------------------------------------------------------------------------
// 数据结构
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SpaceInfo {
    id: String,
    name: String,
    path: Option<String>,
    pinned: i64,
    sort_order: Option<i64>,
    status: String,
    deleted_at: Option<i64>,
    created_at: i64,
    updated_at: i64,
    source_kind: Option<String>,
}

impl SpaceInfo {
    fn active(&self) -> bool {
        self.deleted_at.is_none_or(|v| v < 0) && self.status.eq_ignore_ascii_case("active")
    }
}

/// 判断重复用的精简信息。
#[derive(Debug, Clone)]
struct SpaceLite {
    id: String,
    name: String,
    path: Option<String>,
    sessions: usize,
    created_at: i64,
    order: i64,
}

/// 合并统计（迁移回执 / 「合并重复空间」共用）。
#[derive(Debug, Clone, Default)]
pub(crate) struct ConsolidateReport {
    /// 被合并的重复分组数（每组至少合并掉 1 个空间）。
    pub merged_groups: usize,
    /// 被合并掉的空间行数（软删除）。
    pub merged_spaces: usize,
    /// 迁移到规范空间的会话数（含已删除会话的引用）。
    pub moved_sessions: usize,
}

// ---------------------------------------------------------------------------
// 路径与名称规范化
// ---------------------------------------------------------------------------

/// 规范化目录路径：统一分隔符、去尾部斜杠、小写（Windows 路径不区分大小写）。
/// 空串返回 `None`（视为「没填目录」）。
pub fn norm_path(raw: &str) -> Option<String> {
    let unified = raw.trim().replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_lowercase())
    }
}

fn clean_name(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn clean_folders(folders: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for f in folders {
        let t = f.trim();
        if t.is_empty() {
            continue;
        }
        if seen.insert(t.to_string()) {
            out.push(t.to_string());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 目录辅助（空间编辑：从文件管理器选目录、移除时探测空目录 / 删除空目录）
// ---------------------------------------------------------------------------

/// 校验可操作的目录路径：必须是绝对路径，且拒绝盘根与用户主目录。
fn safe_dir(raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("目录路径为空".to_string());
    }
    let p = PathBuf::from(raw);
    if !p.is_absolute() {
        return Err("仅支持操作绝对路径的目录".to_string());
    }
    if p.parent().is_none() || p.components().count() <= 1 {
        return Err("不能删除磁盘根目录".to_string());
    }
    if let Some(home) = dirs::home_dir() {
        if p == home {
            return Err("不能删除用户主目录".to_string());
        }
    }
    Ok(p)
}

/// 探测目录：是否存在、是否普通目录、是否为空目录（符号链接不算目录）。
/// 前端在移除空间的项目目录前调用：空目录询问是否一并从磁盘删除，非空目录只从空间移除。
pub fn folder_probe(raw: &str) -> Value {
    let raw = raw.trim();
    let p = PathBuf::from(raw);
    let Ok(meta) = std::fs::symlink_metadata(&p) else {
        return json!({
            "path": raw, "exists": false, "isDir": false, "symlink": false,
            "isEmpty": false
        });
    };
    let symlink = meta.file_type().is_symlink();
    if !meta.is_dir() {
        return json!({
            "path": raw, "exists": true, "isDir": false, "symlink": symlink,
            "isEmpty": false
        });
    }
    match std::fs::read_dir(&p) {
        Ok(mut rd) => {
            let is_empty = rd.next().is_none();
            json!({
                "path": raw, "exists": true, "isDir": true, "symlink": false,
                "isEmpty": is_empty
            })
        }
        Err(e) => json!({
            "path": raw, "exists": true, "isDir": true, "symlink": false,
            "isEmpty": false, "error": e.to_string()
        }),
    }
}

/// 仅当目录存在、是普通目录（非符号链接）且为空时删除它。
/// 非空目录一律拒绝——前端此时只做「从空间移除」，不动磁盘文件。
pub fn delete_empty_folder(raw: &str) -> Result<Value, String> {
    let p = safe_dir(raw)?;
    let meta = std::fs::symlink_metadata(&p).map_err(|e| format!("目录不存在或无法访问：{e}"))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("目标不是可删除的普通目录".to_string());
    }
    let mut rd = std::fs::read_dir(&p).map_err(|e| format!("无法读取目录：{e}"))?;
    if rd.next().is_some() {
        return Err("目录不是空目录，已拒绝从磁盘删除".to_string());
    }
    drop(rd);
    std::fs::remove_dir(&p).map_err(|e| format!("删除空目录失败：{e}"))?;
    Ok(json!({ "ok": true, "path": p.to_string_lossy() }))
}

// ---------------------------------------------------------------------------
// 读取
// ---------------------------------------------------------------------------

fn fetch_spaces(conn: &Connection, uid: &str) -> Result<Vec<SpaceInfo>, String> {
    if !table_exists(conn, "spaces") {
        return Err("当前数据库没有空间表".to_string());
    }
    let path_expr = col_or_null(conn, "spaces", "primary_folder_path");
    let pinned_expr = if column_exists(conn, "spaces", "pinned") { "COALESCE(pinned, 0)" } else { "0" };
    let status_expr = if column_exists(conn, "spaces", "status") { "COALESCE(status, 'active')" } else { "'active'" };
    let deleted_expr = if column_exists(conn, "spaces", "deleted_at") { "deleted_at" } else { "-1" };
    let created_expr = if column_exists(conn, "spaces", "created_at") { "COALESCE(created_at, 0)" } else { "0" };
    let updated_expr = if column_exists(conn, "spaces", "updated_at") { "COALESCE(updated_at, 0)" } else { "0" };
    let source_expr = col_or_null(conn, "spaces", "source_kind");
    let sql = format!(
        "SELECT id, COALESCE(name, ''), {path_expr}, {pinned_expr}, sort_order, {status_expr}, \
         {deleted_expr}, {created_expr}, {updated_expr}, {source_expr} FROM spaces WHERE user_id = ?1"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("读取空间失败：{e}"))?;
    let rows = stmt
        .query_map([uid], |r| {
            Ok(SpaceInfo {
                id: r.get(0)?,
                name: r.get(1)?,
                path: r.get(2)?,
                pinned: r.get(3)?,
                sort_order: r.get(4)?,
                status: r.get(5)?,
                deleted_at: r.get(6)?,
                created_at: r.get(7)?,
                updated_at: r.get(8)?,
                source_kind: r.get(9)?,
            })
        })
        .map_err(|e| format!("读取空间失败：{e}"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("读取空间失败：{e}"))?;
    Ok(rows)
}

/// 每个空间当前的活跃会话数（未软删除，且排除没有内容 / 标题的空占位会话）。
fn active_session_counts(conn: &Connection, exclude: &HashSet<String>) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    if !table_exists(conn, "sessions") || !column_exists(conn, "sessions", "space_id") {
        return map;
    }
    let active_expr = if column_exists(conn, "sessions", "deleted_at") {
        "(deleted_at IS NULL OR deleted_at < 0)"
    } else {
        "1=1"
    };
    let sql = format!(
        "SELECT space_id, id FROM sessions WHERE space_id IS NOT NULL AND space_id <> '' AND {active_expr}"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return map;
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) else {
        return map;
    };
    for (sid, id) in rows.flatten() {
        if exclude.contains(&id) {
            continue;
        }
        *map.entry(sid).or_insert(0usize) += 1;
    }
    map
}

fn folders_of(conn: &Connection, space_id: &str) -> Vec<String> {
    if !table_exists(conn, "space_folders")
        || !column_exists(conn, "space_folders", "space_id")
        || !column_exists(conn, "space_folders", "path")
    {
        return Vec::new();
    }
    let order = if column_exists(conn, "space_folders", "sort_order") {
        "ORDER BY sort_order, path"
    } else {
        "ORDER BY path"
    };
    let sql = format!("SELECT path FROM space_folders WHERE space_id = ?1 {order}");
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    stmt.query_map([space_id], |r| r.get::<_, String>(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

fn to_lite(info: &SpaceInfo, sessions: usize) -> SpaceLite {
    SpaceLite {
        id: info.id.clone(),
        name: info.name.clone(),
        path: info.path.as_deref().and_then(norm_path),
        sessions,
        created_at: info.created_at,
        order: info.sort_order.unwrap_or(i64::MAX),
    }
}

// ---------------------------------------------------------------------------
// 重复空间识别与合并
// ---------------------------------------------------------------------------

/// 规范项优先顺序：活跃会话多 > 有目录 > 排序靠前 > 创建更早 > id 字典序。
fn cmp_canonical(a: &SpaceLite, b: &SpaceLite) -> std::cmp::Ordering {
    b.sessions
        .cmp(&a.sessions)
        .then_with(|| b.path.is_some().cmp(&a.path.is_some()))
        .then_with(|| a.order.cmp(&b.order))
        .then_with(|| a.created_at.cmp(&b.created_at))
        .then_with(|| a.id.cmp(&b.id))
}

/// 把同账号下重复的空间聚成簇；每簇第一项为规范项（保留），其余为待合并项。
/// 只返回长度 ≥ 2 的簇，按规范项 id 排序保证输出稳定。
fn duplicate_clusters(items: &[SpaceLite]) -> Vec<Vec<usize>> {
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        let key = it.name.trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        by_name.entry(key).or_default().push(i);
    }
    let mut out: Vec<Vec<usize>> = Vec::new();
    for idxs in by_name.values() {
        if idxs.len() < 2 {
            continue;
        }
        let mut with_path: HashMap<String, Vec<usize>> = HashMap::new();
        let mut no_path: Vec<usize> = Vec::new();
        for &i in idxs {
            match &items[i].path {
                Some(p) => with_path.entry(p.clone()).or_default().push(i),
                None => no_path.push(i),
            }
        }
        let mut groups: Vec<Vec<usize>> = with_path.into_values().collect();
        if groups.is_empty() {
            // 全都没填目录：按名称合并
            groups.push(no_path);
        } else if groups.len() == 1 {
            // 只有一种目录：没填目录的一并合并
            groups[0].extend(no_path);
        }
        // 多种不同目录：各自同目录合并；没填目录的不强行归并
        for mut g in groups {
            if g.len() < 2 {
                continue;
            }
            g.sort_by(|&a, &b| cmp_canonical(&items[a], &items[b]));
            out.push(g);
        }
    }
    out.sort_by(|a, b| items[a[0]].id.cmp(&items[b[0]].id));
    out
}

/// 在已开启的事务中合并某账号的重复空间（迁移与「合并重复空间」共用）。
///
/// 调用方负责事务边界；本函数不提交。
pub(crate) fn consolidate_conn(
    conn: &Connection,
    uid: &str,
    now: i64,
    exclude: &HashSet<String>,
) -> Result<ConsolidateReport, String> {
    let mut report = ConsolidateReport::default();
    let spaces = fetch_spaces(conn, uid)?;
    let counts = active_session_counts(conn, exclude);
    let active: Vec<&SpaceInfo> = spaces.iter().filter(|s| s.active()).collect();
    let lites: Vec<SpaceLite> = active
        .iter()
        .map(|s| to_lite(s, counts.get(&s.id).copied().unwrap_or(0)))
        .collect();
    let clusters = duplicate_clusters(&lites);
    if clusters.is_empty() {
        return Ok(report);
    }
    let info_by_id: HashMap<&str, &SpaceInfo> = active.iter().map(|s| (s.id.as_str(), *s)).collect();

    for cluster in &clusters {
        let canonical = &lites[cluster[0]];
        let canonical_info = info_by_id[canonical.id.as_str()];
        let mut merged_folders = folders_of(conn, &canonical.id);
        let mut any_pinned = canonical_info.pinned != 0;
        let mut merged_any = false;

        for &idx in cluster.iter().skip(1) {
            let dup = &lites[idx];
            let moved = conn
                .execute(
                    "UPDATE sessions SET space_id = ?1 WHERE space_id = ?2",
                    [canonical.id.as_str(), dup.id.as_str()],
                )
                .map_err(|e| format!("迁移会话空间引用失败：{e}"))?;
            report.moved_sessions += moved;

            merged_folders.extend(folders_of(conn, &dup.id));
            if table_exists(conn, "space_folders") {
                let _ = conn.execute("DELETE FROM space_folders WHERE space_id = ?1", [dup.id.as_str()]);
            }
            if info_by_id[dup.id.as_str()].pinned != 0 {
                any_pinned = true;
            }

            // 空间资料夹（云空间文件夹）引用：存在则迁移后删除
            if table_exists(conn, "space_library_folders") {
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO space_library_folders \
                     (space_id, library_space_id, node_id, kind, sort_order, name) \
                     SELECT ?1, library_space_id, node_id, kind, sort_order, name \
                     FROM space_library_folders WHERE space_id = ?2",
                    [canonical.id.as_str(), dup.id.as_str()],
                );
                let _ = conn.execute(
                    "DELETE FROM space_library_folders WHERE space_id = ?1",
                    [dup.id.as_str()],
                );
            }
            // 定时任务若引用了被合并空间，一并改到规范空间
            if table_exists(conn, "automations") && column_exists(conn, "automations", "space_id") {
                let _ = conn.execute(
                    "UPDATE automations SET space_id = ?1 WHERE space_id = ?2",
                    [canonical.id.as_str(), dup.id.as_str()],
                );
            }
            // 软删除被合并空间（对齐 WorkBuddy 约定：deleted_at = 时间戳）
            conn.execute(
                "UPDATE spaces SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2",
                rusqlite::params![now, dup.id.as_str()],
            )
            .map_err(|e| format!("合并空间失败：{e}"))?;

            report.merged_spaces += 1;
            merged_any = true;
        }

        if merged_any {
            let folders = clean_folders(&merged_folders);
            replace_space_folders(conn, &canonical.id, &folders)?;
            if column_exists(conn, "spaces", "primary_folder_path") {
                let primary = folders.first().cloned();
                if primary.is_some() {
                    conn.execute(
                        "UPDATE spaces SET primary_folder_path = ?1 WHERE id = ?2",
                        rusqlite::params![primary, canonical.id.as_str()],
                    )
                    .map_err(|e| format!("更新空间目录失败：{e}"))?;
                }
            }
            if column_exists(conn, "spaces", "pinned") {
                conn.execute(
                    "UPDATE spaces SET pinned = ?1, updated_at = ?2 WHERE id = ?3",
                    rusqlite::params![if any_pinned { 1 } else { 0 }, now, canonical.id.as_str()],
                )
                .map_err(|e| format!("更新空间失败：{e}"))?;
            } else {
                let _ = conn.execute(
                    "UPDATE spaces SET updated_at = ?1 WHERE id = ?2",
                    rusqlite::params![now, canonical.id.as_str()],
                );
            }
            report.merged_groups += 1;
        }
    }
    Ok(report)
}

/// 预检：来源 + 目标两个账号合并后，将有多少重复空间被合并（只读，不写库）。
/// 预估合并重复空间：`owner_uids` 的数据都会并到 `target_uid`，与目标已有的空间一起做同名合并预估。
pub(crate) fn preview_merge(v: Variant, owner_uids: &[String], target_uid: &str) -> Value {
    let empty = json!({ "mergedSpaces": 0, "mergedGroups": 0 });
    let db = v.workbuddy_db();
    if !db.is_file() {
        return empty;
    }
    let Ok(conn) = db::open_ro(&db) else {
        return empty;
    };
    let exclude = sessions::placeholder_ids(&conn, v);
    let counts = active_session_counts(&conn, &exclude);
    let mut lites: Vec<SpaceLite> = Vec::new();
    let uids = owner_uids
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(target_uid));
    for uid in uids {
        let Ok(spaces) = fetch_spaces(&conn, uid) else {
            continue;
        };
        for s in spaces.iter().filter(|s| s.active()) {
            lites.push(to_lite(s, counts.get(&s.id).copied().unwrap_or(0)));
        }
    }
    let clusters = duplicate_clusters(&lites);
    let merged_spaces: usize = clusters.iter().map(|c| c.len() - 1).sum();
    json!({ "mergedSpaces": merged_spaces, "mergedGroups": clusters.len() })
}

// ---------------------------------------------------------------------------
// 写入辅助
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 空间目录变更 → 归属会话目录（cwd）同步
// ---------------------------------------------------------------------------

/// 空间目录变动时的级联结果（会话数 / 目标目录 / 警告 / 备份路径）。
#[derive(Debug, Clone, Default)]
pub(crate) struct FolderCascade {
    pub sessions: usize,
    pub target: Option<String>,
    pub warnings: Vec<String>,
    pub backup: Option<String>,
}

impl FolderCascade {
    fn to_json(&self) -> Value {
        json!({
            "sessions": self.sessions,
            "target": self.target,
            "warnings": self.warnings,
            "backup": self.backup,
        })
    }
}

/// WorkBuddy 会话正文桶目录名：去掉盘符冒号、路径分隔符转 `-`，保留大小写。
/// （`E:\open\workbuddy-switch` → `E-open-workbuddy-switch`，与客户端实际桶目录一致）
pub(crate) fn workbuddy_project_dir_name(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['/', '\\']);
    trimmed.replace(':', "").replace(['\\', '/'], "-")
}

/// 目录集合变更后，归属会话应迁移到的目标目录。
/// 归一后目录集合未变（只改名 / 置顶 / 仅大小写或分隔符差异）或新目录为空时返回 `None`。
fn folder_migration_target(old_folders: &[String], new_folders: &[String]) -> Option<String> {
    let old: HashSet<String> = old_folders.iter().filter_map(|f| norm_path(f)).collect();
    let next: HashSet<String> = new_folders.iter().filter_map(|f| norm_path(f)).collect();
    if next.is_empty() || old == next {
        return None;
    }
    // 优先选新加入的目录，否则用新列表的第一个目录（主目录）
    new_folders
        .iter()
        .find(|f| norm_path(f).is_some_and(|k| !old.contains(&k)))
        .or_else(|| new_folders.first())
        .filter(|f| norm_path(f).is_some())
        .cloned()
}

/// 逐个搬移文件 / 目录（跨卷退回复制后删除）。
fn move_entry(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目标目录失败：{e}"))?;
    }
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_path(src, dst)?;
            remove_path(src)
        }
    }
}

fn copy_path(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(src).map_err(|e| format!("读取备份源失败：{e}"))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.file_type().is_dir() {
        std::fs::create_dir_all(dst).map_err(|e| format!("创建备份目录失败：{e}"))?;
        for entry in std::fs::read_dir(src).map_err(|e| format!("读取备份源目录失败：{e}"))? {
            let entry = entry.map_err(|e| format!("读取备份源目录失败：{e}"))?;
            copy_path(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建备份目录失败：{e}"))?;
        }
        std::fs::copy(src, dst).map_err(|e| format!("备份文件失败：{e}"))?;
        Ok(())
    }
}

fn remove_path(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("读取路径失败：{e}"))?;
    if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
        std::fs::remove_dir_all(path).map_err(|e| format!("删除目录失败：{e}"))
    } else {
        std::fs::remove_file(path).map_err(|e| format!("删除文件失败：{e}"))
    }
}

/// 改写会话主正文 jsonl：仅把顶层字符串字段 `cwd` 换成新目录（无该字段时保持原文件不动）。
fn rewrite_cwd_in_jsonl(path: &Path, target: &str) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("读取会话正文失败：{e}"))?;
    let reader = BufReader::with_capacity(256 * 1024, file);
    let tmp = path.with_extension("jsonl.nexum-tmp");
    let out = std::fs::File::create(&tmp).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut writer = std::io::BufWriter::new(out);
    let mut changed = false;
    for line in reader.lines() {
        let line = line.map_err(|e| format!("读取会话正文失败：{e}"))?;
        let replaced = serde_json::from_str::<Value>(&line).ok().and_then(|mut v| {
            let field = v.as_object_mut()?.get_mut("cwd")?;
            if !field.is_string() {
                return None;
            }
            *field = Value::String(target.to_string());
            Some(v)
        });
        match replaced {
            Some(v) => {
                changed = true;
                writeln!(writer, "{v}").map_err(|e| format!("写入临时文件失败：{e}"))?;
            }
            None => {
                writeln!(writer, "{line}").map_err(|e| format!("写入临时文件失败：{e}"))?;
            }
        }
    }
    writer.flush().map_err(|e| format!("写入临时文件失败：{e}"))?;
    drop(writer);
    if changed {
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("替换会话正文失败：{e}")
        })
    } else {
        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }
}

/// 某个桶目录里属于该会话的整包条目（`<sid>` 目录与 `<sid>.*` 文件）。
fn session_bundle_names(bucket: &Path, sid: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(bucket) else {
        return Vec::new();
    };
    let prefix = format!("{sid}.");
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n == sid || n.starts_with(&prefix))
        .collect();
    names.sort();
    names
}

/// 把某个会话在 `projects/<旧桶>/` 下的整包正文（`<sid>` 目录与 `<sid>.*` 文件）搬到新目录对应的桶。
/// 过程尽力而为：冲突 / 备份失败 / 搬移失败都只记 warning，不覆盖目标已有数据。
fn relocate_session_bundle(
    old_bucket: &Path,
    new_bucket: &Path,
    sid: &str,
    target_cwd: &str,
    backup_dir: Option<&Path>,
    warnings: &mut Vec<String>,
) {
    let names = session_bundle_names(old_bucket, sid);
    if names.is_empty() {
        return;
    }
    // 冲突预检：目标桶已有同名项时整包跳过，绝不覆盖
    if names.iter().any(|n| new_bucket.join(n).exists()) {
        warnings.push("有会话的正文目标已存在同名项，已跳过搬移".to_string());
        return;
    }
    // 搬移前备份（开启「操作前自动备份」时）
    if let Some(root) = backup_dir {
        let bucket_name = old_bucket
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let dst_root = root.join("projects").join(bucket_name);
        for name in &names {
            if let Err(e) = copy_path(&old_bucket.join(name), &dst_root.join(name)) {
                warnings.push(format!("正文备份失败，已跳过搬移：{e}"));
                return;
            }
        }
    }
    if let Err(e) = std::fs::create_dir_all(new_bucket) {
        warnings.push(format!("创建正文目录失败，已跳过搬移：{e}"));
        return;
    }
    let mut moved: Vec<String> = Vec::new();
    for name in &names {
        match move_entry(&old_bucket.join(name), &new_bucket.join(name)) {
            Ok(()) => moved.push(name.clone()),
            Err(e) => {
                warnings.push(format!("正文搬移失败：{e}"));
                for m in &moved {
                    let _ = move_entry(&new_bucket.join(m), &old_bucket.join(m));
                }
                return;
            }
        }
    }
    let jsonl = new_bucket.join(format!("{sid}.jsonl"));
    if jsonl.is_file() {
        if let Err(e) = rewrite_cwd_in_jsonl(&jsonl, target_cwd) {
            warnings.push(format!("正文里的目录信息改写失败：{e}"));
        }
    }
    // 旧桶已空则顺手移除桶目录（只删空目录）
    if old_bucket != new_bucket && old_bucket.parent().is_some() {
        let empty = std::fs::read_dir(old_bucket)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if empty {
            let _ = std::fs::remove_dir(old_bucket);
        }
    }
}

/// 空间目录变动后，把该空间下目录不再属于 `new_folders` 的会话迁到 `target`：
/// 1. 改写 `sessions.cwd`（不改 `updated_at` / 最后活跃时间）；
/// 2. 把 `~/.workbuddy/projects/<旧桶>/<sid>*` 正文整包搬到新目录对应的桶并改写正文里的 `cwd`。
///
/// 数据库写入出错会返回 `Err`（由外层事务回滚）；正文搬移尽力而为，失败只记 warning。
fn repoint_space_sessions(
    conn: &Connection,
    space_id: &str,
    new_folders: &[String],
    target: &str,
    projects_root: Option<&Path>,
    backup_dir: Option<&Path>,
) -> Result<(usize, Vec<String>), String> {
    let Some(target_key) = norm_path(target) else {
        return Ok((0, Vec::new()));
    };
    if !table_exists(conn, "sessions")
        || !column_exists(conn, "sessions", "space_id")
        || !column_exists(conn, "sessions", "cwd")
    {
        return Ok((0, Vec::new()));
    }
    let rows: Vec<(String, Option<String>)> = {
        let mut stmt = conn
            .prepare("SELECT id, cwd FROM sessions WHERE space_id = ?1")
            .map_err(|e| format!("读取空间会话失败：{e}"))?;
        let iter = stmt
            .query_map([space_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(|e| format!("读取空间会话失败：{e}"))?;
        iter.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| format!("读取空间会话失败：{e}"))?
    };
    let keep: HashSet<String> = new_folders.iter().filter_map(|f| norm_path(f)).collect();
    let mut moved: Vec<(String, Option<String>)> = Vec::new();
    for (id, cwd) in rows {
        let cur = cwd.as_deref().and_then(norm_path);
        if cur.as_deref() == Some(target_key.as_str()) {
            continue;
        }
        if cur.as_ref().is_some_and(|k| keep.contains(k)) {
            continue;
        }
        let changed = conn
            .execute(
                "UPDATE sessions SET cwd = ?1 WHERE id = ?2",
                rusqlite::params![target, id],
            )
            .map_err(|e| format!("更新会话目录失败：{e}"))?;
        if changed > 0 {
            moved.push((id, cwd));
        }
    }
    let mut warnings: Vec<String> = Vec::new();
    if !moved.is_empty() {
        if let Some(root) = projects_root {
            if root.is_dir() {
                let index = crate::dedup::jsonl_index(root);
                let new_bucket = root.join(workbuddy_project_dir_name(target));
                for (sid, old_cwd) in &moved {
                    // 优先用会话原目录推算旧桶（同桶已有同名冲突项时不至于误判为「无需搬移」）
                    let old_bucket = old_cwd
                        .as_deref()
                        .map(workbuddy_project_dir_name)
                        .map(|b| root.join(b))
                        .filter(|b| b.is_dir() && b != &new_bucket)
                        .filter(|b| !session_bundle_names(b, sid).is_empty())
                        .or_else(|| {
                            index
                                .get(sid)
                                .and_then(|src| src.parent().map(|p| p.to_path_buf()))
                        });
                    let Some(old_bucket) = old_bucket else {
                        continue;
                    };
                    if old_bucket == new_bucket {
                        continue;
                    }
                    relocate_session_bundle(
                        &old_bucket,
                        &new_bucket,
                        sid,
                        target,
                        backup_dir,
                        &mut warnings,
                    );
                }
            }
        }
    }
    Ok((moved.len(), warnings))
}

fn replace_space_folders(conn: &Connection, space_id: &str, folders: &[String]) -> Result<(), String> {
    if !table_exists(conn, "space_folders")
        || !column_exists(conn, "space_folders", "space_id")
        || !column_exists(conn, "space_folders", "path")
    {
        return Ok(());
    }
    conn.execute("DELETE FROM space_folders WHERE space_id = ?1", [space_id])
        .map_err(|e| format!("清理空间目录失败：{e}"))?;
    let has_order = column_exists(conn, "space_folders", "sort_order");
    let has_type = column_exists(conn, "space_folders", "type");
    for (i, path) in folders.iter().enumerate() {
        let mut cols = vec!["space_id", "path"];
        let mut vals: Vec<Sql> = vec![Sql::Text(space_id.to_string()), Sql::Text(path.clone())];
        if has_order {
            cols.push("sort_order");
            vals.push(Sql::Integer(i as i64));
        }
        if has_type {
            cols.push("type");
            vals.push(Sql::Text("local".to_string()));
        }
        let placeholders = vec!["?"; cols.len()].join(",");
        conn.execute(
            &format!("INSERT INTO space_folders ({}) VALUES ({placeholders})", cols.join(",")),
            params_from_iter(vals),
        )
        .map_err(|e| format!("写入空间目录失败：{e}"))?;
    }
    Ok(())
}

fn device_id_for(conn: &Connection, uid: &str, v: Variant) -> String {
    if table_exists(conn, "spaces") && column_exists(conn, "spaces", "device_id") {
        if let Ok(Some(id)) = conn
            .query_row(
                "SELECT device_id FROM spaces WHERE user_id = ?1 AND device_id IS NOT NULL AND device_id <> '' LIMIT 1",
                [uid],
                |r| r.get::<_, String>(0),
            )
            .optional()
        {
            return id;
        }
        if let Ok(Some(id)) = conn
            .query_row(
                "SELECT device_id FROM spaces WHERE device_id IS NOT NULL AND device_id <> '' LIMIT 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
        {
            return id;
        }
    }
    std::fs::read_to_string(v.data_root().join("device-id"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn next_sort_order(conn: &Connection, uid: &str) -> i64 {
    if !column_exists(conn, "spaces", "sort_order") {
        return 0;
    }
    conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM spaces WHERE user_id = ?1 AND (deleted_at IS NULL OR deleted_at < 0)",
        [uid],
        |r| r.get::<_, i64>(0),
    )
    .unwrap_or(0)
}

/// 与 WorkBuddy 新建空间一致的占位目录（客户端用它标记创建目录）。
fn placeholder_folder(now: i64) -> String {
    let stamp = chrono::Local
        .timestamp_millis_opt(now)
        .single()
        .map(|dt| dt.format("%Y_%m_%d_%H-%M-%S").to_string())
        .unwrap_or_else(|| now.to_string());
    paths::home_dir()
        .join("WorkBuddy")
        .join("spaces")
        .join(stamp)
        .to_string_lossy()
        .to_string()
}

/// 在已开启的事务里插入一条空间记录（不含会话分配），返回新空间 id。
fn insert_space_conn(
    conn: &Connection,
    uid: &str,
    name: &str,
    folders: &[String],
    device_id: &str,
    now: i64,
) -> Result<String, String> {
    let id = uuid::Uuid::new_v4().to_string();
    let sort_order = next_sort_order(conn, uid);
    let mut pairs: Vec<(&str, Sql)> = vec![
        ("id", Sql::Text(id.clone())),
        ("user_id", Sql::Text(uid.to_string())),
        ("device_id", Sql::Text(device_id.to_string())),
        ("name", Sql::Text(name.to_string())),
        ("pinned", Sql::Integer(0)),
        ("sort_order", Sql::Integer(sort_order)),
        (
            "primary_folder_path",
            folders.first().cloned().map(Sql::Text).unwrap_or(Sql::Null),
        ),
        ("create_folder_path", Sql::Text(placeholder_folder(now))),
        ("status", Sql::Text("active".to_string())),
        ("transport", Sql::Text("local".to_string())),
        ("deleted_at", Sql::Integer(-1)),
        ("created_at", Sql::Integer(now)),
        ("updated_at", Sql::Integer(now)),
        ("source_kind", Sql::Text("user".to_string())),
    ];
    pairs.retain(|(c, _)| column_exists(conn, "spaces", c));
    let cols: Vec<&str> = pairs.iter().map(|(c, _)| *c).collect();
    let vals: Vec<Sql> = pairs.into_iter().map(|(_, v)| v).collect();
    let placeholders = vec!["?"; cols.len()].join(",");
    conn.execute(
        &format!("INSERT INTO spaces ({}) VALUES ({placeholders})", cols.join(",")),
        params_from_iter(vals),
    )
    .map_err(|e| format!("新建空间失败：{e}"))?;
    replace_space_folders(conn, &id, folders)?;
    Ok(id)
}

fn space_owner(conn: &Connection, space_id: &str) -> Result<Option<(String, bool)>, String> {
    if !table_exists(conn, "spaces") {
        return Ok(None);
    }
    let deleted_expr = if column_exists(conn, "spaces", "deleted_at") { "deleted_at" } else { "-1" };
    let status_expr = if column_exists(conn, "spaces", "status") { "COALESCE(status, 'active')" } else { "'active'" };
    let sql = format!("SELECT user_id, {deleted_expr}, {status_expr} FROM spaces WHERE id = ?1");
    conn.query_row(&sql, [space_id], |r| {
        let uid: String = r.get(0)?;
        let deleted: Option<i64> = r.get(1)?;
        let status: String = r.get(2)?;
        let active = deleted.is_none_or(|v| v < 0) && status.eq_ignore_ascii_case("active");
        Ok((uid, active))
    })
    .optional()
    .map_err(|e| format!("读取空间失败：{e}"))
}

/// 校验并读取一批会话的 uid（不存在则报错）。
fn session_uids(conn: &Connection, ids: &[String]) -> Result<Vec<(String, String)>, String> {
    if ids.is_empty() {
        return Err("请先选择会话".to_string());
    }
    let mut out = Vec::new();
    for id in ids {
        let uid: Option<String> = conn
            .query_row("SELECT user_id FROM sessions WHERE id = ?1", [id.as_str()], |r| r.get(0))
            .optional()
            .map_err(|e| format!("读取会话失败：{e}"))?;
        let uid = uid.ok_or_else(|| "所选会话已不存在，请刷新列表".to_string())?;
        out.push((id.clone(), uid));
    }
    Ok(out)
}

pub(crate) fn assign_space_tx(
    conn: &Connection,
    ids: &[String],
    space_id: Option<&str>,
) -> Result<usize, String> {
    let uids = session_uids(conn, ids)?;
    let now = db::now_ms();
    let target = space_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(sid) = target {
        let Some((owner, active)) = space_owner(conn, sid)? else {
            return Err("目标空间不存在，请刷新后重试".to_string());
        };
        if !active {
            return Err("目标空间已删除，无法分配".to_string());
        }
        for (_, uid) in &uids {
            if *uid != owner {
                return Err("所选会话与目标空间不属于同一账号".to_string());
            }
        }
        let mut changed = 0usize;
        for (id, _) in &uids {
            changed += conn
                .execute(
                    "UPDATE sessions SET space_id = ?1, updated_at = ?2 WHERE id = ?3",
                    rusqlite::params![sid, now, id],
                )
                .map_err(|e| format!("分配空间失败：{e}"))?;
        }
        Ok(changed)
    } else {
        let mut changed = 0usize;
        for (id, _) in &uids {
            changed += conn
                .execute(
                    "UPDATE sessions SET space_id = NULL, updated_at = ?1 WHERE id = ?2",
                    rusqlite::params![now, id],
                )
                .map_err(|e| format!("移出空间失败：{e}"))?;
        }
        Ok(changed)
    }
}

pub(crate) fn assign_group_tx(
    conn: &Connection,
    ids: &[String],
    group_id: Option<&str>,
) -> Result<usize, String> {
    let uids = session_uids(conn, ids)?;
    let now = db::now_ms();
    let target = group_id.map(str::trim).filter(|s| !s.is_empty());
    match target {
        Some(gid) => {
            // 以现有成员为锚点取 (owner uid, group_title)
            let anchor: Option<(String, String)> = conn
                .query_row(
                    "SELECT user_id, COALESCE(group_title, '') FROM sessions WHERE group_id = ?1 LIMIT 1",
                    [gid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| format!("读取任务分组失败：{e}"))?;
            let Some((owner, title)) = anchor else {
                return Err("目标任务分组不存在，请刷新后重试".to_string());
            };
            if title.trim().is_empty() {
                return Err("目标任务分组名称缺失，请先重命名".to_string());
            }
            for (_, uid) in &uids {
                if *uid != owner {
                    return Err("所选会话与目标任务分组不属于同一账号".to_string());
                }
            }
            let mut changed = 0usize;
            for (id, _) in &uids {
                changed += conn
                    .execute(
                        "UPDATE sessions SET group_id = ?1, group_title = ?2, updated_at = ?3 WHERE id = ?4",
                        rusqlite::params![gid, title, now, id],
                    )
                    .map_err(|e| format!("加入任务分组失败：{e}"))?;
            }
            Ok(changed)
        }
        None => {
            let mut changed = 0usize;
            for (id, _) in &uids {
                changed += conn
                    .execute(
                        "UPDATE sessions SET group_id = NULL, group_title = NULL, updated_at = ?1 WHERE id = ?2",
                        rusqlite::params![now, id],
                    )
                    .map_err(|e| format!("移出任务分组失败：{e}"))?;
            }
            Ok(changed)
        }
    }
}

// ---------------------------------------------------------------------------
// 空间管理（对外命令实现）
// ---------------------------------------------------------------------------

fn list_payload(conn: &Connection, v: Variant, uid: &str) -> Result<Value, String> {
    if uid.trim().is_empty() {
        return Err("请先选择账号".to_string());
    }
    let spaces = fetch_spaces(conn, uid)?;
    let exclude = sessions::placeholder_ids(conn, v);
    let counts = active_session_counts(conn, &exclude);
    let active_lites: Vec<SpaceLite> = spaces
        .iter()
        .filter(|s| s.active())
        .map(|s| to_lite(s, counts.get(&s.id).copied().unwrap_or(0)))
        .collect();
    let clusters = duplicate_clusters(&active_lites);
    let mut dup_of: HashMap<String, String> = HashMap::new();
    for c in &clusters {
        let canon = active_lites[c[0]].id.clone();
        for &i in c.iter().skip(1) {
            dup_of.insert(active_lites[i].id.clone(), canon.clone());
        }
    }

    let mut rows: Vec<Value> = spaces
        .iter()
        .map(|s| {
            let folders = folders_of(conn, &s.id);
            json!({
                "id": s.id,
                "name": s.name,
                "folders": folders,
                "path": s.path,
                "pinned": s.pinned != 0,
                "sortOrder": s.sort_order,
                "active": s.active(),
                "deleted": s.deleted_at.is_some_and(|v| v >= 0),
                "sessionCount": counts.get(&s.id).copied().unwrap_or(0),
                "createdAt": s.created_at,
                "updatedAt": s.updated_at,
                "sourceKind": s.source_kind,
                "duplicateOf": dup_of.get(&s.id),
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        let key = |v: &Value| {
            (
                v["deleted"].as_bool().unwrap_or(false),
                v["duplicateOf"].is_string(),
                v["sortOrder"].as_i64().unwrap_or(i64::MAX),
                v["name"].as_str().unwrap_or("").to_lowercase(),
                v["id"].as_str().unwrap_or("").to_string(),
            )
        };
        key(a).cmp(&key(b))
    });

    let active_count = spaces.iter().filter(|s| s.active()).count();
    let session_total: usize = active_lites.iter().map(|l| l.sessions).sum();
    let mut duplicate_ids: Vec<String> = dup_of.keys().cloned().collect();
    duplicate_ids.sort();
    Ok(json!({
        "variant": v.as_str(),
        "uid": uid,
        "spaces": rows,
        "duplicateIds": duplicate_ids,
        "totals": {
            "spaces": spaces.len(),
            "active": active_count,
            "deleted": spaces.len() - active_count,
            "duplicates": dup_of.len(),
            "mergeableGroups": clusters.len(),
            "sessions": session_total,
        },
    }))
}

pub fn list(variant: &str, uid: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db = db::workbuddy_db(v)?;
    let conn = db::open_ro(&db)?;
    list_payload(&conn, v, uid)
}

/// 在已开启的事务里新建空间；校验同账号下名称不能重复。
fn create_conn(
    conn: &Connection,
    uid: &str,
    name: &str,
    folders: &[String],
    v: Variant,
    now: i64,
) -> Result<String, String> {
    let name = clean_name(name).ok_or_else(|| "空间名称不能为空".to_string())?;
    let spaces = fetch_spaces(conn, uid)?;
    let lower = name.to_lowercase();
    if spaces
        .iter()
        .any(|s| s.active() && s.name.trim().to_lowercase() == lower)
    {
        return Err(format!("该账号下已存在同名空间「{name}」"));
    }
    let device_id = device_id_for(conn, uid, v);
    let clean = clean_folders(folders);
    insert_space_conn(conn, uid, &name, &clean, &device_id, now)
}

/// 跨平台迁移落库用：为某个工作目录找到（或新建）归属空间，返回空间 id。
/// 优先复用目录集合已包含该目录的活跃空间；其次复用同名活跃空间；否则新建同名空间。
pub(crate) fn ensure_space_for_folder(
    conn: &Connection,
    uid: &str,
    preferred_name: &str,
    folder: &str,
    v: Variant,
    now: i64,
) -> Result<String, String> {
    let Some(target_key) = norm_path(folder) else {
        return Err("工作目录无效".to_string());
    };
    let spaces = fetch_spaces(conn, uid)?;
    for s in spaces.iter().filter(|s| s.active()) {
        if folders_of(conn, &s.id)
            .iter()
            .filter_map(|f| norm_path(f))
            .any(|k| k == target_key)
        {
            return Ok(s.id.clone());
        }
    }
    let base = clean_name(preferred_name)
        .or_else(|| {
            let trimmed = folder.trim().trim_end_matches(['/', '\\']);
            trimmed
                .rsplit(['/', '\\'])
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "迁移空间".to_string());
    let lower = base.to_lowercase();
    if let Some(existing) = spaces
        .iter()
        .find(|s| s.active() && s.name.trim().to_lowercase() == lower)
    {
        let mut dirs = folders_of(conn, &existing.id);
        if !dirs
            .iter()
            .filter_map(|f| norm_path(f))
            .any(|k| k == target_key)
        {
            dirs.push(folder.to_string());
            replace_space_folders(conn, &existing.id, &dirs)?;
        }
        return Ok(existing.id.clone());
    }
    let mut name = base.clone();
    let mut n = 2;
    while spaces
        .iter()
        .any(|s| s.active() && s.name.trim().to_lowercase() == name.to_lowercase())
    {
        name = format!("{base} {n}");
        n += 1;
    }
    create_conn(conn, uid, &name, &[folder.to_string()], v, now)
}

pub fn create(variant: &str, uid: &str, name: &str, folders: &[String]) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    if uid.trim().is_empty() {
        return Err("请先选择账号".to_string());
    }
    let db = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db)?;
    let now = db::now_ms();
    let space_id = db::in_transaction(&conn, || create_conn(&conn, uid.trim(), name, folders, v, now))?;
    Ok(json!({ "ok": true, "spaceId": space_id, "name": name.trim(), "uid": uid.trim() }))
}

/// 目录变更计划：新目录列表（已清洗）与会话要迁到的目标目录。
struct FolderPlan {
    target: String,
    clean: Vec<String>,
}

fn plan_folder_change(
    conn: &Connection,
    space_id: &str,
    folders: Option<&[String]>,
) -> Option<FolderPlan> {
    let clean = clean_folders(folders?);
    if !clean.iter().any(|f| norm_path(f).is_some()) {
        return None;
    }
    let old = folders_of(conn, space_id);
    // 目录集合变化时按规则选目标；集合未变（或历史遗留）也把目录已不属于本空间的陈旧会话
    // 校准回主目录，这样编辑空间再次保存即可自愈「会话目录停在旧目录」的存量数据。
    let target = folder_migration_target(&old, &clean)
        .or_else(|| clean.iter().find(|f| norm_path(f).is_some()).cloned())?;
    Some(FolderPlan { target, clean })
}

/// 是否存在需要随空间目录变更而迁到 `target` 的归属会话（备份前预判，避免空空间也产生备份）。
fn has_sessions_needing_repoint(
    conn: &Connection,
    space_id: &str,
    clean_folders: &[String],
    target: &str,
) -> bool {
    let Some(target_key) = norm_path(target) else {
        return false;
    };
    if !table_exists(conn, "sessions")
        || !column_exists(conn, "sessions", "space_id")
        || !column_exists(conn, "sessions", "cwd")
    {
        return false;
    }
    let keep: HashSet<String> = clean_folders.iter().filter_map(|f| norm_path(f)).collect();
    let Ok(mut stmt) = conn.prepare("SELECT cwd FROM sessions WHERE space_id = ?1") else {
        return false;
    };
    let Ok(rows) = stmt.query_map([space_id], |r| r.get::<_, Option<String>>(0)) else {
        return false;
    };
    let pending = rows.flatten().any(|cwd| {
        let cur = cwd.as_deref().and_then(norm_path);
        cur.as_deref() != Some(target_key.as_str()) && !cur.as_ref().is_some_and(|k| keep.contains(k))
    });
    pending
}

/// 在已开启的事务里更新空间名称 / 目录。`name: None` 表示不改名，
/// `folders: None` 表示不改目录。
///
/// 目录集合变化时**连带同步归属会话的目录**（`sessions.cwd` 与正文桶），返回 `(新名称, 级联结果)`。
#[allow(clippy::too_many_arguments)]
fn update_conn(
    conn: &Connection,
    space_id: &str,
    name: Option<&str>,
    folders: Option<&[String]>,
    pinned: Option<bool>,
    now: i64,
    projects_root: Option<&Path>,
    backup_root: Option<&Path>,
) -> Result<(String, FolderCascade), String> {
    let spaces_all: Vec<SpaceInfo> = {
        // 不限定 uid：直接按 id 找
        let uid: Option<String> = conn
            .query_row("SELECT user_id FROM spaces WHERE id = ?1", [space_id], |r| r.get(0))
            .optional()
            .map_err(|e| format!("读取空间失败：{e}"))?;
        let uid = uid.ok_or_else(|| "空间不存在或已被彻底删除".to_string())?;
        fetch_spaces(conn, &uid)?
    };
    let current = spaces_all
        .iter()
        .find(|s| s.id == space_id)
        .ok_or_else(|| "空间不存在或已被彻底删除".to_string())?;
    if !current.active() {
        return Err("该空间已删除，请先恢复再编辑".to_string());
    }
    let next_name = match name {
        Some(raw) => clean_name(raw).ok_or_else(|| "空间名称不能为空".to_string())?,
        None => current.name.clone(),
    };
    if next_name.trim().to_lowercase() != current.name.trim().to_lowercase() {
        let lower = next_name.to_lowercase();
        if spaces_all
            .iter()
            .any(|s| s.id != space_id && s.active() && s.name.trim().to_lowercase() == lower)
        {
            return Err(format!("该账号下已存在同名空间「{next_name}」"));
        }
    }
    let folder_plan = plan_folder_change(conn, space_id, folders);
    let mut sets: Vec<&str> = vec!["name = ?", "updated_at = ?"];
    let mut params: Vec<Sql> = vec![Sql::Text(next_name.clone()), Sql::Integer(now)];
    if let Some(plan) = &folder_plan {
        if column_exists(conn, "spaces", "primary_folder_path") {
            sets.push("primary_folder_path = ?");
            params.push(plan.clean.first().cloned().map(Sql::Text).unwrap_or(Sql::Null));
        }
        replace_space_folders(conn, space_id, &plan.clean)?;
    }
    if let Some(pin) = pinned {
        if column_exists(conn, "spaces", "pinned") {
            sets.push("pinned = ?");
            params.push(Sql::Integer(if pin { 1 } else { 0 }));
        }
    }
    params.push(Sql::Text(space_id.to_string()));
    conn.execute(
        &format!("UPDATE spaces SET {} WHERE id = ?", sets.join(", ")),
        params_from_iter(params),
    )
    .map_err(|e| format!("更新空间失败：{e}"))?;
    // 空间行与目录写完后最后同步会话（保持在同一事务里，数据库出错整体回滚）
    let mut cascade = FolderCascade::default();
    if let Some(plan) = folder_plan {
        let (sessions, warnings) = repoint_space_sessions(
            conn,
            space_id,
            &plan.clean,
            &plan.target,
            projects_root,
            backup_root,
        )?;
        if sessions > 0 {
            cascade.target = Some(plan.target);
        }
        cascade.sessions = sessions;
        cascade.warnings = warnings;
        cascade.backup = backup_root.map(|p| p.join("workbuddy.db").to_string_lossy().to_string());
    }
    Ok((next_name, cascade))
}

pub fn update(
    variant: &str,
    space_id: &str,
    name: Option<String>,
    folders: Option<Vec<String>>,
    pinned: Option<bool>,
) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let sid = space_id.trim();
    let db = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db)?;
    let now = db::now_ms();
    // 目录变动且确有归属会话需要跟随：先按设置备份整库（含正文文件备份，见 repoint）
    let backup_root = match plan_folder_change(&conn, sid, folders.as_deref()) {
        Some(plan)
            if matches!(space_owner(&conn, sid), Ok(Some((_, true))))
                && has_sessions_needing_repoint(&conn, sid, &plan.clean, &plan.target) =>
        {
            let root = db::backup_dir("spaces");
            if db::backup_sqlite_if_enabled(&db, &root, "workbuddy.db")?.is_some() {
                Some(root)
            } else {
                None
            }
        }
        _ => None,
    };
    let projects_root = v.data_root().join("projects");
    let (next, cascade) = db::in_transaction(&conn, || {
        update_conn(
            &conn,
            sid,
            name.as_deref(),
            folders.as_deref(),
            pinned,
            now,
            Some(&projects_root),
            backup_root.as_deref(),
        )
    })?;
    Ok(json!({
        "ok": true,
        "spaceId": space_id,
        "name": next,
        "cascade": cascade.to_json(),
    }))
}

/// 在已开启的事务里**只移除指定目录**：按 `space_id + path` 精确删除一行 `space_folders`，
/// 其余目录原样保留；`primary_folder_path` 指向被删目录时顺延到剩余的第一个目录。
/// 返回移除后剩余的目录列表与级联结果；该目录本来就不属于这个空间时返回 `None`。
fn remove_folder_conn(
    conn: &Connection,
    space_id: &str,
    path: &str,
    now: i64,
    projects_root: Option<&Path>,
    backup_root: Option<&Path>,
) -> Result<Option<(Vec<String>, FolderCascade)>, String> {
    if !table_exists(conn, "space_folders")
        || !column_exists(conn, "space_folders", "space_id")
        || !column_exists(conn, "space_folders", "path")
    {
        return Err("当前数据库不支持空间目录表".to_string());
    }
    let removed = conn
        .execute(
            "DELETE FROM space_folders WHERE space_id = ?1 AND path = ?2",
            rusqlite::params![space_id, path],
        )
        .map_err(|e| format!("移除空间目录失败：{e}"))?;
    if removed == 0 {
        return Ok(None);
    }
    let remaining = folders_of(conn, space_id);
    let mut sets: Vec<&str> = vec!["updated_at = ?"];
    let mut params: Vec<Sql> = vec![Sql::Integer(now)];
    if column_exists(conn, "spaces", "primary_folder_path") {
        sets.push("primary_folder_path = ?");
        params.push(
            remaining
                .first()
                .cloned()
                .map(Sql::Text)
                .unwrap_or(Sql::Null),
        );
    }
    params.push(Sql::Text(space_id.to_string()));
    conn.execute(
        &format!("UPDATE spaces SET {} WHERE id = ?", sets.join(", ")),
        params_from_iter(params),
    )
    .map_err(|e| format!("更新空间目录失败：{e}"))?;
    // 被移除目录下的会话跟随到剩余的第一个目录（没有剩余目录时不迁移）
    let mut cascade = FolderCascade::default();
    if let Some(target) = remaining.first().filter(|t| norm_path(t).is_some()).cloned() {
        let (sessions, warnings) = repoint_space_sessions(
            conn,
            space_id,
            &remaining,
            &target,
            projects_root,
            backup_root,
        )?;
        if sessions > 0 {
            cascade.target = Some(target);
        }
        cascade.sessions = sessions;
        cascade.warnings = warnings;
        cascade.backup =
            backup_root.map(|p| p.join("workbuddy.db").to_string_lossy().to_string());
    }
    Ok(Some((remaining, cascade)))
}

/// 移除空间的单个项目目录（只动点中的这一条，其余目录不受影响）。
///
/// `delete_dir = true` 时先尝试从磁盘删除该目录：只允许存在、非符号链接、为空的普通目录；
/// 删除失败（如变成非空、无权限）时**不改动空间关联**并返回错误。确认可删除后再移除关联。
pub fn remove_folder(
    variant: &str,
    space_id: &str,
    path: &str,
    delete_dir: bool,
) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let path = path.trim();
    if space_id.trim().is_empty() || path.is_empty() {
        return Err("参数不完整：缺少空间或目录".to_string());
    }
    let db = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db)?;

    // 先确认该目录确实关联在这个空间下（避免误删磁盘目录）
    let associated: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM space_folders WHERE space_id = ?1 AND path = ?2",
            rusqlite::params![space_id.trim(), path],
            |r| r.get(0),
        )
        .map_err(|e| format!("读取空间目录失败：{e}"))?;
    if associated == 0 {
        return Err("该空间下没有这个目录（可能已被移除）".to_string());
    }

    if delete_dir {
        // 只允许删除空目录；非空 / 符号链接 / 盘根等会被拒绝，此时空间关联保持不变。
        delete_empty_folder(path)?;
    }

    let now = db::now_ms();
    // 被移除目录下的归属会话会跟随到剩余的第一个目录：确有会话要迁移时先备份整库
    let preview: Vec<String> = folders_of(&conn, space_id.trim())
        .into_iter()
        .filter(|f| f != path)
        .collect();
    let backup_root = match preview.first().cloned() {
        Some(target)
            if has_sessions_needing_repoint(&conn, space_id.trim(), &preview, &target) =>
        {
            let root = db::backup_dir("spaces");
            if db::backup_sqlite_if_enabled(&db, &root, "workbuddy.db")?.is_some() {
                Some(root)
            } else {
                None
            }
        }
        _ => None,
    };
    let projects_root = v.data_root().join("projects");
    let (remaining, cascade) = db::in_transaction(&conn, || {
        remove_folder_conn(
            &conn,
            space_id.trim(),
            path,
            now,
            Some(&projects_root),
            backup_root.as_deref(),
        )
    })?
    .ok_or_else(|| "该空间下没有这个目录（可能已被移除）".to_string())?;

    Ok(json!({
        "ok": true,
        "spaceId": space_id.trim(),
        "removed": path,
        "dirDeleted": delete_dir,
        "remaining": remaining,
        "cascade": cascade.to_json(),
    }))
}

// ---------------------------------------------------------------------------
// 空间级联记录（删除空间时被清空归属的会话，恢复 / 彻底删除时使用）
// ---------------------------------------------------------------------------

/// 持久化 `~/.nexum/space-cascade.json`：`{ variant: { spaceId: [sessionId...] } }`。
type CascadeMap = std::collections::BTreeMap<String, std::collections::BTreeMap<String, Vec<String>>>;

fn cascade_file() -> PathBuf {
    crate::accounts::store_dir().join("space-cascade.json")
}

fn load_cascade_at(path: &std::path::Path) -> CascadeMap {
    let Ok(text) = std::fs::read_to_string(path) else {
        return CascadeMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_cascade_at(path: &std::path::Path, map: &CascadeMap) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建空间级联状态目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(map).map_err(|e| format!("序列化空间级联状态失败：{e}"))?;
    crate::fsutil::durable_write_str(path, &text).map_err(|e| format!("写入空间级联状态失败：{e}"))
}

fn cascade_ids(variant: &str, space_id: &str) -> Vec<String> {
    load_cascade_at(&cascade_file())
        .get(variant)
        .and_then(|m| m.get(space_id))
        .cloned()
        .unwrap_or_default()
}

/// 写入 / 清除某空间的级联会话记录；`ids` 为空或 `None` 表示删除该条记录。
fn update_cascade(variant: &str, space_id: &str, ids: Option<&[String]>) -> Result<(), String> {
    let path = cascade_file();
    let mut map = load_cascade_at(&path);
    match ids {
        Some(list) if !list.is_empty() => {
            map.entry(variant.to_string())
                .or_default()
                .insert(space_id.to_string(), list.to_vec());
        }
        _ => {
            let Some(per_variant) = map.get_mut(variant) else {
                return Ok(());
            };
            per_variant.remove(space_id);
            if per_variant.is_empty() {
                map.remove(variant);
            }
        }
    }
    save_cascade_at(&path, &map)
}

/// 恢复空间时把删除空间那一刻被清空 `space_id` 的会话放回该空间（仅限仍存在且当前未归入任何空间的会话）。
fn restore_space_sessions(
    conn: &Connection,
    space_id: &str,
    ids: &[String],
    now: i64,
) -> Result<usize, String> {
    if ids.is_empty()
        || !table_exists(conn, "sessions")
        || !column_exists(conn, "sessions", "space_id")
    {
        return Ok(0);
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let mut params: Vec<Sql> = vec![Sql::Text(space_id.to_string()), Sql::Integer(now)];
    params.extend(ids.iter().cloned().map(Sql::Text));
    conn.execute(
        &format!(
            "UPDATE sessions SET space_id = ?, updated_at = ? WHERE space_id IS NULL AND id IN ({placeholders})"
        ),
        params_from_iter(params),
    )
    .map_err(|e| format!("恢复会话空间归属失败：{e}"))
}

/// 软删除 / 恢复空间（在已开启的事务里）。返回 `(受影响的会话数, 软删时被清空 space_id 的会话 id)`。
fn set_deleted_conn(
    conn: &Connection,
    space_id: &str,
    restore: bool,
    now: i64,
) -> Result<(usize, Vec<String>), String> {
    let exists: Option<(String, Option<i64>)> = conn
        .query_row(
            "SELECT user_id, deleted_at FROM spaces WHERE id = ?1",
            [space_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("读取空间失败：{e}"))?;
    let Some((_, deleted)) = exists else {
        return Err("空间不存在".to_string());
    };
    let is_deleted = deleted.is_some_and(|v| v >= 0);
    if restore && !is_deleted {
        return Err("该空间当前处于正常状态，无需恢复".to_string());
    }
    if !restore && is_deleted {
        return Err("该空间已在回收站中".to_string());
    }
    let value = if restore { -1 } else { now };
    conn.execute(
        "UPDATE spaces SET deleted_at = ?1, updated_at = ?2 WHERE id = ?3",
        rusqlite::params![value, now, space_id],
    )
    .map_err(|e| format!("更新空间状态失败：{e}"))?;
    if restore {
        return Ok((0, Vec::new()));
    }
    let has_sessions = table_exists(conn, "sessions") && column_exists(conn, "sessions", "space_id");
    // 与 WorkBuddy 的软删除一致：清空会话引用，避免侧栏出现「失效空间」而隐藏会话。
    // 先记下被清空归属的会话 id，供恢复空间时回填、彻底删除时级联删除。
    let mut cleared_ids: Vec<String> = Vec::new();
    if has_sessions {
        if let Ok(mut stmt) = conn.prepare("SELECT id FROM sessions WHERE space_id = ?1 ORDER BY id") {
            if let Ok(rows) = stmt.query_map([space_id], |r| r.get::<_, String>(0)) {
                cleared_ids = rows.flatten().collect();
            }
        }
    }
    let cleared = if has_sessions {
        conn.execute(
            "UPDATE sessions SET space_id = NULL, updated_at = ?1 WHERE space_id = ?2",
            rusqlite::params![now, space_id],
        )
        .map_err(|e| format!("清理会话空间引用失败：{e}"))?
    } else {
        0
    };
    Ok((cleared, cleared_ids))
}

pub fn delete(variant: &str, space_id: &str, restore: bool) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let sid = space_id.trim();
    let db = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db)?;
    let now = db::now_ms();
    let restore_record = if restore { cascade_ids(v.as_str(), sid) } else { Vec::new() };
    let (changed, cleared_ids) = db::in_transaction(&conn, || {
        let (count, ids) = set_deleted_conn(&conn, sid, restore, now)?;
        if restore {
            let restored = restore_space_sessions(&conn, sid, &restore_record, now)?;
            Ok((restored, Vec::new()))
        } else {
            Ok((count, ids))
        }
    })?;
    if restore {
        update_cascade(v.as_str(), sid, None)?;
    } else {
        update_cascade(
            v.as_str(),
            sid,
            if cleared_ids.is_empty() { None } else { Some(&cleared_ids) },
        )?;
    }
    let action = if restore { "restore" } else { "delete" };
    Ok(json!({
        "ok": true,
        "spaceId": space_id,
        "restored": restore,
        "clearedSessions": if restore { 0 } else { changed },
        "restoredSessions": if restore { changed } else { 0 },
        "cascade": { "action": action, "sessions": changed, "failed": [], "backup": Value::Null }
    }))
}

/// 彻底删除空间（先备份整库）：级联彻底删除归属会话（含回收站里的），再清理目录与云文件夹引用、删空间行。
pub fn purge(variant: &str, space_id: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let sid = space_id.trim();
    let db = db::workbuddy_db(v)?;
    let backup_root = db::backup_dir("spaces");
    let backup = db::backup_sqlite_if_enabled(&db, &backup_root, "workbuddy.db")?;
    let backup_str = backup.as_deref().map(|p| p.to_string_lossy().to_string());
    let conn = db::open_rw(&db)?;
    let recorded = cascade_ids(v.as_str(), sid);
    let deleted_sessions = db::in_transaction(&conn, || {
        let exists: Option<String> = conn
            .query_row("SELECT id FROM spaces WHERE id = ?1", [sid], |r| r.get(0))
            .optional()
            .map_err(|e| format!("读取空间失败：{e}"))?;
        if exists.is_none() {
            return Err("空间不存在或已被彻底删除".to_string());
        }
        // 归属会话 = 删除空间时记录的级联会话 ∪ 仍通过 space_id 指向本空间的会话（含回收站）
        let mut ids = recorded.clone();
        if table_exists(&conn, "sessions") && column_exists(&conn, "sessions", "space_id") {
            if let Ok(mut stmt) = conn.prepare("SELECT id FROM sessions WHERE space_id = ?1") {
                if let Ok(rows) = stmt.query_map([sid], |r| r.get::<_, String>(0)) {
                    for id in rows.flatten() {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                }
            }
        }
        let deleted = if ids.is_empty() {
            0
        } else {
            sessions::purge_conn(&conn, &ids)?
        };
        if table_exists(&conn, "space_folders") {
            let _ = conn.execute("DELETE FROM space_folders WHERE space_id = ?1", [sid]);
        }
        if table_exists(&conn, "space_library_folders") {
            let _ = conn.execute("DELETE FROM space_library_folders WHERE space_id = ?1", [sid]);
        }
        if table_exists(&conn, "automations") && column_exists(&conn, "automations", "space_id") {
            let _ = conn.execute(
                "UPDATE automations SET space_id = NULL WHERE space_id = ?1",
                [sid],
            );
        }
        conn.execute("DELETE FROM spaces WHERE id = ?1", [sid])
            .map_err(|e| format!("删除空间失败：{e}"))?;
        Ok(deleted)
    })?;
    update_cascade(v.as_str(), sid, None)?;
    Ok(json!({
        "ok": true,
        "spaceId": space_id,
        "clearedSessions": 0,
        "deletedSessions": deleted_sessions,
        "backup": backup_str.clone(),
        "cascade": {
            "action": "purge",
            "sessions": deleted_sessions,
            "failed": [],
            "backup": backup_str,
        }
    }))
}

/// 合并某账号下的重复空间（重复=同账号内同名且目录相同，或一方未填目录）。
/// 执行前先备份整库；返回合并统计。
pub fn merge_duplicates(variant: &str, uid: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let uid = uid.trim();
    if uid.is_empty() {
        return Err("请先选择账号".to_string());
    }
    let db = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db)?;
    let now = db::now_ms();
    let exclude = sessions::placeholder_ids(&conn, v);
    // 先只读探测是否存在可合并项，没有就不必备份
    let has_dup = {
        let spaces = fetch_spaces(&conn, uid)?;
        let counts = active_session_counts(&conn, &exclude);
        let lites: Vec<SpaceLite> = spaces
            .iter()
            .filter(|s| s.active())
            .map(|s| to_lite(s, counts.get(&s.id).copied().unwrap_or(0)))
            .collect();
        !duplicate_clusters(&lites).is_empty()
    };
    if !has_dup {
        return Ok(json!({
            "ok": true, "mergedGroups": 0, "mergedSpaces": 0, "movedSessions": 0, "backup": Value::Null
        }));
    }
    let backup_root = db::backup_dir("spaces");
    let backup = db::backup_sqlite_if_enabled(&db, &backup_root, "workbuddy.db")?;
    let report = db::in_transaction(&conn, || consolidate_conn(&conn, uid, now, &exclude))?;
    Ok(json!({
        "ok": true,
        "mergedGroups": report.merged_groups,
        "mergedSpaces": report.merged_spaces,
        "movedSessions": report.moved_sessions,
        "backup": backup.as_deref().map(|p| p.to_string_lossy().to_string()),
    }))
}

// ---------------------------------------------------------------------------
// 任务分组（任务管理）
// ---------------------------------------------------------------------------

fn clean_group_title(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

pub(crate) fn task_groups_payload(conn: &Connection, uid: &str) -> Result<Value, String> {
    if !table_exists(conn, "sessions") {
        return Err("当前数据库没有会话表".to_string());
    }
    if uid.trim().is_empty() {
        return Err("请先选择账号".to_string());
    }
    let active_expr = if column_exists(conn, "sessions", "deleted_at") {
        "(deleted_at IS NULL OR deleted_at < 0)"
    } else {
        "1=1"
    };
    let title_expr = if column_exists(conn, "sessions", "custom_title") {
        "COALESCE(NULLIF(custom_title, ''), title, '')"
    } else {
        "COALESCE(title, '')"
    };
    let space_expr = col_or_null(conn, "sessions", "space_id");
    let updated_expr = if column_exists(conn, "sessions", "updated_at") { "COALESCE(updated_at, 0)" } else { "0" };
    let sql = format!(
        "SELECT id, group_id, COALESCE(group_title, ''), {space_expr}, {title_expr}, {updated_expr} \
         FROM sessions WHERE user_id = ?1 AND group_id IS NOT NULL AND group_id <> '' AND {active_expr} \
         ORDER BY {updated_expr} DESC"
    );
    // 空间名映射（含已删除，便于展示历史）
    let spaces = fetch_spaces(conn, uid).unwrap_or_default();
    let space_names: HashMap<String, String> = spaces
        .iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();

    let mut stmt = conn.prepare(&sql).map_err(|e| format!("读取任务分组失败：{e}"))?;
    let rows = stmt
        .query_map([uid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(|e| format!("读取任务分组失败：{e}"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("读取任务分组失败：{e}"))?;

    struct Acc {
        title: String,
        updated_at: i64,
        members: Vec<Value>,
    }
    let mut map: HashMap<String, Acc> = HashMap::new();
    for (id, gid, gtitle, space_id, title, updated_at) in rows {
        let entry = map.entry(gid.clone()).or_insert_with(|| Acc {
            title: gtitle.clone(),
            updated_at,
            members: Vec::new(),
        });
        if entry.title.trim().is_empty() && !gtitle.trim().is_empty() {
            entry.title = gtitle;
        }
        if updated_at > entry.updated_at {
            entry.updated_at = updated_at;
        }
        let space_id = space_id.filter(|s| !s.trim().is_empty());
        let space_name = space_id.as_deref().and_then(|sid| space_names.get(sid).cloned());
        entry.members.push(json!({
            "id": id,
            "title": if title.trim().is_empty() { "未命名会话".to_string() } else { title },
            "spaceId": space_id,
            "spaceName": space_name,
            "updatedAt": updated_at,
        }));
    }
    let mut groups: Vec<Value> = map
        .into_iter()
        .map(|(gid, acc)| {
            json!({
                "groupId": gid,
                "title": if acc.title.trim().is_empty() { Value::Null } else { json!(acc.title) },
                "sessionCount": acc.members.len(),
                "updatedAt": acc.updated_at,
                "members": acc.members,
            })
        })
        .collect();
    groups.sort_by(|a, b| {
        let ka = (
            a["title"].is_null(),
            a["title"].as_str().unwrap_or("").to_lowercase(),
            a["groupId"].as_str().unwrap_or("").to_string(),
        );
        let kb = (
            b["title"].is_null(),
            b["title"].as_str().unwrap_or("").to_lowercase(),
            b["groupId"].as_str().unwrap_or("").to_string(),
        );
        ka.cmp(&kb)
    });
    let total: usize = groups
        .iter()
        .map(|g| g["sessionCount"].as_u64().unwrap_or(0) as usize)
        .sum();
    Ok(json!({
        "uid": uid,
        "groups": groups,
        "totals": { "groups": groups.len(), "sessions": total },
    }))
}

pub fn task_groups_list(variant: &str, uid: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db = db::workbuddy_db(v)?;
    let conn = db::open_ro(&db)?;
    task_groups_payload(&conn, uid)
}

fn create_group_conn(
    conn: &Connection,
    uid: &str,
    title: &str,
    session_ids: &[String],
    now: i64,
) -> Result<(String, String, usize), String> {
    let title = clean_group_title(title).ok_or_else(|| "任务分组名称不能为空".to_string())?;
    let ids: Vec<String> = session_ids
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if ids.is_empty() {
        return Err("请至少选择一条会话".to_string());
    }
    for (_, owner) in session_uids(conn, &ids)? {
        if owner != uid {
            return Err("所选会话不属于当前账号".to_string());
        }
    }
    let gid = uuid::Uuid::new_v4().to_string();
    let mut changed = 0usize;
    for id in &ids {
        changed += conn
            .execute(
                "UPDATE sessions SET group_id = ?1, group_title = ?2, updated_at = ?3 WHERE id = ?4",
                rusqlite::params![gid, title, now, id],
            )
            .map_err(|e| format!("创建任务分组失败：{e}"))?;
    }
    Ok((gid, title, changed))
}

pub fn task_group_create(
    variant: &str,
    uid: &str,
    title: &str,
    session_ids: &[String],
) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    if uid.trim().is_empty() {
        return Err("请先选择账号".to_string());
    }
    let db = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db)?;
    let now = db::now_ms();
    let (gid, title, updated) =
        db::in_transaction(&conn, || create_group_conn(&conn, uid.trim(), title, session_ids, now))?;
    Ok(json!({ "ok": true, "groupId": gid, "title": title, "uid": uid.trim(), "updated": updated }))
}

/// 修改任务分组：重命名 / 加入会话 / 移出会话（三者可同时给）。
fn update_group_conn(
    conn: &Connection,
    group_id: &str,
    title: Option<&str>,
    add_ids: Option<&[String]>,
    remove_ids: Option<&[String]>,
    now: i64,
) -> Result<Value, String> {
    let anchor: Option<(String, String)> = conn
        .query_row(
            "SELECT user_id, COALESCE(group_title, '') FROM sessions WHERE group_id = ?1 LIMIT 1",
            [group_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("读取任务分组失败：{e}"))?;
    let Some((owner, current_title)) = anchor else {
        return Err("任务分组不存在（可能成员已全部移出或会话已删除）".to_string());
    };
    let mut renamed = 0usize;
    if let Some(t) = title {
        let t = clean_group_title(t).ok_or_else(|| "任务分组名称不能为空".to_string())?;
        if t != current_title {
            renamed = conn
                .execute(
                    "UPDATE sessions SET group_title = ?1, updated_at = ?2 WHERE group_id = ?3",
                    rusqlite::params![t, now, group_id],
                )
                .map_err(|e| format!("重命名任务分组失败：{e}"))?;
        }
    }
    let mut added = 0usize;
    if let Some(ids) = add_ids {
        let ids: Vec<String> = ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !ids.is_empty() {
            let final_title: String = conn
                .query_row("SELECT COALESCE(group_title, '') FROM sessions WHERE group_id = ?1 LIMIT 1", [group_id], |r| r.get(0))
                .unwrap_or(current_title.clone());
            for (id, uid) in session_uids(conn, &ids)? {
                if uid != owner {
                    return Err("所选会话不属于该分组所在账号".to_string());
                }
                added += conn
                    .execute(
                        "UPDATE sessions SET group_id = ?1, group_title = ?2, updated_at = ?3 WHERE id = ?4",
                        rusqlite::params![group_id, final_title, now, id],
                    )
                    .map_err(|e| format!("加入任务分组失败：{e}"))?;
            }
        }
    }
    let mut removed = 0usize;
    if let Some(ids) = remove_ids {
        let ids: Vec<String> = ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        for id in &ids {
            removed += conn
                .execute(
                    "UPDATE sessions SET group_id = NULL, group_title = NULL, updated_at = ?1 \
                     WHERE id = ?2 AND group_id = ?3",
                    rusqlite::params![now, id, group_id],
                )
                .map_err(|e| format!("移出任务分组失败：{e}"))?;
        }
    }
    Ok(json!({ "renamed": renamed, "added": added, "removed": removed }))
}

pub fn task_group_update(
    variant: &str,
    group_id: &str,
    title: Option<String>,
    add_ids: Option<Vec<String>>,
    remove_ids: Option<Vec<String>>,
) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db)?;
    let now = db::now_ms();
    let counts = db::in_transaction(&conn, || {
        update_group_conn(
            &conn,
            group_id.trim(),
            title.as_deref(),
            add_ids.as_deref(),
            remove_ids.as_deref(),
            now,
        )
    })?;
    Ok(json!({
        "ok": true,
        "groupId": group_id,
        "renamed": counts["renamed"],
        "added": counts["added"],
        "removed": counts["removed"],
    }))
}

fn delete_group_conn(conn: &Connection, group_id: &str, now: i64) -> Result<usize, String> {
    let exists: Option<String> = conn
        .query_row("SELECT group_id FROM sessions WHERE group_id = ?1 LIMIT 1", [group_id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("读取任务分组失败：{e}"))?;
    if exists.is_none() {
        return Err("任务分组不存在或已被删除".to_string());
    }
    conn.execute(
        "UPDATE sessions SET group_id = NULL, group_title = NULL, updated_at = ?1 WHERE group_id = ?2",
        rusqlite::params![now, group_id],
    )
    .map_err(|e| format!("删除任务分组失败：{e}"))
}

pub fn task_group_delete(variant: &str, group_id: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let db = db::workbuddy_db(v)?;
    let conn = db::open_rw(&db)?;
    let now = db::now_ms();
    let changed = db::in_transaction(&conn, || delete_group_conn(&conn, group_id.trim(), now))?;
    Ok(json!({ "ok": true, "groupId": group_id, "updated": changed }))
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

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
    ";

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn
    }

    fn add_space(conn: &Connection, id: &str, uid: &str, name: &str, path: Option<&str>, sessions: usize) {
        conn.execute(
            "INSERT INTO spaces (id, user_id, device_id, name, primary_folder_path, sort_order, created_at, updated_at) \
             VALUES (?1, ?2, 'dev', ?3, ?4, NULL, 1, 1)",
            rusqlite::params![id, uid, name, path],
        )
        .unwrap();
        for i in 0..sessions {
            let sid = format!("{id}-s{i}");
            conn.execute(
                "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, space_id) VALUES (?1, 'c', ?2, 't', 1, 1, ?3)",
                rusqlite::params![sid, uid, id],
            )
            .unwrap();
        }
    }

    #[test]
    fn norm_path_normalizes_separators_and_case() {
        assert_eq!(norm_path("E:\\Project\\KiCad\\"), Some("e:/project/kicad".into()));
        assert_eq!(norm_path("  e:/project/kicad  "), Some("e:/project/kicad".into()));
        assert_eq!(norm_path("   "), None);
        assert_eq!(norm_path("/"), None);
    }

    #[test]
    fn consolidate_merges_same_name_spaces_and_keeps_sessions_visible() {
        let conn = mem();
        let uid = "u1";
        // 目标原有：workbuddy-switch（1 条会话）
        add_space(&conn, "a1", uid, "workbuddy-switch", Some("E:\\open\\workbuddy-switch"), 1);
        // 来源迁移过来的同名同目录空壳
        add_space(&conn, "a2", uid, "workbuddy-switch", Some("e:/open/workbuddy-switch/"), 0);
        // 另一组：两边同名但目录不同 → 不应合并
        add_space(&conn, "b1", uid, "proj", Some("E:\\proj1"), 1);
        add_space(&conn, "b2", uid, "proj", Some("E:\\proj2"), 1);
        // 同名、一边没填目录 → 合并
        add_space(&conn, "c1", uid, "blogs", None, 0);
        add_space(&conn, "c2", uid, "blogs", None, 1);
        // 已删除的空间不参与
        add_space(&conn, "d1", uid, "workbuddy-switch", Some("E:\\open\\workbuddy-switch"), 0);
        conn.execute("UPDATE spaces SET deleted_at = 999 WHERE id = 'd1'", []).unwrap();
        // 目录记录：规范空间与重复空间各有不同目录
        conn.execute_batch(
            "INSERT INTO space_folders (space_id, path, sort_order) VALUES ('a1', 'E:\\a', 0);
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('a2', 'E:\\b', 0);",
        )
        .unwrap();

        let report = consolidate_conn(&conn, uid, 5000, &HashSet::new()).unwrap();
        assert_eq!(report.merged_groups, 2);
        assert_eq!(report.merged_spaces, 2);
        // a1 有 1 条会话、a2 空壳 → a1 为规范项：a2 的会话（无）迁入，a2 软删
        let a2_deleted: i64 = conn
            .query_row("SELECT deleted_at FROM spaces WHERE id='a2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(a2_deleted, 5000);
        let a1_deleted: i64 = conn
            .query_row("SELECT deleted_at FROM spaces WHERE id='a1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(a1_deleted, -1);
        // 目录合并到规范空间
        let folders = folders_of(&conn, "a1");
        assert_eq!(folders, vec!["E:\\a".to_string(), "E:\\b".to_string()]);
        assert!(folders_of(&conn, "a2").is_empty());
        // 不同目录的同名空间保持不动
        let b2_deleted: i64 = conn
            .query_row("SELECT deleted_at FROM spaces WHERE id='b2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(b2_deleted, -1);
        // blogs：c2 有 1 条会话 → c2 为规范项，c1 合并掉
        let c1_deleted: i64 = conn
            .query_row("SELECT deleted_at FROM spaces WHERE id='c1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(c1_deleted, 5000);
        let c2_deleted: i64 = conn
            .query_row("SELECT deleted_at FROM spaces WHERE id='c2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(c2_deleted, -1);

        // 再跑一次应当无事可做（幂等）
        let again = consolidate_conn(&conn, uid, 6000, &HashSet::new()).unwrap();
        assert_eq!(again.merged_spaces, 0);
    }

    #[test]
    fn consolidate_moves_sessions_from_empty_duplicate_to_busy_canonical() {
        let conn = mem();
        let uid = "u1";
        add_space(&conn, "x1", uid, "demo", Some("E:\\demo"), 0); // 空壳（旧）
        add_space(&conn, "x2", uid, "demo", Some("E:\\demo"), 3); // 有会话（新）
        // 人为让旧空间的 sort_order 更靠前，确认排序不决定规范项
        conn.execute("UPDATE spaces SET sort_order = 0 WHERE id='x1'", []).unwrap();
        conn.execute("UPDATE spaces SET sort_order = 5 WHERE id='x2'", []).unwrap();
        let report = consolidate_conn(&conn, uid, 100, &HashSet::new()).unwrap();
        assert_eq!(report.merged_spaces, 1);
        assert_eq!(report.moved_sessions, 0);
        let kept: i64 = conn
            .query_row("SELECT deleted_at FROM spaces WHERE id='x2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, -1);
        let hidden: i64 = conn
            .query_row("SELECT deleted_at FROM spaces WHERE id='x1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(hidden, 100);

        // 若重复空间里也带会话，引用应改到规范项（y1 有 2 条、y2 有 1 条 → y1 为规范项）
        add_space(&conn, "y1", uid, "other", Some("E:\\o"), 2);
        add_space(&conn, "y2", uid, "other", Some("E:\\o"), 1);
        let r2 = consolidate_conn(&conn, uid, 200, &HashSet::new()).unwrap();
        assert_eq!(r2.merged_spaces, 1);
        assert_eq!(r2.moved_sessions, 1);
        let moved_to: String = conn
            .query_row("SELECT space_id FROM sessions WHERE id='y2-s0'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(moved_to, "y1");
    }

    #[test]
    fn list_marks_duplicates_and_counts_sessions() {
        let conn = mem();
        let uid = "u1";
        add_space(&conn, "a1", uid, "workbuddy-switch", Some("E:\\open\\workbuddy-switch"), 2);
        add_space(&conn, "a2", uid, "workbuddy-switch", Some("E:\\open\\workbuddy-switch"), 0);
        let payload = list_payload(&conn, Variant::Cn, uid).unwrap();
        assert_eq!(payload["totals"]["spaces"], 2);
        assert_eq!(payload["totals"]["duplicates"], 1);
        assert_eq!(payload["totals"]["mergeableGroups"], 1);
        assert_eq!(payload["totals"]["sessions"], 2);
        let dup_ids: Vec<&str> = payload["duplicateIds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(dup_ids, vec!["a2"]);
        let spaces = payload["spaces"].as_array().unwrap();
        let canonical = spaces.iter().find(|s| s["id"] == "a1").unwrap();
        assert!(canonical["duplicateOf"].is_null());
        let dup = spaces.iter().find(|s| s["id"] == "a2").unwrap();
        assert_eq!(dup["duplicateOf"], "a1");
    }

    #[test]
    fn create_update_delete_restore_space() {
        let conn = mem();
        let uid = "u1";
        conn.execute(
            "INSERT INTO spaces (id, user_id, device_id, name, sort_order, created_at, updated_at) VALUES ('seed', ?1, 'dev', 'seed', 0, 1, 1)",
            [uid],
        )
        .unwrap();
        let id = db::in_transaction(&conn, || {
            create_conn(
                &conn,
                uid,
                " 新空间 ",
                &["E:\\a".to_string(), "E:\\a".to_string(), " ".to_string()],
                Variant::Cn,
                100,
            )
        })
        .unwrap();
        // 同名空间拒绝重复创建
        let dup = db::in_transaction(&conn, || create_conn(&conn, uid, "新空间", &[], Variant::Cn, 100));
        assert!(dup.is_err());
        // 名称与目录都写入
        let (name, path, folders): (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT name, primary_folder_path, (SELECT GROUP_CONCAT(path, '|') FROM space_folders WHERE space_id = spaces.id) FROM spaces WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(name, "新空间");
        assert_eq!(path.as_deref(), Some("E:\\a"));
        assert_eq!(folders.as_deref(), Some("E:\\a"));
        // 目录去重后只应有一行
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM space_folders WHERE space_id = ?1", [&id], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);

        // 改名 + 改目录 + 置顶（空间下还没有会话，不触发会话迁移）
        let (next, cascade) = db::in_transaction(&conn, || {
            update_conn(
                &conn,
                &id,
                Some("改名后"),
                Some(&["E:\\x".to_string()]),
                Some(true),
                200,
                None,
                None,
            )
        })
        .unwrap();
        assert_eq!(next, "改名后");
        assert_eq!(cascade.sessions, 0);
        assert_eq!(folders_of(&conn, &id), vec!["E:\\x".to_string()]);
        let pinned: i64 = conn
            .query_row("SELECT pinned FROM spaces WHERE id = ?1", [&id], |r| r.get(0))
            .unwrap();
        assert_eq!(pinned, 1);
        // 不传 pinned 时保持原值（编辑名称 / 目录不应误清置顶）
        db::in_transaction(&conn, || update_conn(&conn, &id, Some("再改名"), None, None, 210, None, None))
            .unwrap();
        let pinned: i64 = conn
            .query_row("SELECT pinned FROM spaces WHERE id = ?1", [&id], |r| r.get(0))
            .unwrap();
        assert_eq!(pinned, 1);
        // 改名撞车（与 seed 同名）应失败
        let collide = db::in_transaction(&conn, || {
            update_conn(&conn, &id, Some("seed"), None, None, 200, None, None)
        });
        assert!(collide.is_err());

        // 空间里放一条会话，软删后引用被清空并记下 id；恢复空间时回填归属
        conn.execute(
            "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, space_id) VALUES ('s1', 'c', ?1, 't', 1, 1, ?2)",
            rusqlite::params![uid, id],
        )
        .unwrap();
        let (cleared, cleared_ids) =
            db::in_transaction(&conn, || set_deleted_conn(&conn, &id, false, 300)).unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(cleared_ids, vec!["s1".to_string()]);
        let space_id: Option<String> = conn
            .query_row("SELECT space_id FROM sessions WHERE id='s1'", [], |r| r.get(0))
            .unwrap();
        assert!(space_id.is_none());
        let (restored_space, _) =
            db::in_transaction(&conn, || set_deleted_conn(&conn, &id, true, 400)).unwrap();
        assert_eq!(restored_space, 0);
        let back = db::in_transaction(&conn, || {
            restore_space_sessions(&conn, &id, &cleared_ids, 400)
        })
        .unwrap();
        assert_eq!(back, 1);
        let space_id: Option<String> = conn
            .query_row("SELECT space_id FROM sessions WHERE id='s1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(space_id.as_deref(), Some(id.as_str()));
        let deleted_at: i64 = conn
            .query_row("SELECT deleted_at FROM spaces WHERE id = ?1", [&id], |r| r.get(0))
            .unwrap();
        assert_eq!(deleted_at, -1);
        // 已恢复的空间不能再次恢复
        let again = db::in_transaction(&conn, || set_deleted_conn(&conn, &id, true, 500));
        assert!(again.is_err());
        // 会话已被改派到别的空间后，恢复空间不会把它抢回来
        db::in_transaction(&conn, || set_deleted_conn(&conn, &id, false, 510)).unwrap();
        conn.execute("UPDATE sessions SET space_id = 'other' WHERE id = 's1'", [])
            .unwrap();
        let not_moved = db::in_transaction(&conn, || {
            restore_space_sessions(&conn, &id, &["s1".to_string()], 520)
        })
        .unwrap();
        assert_eq!(not_moved, 0);
    }

    #[test]
    fn cascade_record_round_trips_and_clears() {
        let path = std::env::temp_dir().join(format!("nexum-cascade-{}.json", uuid::Uuid::new_v4()));
        let ids = vec!["s1".to_string(), "s2".to_string()];
        let mut map: CascadeMap = CascadeMap::new();
        map.entry("cn".to_string())
            .or_default()
            .insert("sp1".to_string(), ids.clone());
        save_cascade_at(&path, &map).unwrap();
        assert_eq!(load_cascade_at(&path)["cn"]["sp1"], ids);
        // 清空后空变体键也要消失
        map.get_mut("cn").unwrap().remove("sp1");
        map.remove("cn");
        save_cascade_at(&path, &map).unwrap();
        assert!(load_cascade_at(&path).is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn remove_folder_only_drops_the_clicked_folder() {
        let conn = mem();
        let uid = "u1";
        add_space(&conn, "sp1", uid, "多目录空间", Some("E:\\a"), 0);
        conn.execute_batch(
            "DELETE FROM space_folders;
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('sp1', 'E:\\a', 0);
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('sp1', 'E:\\b', 1);
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('sp1', 'E:\\c', 2);",
        )
        .unwrap();
        // 只移除中间那个目录：其余两个必须原样保留
        let (left, cascade) = db::in_transaction(&conn, || {
            remove_folder_conn(&conn, "sp1", "E:\\b", 900, None, None)
        })
        .unwrap()
        .expect("目录应存在");
        assert_eq!(left, vec!["E:\\a".to_string(), "E:\\c".to_string()]);
        assert_eq!(cascade.sessions, 0);
        assert_eq!(folders_of(&conn, "sp1"), vec!["E:\\a".to_string(), "E:\\c".to_string()]);
        // 主目录仍指向 E:\a
        let primary: Option<String> = conn
            .query_row("SELECT primary_folder_path FROM spaces WHERE id = 'sp1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(primary.as_deref(), Some("E:\\a"));
        // 移除主目录后主目录顺延到剩余第一个
        db::in_transaction(&conn, || {
            remove_folder_conn(&conn, "sp1", "E:\\a", 901, None, None)
        })
        .unwrap()
        .unwrap();
        let primary: Option<String> = conn
            .query_row("SELECT primary_folder_path FROM spaces WHERE id = 'sp1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(primary.as_deref(), Some("E:\\c"));
        // 不存在的目录返回 None，且不影响已有目录
        assert!(db::in_transaction(&conn, || {
            remove_folder_conn(&conn, "sp1", "E:\\zzz", 902, None, None)
        })
        .unwrap()
        .is_none());
        assert_eq!(folders_of(&conn, "sp1"), vec!["E:\\c".to_string()]);
    }

    fn cwd_of(conn: &Connection, sid: &str) -> String {
        conn.query_row("SELECT cwd FROM sessions WHERE id = ?1", [sid], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn workbuddy_project_dir_name_matches_client_buckets() {
        assert_eq!(
            workbuddy_project_dir_name("E:\\open\\workbuddy-switch"),
            "E-open-workbuddy-switch"
        );
        assert_eq!(workbuddy_project_dir_name("E:\\project\\Nexum\\"), "E-project-Nexum");
    }

    #[test]
    fn folder_migration_target_picks_new_folder_or_first_remaining() {
        let old = vec!["E:\\a".to_string(), "E:\\b".to_string()];
        // 只改名 / 目录未变（含大小写与分隔符差异）不迁移
        assert_eq!(
            folder_migration_target(&old, &["e:/A".to_string(), "E:\\b".to_string()]),
            None
        );
        // 替换目录：迁到新加入的目录
        assert_eq!(
            folder_migration_target(&old, &["E:\\a".to_string(), "E:\\c".to_string()]),
            Some("E:\\c".to_string())
        );
        // 只删不增：迁到剩余第一个目录
        assert_eq!(
            folder_migration_target(&old, &["E:\\b".to_string()]),
            Some("E:\\b".to_string())
        );
        // 新目录为空：没有可迁移目标
        assert_eq!(folder_migration_target(&old, &[]), None);
    }

    #[test]
    fn update_folders_repoints_space_sessions_to_new_dir() {
        let conn = mem();
        let uid = "u1";
        add_space(&conn, "sp1", uid, "Nexum", Some("E:\\open\\workbuddy-switch"), 0);
        conn.execute_batch(
            "DELETE FROM space_folders;
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('sp1', 'E:\\open\\workbuddy-switch', 0);
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('sp1', 'E:\\project\\Nexum', 1);
             INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, space_id) VALUES
               ('s-old', 'E:\\open\\workbuddy-switch', 'u1', 't', 1, 1, 'sp1'),
               ('s-new', 'E:\\project\\Nexum', 'u1', 't', 1, 1, 'sp1'),
               ('s-other', 'E:\\other', 'u1', 't', 1, 1, 'sp2');",
        )
        .unwrap();

        // 目录集合未变（仅改名 / 置顶 / 大小写差异）不动会话目录
        let (_, no_change) = db::in_transaction(&conn, || {
            update_conn(
                &conn,
                "sp1",
                Some("Nexum2"),
                Some(&[
                    "e:/open/workbuddy-switch".to_string(),
                    "E:\\project\\Nexum\\".to_string(),
                ]),
                Some(true),
                100,
                None,
                None,
            )
        })
        .unwrap();
        assert_eq!(no_change.sessions, 0);
        assert_eq!(cwd_of(&conn, "s-old"), "E:\\open\\workbuddy-switch");

        // 移除旧目录：旧目录下的会话跟随到剩余目录，其它空间会话不受影响
        let (_, cascade) = db::in_transaction(&conn, || {
            update_conn(
                &conn,
                "sp1",
                None,
                Some(&["E:\\project\\Nexum".to_string()]),
                None,
                200,
                None,
                None,
            )
        })
        .unwrap();
        assert_eq!(cascade.sessions, 1);
        assert_eq!(cascade.target.as_deref(), Some("E:\\project\\Nexum"));
        assert_eq!(cwd_of(&conn, "s-old"), "E:\\project\\Nexum");
        assert_eq!(cwd_of(&conn, "s-new"), "E:\\project\\Nexum");
        assert_eq!(cwd_of(&conn, "s-other"), "E:\\other");
    }

    #[test]
    fn update_same_folders_heals_stale_session_cwd_to_primary() {
        let conn = mem();
        let uid = "u1";
        add_space(&conn, "sp1", uid, "Nexum", Some("E:\\project\\Nexum"), 0);
        conn.execute_batch(
            "DELETE FROM space_folders;
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('sp1', 'E:\\project\\Nexum', 0);
             INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, space_id) VALUES
               ('s-stale', 'E:\\open\\workbuddy-switch', 'u1', 't', 1, 1, 'sp1'),
               ('s-ok', 'E:\\project\\Nexum', 'u1', 't', 1, 1, 'sp1');",
        )
        .unwrap();
        // 目录集合未变也会把「不属于本空间目录」的陈旧会话校准回主目录
        let (_, cascade) = db::in_transaction(&conn, || {
            update_conn(
                &conn,
                "sp1",
                Some("Nexum"),
                Some(&["E:\\project\\Nexum".to_string()]),
                None,
                300,
                None,
                None,
            )
        })
        .unwrap();
        assert_eq!(cascade.sessions, 1);
        assert_eq!(cascade.target.as_deref(), Some("E:\\project\\Nexum"));
        assert_eq!(cwd_of(&conn, "s-stale"), "E:\\project\\Nexum");
        assert_eq!(cwd_of(&conn, "s-ok"), "E:\\project\\Nexum");
    }

    #[test]
    fn remove_folder_repoints_sessions_and_relocates_body_bucket() {
        let conn = mem();
        let uid = "u1";
        add_space(&conn, "sp1", uid, "Nexum", Some("E:\\open\\workbuddy-switch"), 0);
        conn.execute_batch(
            "DELETE FROM space_folders;
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('sp1', 'E:\\open\\workbuddy-switch', 0);
             INSERT INTO space_folders (space_id, path, sort_order) VALUES ('sp1', 'E:\\project\\Nexum', 1);
             INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, space_id) VALUES
               ('s1', 'E:\\open\\workbuddy-switch', 'u1', 't', 1, 1, 'sp1'),
               ('s2', 'E:\\project\\Nexum', 'u1', 't', 1, 1, 'sp1');",
        )
        .unwrap();
        let root = std::env::temp_dir().join(format!("nexum-spaces-proj-{}", uuid::Uuid::new_v4()));
        let old_bucket = root.join("E-open-workbuddy-switch");
        std::fs::create_dir_all(old_bucket.join("s1")).unwrap();
        let line1 = json!({"type": "message", "cwd": "E:\\open\\workbuddy-switch"}).to_string();
        let line2 = json!({"type": "message", "text": "hi"}).to_string();
        std::fs::write(old_bucket.join("s1.jsonl"), format!("{line1}\n{line2}\n")).unwrap();
        std::fs::write(old_bucket.join("s1.acp-session.json"), "{}").unwrap();
        std::fs::write(old_bucket.join("s1").join("note.txt"), "x").unwrap();
        // 同桶里其它会话的正文不动，旧桶因此应保留
        std::fs::write(old_bucket.join("s2.jsonl"), "{}\n").unwrap();

        let (remaining, cascade) = db::in_transaction(&conn, || {
            remove_folder_conn(
                &conn,
                "sp1",
                "E:\\open\\workbuddy-switch",
                900,
                Some(&root),
                None,
            )
        })
        .unwrap()
        .unwrap();
        assert_eq!(remaining, vec!["E:\\project\\Nexum".to_string()]);
        assert_eq!(cascade.sessions, 1);
        assert_eq!(cascade.target.as_deref(), Some("E:\\project\\Nexum"));
        assert_eq!(cwd_of(&conn, "s1"), "E:\\project\\Nexum");
        assert_eq!(cwd_of(&conn, "s2"), "E:\\project\\Nexum");

        let new_bucket = root.join("E-project-Nexum");
        assert!(new_bucket.join("s1.jsonl").is_file());
        assert!(new_bucket.join("s1").join("note.txt").is_file());
        let body = std::fs::read_to_string(new_bucket.join("s1.jsonl")).unwrap();
        let first: Value = serde_json::from_str(body.lines().next().unwrap()).unwrap();
        assert_eq!(first["cwd"], "E:\\project\\Nexum");
        assert!(body.contains("\"hi\""));
        // s1 已搬走、s2 仍留在旧桶
        assert!(!old_bucket.join("s1.jsonl").exists());
        assert!(old_bucket.join("s2.jsonl").is_file());
        // 全部搬空时旧桶目录会被清理
        let _ = std::fs::remove_file(old_bucket.join("s2.jsonl"));
        conn.execute(
            "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, space_id) VALUES ('s3', 'E:\\open\\workbuddy-switch', 'u1', 't', 1, 1, 'sp1')",
            [],
        )
        .unwrap();
        std::fs::write(old_bucket.join("s3.jsonl"), "{}\n").unwrap();
        db::in_transaction(&conn, || {
            update_conn(
                &conn,
                "sp1",
                None,
                Some(&[
                    "E:\\project\\Nexum".to_string(),
                    "E:\\project\\Other".to_string(),
                ]),
                None,
                910,
                Some(&root),
                None,
            )
        })
        .unwrap();
        assert!(!old_bucket.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn repoint_skips_body_move_on_target_conflict_without_overwriting() {
        let conn = mem();
        let uid = "u1";
        add_space(&conn, "sp1", uid, "Nexum", Some("E:\\old"), 0);
        conn.execute_batch(
            "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, space_id) VALUES
               ('s1', 'E:\\old', 'u1', 't', 1, 1, 'sp1');",
        )
        .unwrap();
        let root = std::env::temp_dir().join(format!("nexum-spaces-conflict-{}", uuid::Uuid::new_v4()));
        let old_bucket = root.join("E-old");
        let new_bucket = root.join("E-new");
        std::fs::create_dir_all(&old_bucket).unwrap();
        std::fs::create_dir_all(&new_bucket).unwrap();
        std::fs::write(old_bucket.join("s1.jsonl"), "old\n").unwrap();
        std::fs::write(new_bucket.join("s1.jsonl"), "keep\n").unwrap();

        let (_, cascade) = db::in_transaction(&conn, || {
            update_conn(
                &conn,
                "sp1",
                None,
                Some(&["E:\\new".to_string()]),
                None,
                920,
                Some(&root),
                None,
            )
        })
        .unwrap();
        // 数据库目录已跟随空间目录，但冲突的正文不覆盖、不搬移，并给出警告
        assert_eq!(cwd_of(&conn, "s1"), "E:\\new");
        assert_eq!(cascade.sessions, 1);
        assert!(!cascade.warnings.is_empty());
        assert_eq!(std::fs::read_to_string(new_bucket.join("s1.jsonl")).unwrap(), "keep\n");
        assert!(old_bucket.join("s1.jsonl").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn task_group_lifecycle() {
        let conn = mem();
        let uid = "u1";
        conn.execute_batch(
            "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at) VALUES
               ('s1', 'c', 'u1', '会话一', 1, 1),
               ('s2', 'c', 'u1', '会话二', 1, 2),
               ('s3', 'c', 'u1', '会话三', 1, 3),
               ('o1', 'c', 'u2', '别人的', 1, 1);",
        )
        .unwrap();
        // 创建：跨账号会话被拒绝
        let bad = db::in_transaction(&conn, || {
            create_group_conn(&conn, uid, "任务A", &["s1".into(), "o1".into()], 10)
        });
        assert!(bad.is_err());
        // 创建成功
        let (gid, _, updated) = db::in_transaction(&conn, || {
            create_group_conn(&conn, uid, "任务A", &["s1".into(), "s2".into()], 10)
        })
        .unwrap();
        assert_eq!(updated, 2);
        let payload = task_groups_payload(&conn, uid).unwrap();
        assert_eq!(payload["totals"]["groups"], 1);
        assert_eq!(payload["groups"][0]["title"], "任务A");
        assert_eq!(payload["groups"][0]["sessionCount"], 2);

        // 重命名 + 加入 s3 + 移出 s2
        db::in_transaction(&conn, || {
            update_group_conn(&conn, &gid, Some("任务B"), Some(&["s3".into()]), Some(&["s2".into()]), 20)
        })
        .unwrap();
        let gtitle: String = conn
            .query_row("SELECT group_title FROM sessions WHERE id='s3'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(gtitle, "任务B");
        let s2_group: Option<String> = conn
            .query_row("SELECT group_id FROM sessions WHERE id='s2'", [], |r| r.get(0))
            .unwrap();
        assert!(s2_group.is_none());

        // 单条加入（assign_group_tx）：空分组 ID 应报错
        let missing = db::in_transaction(&conn, || assign_group_tx(&conn, &["s2".into()], Some("nope")));
        assert!(missing.is_err());
        db::in_transaction(&conn, || assign_group_tx(&conn, &["s2".into()], Some(&gid))).unwrap();
        let count: usize = task_groups_payload(&conn, uid).unwrap()["groups"][0]["sessionCount"]
            .as_u64()
            .unwrap() as usize;
        assert_eq!(count, 3);

        // 移出单条
        db::in_transaction(&conn, || assign_group_tx(&conn, &["s2".into()], None)).unwrap();
        // 删除分组：成员全部解除
        let changed = db::in_transaction(&conn, || delete_group_conn(&conn, &gid, 30)).unwrap();
        assert_eq!(changed, 2);
        assert_eq!(task_groups_payload(&conn, uid).unwrap()["totals"]["groups"], 0);
        let again = db::in_transaction(&conn, || delete_group_conn(&conn, &gid, 31));
        assert!(again.is_err());
    }

    #[test]
    fn assign_space_validates_owner_and_active() {
        let conn = mem();
        add_space(&conn, "p1", "u1", "p", Some("E:\\p"), 0);
        add_space(&conn, "p2", "u2", "p2", Some("E:\\p2"), 0);
        conn.execute(
            "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at) VALUES ('s1', 'c', 'u1', 't', 1, 1)",
            [],
        )
        .unwrap();
        // 别的账号的空间不能分配
        let wrong = db::in_transaction(&conn, || assign_space_tx(&conn, &["s1".into()], Some("p2")));
        assert!(wrong.is_err());
        // 已删除的空间不能分配
        conn.execute("UPDATE spaces SET deleted_at = 10 WHERE id='p1'", []).unwrap();
        let deleted = db::in_transaction(&conn, || assign_space_tx(&conn, &["s1".into()], Some("p1")));
        assert!(deleted.is_err());
        conn.execute("UPDATE spaces SET deleted_at = -1 WHERE id='p1'", []).unwrap();
        db::in_transaction(&conn, || assign_space_tx(&conn, &["s1".into()], Some("p1"))).unwrap();
        let sid: String = conn.query_row("SELECT space_id FROM sessions WHERE id='s1'", [], |r| r.get(0)).unwrap();
        assert_eq!(sid, "p1");
        db::in_transaction(&conn, || assign_space_tx(&conn, &["s1".into()], None)).unwrap();
        let sid: Option<String> = conn.query_row("SELECT space_id FROM sessions WHERE id='s1'", [], |r| r.get(0)).unwrap();
        assert!(sid.is_none());
    }

    #[test]
    fn folder_probe_and_delete_only_empty_directories() {
        let base = std::env::temp_dir().join(format!("nexum-folder-{}", uuid::Uuid::new_v4().simple()));
        let empty = base.join("empty");
        let busy = base.join("busy");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("keep.txt"), "x").unwrap();

        let probe_empty = folder_probe(empty.to_string_lossy().as_ref());
        assert_eq!(probe_empty["exists"], true);
        assert_eq!(probe_empty["isDir"], true);
        assert_eq!(probe_empty["isEmpty"], true);
        let probe_busy = folder_probe(busy.to_string_lossy().as_ref());
        assert_eq!(probe_busy["isEmpty"], false);
        let probe_missing = folder_probe(base.join("nope").to_string_lossy().as_ref());
        assert_eq!(probe_missing["exists"], false);

        // 非空目录拒绝删除
        assert!(delete_empty_folder(busy.to_string_lossy().as_ref()).is_err());
        assert!(busy.join("keep.txt").is_file());
        // 空目录才能删除
        assert!(delete_empty_folder(empty.to_string_lossy().as_ref()).is_ok());
        assert!(!empty.exists());
        // 盘根等危险路径拒绝
        assert!(delete_empty_folder("C:\\").is_err());
        std::fs::remove_dir_all(&base).ok();
    }
}
