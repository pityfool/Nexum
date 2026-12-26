//! 工具 / AI Agent 平台的「空间管理」（工作空间 = 一组工作目录）。
//!
//! 背景：除 WorkBuddy 外，各工具平台（CodeBuddy IDE / CLI / VS Code 插件，以及
//! Claude Code、Codex 等 16 个会话来源）的会话都带有「工作目录 / 项目目录」字段
//! （tool 平台为 `workspace`，agent 平台为 `projectDir`）。这些平台本身没有像
//! WorkBuddy 那样的 `spaces` 表，因此 Nexum 在此维护一份**按平台独立**的空间定义：
//!
//! - 一个空间 = 名称 + 一组工作目录（`folders`）+ 置顶 / 排序 / 回收站状态；
//! - 会话按其所在目录归入对应空间，`folders` 里没有任何会话目录匹配的空间为空空间
//!   （用户可先建空空间再逐步挂目录，与 WorkBuddy 的交互一致）；
//! - 未被任何空间认领的目录，实时聚合为「未归入空间」的虚拟分组，仅展示、不落盘；
//! - 同名且目录重叠 / 相同的空间可合并；软删除可恢复，彻底删除前先备份。
//!
//! 持久化到 `~/.nexum/tool-spaces.json`，结构为 `{ version, platforms: { <platformId>: [Space...] } }`。
//! 只记录 Nexum 自己的空间定义，绝不改写任何工具平台的原始会话数据。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::accounts;
use crate::fsutil::durable_write_str;
use crate::{agent_sessions, tool_sessions};

/// 一个空间定义（持久化）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Space {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub sort_order: Option<i64>,
    /// 软删除时间（毫秒）；非空表示在回收站。
    #[serde(default)]
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Store {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    platforms: BTreeMap<String, Vec<Space>>,
}

fn default_version() -> u32 {
    1
}

impl Default for Store {
    fn default() -> Self {
        Self { version: 1, platforms: BTreeMap::new() }
    }
}

fn state_file() -> std::path::PathBuf {
    accounts::store_dir().join("tool-spaces.json")
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn load_store() -> Store {
    let path = state_file();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Store::default();
    };
    let mut store: Store = serde_json::from_str(&text).unwrap_or_default();
    if store.version == 0 {
        store.version = 1;
    }
    store
}

fn save_store(store: &Store) -> Result<(), String> {
    let path = state_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建空间状态目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(store).map_err(|e| format!("序列化空间状态失败：{e}"))?;
    durable_write_str(&path, &text).map_err(|e| format!("写入空间状态失败：{e}"))
}

// ---------------------------------------------------------------------------
// 目录归一化与「会话目录 → 空间」映射
// ---------------------------------------------------------------------------

/// 归一化目录：去除首尾空白与结尾分隔符，Windows 下统一分隔符并转小写以便大小写不敏感比较。
/// 说明：同一目录在不同会话里可能写作 `e:\project\X` 与 `e:/project/X`，
/// 若不统一分隔符会被拆成两个空间，导致「会话很多、空间却翻倍/错乱」。
fn norm_dir(dir: &str) -> String {
    let mut s = dir.trim().to_string();
    #[cfg(windows)]
    {
        s = s.replace('/', "\\");
    }
    while s.len() > 1 && (s.ends_with('/') || s.ends_with('\\')) {
        s.pop();
    }
    #[cfg(windows)]
    {
        s = s.to_lowercase();
    }
    s
}

fn last_segment(dir: &str) -> String {
    dir.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(dir)
        .to_string()
}

/// 从一个会话 JSON 里提取 (目录, 目录展示名)。tool 平台取 `workspace`，agent 平台取 `projectDir`。
fn session_dir(v: &Value) -> Option<String> {
    for key in ["workspace", "projectDir"] {
        if let Some(d) = v.get(key).and_then(Value::as_str) {
            if !d.trim().is_empty() {
                return Some(d.to_string());
            }
        }
    }
    None
}

/// 平台 id → tool_sessions 数据来源（与前端 ToolSessionsPage 的 PLATFORM_SOURCE 保持一致）。
/// 注意：平台 id 是 `vscode-codebuddy`，而会话来源是 `vscode-ext`，两者不同名。
fn tool_source_of(platform_id: &str) -> String {
    crate::providers::session_source_of(platform_id)
}

