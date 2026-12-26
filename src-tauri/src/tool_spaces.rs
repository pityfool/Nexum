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
//! - 未绑定到任何空间的目录，实时聚合为「自动」分组（只读展示、不落盘）；
//! - 同名且目录重叠 / 相同的空间可合并；软删除可恢复，彻底删除前先备份。
//!
//! ## 空间级 CRUD 约定（见 docs/SPACE_CRUD.md / AGENTS.md）
//!
//! 对空间的操作不是只改空间定义本身，而是**作用于该空间下的全部归属会话**：
//! - 删除空间（软删，进回收站）：把其目录下的活跃会话一并移入各平台回收站，
//!   并在 `Space::cascaded_sessions` 记下被连带移入的会话，便于恢复时只恢复这一批；
//! - 恢复空间：恢复空间定义，并只恢复 `cascaded_sessions` 中仍处于回收站的会话
//!   （删除空间前就已经单独删掉的会话不会被复活）；
//! - 彻底删除空间（purge）：先备份空间状态文件，再对其目录下的全部归属会话
//!   （正常 + 回收站）执行彻底删除（各会话模块内部会先备份原始数据），全部成功后
//!   才删除空间定义；有会话删不掉时保留空间便于重试；
//! - 合并重复空间：冗余空间的目录并入保留空间，其会话按目录归属自动归入保留空间，
//!   冗余空间软删进回收站。
//!
//! 归属判定与展示口径一致：会话工作目录（tool 平台 `workspace` / agent 平台
//! `projectDir`）经 [`norm_dir`] 归一后与空间 `folders` 精确匹配。新建 / 编辑空间
//! （改名、加删目录）不改会话数据，归属随目录集合实时变化。
//!
//! 持久化到 `~/.nexum/tool-spaces.json`，结构为 `{ version, platforms: { <platformId>: [Space...] } }`。
//! 空间定义本身由 Nexum 维护；级联的会话增删改走各平台自己的会话模块，真正写入平台原始数据。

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
    /// 软删除本空间时被连带移入回收站的会话 id（tool 复合键 / agent 的 `tool|sid`）。
    /// 恢复空间时只恢复这些会话；彻底删除结束后不再保留。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cascaded_sessions: Vec<String>,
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

/// 平台 id → tool_sessions 数据来源（与前端 src/lib/platformManifest.ts 的清单保持一致）。
/// 注意：平台 id 是 `vscode-codebuddy`，而会话来源是 `vscode-ext`，两者不同名。
fn tool_source_of(platform_id: &str) -> String {
    crate::providers::session_source_of(platform_id)
}

/// 一条会话在「空间管理」维度需要的最小信息。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SpaceSession {
    /// 会话复合键：tool 平台为 `source|uid|ns|ws|convId`，agent 平台为 `tool|sid`。
    id: String,
    /// 原始工作目录（展示用）。
    raw_dir: String,
    /// 归一化后的工作目录（归属判定用，与 `norm_dir` 同口径）。
    dir: String,
    /// 是否已在各平台回收站（`deletedAt` 非空）。
    deleted: bool,
}

