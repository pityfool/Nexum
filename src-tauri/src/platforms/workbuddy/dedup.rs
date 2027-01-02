//! 按关联组去重：同一逻辑会话在多个账号上的副本，合并到单账号时只保留最新一份，
//! 其余副本用 `deleted_at` 隐藏（可恢复，不动正文 jsonl）。
//!
//! 关联组来自 Nexum 自己的关联库（`~/.nexum/session_links.json`），记录「哪些会话 id
//! 属于同一个逻辑会话」。迁移后会把「已被隐藏的副本」从组里移除，避免留下悬空成员
//! （移除前先备份原文件）。
//!
//! **作用域铁律**：只在「本次参与合并的账号」（来源 + 目标）之间去重，
//! 绝不隐藏其它账号的行。多次「逐账号合并」会单调收敛到每组最新版，且每一步都
//! 不触碰尚未合并的账号。

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::infrastructure::sqlite::column_exists;
use crate::platforms::workbuddy::paths::{self, Variant};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LinkStore {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    groups: Vec<LinkGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LinkGroup {
    id: String,
    #[serde(default)]
    variant: String,
    #[serde(default)]
    members: Vec<LinkMember>,
    #[serde(default, rename = "pairBases")]
    pair_bases: Vec<PairBase>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LinkMember {
    #[serde(rename = "memberId")]
    member_id: String,
    uid: String,
    #[serde(rename = "sessionId")]
    session_id: String,
    #[serde(default)]
    variant: Option<String>,
    #[serde(default)]
    state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PairBase {
    #[serde(rename = "memberIds")]
    member_ids: [String; 2],
}

pub fn link_store_path() -> PathBuf {
    paths::home_dir().join(".nexum").join("session_links.json")
}

fn load_store(path: &PathBuf) -> Option<LinkStore> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<LinkStore>(&text).ok()
}

/// 一条待隐藏的副本。
#[derive(Debug, Clone)]
pub struct HideRow {
    pub session_id: String,
    #[allow(dead_code)]
    pub uid: String,
}

/// 去重分析结果。
#[derive(Debug, Clone, Default)]
pub struct DedupPlan {
    /// 被隐藏的副本（作用域内、同组非最新）。
    pub hide: Vec<HideRow>,
    /// 涉及组数（作用域内出现 ≥2 个活跃本地成员的组）。
    pub groups: usize,
    /// 保留的最新版会话 id 集合（作用域内）。
    pub keep: Vec<String>,
}

/// 依据关联组 + 会话最新时间，算出「本次合并的账号之间保留哪一份、隐藏哪些」。
///
/// `scope_uids`：本次参与合并的账号（来源 + 目标）。只有这些 uid 的成员参与判断。
/// `latest_of`：给定 session_id 返回 `(updated_at, active_local)`；只有 active 且非
/// cloud 的成员参与（其余本就不在侧栏可见）。时间并列时按 session_id 字典序稳定取一。
pub fn plan(
    variant: &str,
    scope_uids: &[&str],
    latest_of: impl Fn(&str) -> Option<(i64, bool)>,
) -> DedupPlan {
    plan_at(&link_store_path(), variant, scope_uids, latest_of)
}

/// [`plan`] 的可测实现：显式传入关联库路径。
pub fn plan_at(
    store_path: &PathBuf,
    variant: &str,
    scope_uids: &[&str],
    latest_of: impl Fn(&str) -> Option<(i64, bool)>,
) -> DedupPlan {
    let mut result = DedupPlan::default();
    let scope: std::collections::HashSet<&str> = scope_uids.iter().copied().collect();
    let Some(store) = load_store(store_path) else {
        return result;
    };
    for group in &store.groups {
        let gv = group.variant.trim();
        if !gv.is_empty() && gv != variant {
            continue;
        }
        let mut members: Vec<(i64, String, String)> = Vec::new();
        for m in &group.members {
            if !scope.contains(m.uid.as_str()) {
                continue; // 作用域外账号：绝不触碰
            }
            if let Some(mv) = m.variant.as_deref() {
                if !mv.trim().is_empty() && mv.trim() != variant {
                    continue;
                }
            }
            if let Some((ts, active_local)) = latest_of(&m.session_id) {
                if active_local {
                    members.push((ts, m.session_id.clone(), m.uid.clone()));
                }
            }
        }
        if members.len() < 2 {
            continue;
        }
        result.groups += 1;
        members.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let keep = members[0].1.clone();
        result.keep.push(keep);
        for (_, sid, uid) in members.iter().skip(1) {
            result.hide.push(HideRow {
                session_id: sid.clone(),
                uid: uid.clone(),
            });
        }
    }
    result
}

/// 迁移后清理关联组：移除被隐藏的副本成员（其数据已被隐藏，避免悬空），清理空壳组与基线。
/// 移除前把原 `session_links.json` 备份到迁移备份目录。返回移除成员数。
pub fn strip_hidden_members(hide: &[HideRow], backup_dir: &std::path::Path) -> Result<usize, String> {
    if hide.is_empty() {
        return Ok(0);
    }
    let path = link_store_path();
    if !path.exists() {
        return Ok(0);
    }
    if crate::application::settings::backup_enabled() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let _ = std::fs::create_dir_all(backup_dir);
            let dest = backup_dir.join("session_links.json");
            let _ = crate::infrastructure::fs::durable_write_str(&dest, &text);
        }
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("关联库读取失败：{e}"))?;
    let mut store: LinkStore = serde_json::from_str(&text)
        .map_err(|e| format!("关联库已损坏，已保留原文件：{e}"))?;

    let hide_ids: std::collections::HashSet<String> =
        hide.iter().map(|h| h.session_id.clone()).collect();

    let mut removed = 0usize;
    for group in store.groups.iter_mut() {
        let before = group.members.len();
        let drop_member_ids: std::collections::HashSet<String> = group
            .members
            .iter()
            .filter(|m| hide_ids.contains(&m.session_id))
            .map(|m| m.member_id.clone())
            .collect();
        if drop_member_ids.is_empty() {
            continue;
        }
        group.members.retain(|m| !drop_member_ids.contains(&m.member_id));
        group.pair_bases.retain(|p| {
            !drop_member_ids.contains(&p.member_ids[0])
                && !drop_member_ids.contains(&p.member_ids[1])
        });
        removed += before - group.members.len();
    }
    store.groups.retain(|g| !g.members.is_empty());

    if removed > 0 {
        store.version = if store.version == 0 { 1 } else { store.version };
        store.revision = store.revision.saturating_add(1);
        let content = serde_json::to_string_pretty(&store).map_err(|e| e.to_string())?;
        crate::infrastructure::fs::durable_write_str(&path, &content).map_err(|e| e.to_string())?;
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------
// 内容指纹去重（会话正文副本识别）
// ---------------------------------------------------------------------------
//
// 关联组只覆盖「Nexum 记录过的同一逻辑会话」；跨账号合并后常出现正文完全相同、
// 但 session id 不同且从未被登记到关联组的副本（迁移后的大量重复会话）。
// 这里直接读会话正文 `~/.workbuddy/projects/<目录>/<sessionId>.jsonl`：
// - 取 `type == "message"` 的行，把本会话 id 替换成占位符后计算 128 位指纹；
// - 指纹相同 = 同一段对话的副本，只保留最新活跃的一份，其余 `deleted_at` 隐藏；
// - 正文文件缺失时，保守回退为「标题 + 目录」完全相同（且不与多种正文指纹冲突）。

/// 去重候选会话。
#[derive(Debug, Clone)]
pub struct ContentMember {
    pub id: String,
    pub uid: String,
    pub title: String,
    pub cwd: String,
    pub activity_at: i64,
    pub updated_at: i64,
    pub created_at: i64,
    pub has_content: bool,
}

/// 一组重复会话：`keep` 为保留项，`hide` 为将被隐藏的副本。
#[derive(Debug, Clone)]
pub struct ContentDupGroup {
    /// `"content"`（正文指纹一致）或 `"title"`（正文缺失，标题+目录一致）。
    pub reason: &'static str,
    pub title: String,
    pub cwd: String,
    pub keep: ContentMember,
    pub hide: Vec<ContentMember>,
}

/// 内容去重分析结果。
#[derive(Debug, Clone, Default)]
pub struct ContentDupPlan {
    pub scanned: usize,
    pub with_content: usize,
    pub missing_content: usize,
    pub groups: Vec<ContentDupGroup>,
}

impl ContentDupPlan {
    /// 将被隐藏的副本总数。
    pub fn hidden(&self) -> usize {
        self.groups.iter().map(|g| g.hide.len()).sum()
    }

    pub fn hide_ids(&self) -> Vec<String> {
        self.groups
            .iter()
            .flat_map(|g| g.hide.iter().map(|m| m.id.clone()))
            .collect()
    }

    pub fn hide_rows(&self) -> Vec<HideRow> {
        self.groups
            .iter()
            .flat_map(|g| {
                g.hide.iter().map(|m| HideRow {
                    session_id: m.id.clone(),
                    uid: m.uid.clone(),
                })
            })
            .collect()
    }
}

fn norm_title(raw: &str) -> String {
    raw.trim().to_lowercase()
}

fn norm_cwd(raw: &str) -> String {
    raw.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// 标题是否足以作为回退判重依据（过短 / 占位标题不参与）。
fn usable_fallback_title(norm: &str) -> bool {
    let t = norm.trim();
    t.chars().count() >= 4 && t != "未命名会话" && t != "untitled"
}

/// 建立 `sessionId -> 正文 jsonl 路径` 索引（扫 `projects/*/<sid>.jsonl`）。
pub fn jsonl_index(projects_dir: &Path) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    let Ok(dirs) = std::fs::read_dir(projects_dir) else {
        return map;
    };
    for dir in dirs.flatten() {
        let dir_path = dir.path();
        if !dir_path.is_dir() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&dir_path) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".jsonl") else {
                continue;
            };
            if stem.is_empty() || p.is_dir() {
                continue;
            }
            map.entry(stem.to_string()).or_insert(p);
        }
    }
    map
}