/// 读取某平台的会话列表（正常 + 回收站），返回目录 → 会话数 的聚合。
fn scan_platform_dirs(platform_id: &str) -> Result<HashMap<String, DirStat>, String> {
    let sessions: Vec<Value> = if crate::agent_sessions::is_agent_tool(platform_id) {
        let payload = agent_sessions::list_for(Some(platform_id))?;
        payload
            .get("sessions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    } else {
        let payload = tool_sessions::list(&tool_source_of(platform_id))?;
        payload
            .get("sessions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };

    let mut map: HashMap<String, DirStat> = HashMap::new();
    for s in sessions {
        let Some(dir) = session_dir(&s) else { continue };
        let key = norm_dir(&dir);
        if key.is_empty() {
            continue;
        }
        let entry = map.entry(key).or_insert_with(|| DirStat {
            path: dir.clone(),
            label: last_segment(&dir),
            sessions: 0,
            trash: 0,
        });
        entry.sessions += 1;
        let deleted = s.get("deletedAt").map(|v| !v.is_null()).unwrap_or(false)
            || s.get("deleted").and_then(Value::as_bool).unwrap_or(false);
        if deleted {
            entry.trash += 1;
        }
    }
    Ok(map)
}

struct DirStat {
    /// 原始目录路径（展示用）。
    path: String,
    label: String,
    sessions: usize,
    trash: usize,
}

/// 把平台下的空间列表与实时目录聚合成前端可用的视图。
fn build_view(platform_id: &str) -> Result<Value, String> {
    let store = load_store();
    let spaces = store.platforms.get(platform_id).cloned().unwrap_or_default();
    let dir_stats = scan_platform_dirs(platform_id).unwrap_or_default();

    // 手动空间：按持久化的目录聚合会话数
    let mut items: Vec<Value> = Vec::new();

    for sp in &spaces {
        let mut session_total = 0usize;
        let mut folder_views: Vec<Value> = Vec::new();
        for (orig, norm) in sp.folders.iter().zip(sp.folders.iter().map(|f| norm_dir(f))) {
            if norm.is_empty() {
                continue;
            }
            let stat = dir_stats.get(&norm);
            let count = stat.map(|d| d.sessions).unwrap_or(0);
            session_total += count;
            folder_views.push(json!({
                "path": orig,
                "label": stat.map(|s| s.label.clone()).unwrap_or_else(|| last_segment(orig)),
                "sessions": count,
                "exists": stat.is_some(),
            }));
        }
        let deleted = sp.deleted_at.is_some();
        items.push(json!({
            "id": sp.id,
            "name": sp.name,
            "folders": sp.folders,
            "folderViews": folder_views,
            "path": sp.folders.first(),
            "pinned": sp.pinned,
            "sortOrder": sp.sort_order,
            "active": !deleted,
            "deleted": deleted,
            "sessionCount": session_total,
            "folderCount": sp.folders.len(),
            "sourceKind": "manual",
            "duplicateOf": Value::Null,
            "createdAt": sp.created_at,
            "updatedAt": sp.updated_at,
        }));
    }

    // 未归入任何活跃空间的目录 → 虚拟分组
    let active_claimed: HashSet<String> = spaces
        .iter()
        .filter(|s| s.deleted_at.is_none())
        .flat_map(|s| s.folders.iter().map(|f| norm_dir(f)))
        .filter(|f| !f.is_empty())
        .collect();
    let mut orphan: Vec<(String, &DirStat)> = dir_stats
        .iter()
        .filter(|(k, _)| !active_claimed.contains(*k))
        .map(|(k, v)| (k.clone(), v))
        .collect();
    orphan.sort_by(|a, b| b.1.sessions.cmp(&a.1.sessions));
    for (norm, stat) in orphan {
        items.push(json!({
            "id": format!("orphan:{norm}"),
            "name": stat.label,
            "folders": [stat.path],
            "folderViews": [json!({
                "path": stat.path,
                "label": stat.label,
                "sessions": stat.sessions,
                "exists": true,
            })],
            "path": stat.path,
            "pinned": false,
            "sortOrder": Value::Null,
            "active": true,
            "deleted": false,
            "sessionCount": stat.sessions,
            "folderCount": 1,
            "sourceKind": "auto",
            "duplicateOf": Value::Null,
            "createdAt": 0,
            "updatedAt": 0,
        }));
    }

    let active_count = items.iter().filter(|i| i["active"] == true).count();
    let deleted_count = items.iter().filter(|i| i["deleted"] == true).count();
    let auto_count = items.iter().filter(|i| i["sourceKind"] == "auto").count();
    let manual_count = items.iter().filter(|i| i["sourceKind"] == "manual").count();
    let total_sessions: usize = dir_stats.values().map(|d| d.sessions).sum();

    Ok(json!({
        "platformId": platform_id,
        "spaces": items,
        "totals": {
            "spaces": manual_count + auto_count,
            "active": active_count,
            "deleted": deleted_count,
            "auto": auto_count,
            "manual": manual_count,
            "sessions": total_sessions,
        },
    }))
}

// ---------------------------------------------------------------------------
// 公开命令实现
// ---------------------------------------------------------------------------

pub fn list(platform_id: &str) -> Result<Value, String> {
    build_view(platform_id)
}

fn find_mut<'a>(store: &'a mut Store, platform_id: &str, space_id: &str) -> Option<&'a mut Space> {
    store
        .platforms
        .get_mut(platform_id)
        .and_then(|v| v.iter_mut().find(|s| s.id == space_id))
}

pub fn create(platform_id: &str, name: &str, folders: Vec<String>) -> Result<Value, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("空间名称不能为空".into());
    }
    let clean: Vec<String> = folders
        .into_iter()
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    let mut store = load_store();
    let ts = now_ms();
    let id = format!("sp-{ts}-{}", store.platforms.len());
    store
        .platforms
        .entry(platform_id.to_string())
        .or_default()
        .push(Space {
            id,
            name: name.to_string(),
            folders: clean,
            pinned: false,
            sort_order: None,
            deleted_at: None,
            created_at: ts,
            updated_at: ts,
        });
    save_store(&store)?;
    build_view(platform_id)
}