/// 读取某平台的全部会话（正常 + 回收站），附带归一化目录与回收站状态。
fn scan_platform_sessions(platform_id: &str) -> Result<Vec<SpaceSession>, String> {
    let sessions: Vec<Value> = if agent_sessions::is_agent_tool(platform_id) {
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

    let mut out: Vec<SpaceSession> = Vec::with_capacity(sessions.len());
    for s in sessions {
        let Some(id) = s
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let Some(dir) = session_dir(&s) else { continue };
        let norm = norm_dir(&dir);
        if norm.is_empty() {
            continue;
        }
        let deleted = s.get("deletedAt").map(|v| !v.is_null()).unwrap_or(false)
            || s.get("deleted").and_then(Value::as_bool).unwrap_or(false);
        out.push(SpaceSession {
            id: id.to_string(),
            raw_dir: dir,
            dir: norm,
            deleted,
        });
    }
    Ok(out)
}

/// 按空间的目录集合筛出归属会话：归一化后精确匹配 `folders`，与列表展示 / 空间详情的口径一致。
/// `include_deleted = false` 只返回正常态会话；空间未绑定任何目录时没有归属会话。
fn filter_space_members(
    sessions: &[SpaceSession],
    folders: &[String],
    include_deleted: bool,
) -> Vec<SpaceSession> {
    let keys: HashSet<String> = folders
        .iter()
        .map(|f| norm_dir(f))
        .filter(|k| !k.is_empty())
        .collect();
    if keys.is_empty() {
        return Vec::new();
    }
    sessions
        .iter()
        .filter(|s| keys.contains(&s.dir))
        .filter(|s| include_deleted || !s.deleted)
        .cloned()
        .collect()
}

/// 读取某平台的会话列表（正常 + 回收站），返回目录 → 会话数 的聚合。
fn scan_platform_dirs(platform_id: &str) -> Result<HashMap<String, DirStat>, String> {
    let mut map: HashMap<String, DirStat> = HashMap::new();
    for s in scan_platform_sessions(platform_id)? {
        let entry = map.entry(s.dir).or_insert_with(|| DirStat {
            path: s.raw_dir.clone(),
            label: last_segment(&s.raw_dir),
            sessions: 0,
            trash: 0,
        });
        entry.sessions += 1;
        if s.deleted {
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
    // 扫描失败要如实报错：之前 `unwrap_or_default()` 会把错误吞成「空间全部 0 条会话」。
    let dir_stats = scan_platform_dirs(platform_id)?;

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

    // 未绑定到任何活跃空间的目录 → 自动分组（只读，不落盘）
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
    let clean = clean_folders(folders);
    let mut store = load_store();
    let ts = now_ms();
    // 用随机 id：之前 `sp-{ts}-{平台数}` 在同一毫秒 / 删过空间后会撞号（编辑时改到别人的空间）。
    let id = format!("sp-{ts}-{}", uuid::Uuid::new_v4().simple());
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
            cascaded_sessions: Vec::new(),
            created_at: ts,
            updated_at: ts,
        });
    save_store(&store)?;
    build_view(platform_id)
}

/// 清洗目录列表：去空白、丢空项，并按 `norm_dir` 去重（`E:\X` 与 `e:/x/` 视为同一个目录，
/// 否则重复绑定会让会话数被算两遍）。
fn clean_folders(folders: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for f in folders {
        let f = f.trim().to_string();
        if f.is_empty() {
            continue;
        }
        let key = norm_dir(&f);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        out.push(f);
    }
    out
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
            sp.folders = clean_folders(f);
        }
        if let Some(p) = pinned {
            sp.pinned = p;
        }
        sp.updated_at = now_ms();
    }
    save_store(&store)?;
    build_view(platform_id)
}

// ---------------------------------------------------------------------------
// 空间级会话 CRUD：空间删除 / 恢复 / 彻底删除统一作用于「归属会话」
// ---------------------------------------------------------------------------

/// 一次级联操作的结果：(实际影响的会话数, 失败明细)。
type CascadeResult = (usize, Vec<String>);

/// 会话模块删除 / 恢复接口的返回统计：`changed` 为成功数，`failed` / `warnings` 为问题明细。
fn changed_and_failed(payload: &Value) -> CascadeResult {
    let changed = payload
        .get("changed")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let mut failed: Vec<String> = payload
        .get("failed")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    if let Some(warnings) = payload.get("warnings").and_then(Value::as_array) {
        failed.extend(warnings.iter().filter_map(Value::as_str).map(String::from));
    }
    (changed, failed)
}

/// 对一批会话执行删除（`hard = false` 移入回收站，`hard = true` 彻底删除且先备份）。
/// 批量调用失败时逐条重试，隔离坏会话，避免一条出错拖累整批。
fn delete_sessions(platform_id: &str, ids: &[String], hard: bool) -> CascadeResult {
    if ids.is_empty() {
        return (0, Vec::new());
    }
    if agent_sessions::is_agent_tool(platform_id) {
        return match agent_sessions::delete(ids, hard) {
            Ok(v) => changed_and_failed(&v),
            Err(e) => (0, vec![e]),
        };
    }
    let source = tool_source_of(platform_id);
    match tool_sessions::delete(&source, ids, hard) {
        Ok(v) => changed_and_failed(&v),
        Err(_) => {
            let mut total = 0usize;
            let mut failed: Vec<String> = Vec::new();
            for id in ids {
                match tool_sessions::delete(&source, std::slice::from_ref(id), hard) {
                    Ok(v) => {
                        let (changed, mut issues) = changed_and_failed(&v);
                        total += changed;
                        failed.append(&mut issues);
                    }
                    Err(e) => failed.push(format!("{id}：{e}")),
                }
            }
            (total, failed)
        }
    }
}