/// 有非空正文文件的会话 id 集合（`projects/*/<sid>.jsonl` 且文件大小 > 0）。
/// 用于区分「真正有对话内容的会话」与空占位（预热的 0 字节文件 / 无正文文件）。
pub fn nonempty_body_ids(projects_dir: &Path) -> HashSet<String> {
    let mut set = HashSet::new();
    for (sid, p) in jsonl_index(projects_dir) {
        if std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false) {
            set.insert(sid);
        }
    }
    set
}

fn fnv_update(h1: &mut u64, h2: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h1 ^= b as u64;
        *h1 = h1.wrapping_mul(0x100000001b3);
        *h2 = h2.wrapping_mul(0x100000001b3) ^ (b as u64).wrapping_add(0x9e3779b97f4a7c15);
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// 计算会话正文指纹：只哈希 `type == "message"` 的行，并把自身 session id 归一化为占位符
/// （副本之间仅 `sessionId` / 内嵌 id 不同）。无正文文件或无消息时返回 `None`。
fn content_signature(path: &Path, sid: &str) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line: Vec<u8> = Vec::new();
    let sid_bytes = sid.as_bytes();
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mut messages = 0usize;
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line).ok()?;
        if n == 0 {
            break;
        }
        let is_message = contains_bytes(&line, b"\"type\":\"message\"")
            || contains_bytes(&line, b"\"type\": \"message\"");
        if !is_message {
            continue;
        }
        messages += 1;
        let mut i = 0usize;
        let mut start = 0usize;
        while i + sid_bytes.len() <= line.len() {
            if &line[i..i + sid_bytes.len()] == sid_bytes {
                fnv_update(&mut h1, &mut h2, &line[start..i]);
                fnv_update(&mut h1, &mut h2, b"<SID>");
                i += sid_bytes.len();
                start = i;
            } else {
                i += 1;
            }
        }
        fnv_update(&mut h1, &mut h2, &line[start..]);
        fnv_update(&mut h1, &mut h2, b"\n");
    }
    if messages == 0 {
        return None;
    }
    Some(format!("{h1:016x}{h2:016x}"))
}