pub fn update(
    platform_id: &str,
    space_id: &str,
    name: Option<String>,
    folders: Option<Vec<String>>,
    pinned: Option<bool>,
) -> Result<Value, String> {
    let mut store = load_store();
    {
        let Some(sp) = find_mut(&mut store, platform_id, space_id) else {
            return Err("空间不存在或已被删除".into());
        };
        if let Some(n) = name {
            let n = n.trim();
            if n.is_empty() {
                return Err("空间名称不能为空".into());
            }
            sp.name = n.to_string();
        }
        if let Some(f) = folders {
            sp.folders = f
                .into_iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect();
        }
        if let Some(p) = pinned {
            sp.pinned = p;
        }
        sp.updated_at = now_ms();
    }
    save_store(&store)?;
    build_view(platform_id)
}

pub fn delete(platform_id: &str, space_id: &str, restore: bool) -> Result<Value, String> {
    let mut store = load_store();
    {
        let Some(sp) = find_mut(&mut store, platform_id, space_id) else {
            return Err("空间不存在".into());
        };
        sp.deleted_at = if restore { None } else { Some(now_ms()) };
        sp.updated_at = now_ms();
    }
    save_store(&store)?;
    build_view(platform_id)
}

pub fn purge(platform_id: &str, space_id: &str) -> Result<Value, String> {
    // 彻底删除只影响 Nexum 的空间定义，不触碰任何会话数据；先备份状态文件。
    let mut store = load_store();
    let backup = backup_store();
    let Some(list) = store.platforms.get_mut(platform_id) else {
        return Err("空间不存在".into());
    };
    let before = list.len();
    list.retain(|s| s.id != space_id);
    if list.len() == before {
        return Err("空间不存在".into());
    }
    save_store(&store)?;
    let _ = backup;
    build_view(platform_id)
}

fn backup_store() -> Option<String> {
    let src = state_file();
    if !src.exists() {
        return None;
    }
    let dir = accounts::store_dir().join("backups").join("tool-spaces");
    std::fs::create_dir_all(&dir).ok()?;
    let dst = dir.join(format!("tool-spaces-{}.json", now_ms()));
    std::fs::copy(&src, &dst).ok()?;
    Some(dst.to_string_lossy().to_string())
}