/// 从回收站恢复一批会话；批量失败时逐条重试。
fn restore_sessions(platform_id: &str, ids: &[String]) -> CascadeResult {
    if ids.is_empty() {
        return (0, Vec::new());
    }
    if agent_sessions::is_agent_tool(platform_id) {
        return match agent_sessions::restore(ids) {
            Ok(v) => changed_and_failed(&v),
            Err(e) => (0, vec![e]),
        };
    }
    let source = tool_source_of(platform_id);
    match tool_sessions::restore(&source, ids) {
        Ok(v) => changed_and_failed(&v),
        Err(_) => {
            let mut total = 0usize;
            let mut failed: Vec<String> = Vec::new();
            for id in ids {
                match tool_sessions::restore(&source, std::slice::from_ref(id)) {
                    Ok(v) => {
                        let (changed, _) = changed_and_failed(&v);
                        total += changed;
                    }
                    Err(e) => failed.push(format!("{id}：{e}")),
                }
            }
            (total, failed)
        }
    }
}

/// 空间级 CRUD 依赖的三件事：扫会话、删会话、恢复会话。
/// 生产走平台会话模块；单元测试可注入内存桩，无需真实平台数据即可验证级联语义。
struct SessionOps<'a> {
    scan: Box<dyn Fn() -> Result<Vec<SpaceSession>, String> + 'a>,
    delete: Box<dyn Fn(&[String], bool) -> CascadeResult + 'a>,
    restore: Box<dyn Fn(&[String]) -> CascadeResult + 'a>,
}

fn real_session_ops(platform_id: &str) -> SessionOps<'_> {
    let scan_platform = platform_id.to_string();
    let delete_platform = platform_id.to_string();
    let restore_platform = platform_id.to_string();
    SessionOps {
        scan: Box::new(move || scan_platform_sessions(&scan_platform)),
        delete: Box::new(move |ids, hard| delete_sessions(&delete_platform, ids, hard)),
        restore: Box::new(move |ids| restore_sessions(&restore_platform, ids)),
    }
}

fn space_index(store: &Store, platform_id: &str, space_id: &str) -> Result<usize, String> {
    store
        .platforms
        .get(platform_id)
        .and_then(|list| list.iter().position(|s| s.id == space_id))
        .ok_or_else(|| "空间不存在".to_string())
}