fn load_active_local_sessions(conn: &Connection, uid: Option<&str>) -> Vec<ContentMember> {
    if !crate::infrastructure::sqlite::table_exists(conn, "sessions") {
        return Vec::new();
    }
    let has_deleted = column_exists(conn, "sessions", "deleted_at");
    let has_transport = column_exists(conn, "sessions", "transport");
    let has_playground = column_exists(conn, "sessions", "is_playground");
    let title_expr = if column_exists(conn, "sessions", "custom_title") {
        "COALESCE(NULLIF(TRIM(custom_title), ''), NULLIF(TRIM(title), ''), '')"
    } else {
        "COALESCE(NULLIF(TRIM(title), ''), '')"
    };
    let cwd_expr = if column_exists(conn, "sessions", "cwd") {
        "COALESCE(cwd, '')"
    } else {
        "''"
    };
    let act_expr = if column_exists(conn, "sessions", "last_activity_at") {
        "COALESCE(last_activity_at, updated_at, created_at, 0)"
    } else {
        "COALESCE(updated_at, created_at, 0)"
    };
    let updated_expr = if column_exists(conn, "sessions", "updated_at") { "COALESCE(updated_at, 0)" } else { "0" };
    let created_expr = if column_exists(conn, "sessions", "created_at") { "COALESCE(created_at, 0)" } else { "0" };
    let uid_expr = if column_exists(conn, "sessions", "user_id") { "COALESCE(user_id, '')" } else { "''" };

    let mut where_sql = String::from("1=1");
    if has_deleted {
        where_sql.push_str(" AND (deleted_at IS NULL OR deleted_at < 0)");
    }
    if has_transport {
        where_sql.push_str(" AND COALESCE(transport, '') <> 'cloud'");
    }
    if has_playground {
        where_sql.push_str(" AND COALESCE(is_playground, 0) = 0");
    }
    let sql = if uid.is_some() {
        where_sql.push_str(" AND user_id = ?1");
        format!(
            "SELECT id, {uid_expr}, {title_expr}, {cwd_expr}, {act_expr}, {updated_expr}, {created_expr} \
             FROM sessions WHERE {where_sql}"
        )
    } else {
        format!(
            "SELECT id, {uid_expr}, {title_expr}, {cwd_expr}, {act_expr}, {updated_expr}, {created_expr} \
             FROM sessions WHERE {where_sql}"
        )
    };
    let mut out = Vec::new();
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return out;
    };
    let map_row = |r: &rusqlite::Row<'_>| {
        Ok(ContentMember {
            id: r.get(0)?,
            uid: r.get(1)?,
            title: r.get(2)?,
            cwd: r.get(3)?,
            activity_at: r.get(4)?,
            updated_at: r.get(5)?,
            created_at: r.get(6)?,
            has_content: false,
        })
    };
    if let Some(uid) = uid {
        if let Ok(rows) = stmt.query_map([uid], map_row) {
            out.extend(rows.flatten());
        }
    } else if let Ok(rows) = stmt.query_map([], map_row) {
        out.extend(rows.flatten());
    }
    out
}

