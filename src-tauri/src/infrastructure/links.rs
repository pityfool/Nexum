//! 本工具自己的关联组存储（`~/.nexum/session_links.json`）。
//!
//! C 方案在迁移后，来源账号的数据被搬空，工具记录的「接力组成员」若仍指向来源，
//! 就变成悬空成员。这里按来源 uid 移除对应成员，并清理空壳组与相关配对基线。
//! **独立文件、独立目录**，不读写其它工具数据。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::platforms::workbuddy::paths::home_dir;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkStore {
    pub version: u32,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub groups: Vec<LinkGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkGroup {
    pub id: String,
    #[serde(default)]
    pub variant: String,
    #[serde(default)]
    pub members: Vec<LinkMember>,
    #[serde(default)]
    pub pair_bases: Vec<PairBase>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkMember {
    pub member_id: String,
    pub uid: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub variant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairBase {
    pub member_ids: [String; 2],
}

const LINK_STORE_VERSION: u32 = 1;

pub fn store_dir() -> PathBuf {
    home_dir().join(".nexum")
}

pub fn link_store_file() -> PathBuf {
    store_dir().join("session_links.json")
}

pub fn load() -> Option<LinkStore> {
    let text = std::fs::read_to_string(link_store_file()).ok()?;
    serde_json::from_str::<LinkStore>(&text).ok()
}

/// 移除某账号在关联组中的成员，清理空壳组与相关基线。返回移除数量。
/// 存储不存在时返回 0；存在但无法解析时报错（不静默覆盖）。
pub fn strip_members(variant: &str, uid: &str) -> Result<usize, String> {
    let path = link_store_file();
    if !path.exists() {
        return Ok(0);
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("关联记录无法读取：{e}"))?;
    let mut store: LinkStore = serde_json::from_str(&text)
        .map_err(|e| format!("关联记录已损坏，已保留原文件：{e}"))?;

    let mut removed = 0usize;
    for group in store.groups.iter_mut() {
        let group_variant = group.variant.clone();
        let drop_ids: std::collections::HashSet<String> = group
            .members
            .iter()
            .filter(|m| {
                m.variant.clone().unwrap_or_else(|| group_variant.clone()) == variant && m.uid == uid
            })
            .map(|m| m.member_id.clone())
            .collect();
        if drop_ids.is_empty() {
            continue;
        }
        let before = group.members.len();
        group.members.retain(|m| !drop_ids.contains(&m.member_id));
        group.pair_bases.retain(|p| {
            !drop_ids.contains(&p.member_ids[0]) && !drop_ids.contains(&p.member_ids[1])
        });
        removed += before - group.members.len();
    }
    store.groups.retain(|g| !g.members.is_empty());

    if removed > 0 {
        store.version = LINK_STORE_VERSION;
        store.revision = store.revision.saturating_add(1);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let content = serde_json::to_string_pretty(&store).map_err(|e| e.to_string())?;
        crate::infrastructure::fs::durable_write_str(&path, &content).map_err(|e| e.to_string())?;
    }
    Ok(removed)
}

/// 预览：统计某账号在关联组中的成员数。
pub fn count_members(uid: &str) -> usize {
    load()
        .map(|store| {
            store
                .groups
                .iter()
                .flat_map(|g| g.members.iter())
                .filter(|m| m.uid == uid)
                .count()
        })
        .unwrap_or(0)
}