/// 在内存 store 上执行空间的软删 / 恢复（级联归属会话），不改磁盘。
///
/// - 软删：把空间目录下的活跃会话逐条移入回收站，实际移入的会话记入 `cascaded_sessions`，
///   再标记空间 `deleted_at`；已在回收站的空间幂等返回。
/// - 恢复：清掉空间 `deleted_at`，只恢复 `cascaded_sessions` 中仍处于回收站的会话，
///   恢复不掉的保留在清单里，下次恢复空间还能再试。
fn run_delete(
    store: &mut Store,
    platform_id: &str,
    space_id: &str,
    restore: bool,
    ops: &SessionOps<'_>,
) -> Result<CascadeResult, String> {
    let idx = space_index(store, platform_id, space_id)?;
    if restore {
        let ids = std::mem::take(
            &mut store
                .platforms
                .get_mut(platform_id)
                .ok_or_else(|| "空间不存在".to_string())?[idx]
                .cascaded_sessions,
        );
        {
            let sp = &mut store.platforms.get_mut(platform_id).unwrap()[idx];
            sp.deleted_at = None;
            sp.updated_at = now_ms();
        }
        if ids.is_empty() {
            return Ok((0, Vec::new()));
        }
        let (changed, op_failed) = (ops.restore)(&ids);
        // 以平台当前状态为准核对：仍处于回收站的才算未恢复
        let deleted_now: HashSet<String> = (ops.scan)()?
            .into_iter()
            .filter(|s| s.deleted)
            .map(|s| s.id)
            .collect();
        let remaining: Vec<String> = ids
            .iter()
            .filter(|id| deleted_now.contains(*id))
            .cloned()
            .collect();
        let failed = if remaining.is_empty() {
            Vec::new()
        } else {
            let mut filtered: Vec<String> = op_failed
                .into_iter()
                .filter(|msg| remaining.iter().any(|id| msg.contains(id.as_str())))
                .collect();
            if filtered.is_empty() {
                filtered.push(format!("仍有 {} 条会话未能从回收站恢复", remaining.len()));
            }
            filtered
        };
        let sp = &mut store.platforms.get_mut(platform_id).unwrap()[idx];
        sp.cascaded_sessions = remaining;
        return Ok((changed, failed));
    }

    let (already_deleted, folders, existing_cascaded) = {
        let sp = &store.platforms[platform_id][idx];
        (
            sp.deleted_at.is_some(),
            sp.folders.clone(),
            sp.cascaded_sessions.clone(),
        )
    };
    if already_deleted {
        return Ok((0, Vec::new()));
    }
    let targets: Vec<String> = filter_space_members(&(ops.scan)()?, &folders, false)
        .into_iter()
        .map(|s| s.id)
        .collect();
    if targets.is_empty() {
        let sp = &mut store.platforms.get_mut(platform_id).unwrap()[idx];
        sp.deleted_at = Some(now_ms());
        sp.updated_at = now_ms();
        return Ok((0, Vec::new()));
    }
    let (_changed, op_failed) = (ops.delete)(&targets, false);
    let deleted_now: HashSet<String> = (ops.scan)()?
        .into_iter()
        .filter(|s| s.deleted)
        .map(|s| s.id)
        .collect();
    let mut cascaded = existing_cascaded;
    for id in &targets {
        if deleted_now.contains(id) && !cascaded.contains(id) {
            cascaded.push(id.clone());
        }
    }
    let affected = targets.iter().filter(|id| deleted_now.contains(*id)).count();
    let mut failed = op_failed;
    for id in &targets {
        if !deleted_now.contains(id) && !failed.iter().any(|msg| msg.contains(id.as_str())) {
            failed.push(format!("{id}：未能移入回收站"));
        }
    }
    let sp = &mut store.platforms.get_mut(platform_id).unwrap()[idx];
    sp.cascaded_sessions = cascaded;
    sp.deleted_at = Some(now_ms());
    sp.updated_at = now_ms();
    Ok((affected, failed))
}

/// 在内存 store 上彻底删除空间：先彻底删除其目录下的全部归属会话（正常 + 回收站），
/// 全部处理干净后才移除空间定义；仍有残留会话时保留空间定义以便重试。
/// 返回 `((影响会话数, 失败明细), 是否已移除空间定义)`。
fn run_purge(
    store: &mut Store,
    platform_id: &str,
    space_id: &str,
    ops: &SessionOps<'_>,
) -> Result<(CascadeResult, bool), String> {
    let idx = space_index(store, platform_id, space_id)?;
    let folders = store.platforms[platform_id][idx].folders.clone();
    let members: Vec<String> = filter_space_members(&(ops.scan)()?, &folders, true)
        .into_iter()
        .map(|s| s.id)
        .collect();
    let (changed, mut failed) = if members.is_empty() {
        (0, Vec::new())
    } else {
        (ops.delete)(&members, true)
    };
    if !failed.is_empty() || changed < members.len() {
        // 重扫核对：逐条重试后成功删掉的会话不再算失败；仍存在的会话才算残留。
        let still: HashSet<String> = (ops.scan)()?.into_iter().map(|s| s.id).collect();
        let residual: Vec<&String> = members.iter().filter(|id| still.contains(*id)).collect();
        if !residual.is_empty() {
            failed.retain(|msg| residual.iter().any(|id| msg.contains(id.as_str())));
            if failed.is_empty() {
                failed.push(format!("仍有 {} 条会话未能彻底删除", residual.len()));
            }
            return Ok(((changed, failed), false));
        }
    }
    let list = store
        .platforms
        .get_mut(platform_id)
        .ok_or_else(|| "空间不存在".to_string())?;
    if idx >= list.len() || list[idx].id != space_id {
        return Err("空间不存在".to_string());
    }
    list.remove(idx);
    Ok(((changed, Vec::new()), true))
}

