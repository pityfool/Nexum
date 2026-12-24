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

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths;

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
    if let Ok(text) = std::fs::read_to_string(&path) {
        let _ = std::fs::create_dir_all(backup_dir);
        let dest = backup_dir.join("session_links.json");
        let _ = crate::fsutil::durable_write_str(&dest, &text);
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
        crate::fsutil::durable_write_str(&path, &content).map_err(|e| e.to_string())?;
    }
    Ok(removed)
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
}