/// 合并同名（忽略大小写）且目录有重叠的空间：把被合并方的目录并入规范项，其余软删除。
pub fn merge_duplicates(platform_id: &str) -> Result<Value, String> {
    let mut store = load_store();
    let backup = backup_store();
    let Some(list) = store.platforms.get_mut(platform_id) else {
        return Ok(json!({ "ok": true, "mergedGroups": 0, "mergedSpaces": 0, "backup": backup }));
    };

    // 只处理活跃空间
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, sp) in list.iter().enumerate() {
        if sp.deleted_at.is_some() {
            continue;
        }
        groups.entry(sp.name.trim().to_lowercase()).or_default().push(idx);
    }

    let mut merged_groups = 0usize;
    let mut merged_spaces = 0usize;
    let ts = now_ms();

    for (_name, idxs) in groups {
        if idxs.len() < 2 {
            continue;
        }
        // 目录集合是否有重叠（规范化后）
        let folder_sets: Vec<HashSet<String>> = idxs
            .iter()
            .map(|&i| list[i].folders.iter().map(|f| norm_dir(f)).filter(|f| !f.is_empty()).collect())
            .collect();
        let overlaps = folder_sets.iter().enumerate().any(|(a, sa)| {
            folder_sets.iter().enumerate().skip(a + 1).any(|(_b, sb)| {
                if sa.is_empty() && sb.is_empty() {
                    // 两个都没目录：同名同空，合并
                    return true;
                }
                !sa.is_disjoint(sb)
            })
        });
        if !overlaps {
            continue;
        }

        // 规范项：活跃会话数多 > 有目录 > 创建更早 > id 字典序
        // 这里用「有目录 + 创建更早」近似排序
        let mut order = idxs.clone();
        order.sort_by(|&a, &b| {
            let la = &list[a];
            let lb = &list[b];
            lb.folders.len().cmp(&la.folders.len()).then(la.created_at.cmp(&lb.created_at))
        });
        let keep = order[0];

        let mut merged_folders: Vec<String> = list[keep].folders.clone();
        for &i in order.iter().skip(1) {
            for f in &list[i].folders {
                let nf = norm_dir(f);
                if nf.is_empty() {
                    continue;
                }
                if !merged_folders.iter().any(|m| norm_dir(m) == nf) {
                    merged_folders.push(f.clone());
                }
            }
            list[i].deleted_at = Some(ts);
            list[i].updated_at = ts;
            merged_spaces += 1;
        }
        list[keep].folders = merged_folders;
        list[keep].updated_at = ts;
        merged_groups += 1;
    }

    save_store(&store)?;
    Ok(json!({
        "ok": true,
        "mergedGroups": merged_groups,
        "mergedSpaces": merged_spaces,
        "backup": backup,
    }))
}

/// 探测某个目录是否存在 / 是否为空（供前端「添加目录」时校验）。
pub fn probe_dir(path: &str) -> Value {
    let p = Path::new(path);
    let exists = p.exists();
    let is_dir = p.is_dir();
    let mut count = 0usize;
    if is_dir {
        if let Ok(rd) = std::fs::read_dir(p) {
            count = rd.flatten().count();
        }
    }
    json!({
        "path": path,
        "exists": exists,
        "isDir": is_dir,
        "isEmpty": exists && count == 0,
        "entries": count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_source_maps_vscode_plugin_id() {
        // 平台 id 与会话来源不同名：漏映射会让空间管理取不到任何目录。
        assert_eq!(tool_source_of("vscode-codebuddy"), "vscode-ext");
        assert_eq!(tool_source_of("codebuddy-cli"), "codebuddy-cli");
        assert_eq!(tool_source_of("codebuddy-ide"), "codebuddy-ide");
        // 清单里未登记的未知平台原样返回。
        assert_eq!(tool_source_of("unknown-x"), "unknown-x");
    }

    #[test]
    fn norm_dir_trims_and_normalizes() {
        assert_eq!(norm_dir("  /a/b/  "), {
            #[cfg(windows)]
            {
                "\\a\\b"
            }
            #[cfg(not(windows))]
            {
                "/a/b"
            }
        });
    }

    #[test]
    fn norm_dir_unifies_separators_on_windows() {
        #[cfg(windows)]
        {
            // 同一目录的两种写法必须归一为同一个键，否则空间会被拆成两份。
            assert_eq!(norm_dir("E:/Project/KiCad-PCBpy/"), "e:\\project\\kicad-pcbpy");
            assert_eq!(norm_dir("e:\\project\\KiCad-PCBpy"), "e:\\project\\kicad-pcbpy");
        }
        #[cfg(not(windows))]
        {
            assert_eq!(norm_dir("E:/Project/X/"), "E:/Project/X");
        }
    }

    #[test]
    fn last_segment_extracts_basename() {
        assert_eq!(last_segment("/home/u/proj"), "proj");
        assert_eq!(last_segment("/home/u/proj/"), "proj");
        assert_eq!(last_segment("C:\\Users\\me\\repo"), "repo");
    }

    #[test]
    fn session_dir_reads_workspace_or_project() {
        let tool = json!({ "workspace": "/w/a" });
        assert_eq!(session_dir(&tool).as_deref(), Some("/w/a"));
        let agent = json!({ "projectDir": "/p/b" });
        assert_eq!(session_dir(&agent).as_deref(), Some("/p/b"));
        let none = json!({ "workspace": "", "projectDir": null });
        assert_eq!(session_dir(&none), None);
    }
}