/// 把级联操作结果附加到空间列表视图上（`cascade` 字段，供前端提示与告警）。
/// `backup` 为操作前备份文件路径（彻底删除空间时总是先备份空间状态文件）。
fn with_cascade(
    mut view: Value,
    action: &str,
    sessions: usize,
    failed: Vec<String>,
    backup: Option<String>,
) -> Value {
    if let Some(obj) = view.as_object_mut() {
        obj.insert(
            "cascade".to_string(),
            json!({
                "action": action,
                "sessions": sessions,
                "failed": failed,
                "backup": backup,
            }),
        );
    }
    view
}

/// 删除空间（`restore = false`，移入回收站）或恢复空间（`restore = true`）。
/// 与 WorkBuddy 的空间约定一致，但工具平台的归属完全由目录决定，因此级联落到会话本身：
/// 删除空间会把它目录下的活跃会话一并移入回收站，恢复空间时一并恢复。
pub fn delete(platform_id: &str, space_id: &str, restore: bool) -> Result<Value, String> {
    let mut store = load_store();
    let ops = real_session_ops(platform_id);
    let (affected, failed) = run_delete(&mut store, platform_id, space_id, restore, &ops)?;
    save_store(&store)?;
    let view = build_view(platform_id)?;
    Ok(with_cascade(
        view,
        if restore { "restore" } else { "delete" },
        affected,
        failed,
        None,
    ))
}