/// 排序键：越「该保留」越靠前 —— 最近活跃 > 更新时间 > 创建时间 > 有正文 > id。
fn rank_members(members: &mut [ContentMember]) {
    members.sort_by(|a, b| {
        b.activity_at
            .cmp(&a.activity_at)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| b.has_content.cmp(&a.has_content))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// 扫描并聚类重复会话。`projects_dir` 为 WorkBuddy 数据根下的 `projects` 目录。
pub fn content_plan_with(
    conn: &Connection,
    projects_dir: &Path,
    uid: Option<&str>,
) -> ContentDupPlan {
    let sessions = load_active_local_sessions(conn, uid);
    if sessions.len() < 2 {
        return ContentDupPlan {
            scanned: sessions.len(),
            ..Default::default()
        };
    }

    let index = jsonl_index(projects_dir);
    let mut kept: Vec<ContentMember> = Vec::with_capacity(sessions.len());
    let mut sigs: Vec<Option<String>> = Vec::with_capacity(sessions.len());
    for mut m in sessions {
        let sig = index
            .get(&m.id)
            .and_then(|p| content_signature(p, &m.id));
        m.has_content = sig.is_some();
        // 无标题且没有正文的会话是空占位（项目预热 / 从未发消息），与列表口径一致：不参与去重
        if sig.is_none() && m.title.trim().is_empty() {
            continue;
        }
        kept.push(m);
        sigs.push(sig);
    }
    let sessions = kept;
    let scanned = sessions.len();
    let mut plan = ContentDupPlan {
        scanned,
        ..Default::default()
    };
    if scanned < 2 {
        return plan;
    }
    plan.with_content = sessions.iter().filter(|m| m.has_content).count();
    plan.missing_content = scanned - plan.with_content;

    // 1) 正文指纹分桶（相同指纹 = 同一段对话的副本）
    let mut buckets: Vec<Vec<usize>> = Vec::new();
    let mut bucket_has_content: Vec<bool> = Vec::new();
    let mut sig_bucket: HashMap<&str, usize> = HashMap::new();
    // (标题, 目录) -> 含有正文成员的桶集合（用于正文缺失时的保守归并）
    let mut tc_buckets: HashMap<(String, String), HashSet<usize>> = HashMap::new();
    for (i, sig) in sigs.iter().enumerate() {
        let Some(sig) = sig.as_deref() else { continue };
        let bid = *sig_bucket.entry(sig).or_insert_with(|| {
            buckets.push(Vec::new());
            bucket_has_content.push(true);
            buckets.len() - 1
        });
        buckets[bid].push(i);
        let key = (norm_title(&sessions[i].title), norm_cwd(&sessions[i].cwd));
        tc_buckets.entry(key).or_default().insert(bid);
    }

    // 2) 正文缺失的会话：按「标题 + 目录」保守回退
    let mut missing_by_key: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, sig) in sigs.iter().enumerate() {
        if sig.is_some() {
            continue;
        }
        let key = (norm_title(&sessions[i].title), norm_cwd(&sessions[i].cwd));
        if !usable_fallback_title(&key.0) || key.1.is_empty() {
            continue;
        }
        missing_by_key.entry(key).or_default().push(i);
    }
    for (key, idxs) in missing_by_key {
        match tc_buckets.get(&key) {
            // 已有且仅有一种正文指纹：缺失正文的副本视为同一段对话并入
            Some(set) if set.len() == 1 => {
                let bid = *set.iter().next().unwrap();
                buckets[bid].extend(idxs);
            }
            // 同标题目录下已存在多种正文（说明是不同对话）：不猜，跳过
            Some(_) => {}
            // 没有正文可参照：只有 ≥2 条缺失副本时才按标题+目录成组
            None if idxs.len() >= 2 => {
                buckets.push(idxs);
                bucket_has_content.push(false);
            }
            None => {}
        }
    }

    // 3) 每组 ≥2 的收成一个重复组：保留最新活跃的一份，其余隐藏
    for (bid, idxs) in buckets.into_iter().enumerate() {
        if idxs.len() < 2 {
            continue;
        }
        let mut members: Vec<ContentMember> = idxs.into_iter().map(|i| sessions[i].clone()).collect();
        rank_members(&mut members);
        let keep = members.remove(0);
        let title = keep.title.clone();
        let cwd = keep.cwd.clone();
        plan.groups.push(ContentDupGroup {
            reason: if bucket_has_content[bid] { "content" } else { "title" },
            title,
            cwd,
            keep,
            hide: members,
        });
    }
    plan.groups.sort_by(|a, b| {
        b.hide
            .len()
            .cmp(&a.hide.len())
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.keep.id.cmp(&b.keep.id))
    });
    plan
}