/// 彻底删除空间：先备份空间状态文件，再彻底删除空间下全部归属会话（各会话模块内部会先
/// 备份平台原始数据），全部成功后移除空间定义。
pub fn purge(platform_id: &str, space_id: &str) -> Result<Value, String> {
    let mut store = load_store();
    let backup = backup_store();
    let ops = real_session_ops(platform_id);
    let ((affected, failed), removed) = run_purge(&mut store, platform_id, space_id, &ops)?;
    if removed {
        save_store(&store)?;
    }
    let view = build_view(platform_id)?;
    Ok(with_cascade(view, "purge", affected, failed, backup))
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
/// 冗余空间的会话按目录归属自动归入保留空间（不改写会话数据），返回值里的
/// `movedSessions` 统计因此改归到保留空间的会话数。
pub fn merge_duplicates(platform_id: &str) -> Result<Value, String> {
    let mut store = load_store();
    let backup = backup_store();
    let sessions = scan_platform_sessions(platform_id).unwrap_or_default();
    let Some(list) = store.platforms.get_mut(platform_id) else {
        return Ok(json!({
            "ok": true, "mergedGroups": 0, "mergedSpaces": 0, "movedSessions": 0, "backup": backup
        }));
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
    let mut moved_sessions: HashSet<String> = HashSet::new();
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
        let keep_dirs: HashSet<String> = list[keep]
            .folders
            .iter()
            .map(|f| norm_dir(f))
            .filter(|f| !f.is_empty())
            .collect();

        let mut merged_folders: Vec<String> = list[keep].folders.clone();
        for &i in order.iter().skip(1) {
            // 冗余空间独有的目录下的会话会因目录并入保留空间而自动改归保留空间
            for s in filter_space_members(&sessions, &list[i].folders, true) {
                if !keep_dirs.contains(&s.dir) {
                    moved_sessions.insert(s.id);
                }
            }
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
        "movedSessions": moved_sessions.len(),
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
    fn clean_folders_dedupes_equivalent_dirs() {
        let got = clean_folders(vec![
            " /home/u/proj/ ".to_string(),
            "/home/u/proj".to_string(),
            "".to_string(),
            "/home/u/other".to_string(),
        ]);
        assert_eq!(got, vec!["/home/u/proj/", "/home/u/other"]);
        #[cfg(windows)]
        {
            // 同一目录的不同写法（大小写 / 分隔符 / 尾部斜杠）只保留一条，避免会话数被算两遍。
            let got = clean_folders(vec!["E:/Project/X/".to_string(), "e:\\project\\x".to_string()]);
            assert_eq!(got, vec!["E:/Project/X/"]);
        }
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

    // -----------------------------------------------------------------------
    // 空间级 CRUD 级联约定（docs/SPACE_CRUD.md）的内存桩测试
    // -----------------------------------------------------------------------

    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct FakeCalls {
        deletes: Vec<(Vec<String>, bool)>,
        restores: Vec<Vec<String>>,
    }

    /// 模拟平台会话模块：内存里的会话表 + 记录调用 + 可指定失败项。
    struct FakeSessions {
        state: Rc<RefCell<Vec<SpaceSession>>>,
        calls: Rc<RefCell<FakeCalls>>,
        fail_delete: Rc<RefCell<HashSet<String>>>,
        fail_restore: Rc<RefCell<HashSet<String>>>,
    }

    impl FakeSessions {
        fn new(sessions: Vec<SpaceSession>) -> Self {
            Self {
                state: Rc::new(RefCell::new(sessions)),
                calls: Rc::new(RefCell::new(FakeCalls::default())),
                fail_delete: Rc::new(RefCell::new(HashSet::new())),
                fail_restore: Rc::new(RefCell::new(HashSet::new())),
            }
        }

        fn ops(&self) -> SessionOps<'static> {
            let scan_state = self.state.clone();
            let del_state = self.state.clone();
            let res_state = self.state.clone();
            let del_calls = self.calls.clone();
            let res_calls = self.calls.clone();
            let fail_delete = self.fail_delete.clone();
            let fail_restore = self.fail_restore.clone();
            SessionOps {
                scan: Box::new(move || Ok(scan_state.borrow().clone())),
                delete: Box::new(move |ids, hard| {
                    del_calls.borrow_mut().deletes.push((ids.to_vec(), hard));
                    let mut changed = 0usize;
                    let mut failed: Vec<String> = Vec::new();
                    let mut st = del_state.borrow_mut();
                    for id in ids {
                        if fail_delete.borrow().contains(id) {
                            failed.push(format!("{id}：模拟删除失败"));
                            continue;
                        }
                        let hit = st.iter().position(|s| &s.id == id && (hard || !s.deleted));
                        if let Some(pos) = hit {
                            if hard {
                                st.remove(pos);
                            } else {
                                st[pos].deleted = true;
                            }
                            changed += 1;
                        }
                    }
                    (changed, failed)
                }),
                restore: Box::new(move |ids| {
                    res_calls.borrow_mut().restores.push(ids.to_vec());
                    let mut changed = 0usize;
                    let mut failed: Vec<String> = Vec::new();
                    let mut st = res_state.borrow_mut();
                    for id in ids {
                        if fail_restore.borrow().contains(id) {
                            failed.push(format!("{id}：模拟恢复失败"));
                            continue;
                        }
                        if let Some(s) = st.iter_mut().find(|s| &s.id == id && s.deleted) {
                            s.deleted = false;
                            changed += 1;
                        }
                    }
                    (changed, failed)
                }),
            }
        }

        fn snapshot(&self) -> Vec<(String, bool)> {
            self.state
                .borrow()
                .iter()
                .map(|s| (s.id.clone(), s.deleted))
                .collect()
        }
    }

    fn ss(id: &str, dir: &str, deleted: bool) -> SpaceSession {
        SpaceSession {
            id: id.to_string(),
            raw_dir: dir.to_string(),
            dir: norm_dir(dir),
            deleted,
        }
    }

    fn sp(id: &str, name: &str, folders: &[&str]) -> Space {
        Space {
            id: id.to_string(),
            name: name.to_string(),
            folders: folders.iter().map(|f| f.to_string()).collect(),
            pinned: false,
            sort_order: None,
            deleted_at: None,
            cascaded_sessions: Vec::new(),
            created_at: 1_000,
            updated_at: 1_000,
        }
    }

    fn store_of(platform: &str, spaces: Vec<Space>) -> Store {
        let mut store = Store::default();
        store.platforms.insert(platform.to_string(), spaces);
        store
    }

    #[test]
    fn cascade_soft_delete_moves_active_members_to_trash() {
        let fake = FakeSessions::new(vec![
            ss("a1", "/w/a", false),
            ss("a2", "/w/a", false),
            ss("a3", "/w/b", false),
            ss("a4", "/w/a", true),
        ]);
        let mut store = store_of("p", vec![sp("s1", "空间A", &["/w/a"])]);
        let ops = fake.ops();

        let (affected, failed) = run_delete(&mut store, "p", "s1", false, &ops).unwrap();
        assert_eq!(affected, 2);
        assert!(failed.is_empty());

        let space = &store.platforms["p"][0];
        assert!(space.deleted_at.is_some());
        // 只记录本次真正被连带移入回收站的活跃会话，原先已在回收站的 a4 不算。
        assert_eq!(space.cascaded_sessions, vec!["a1", "a2"]);
        // 空间外目录的 a3 不受影响。
        assert_eq!(
            fake.snapshot(),
            vec![
                ("a1".to_string(), true),
                ("a2".to_string(), true),
                ("a3".to_string(), false),
                ("a4".to_string(), true),
            ]
        );
        assert_eq!(
            fake.calls.borrow().deletes,
            vec![(vec!["a1".to_string(), "a2".to_string()], false)]
        );
    }

    #[test]
    fn cascade_soft_delete_is_idempotent_and_empty_space_is_noop() {
        let fake = FakeSessions::new(vec![ss("a1", "/w/a", false)]);
        let mut store = store_of(
            "p",
            vec![sp("s1", "空间A", &["/w/a"]), sp("s2", "空空间", &[])],
        );
        let ops = fake.ops();

        assert_eq!(run_delete(&mut store, "p", "s1", false, &ops).unwrap(), (1, vec![]));
        // 二次删除幂等：不再调用会话删除，也不重复记 cascaded_sessions。
        let (affected, failed) = run_delete(&mut store, "p", "s1", false, &ops).unwrap();
        assert_eq!((affected, failed.len()), (0, 0));
        assert_eq!(store.platforms["p"][0].cascaded_sessions, vec!["a1"]);
        assert_eq!(fake.calls.borrow().deletes.len(), 1);

        // 没有目录的空间不级联任何会话，但空间照常软删。
        let (affected, failed) = run_delete(&mut store, "p", "s2", false, &ops).unwrap();
        assert_eq!((affected, failed.len()), (0, 0));
        assert!(store.platforms["p"][1].deleted_at.is_some());
        assert!(store.platforms["p"][1].cascaded_sessions.is_empty());
        assert_eq!(fake.calls.borrow().deletes.len(), 1);

        // 不存在的空间报错。
        assert_eq!(
            run_delete(&mut store, "p", "nope", false, &ops).unwrap_err(),
            "空间不存在"
        );
    }

    #[test]
    fn cascade_restore_only_restores_cascaded_sessions() {
        let fake = FakeSessions::new(vec![
            ss("a1", "/w/a", false),
            ss("a2", "/w/a", false),
            // a4 在删空间之前就已经被单独删掉，不应被空间恢复复活。
            ss("a4", "/w/a", true),
        ]);
        let mut store = store_of("p", vec![sp("s1", "空间A", &["/w/a"])]);
        let ops = fake.ops();

        run_delete(&mut store, "p", "s1", false, &ops).unwrap();
        let (affected, failed) = run_delete(&mut store, "p", "s1", true, &ops).unwrap();
        assert_eq!(affected, 2);
        assert!(failed.is_empty());
        let space = &store.platforms["p"][0];
        assert!(space.deleted_at.is_none());
        assert!(space.cascaded_sessions.is_empty());
        assert_eq!(
            fake.snapshot(),
            vec![
                ("a1".to_string(), false),
                ("a2".to_string(), false),
                ("a4".to_string(), true),
            ]
        );
        // 恢复只针对 cascaded_sessions 这一批。
        assert_eq!(
            fake.calls.borrow().restores,
            vec![vec!["a1".to_string(), "a2".to_string()]]
        );
    }

    #[test]
    fn cascade_restore_keeps_failed_sessions_for_retry() {
        let fake = FakeSessions::new(vec![ss("a1", "/w/a", false), ss("a2", "/w/a", false)]);
        let mut store = store_of("p", vec![sp("s1", "空间A", &["/w/a"])]);
        let ops = fake.ops();
        run_delete(&mut store, "p", "s1", false, &ops).unwrap();

        fake.fail_restore.borrow_mut().insert("a2".to_string());
        let (affected, failed) = run_delete(&mut store, "p", "s1", true, &ops).unwrap();
        assert_eq!(affected, 1);
        assert_eq!(failed.len(), 1);
        assert!(failed[0].contains("a2"));
        let space = &store.platforms["p"][0];
        // 空间已恢复，但没恢复成功的会话仍留在清单里，便于再次恢复空间时重试。
        assert!(space.deleted_at.is_none());
        assert_eq!(space.cascaded_sessions, vec!["a2"]);

        fake.fail_restore.borrow_mut().clear();
        let (affected, failed) = run_delete(&mut store, "p", "s1", true, &ops).unwrap();
        assert_eq!(affected, 1);
        assert!(failed.is_empty());
        let space = &store.platforms["p"][0];
        assert!(space.cascaded_sessions.is_empty());
        assert!(fake.snapshot().iter().all(|(_, deleted)| !deleted));
    }

    #[test]
    fn cascade_purge_keeps_space_until_all_sessions_are_gone() {
        let fake = FakeSessions::new(vec![
            ss("a1", "/w/a", false),
            ss("a4", "/w/a", true),
            ss("b1", "/w/b", false),
        ]);
        let mut store = store_of("p", vec![sp("s1", "空间A", &["/w/a"])]);
        let ops = fake.ops();
        fake.fail_delete.borrow_mut().insert("a4".to_string());

        let ((affected, failed), removed) = run_purge(&mut store, "p", "s1", &ops).unwrap();
        assert!(!removed);
        assert_eq!(affected, 1);
        assert_eq!(failed.len(), 1);
        assert!(failed[0].contains("a4"));
        // 有残留会话时保留空间定义，方便重试。
        assert_eq!(store.platforms["p"].len(), 1);
        assert_eq!(store.platforms["p"][0].id, "s1");
        // 彻底删除同时覆盖活跃与回收站会话，且硬删先由会话模块备份。
        assert_eq!(
            fake.calls.borrow().deletes[0],
            (vec!["a1".to_string(), "a4".to_string()], true)
        );
        assert_eq!(
            fake.snapshot(),
            vec![("a4".to_string(), true), ("b1".to_string(), false)]
        );

        // 修掉坏会话后重试：剩余会话删干净，空间定义才被移除；空间外的 b1 不受影响。
        fake.fail_delete.borrow_mut().clear();
        let ((affected, failed), removed) = run_purge(&mut store, "p", "s1", &ops).unwrap();
        assert!(removed);
        assert_eq!(affected, 1);
        assert!(failed.is_empty());
        assert!(store.platforms["p"].is_empty());
        assert_eq!(fake.snapshot(), vec![("b1".to_string(), false)]);
    }

    #[test]
    fn filter_space_members_uses_exact_normalized_match() {
        let sessions = vec![
            ss("a1", "/w/a", false),
            ss("a2", "/w/a", true),
            ss("b1", "/w/b", false),
        ];
        // 目录写法带空格 / 尾部斜杠也应命中同一空间（归一化后精确匹配）。
        let a_dirs = vec![" /w/a/ ".to_string()];
        let active: Vec<String> = filter_space_members(&sessions, &a_dirs, false)
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(active, vec!["a1"]);
        let all: Vec<String> = filter_space_members(&sessions, &a_dirs, true)
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(all, vec!["a1", "a2"]);
        // 前缀不算归属：/w 不包含 /w/a。
        assert!(filter_space_members(&sessions, &["/w".to_string()], true).is_empty());
        // 空目录集合没有归属会话。
        assert!(filter_space_members(&sessions, &[], true).is_empty());
    }

    #[test]
    fn changed_and_failed_reads_session_module_payloads() {
        assert_eq!(changed_and_failed(&json!({ "ok": true, "changed": 2 })), (2, vec![]));
        assert_eq!(
            changed_and_failed(&json!({
                "changed": 1,
                "failed": ["a"],
                "warnings": ["b"],
            })),
            (1, vec!["a".to_string(), "b".to_string()])
        );
        assert_eq!(changed_and_failed(&json!({})), (0, vec![]));
    }

    #[test]
    fn with_cascade_attaches_payload_to_view() {
        let view = json!({ "platformId": "p", "spaces": [] });
        let out = with_cascade(view, "delete", 3, vec!["x".into()], None);
        assert_eq!(out["cascade"]["action"], "delete");
        assert_eq!(out["cascade"]["sessions"], 3);
        assert_eq!(out["cascade"]["failed"][0], "x");
        assert!(out["cascade"]["backup"].is_null());
        let out = with_cascade(json!({}), "purge", 0, vec![], Some("b.json".into()));
        assert_eq!(out["cascade"]["backup"], "b.json");
    }
}