/// 扫描当前数据库（`variant` 对应数据根）里的重复会话。
/// `uid = Some(uid)` 只扫这个账号的会话；`None` 扫全库（迁移合并用）。
pub fn content_plan(conn: &Connection, variant: Variant, uid: Option<&str>) -> ContentDupPlan {
    let projects = variant.data_root().join("projects");
    content_plan_with(conn, &projects, uid)
}

/// 在已开启的事务里把这些会话软隐藏（`deleted_at = now`，可恢复）。
pub fn hide_ids_tx(conn: &Connection, ids: &[String], now: i64) -> Result<usize, String> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut hidden = 0usize;
    for chunk in ids.chunks(200) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "UPDATE sessions SET deleted_at = ?1 WHERE deleted_at IS NULL AND id IN ({placeholders})"
        );
        let mut params: Vec<&dyn rusqlite::ToSql> = vec![&now];
        for id in chunk {
            params.push(id);
        }
        hidden += conn
            .execute(&sql, params.as_slice())
            .map_err(|e| format!("去重隐藏失败：{e}"))?;
    }
    Ok(hidden)
}

/// 把目录取最后一段作为展示名。
pub fn cwd_label(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if last.is_empty() {
        trimmed.to_string()
    } else {
        last.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn write_store(dir: &std::path::Path, groups: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("session_links.json");
        let body = format!(
            r#"{{"version":1,"revision":1,"groups":{groups}}}"#
        );
        std::fs::write(&path, body).unwrap();
        path
    }

    fn member(mid: &str, uid: &str, sid: &str) -> String {
        format!(
            r#"{{"memberId":"{mid}","uid":"{uid}","sessionId":"{sid}","variant":"cn","state":"active"}}"#
        )
    }

    #[test]
    fn keeps_latest_and_hides_older_within_scope() {
        let dir = std::env::temp_dir().join(format!("wbm_dedup_{}", uuid::Uuid::new_v4().simple()));
        let group = format!(
            r#"[{{"id":"g1","variant":"cn","members":[{},{},{}]}}]"#,
            member("m1", "A", "s-old"),
            member("m2", "B", "s-new"),
            member("m3", "C", "s-other"), // 作用域外账号
        );
        let path = write_store(&dir, &group);

        let mut times: HashMap<&str, (i64, bool)> = HashMap::new();
        times.insert("s-old", (100, true));
        times.insert("s-new", (300, true));
        times.insert("s-other", (999, true));
        let plan = plan_at(&path, "cn", &["A", "B"], |sid| times.get(sid).copied());

        assert_eq!(plan.groups, 1);
        // 只应在 A/B 之间比较：保留 s-new，隐藏 s-old；C 完全不动
        assert_eq!(plan.keep, vec!["s-new".to_string()]);
        assert_eq!(plan.hide.len(), 1);
        assert_eq!(plan.hide[0].session_id, "s-old");
        assert!(plan.hide.iter().all(|h| h.uid != "C"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignores_cloud_and_deleted_members() {
        let dir = std::env::temp_dir().join(format!("wbm_dedup_{}", uuid::Uuid::new_v4().simple()));
        let group = format!(
            r#"[{{"id":"g1","variant":"cn","members":[{},{}]}}]"#,
            member("m1", "A", "s1"),
            member("m2", "B", "s2"),
        );
        let path = write_store(&dir, &group);

        let mut times: HashMap<&str, (i64, bool)> = HashMap::new();
        times.insert("s1", (100, true));
        times.insert("s2", (300, false)); // B 是 cloud / 已删，不参与
        let plan = plan_at(&path, "cn", &["A", "B"], |sid| times.get(sid).copied());

        assert_eq!(plan.groups, 0);
        assert_eq!(plan.hide.len(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn different_variant_groups_are_skipped() {
        let dir = std::env::temp_dir().join(format!("wbm_dedup_{}", uuid::Uuid::new_v4().simple()));
        let group = format!(
            r#"[{{"id":"g1","variant":"ai","members":[{},{}]}}]"#,
            member("m1", "A", "s1"),
            member("m2", "B", "s2"),
        );
        let path = write_store(&dir, &group);
        let mut times: HashMap<&str, (i64, bool)> = HashMap::new();
        times.insert("s1", (100, true));
        times.insert("s2", (300, true));
        let plan = plan_at(&path, "cn", &["A", "B"], |sid| times.get(sid).copied());
        assert_eq!(plan.hide.len(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn content_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                cwd TEXT,
                user_id TEXT,
                title TEXT,
                custom_title TEXT,
                created_at INTEGER,
                updated_at INTEGER,
                last_activity_at INTEGER,
                deleted_at INTEGER,
                transport TEXT DEFAULT 'local',
                is_playground INTEGER DEFAULT 0
             );",
        )
        .unwrap();
        conn
    }

    fn add_session(
        conn: &Connection,
        id: &str,
        uid: &str,
        title: &str,
        cwd: &str,
        act: i64,
        updated: i64,
    ) {
        conn.execute(
            "INSERT INTO sessions (id, cwd, user_id, title, created_at, updated_at, last_activity_at) \
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)",
            rusqlite::params![id, cwd, uid, title, updated, act],
        )
        .unwrap();
    }

    fn write_jsonl(dir: &Path, sid: &str, msgs: &[&str]) {
        std::fs::create_dir_all(dir).unwrap();
        let mut body = String::new();
        for (i, m) in msgs.iter().enumerate() {
            body.push_str(&format!(
                "{{\"id\":\"m{i}\",\"type\":\"message\",\"role\":\"user\",\"sessionId\":\"{sid}\",\"content\":[{{\"type\":\"input_text\",\"text\":\"{m}\"}}]}}\n"
            ));
        }
        // 夹带非消息行：不参与指纹
        body.push_str("{\"type\":\"file-history-snapshot\",\"snapshot\":{}}\n");
        std::fs::write(dir.join(format!("{sid}.jsonl")), body).unwrap();
    }

    #[test]
    fn content_plan_groups_identical_transcripts_and_keeps_latest() {
        let dir = std::env::temp_dir().join(format!("wbm_content_{}", uuid::Uuid::new_v4().simple()));
        let projects = dir.join("proj");
        write_jsonl(&projects.join("p1"), "s1", &["hello", "world"]);
        write_jsonl(&projects.join("p1"), "s2", &["hello", "world"]);
        write_jsonl(&projects.join("p1"), "s3", &["hello", "other"]);
        // s4 无正文文件，但标题 + 目录与 s1/s2 相同 → 保守并入同组
        let conn = content_db();
        add_session(&conn, "s1", "u1", "同名对话", "E:/project/a", 100, 100);
        add_session(&conn, "s2", "u1", "同名对话", "E:/project/a", 300, 300);
        add_session(&conn, "s3", "u1", "另一个对话", "E:/project/b", 500, 500);
        add_session(&conn, "s4", "u1", "同名对话", "E:/project/a", 200, 200);
        // 其它账号、cloud、已删、体验会话都不参与
        add_session(&conn, "x1", "u2", "同名对话", "E:/project/a", 900, 900);
        conn.execute("UPDATE sessions SET transport = 'cloud' WHERE id = 'x1'", []).unwrap();

        let plan = content_plan_with(&conn, &projects, Some("u1"));
        assert_eq!(plan.scanned, 4);
        assert_eq!(plan.with_content, 3);
        assert_eq!(plan.missing_content, 1);
        assert_eq!(plan.groups.len(), 1);

        // 正文相同：s1 / s2（+ 缺失正文的 s4）→ 保留活跃时间最新的 s2
        let content_group = plan.groups.iter().find(|g| g.reason == "content").unwrap();
        assert_eq!(content_group.keep.id, "s2");
        let hidden: Vec<&str> = content_group.hide.iter().map(|m| m.id.as_str()).collect();
        assert!(hidden.contains(&"s1") && hidden.contains(&"s4"));
        assert_eq!(hidden.len(), 2);
        // 正文不同（s3）不并入
        assert!(!hidden.contains(&"s3"));
        // 缺失正文且无同组正文副本：不产生额外组
        assert_eq!(plan.hidden(), 2);

        // 只隐藏重复项，不动其它会话
        db_soft_hide(&conn, &plan.hide_ids(), 999);
        let active: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sessions WHERE user_id = 'u1' AND deleted_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(active, 2); // s2 + s3
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn db_soft_hide(conn: &Connection, ids: &[String], now: i64) {
        let n = hide_ids_tx(conn, ids, now).unwrap();
        assert_eq!(n, ids.len());
    }

    #[test]
    fn content_plan_falls_back_to_title_only_when_unambiguous() {
        let dir = std::env::temp_dir().join(format!("wbm_content_{}", uuid::Uuid::new_v4().simple()));
        let projects = dir.join("proj");
        // 同一标题+目录下存在两种不同正文 → 缺失正文的会话不应被猜进任何一组
        write_jsonl(&projects.join("p1"), "a1", &["one"]);
        write_jsonl(&projects.join("p1"), "a2", &["two"]);
        let conn = content_db();
        add_session(&conn, "a1", "u1", "讨论方案", "E:/p", 10, 10);
        add_session(&conn, "a2", "u1", "讨论方案", "E:/p", 20, 20);
        add_session(&conn, "a3", "u1", "讨论方案", "E:/p", 30, 30); // 无正文

        let plan = content_plan_with(&conn, &projects, Some("u1"));
        assert_eq!(plan.groups.len(), 0);

        // 两条缺失正文 + 无任何正文可参照 → 按标题+目录成组（标题过短不参与）
        let conn2 = content_db();
        add_session(&conn2, "b1", "u1", "整理发布清单", "E:/p", 10, 10);
        add_session(&conn2, "b2", "u1", "整理发布清单", "E:/p", 40, 40);
        add_session(&conn2, "c1", "u1", "Hi", "E:/p", 10, 10);
        add_session(&conn2, "c2", "u1", "Hi", "E:/p", 20, 20);
        let plan2 = content_plan_with(&conn2, &projects, Some("u1"));
        assert_eq!(plan2.groups.len(), 1);
        assert_eq!(plan2.groups[0].reason, "title");
        assert_eq!(plan2.groups[0].keep.id, "b2");
        assert_eq!(plan2.groups[0].hide.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
