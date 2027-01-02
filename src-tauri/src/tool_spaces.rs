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
//! - 未绑定到任何活跃空间的会话目录会自动登记成一个真实空间（名称取目录名，持久化到
//!   `tool-spaces.json`），与手动新建的空间完全同权：可编辑 / 置顶 / 删除 / 恢复，
//!   也会出现在「会话管理 → 编辑会话 → 所属空间」的下拉里——用户看到的空间模型与
//!   WorkBuddy 一致（没有只读的「自动」分组）；
//! - 同名且目录重叠 / 绑定同一目录的空间可合并；软删除可恢复，彻底删除前先备份。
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
//! - 编辑空间目录（改名以外的 `folders` 变化）：把因移除旧目录而失去归属的活跃会话
//!   逐条迁移到新目录（真正写回各平台原始会话存储，改写前各会话模块自动备份），
//!   全部成功才落盘空间定义；因此「改了空间目录，整个空间和空间下的会话一起变」。
//!   这样旧目录不会残留会话、也不会被再次自动登记成幽灵 / 重复空间。
//!
//! 归属判定与展示口径一致：会话工作目录（tool 平台 `workspace` / agent 平台
//! `projectDir`）经 [`norm_dir`] 归一后与空间 `folders` 精确匹配。
//!
//! 持久化到 `~/.nexum/tool-spaces.json`，结构为 `{ version, platforms: { <platformId>: [Space...] } }`。
//! 空间定义本身由 Nexum 维护；级联的会话增删改走各平台自己的会话模块，真正写入平台原始数据。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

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

/// 串行化 `tool-spaces.json` 的读-改-写，避免前端并发触发 `tool_spaces_list` /
/// `tool_space_update` 时各自读到旧 store、重复自动登记出同名同目录的空间。
static STORE_LOCK: Mutex<()> = Mutex::new(());

fn lock_store() -> MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn load_store() -> Store {
    load_store_at(&state_file())
}

fn load_store_at(path: &Path) -> Store {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Store::default();
    };
    let mut store: Store = serde_json::from_str(&text).unwrap_or_default();
    if store.version == 0 {
        store.version = 1;
    }
    store
}

fn save_store(store: &Store) -> Result<(), String> {
    save_store_at(store, &state_file())
}

fn save_store_at(store: &Store, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建空间状态目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(store).map_err(|e| format!("序列化空间状态失败：{e}"))?;
    durable_write_str(path, &text).map_err(|e| format!("写入空间状态失败：{e}"))
}

/// 跨平台迁移用：读取指定空间状态文件中，某平台下包含该目录的活跃空间名。
/// 没有匹配的活跃空间时返回 `None`（调用方退回目录名）。
pub(crate) fn space_name_for_folder_at(
    store_path: &Path,
    platform_id: &str,
    folder: &str,
) -> Option<String> {
    let key = norm_dir(folder);
    if key.is_empty() {
        return None;
    }
    let _guard = lock_store();
    let store = load_store_at(store_path);
    store.platforms.get(platform_id).and_then(|list| {
        list.iter()
            .filter(|s| s.deleted_at.is_none())
            .find(|s| s.folders.iter().any(|f| norm_dir(f) == key))
            .map(|s| s.name.trim().to_string())
            .filter(|name| !name.is_empty())
    })
}

/// 跨平台迁移用：在目标平台确保一个包含 `folder` 的活跃空间，并返回空间 id。
///
/// - 已有活跃空间包含该目录 → 直接复用（保留目标平台原有的空间名）；
/// - 否则若存在同名活跃空间（来源空间含多个目录时）→ 把该目录并入同名空间，保持来源分组关系；
/// - 否则按 `name`（空则取目录名）新建空间并落盘。
pub(crate) fn ensure_space_for_folder_at(
    store_path: &Path,
    platform_id: &str,
    name: &str,
    folder: &str,
    ts: i64,
) -> Result<String, String> {
    let key = norm_dir(folder);
    if key.is_empty() {
        return Err("工作目录为空，无法归入空间".to_string());
    }
    let _guard = lock_store();
    let mut store = load_store_at(store_path);
    if let Some(existing) = store.platforms.get(platform_id).and_then(|list| {
        list.iter()
            .find(|s| s.deleted_at.is_none() && s.folders.iter().any(|f| norm_dir(f) == key))
    }) {
        return Ok(existing.id.clone());
    }
    let base = {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            last_segment(folder)
        } else {
            trimmed.to_string()
        }
    };
    let list = store.platforms.entry(platform_id.to_string()).or_default();
    let lower = base.to_lowercase();
    let merged = list
        .iter_mut()
        .find(|s| s.deleted_at.is_none() && s.name.trim().to_lowercase() == lower);
    let id = if let Some(same) = merged {
        if !same.folders.iter().any(|f| norm_dir(f) == key) {
            same.folders.push(folder.to_string());
            same.updated_at = ts;
        }
        same.id.clone()
    } else {
        let id = format!("sp-{ts}-{}", uuid::Uuid::new_v4().simple());
        list.push(Space {
            id: id.clone(),
            name: base,
            folders: vec![folder.to_string()],
            pinned: false,
            sort_order: None,
            deleted_at: None,
            cascaded_sessions: Vec::new(),
            created_at: ts,
            updated_at: ts,
        });
        id
    };
    save_store_at(&store, store_path)?;
    Ok(id)
}

// ---------------------------------------------------------------------------
// 目录归一化与「会话目录 → 空间」映射
// ---------------------------------------------------------------------------

/// 归一化目录：去除首尾空白与结尾分隔符，统一分隔符并转小写以便大小写不敏感比较。
/// 与前端 `folderKey`（`src/lib/platformManifest.ts`）保持**跨平台完全一致**：
/// 同一目录在不同会话里可能写作 `e:\project\X` 与 `e:/project/X`，若不统一口径，
/// 不仅会拆成两个空间，还会让前后端对「是否改了目录」的判断撕裂（macOS / Linux 构建尤甚）。
pub(crate) fn norm_dir(dir: &str) -> String {
    let mut s = dir.trim().replace('/', "\\");
    while s.len() > 1 && s.ends_with('\\') {
        s.pop();
    }
    s.to_lowercase()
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
    crate::platforms::registry::session_source_of(platform_id)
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

/// 读取某平台的会话列表，返回目录 → 活跃会话数 / 回收站会话数 的聚合。
/// 只有**活跃会话**所在目录会被自动登记为空间：仅剩回收站会话的旧目录不应复活成幽灵空间。
fn scan_platform_dirs(platform_id: &str) -> Result<HashMap<String, DirStat>, String> {
    let mut map: HashMap<String, DirStat> = HashMap::new();
    for s in scan_platform_sessions(platform_id)? {
        let entry = map.entry(s.dir).or_insert_with(|| DirStat {
            path: s.raw_dir.clone(),
            label: last_segment(&s.raw_dir),
            sessions: 0,
            trash: 0,
        });
        // 同一目录在不同会话里可能有大小写 / 分隔符差异，固定取字典序最小的展示路径，
        // 保证多次读取时自动登记出的空间名称 / 目录写法稳定。
        if s.raw_dir < entry.path {
            entry.path = s.raw_dir.clone();
            entry.label = last_segment(&entry.path);
        }
        if s.deleted {
            entry.trash += 1;
        } else {
            entry.sessions += 1;
        }
    }
    // 只保留至少有一条活跃会话的目录（纯回收站目录不参与空间登记 / 会话数统计）。
    map.retain(|_, stat| stat.sessions > 0);
    Ok(map)
}

struct DirStat {
    /// 原始目录路径（展示用）。
    path: String,
    label: String,
    sessions: usize,
    trash: usize,
}

/// 把「未归属任何空间」的会话目录登记为真实空间（落盘前先在内存 store 上追加）。
///
/// - 已归属任何空间（**含回收站里的空间**，避免删掉空间后同一目录被重新登记）的目录不重复登记；
/// - 新空间以目录名命名、只绑定该目录，与手动新建的空间完全同权（可编辑 / 置顶 / 删除 / 恢复）；
/// - 返回 `true` 表示 store 有新增项，调用方需要 `save_store` 落盘。
fn adopt_orphan_spaces(
    store: &mut Store,
    platform_id: &str,
    dir_stats: &HashMap<String, DirStat>,
    ts: i64,
) -> bool {
    let claimed: HashSet<String> = store
        .platforms
        .get(platform_id)
        .map(|list| {
            list.iter()
                .flat_map(|s| s.folders.iter().map(|f| norm_dir(f)))
                .filter(|k| !k.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut orphans: Vec<(&String, &DirStat)> = dir_stats
        .iter()
        .filter(|(norm, stat)| !norm.is_empty() && stat.sessions > 0 && !claimed.contains(*norm))
        .collect();
    if orphans.is_empty() {
        return false;
    }
    // 会话多的目录排前面，保证首次登记后的列表顺序稳定、可预期。
    orphans.sort_by(|a, b| b.1.sessions.cmp(&a.1.sessions).then_with(|| a.0.cmp(b.0)));
    let list = store.platforms.entry(platform_id.to_string()).or_default();
    for (_norm, stat) in orphans {
        let label = stat.label.trim();
        let name = if label.is_empty() { last_segment(&stat.path) } else { label.to_string() };
        list.push(Space {
            id: format!("sp-{ts}-{}", uuid::Uuid::new_v4().simple()),
            name,
            folders: vec![stat.path.clone()],
            pinned: false,
            sort_order: None,
            deleted_at: None,
            cascaded_sessions: Vec::new(),
            created_at: ts,
            updated_at: ts,
        });
    }
    true
}

/// 渲染平台空间列表视图（不含落盘；自动登记由 [`build_view`] 完成）。
fn render_view(platform_id: &str, store: &Store, dir_stats: &HashMap<String, DirStat>) -> Value {
    let spaces = store.platforms.get(platform_id).cloned().unwrap_or_default();

    // 所有空间都是持久化的真实空间：按目录聚合会话数（自动登记的目录空间与手动空间同构）。
    let mut items: Vec<Value> = Vec::new();
    for sp in &spaces {
        let deleted = sp.deleted_at.is_some();
        let mut session_total = 0usize;
        let mut folder_views: Vec<Value> = Vec::new();
        for (orig, norm) in sp.folders.iter().zip(sp.folders.iter().map(|f| norm_dir(f))) {
            if norm.is_empty() {
                continue;
            }
            let stat = dir_stats.get(&norm);
            // 回收站空间不得显示当前活跃目录的会话数：那些会话实际归属重叠的活跃空间，
            // 否则界面会误以为「删这个回收站空间会删掉 5 条活跃会话」。
            let count = if deleted {
                0
            } else {
                stat.map(|d| d.sessions).unwrap_or(0)
            };
            session_total += count;
            folder_views.push(json!({
                "path": orig,
                "label": stat.map(|s| s.label.clone()).unwrap_or_else(|| last_segment(orig)),
                "sessions": count,
                "exists": stat.is_some(),
            }));
        }
        if deleted {
            // 回收站空间只展示软删时连带移入回收站的会话数。
            session_total = sp.cascaded_sessions.len();
        }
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

    let active_count = items.iter().filter(|i| i["active"] == true).count();
    let deleted_count = items.iter().filter(|i| i["deleted"] == true).count();
    let manual_count = items.len();
    let total_sessions: usize = dir_stats.values().map(|d| d.sessions).sum();

    json!({
        "platformId": platform_id,
        "spaces": items,
        "totals": {
            "spaces": manual_count,
            "active": active_count,
            "deleted": deleted_count,
            // 兼容旧字段：现在没有只读的自动分组，未归属目录已登记为真实空间。
            "auto": 0,
            "manual": manual_count,
            "sessions": total_sessions,
        },
    })
}

/// 把平台下的空间列表与实时目录聚合成前端可用的视图（调用方需持有 [`STORE_LOCK`]）。
///
/// 读取时若发现还没归属任何活跃空间的会话目录，先自动登记为真实空间并落盘（幂等，只在有新目录时写）。
fn build_view_locked(platform_id: &str) -> Result<Value, String> {
    let mut store = load_store();
    // 扫描失败要如实报错：之前 `unwrap_or_default()` 会把错误吞成「空间全部 0 条会话」。
    let dir_stats = scan_platform_dirs(platform_id)?;
    if adopt_orphan_spaces(&mut store, platform_id, &dir_stats, now_ms()) {
        save_store(&store)?;
    }
    Ok(render_view(platform_id, &store, &dir_stats))
}

// ---------------------------------------------------------------------------
// 公开命令实现（全部在 STORE_LOCK 内串行化，避免并发重复登记）
// ---------------------------------------------------------------------------

pub fn list(platform_id: &str) -> Result<Value, String> {
    let _guard = lock_store();
    build_view_locked(platform_id)
}

pub fn create(platform_id: &str, name: &str, folders: Vec<String>) -> Result<Value, String> {
    let _guard = lock_store();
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
    build_view_locked(platform_id)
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

/// 在内存 store 上执行空间编辑，并把因目录变化而失去归属的活跃会话迁移到新目录。
///
/// - 新旧 `folders` 按 [`norm_dir`] 归一后集合相同：只改名称 / 置顶，不动会话；
/// - 目录变化：原本属于旧目录、但不属于新目录的活跃会话逐条写回新目录
///   （目标取新目录中第一个新增目录，否则取第一个目录）；
/// - 新目录为空且仍有归属会话：报错并保持空间原状，避免会话悬空；
/// - 任意一条会话迁移失败：回滚本次已成功迁移的会话到原目录，整个空间改动不落盘，
///   返回失败 / 回滚明细供前端提示后重试（回滚也失败时如实列出，不留半迁移状态）。
///
/// 返回本次实际迁移的会话数。
fn update_with_ops(
    store: &mut Store,
    platform_id: &str,
    space_id: &str,
    name: Option<String>,
    folders: Option<Vec<String>>,
    pinned: Option<bool>,
    ops: &SessionOps<'_>,
) -> Result<usize, String> {
    let idx = space_index(store, platform_id, space_id)?;
    let (old_folders, new_folders, new_name) = {
        let sp = &store.platforms[platform_id][idx];
        let new_name = match name {
            Some(n) => {
                let n = n.trim();
                if n.is_empty() {
                    return Err("空间名称不能为空".into());
                }
                n.to_string()
            }
            None => sp.name.clone(),
        };
        let new_folders = folders.map(clean_folders);
        (sp.folders.clone(), new_folders, new_name)
    };
    let old_keys: HashSet<String> = old_folders.iter().map(|f| norm_dir(f)).filter(|k| !k.is_empty()).collect();
    let new_keys: HashSet<String> = new_folders
        .as_ref()
        .map(|fs| fs.iter().map(|f| norm_dir(f)).filter(|k| !k.is_empty()).collect())
        .unwrap_or_else(|| old_keys.clone());
    let folders_changed = old_keys != new_keys;

    let mut migrated = 0usize;
    if folders_changed {
        let new_folders = new_folders.as_deref().unwrap_or(&[]);
        // 失去归属的活跃会话：原本在本空间旧目录下，且不在新目录集合内。
        let orphans: Vec<SpaceSession> = filter_space_members(&(ops.scan)()?, &old_folders, false)
            .into_iter()
            .filter(|s| !new_keys.contains(&s.dir))
            .collect();
        if !orphans.is_empty() {
            let target = new_folders
                .iter()
                .find(|f| !old_keys.contains(&norm_dir(f)))
                .or_else(|| new_folders.first())
                .ok_or_else(|| {
                    format!(
                        "空间移除目录后仍有 {} 条归属会话，请先指定至少一个新目录再保存",
                        orphans.len()
                    )
                })?;
            let mut failed: Vec<String> = Vec::new();
            let mut done: Vec<&SpaceSession> = Vec::new();
            for s in &orphans {
                if let Err(e) = (ops.migrate)(&s.id, target) {
                    failed.push(format!("{}：{e}", s.id));
                } else {
                    done.push(s);
                }
            }
            if !failed.is_empty() {
                // 部分成功时逐条写回原目录，避免空间定义仍是旧目录、会话却已落在新目录
                // 进而被自动登记成幽灵空间 / 重复空间。
                let mut rollback_failed: Vec<String> = Vec::new();
                for s in &done {
                    if let Err(e) = (ops.migrate)(&s.id, &s.raw_dir) {
                        rollback_failed.push(format!("{}：{e}", s.id));
                    }
                }
                let detail = failed.first().cloned().unwrap_or_default();
                return Err(if rollback_failed.is_empty() {
                    format!(
                        "{} 条会话迁移到「{target}」失败，空间目录未修改（已回滚 {} 条成功迁移的会话；{}）",
                        failed.len(),
                        done.len(),
                        detail
                    )
                } else {
                    format!(
                        "{} 条会话迁移失败，且 {} 条已迁移会话回滚失败（{}；{}）。空间目录未修改，请检查上述会话的工作目录后重试",
                        failed.len(),
                        rollback_failed.len(),
                        detail,
                        rollback_failed.first().cloned().unwrap_or_default()
                    )
                });
            }
            migrated = orphans.len();
        }
    }

    let sp = &mut store.platforms.get_mut(platform_id).ok_or_else(|| "空间不存在".to_string())?[idx];
    sp.name = new_name;
    if let Some(f) = new_folders {
        sp.folders = f;
    }
    if let Some(p) = pinned {
        sp.pinned = p;
    }
    sp.updated_at = now_ms();
    Ok(migrated)
}

pub fn update(
    platform_id: &str,
    space_id: &str,
    name: Option<String>,
    folders: Option<Vec<String>>,
    pinned: Option<bool>,
) -> Result<Value, String> {
    let _guard = lock_store();
    let mut store = load_store();
    let ops = real_session_ops(platform_id);
    let migrated = update_with_ops(&mut store, platform_id, space_id, name, folders, pinned, &ops)?;
    save_store(&store)?;
    let view = build_view_locked(platform_id)?;
    Ok(with_cascade(view, "update", migrated, Vec::new(), None))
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

/// 拆出 agent 平台会话的纯 sid。
///
/// `scan_platform_sessions` 输出的 agent 会话 id 是复合键 `tool|sid`（与 `delete` /
/// `restore` 的口径一致），而 `agent_sessions::set_workspace` 接收纯 sid；这里显式拆键并
/// 校验平台，避免把整串 `tool|sid` 当成 sid 导致所有 agent 平台迁移必然失败。
fn agent_sid_of<'a>(platform_id: &str, session_id: &'a str) -> Result<&'a str, String> {
    match session_id.split_once('|') {
        Some((tool, sid)) if tool == platform_id && !sid.trim().is_empty() => Ok(sid),
        Some((tool, _)) => Err(format!(
            "会话标识的平台不匹配：{session_id}（期望 {platform_id}，实际 {tool}）"
        )),
        None => Err(format!("无效的 agent 会话标识：{session_id}")),
    }
}

/// 把一条会话的工作目录真正写回平台原始存储（与「编辑会话 → 所属空间」同一条迁移链路）。
fn migrate_session(platform_id: &str, session_id: &str, workspace: &str) -> Result<Value, String> {
    if agent_sessions::is_agent_tool(platform_id) {
        let sid = agent_sid_of(platform_id, session_id)?;
        agent_sessions::set_workspace(platform_id, sid, workspace)
    } else {
        tool_sessions::migrate_workspace(&tool_source_of(platform_id), session_id, workspace)
    }
}

type DeleteOp<'a> = Box<dyn Fn(&[String], bool) -> CascadeResult + 'a>;
type RestoreOp<'a> = Box<dyn Fn(&[String]) -> CascadeResult + 'a>;
type MigrateOp<'a> = Box<dyn Fn(&str, &str) -> Result<Value, String> + 'a>;

/// 空间级 CRUD 依赖的四件事：扫会话、删会话、恢复会话、迁移会话工作目录。
/// 生产走平台会话模块；单元测试可注入内存桩，无需真实平台数据即可验证级联语义。
struct SessionOps<'a> {
    scan: Box<dyn Fn() -> Result<Vec<SpaceSession>, String> + 'a>,
    delete: DeleteOp<'a>,
    restore: RestoreOp<'a>,
    migrate: MigrateOp<'a>,
}

fn real_session_ops(platform_id: &str) -> SessionOps<'_> {
    let scan_platform = platform_id.to_string();
    let delete_platform = platform_id.to_string();
    let restore_platform = platform_id.to_string();
    let migrate_platform = platform_id.to_string();
    SessionOps {
        scan: Box::new(move || scan_platform_sessions(&scan_platform)),
        delete: Box::new(move |ids, hard| delete_sessions(&delete_platform, ids, hard)),
        restore: Box::new(move |ids| restore_sessions(&restore_platform, ids)),
        migrate: Box::new(move |id, target| migrate_session(&migrate_platform, id, target)),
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
///   全部删干净后才标记空间 `deleted_at`；有会话删不掉时保留空间定义以便重试；已在回收站的空间幂等返回。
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
        // 防止恢复出一个与现有活跃空间重复的空间（例如老数据里合并后遗留的冗余项、
        // 或用户软删 A 后又手动建了同目录 / 同名空间 B）。
        {
            let list = &store.platforms[platform_id];
            let sp = &list[idx];
            let target_keys: HashSet<String> = sp
                .folders
                .iter()
                .map(|f| norm_dir(f))
                .filter(|k| !k.is_empty())
                .collect();
            let target_name = sp.name.trim().to_lowercase();
            let conflicts: Vec<&str> = list
                .iter()
                .enumerate()
                .filter(|(i, other)| *i != idx && other.deleted_at.is_none())
                .filter(|(_, other)| {
                    let keys: HashSet<String> = other
                        .folders
                        .iter()
                        .map(|f| norm_dir(f))
                        .filter(|k| !k.is_empty())
                        .collect();
                    !keys.is_disjoint(&target_keys)
                        || (!target_name.is_empty() && other.name.trim().to_lowercase() == target_name)
                })
                .map(|(_, other)| other.name.as_str())
                .collect();
            if !conflicts.is_empty() {
                return Err(format!(
                    "空间「{}」的工作目录或名称已与活跃空间「{}」重复，不能恢复；请先合并或调整其中一个空间",
                    sp.name,
                    conflicts.join("、")
                ));
            }
        }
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
    let mut residual = 0usize;
    for id in &targets {
        if !deleted_now.contains(id) {
            residual += 1;
            if !failed.iter().any(|msg| msg.contains(id.as_str())) {
                failed.push(format!("{id}：未能移入回收站"));
            }
        }
    }
    let sp = &mut store.platforms.get_mut(platform_id).unwrap()[idx];
    sp.cascaded_sessions = cascaded;
    if residual > 0 {
        // 仍有活跃归属会话没删掉时保留空间（不进回收站），避免留下「空间已删、
        // 会话还留在原目录却无法归属任何可见空间」的隐形孤儿，便于用户重试。
        return Ok((affected, failed));
    }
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
    // 防止彻底删除「与活跃空间目录重叠」的空间时误删活跃空间下的会话
    // （典型场景：合并重复后 / 老数据里回收站中的冗余空间与保留空间绑定同一目录）。
    let keys: HashSet<String> = folders
        .iter()
        .map(|f| norm_dir(f))
        .filter(|k| !k.is_empty())
        .collect();
    let owners: Vec<&str> = store.platforms[platform_id]
        .iter()
        .enumerate()
        .filter(|(i, other)| *i != idx && other.deleted_at.is_none())
        .filter(|(_, other)| other.folders.iter().any(|f| keys.contains(&norm_dir(f))))
        .map(|(_, other)| other.name.as_str())
        .collect();
    if !owners.is_empty() {
        // 老数据（新版合并逻辑之前）会在回收站留下与活跃空间目录重叠的冗余空间定义，
        // 既不能恢复又会触发上面的误删防护。若它没有自己的级联会话，仅移除这条冗余定义、
        // 绝不触碰任何会话，让用户可以清理回收站；否则仍拒绝并提示。
        let sp = &store.platforms[platform_id][idx];
        if sp.deleted_at.is_some() && sp.cascaded_sessions.is_empty() {
            let list = store.platforms.get_mut(platform_id).unwrap();
            if idx >= list.len() || list[idx].id != space_id {
                return Err("空间不存在".to_string());
            }
            list.remove(idx);
            return Ok(((0, Vec::new()), true));
        }
        return Err(format!(
            "空间的工作目录仍被活跃空间「{}」绑定，彻底删除会误删其会话；请先合并重复空间或调整目录",
            owners.join("、")
        ));
    }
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
    let _guard = lock_store();
    let mut store = load_store();
    let ops = real_session_ops(platform_id);
    let (affected, failed) = run_delete(&mut store, platform_id, space_id, restore, &ops)?;
    save_store(&store)?;
    let view = build_view_locked(platform_id)?;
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
    let _guard = lock_store();
    let mut store = load_store();
    let backup = backup_store();
    let ops = real_session_ops(platform_id);
    let ((affected, failed), removed) = run_purge(&mut store, platform_id, space_id, &ops)?;
    if removed {
        save_store(&store)?;
    }
    let view = build_view_locked(platform_id)?;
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

/// 合并重复空间：同名（忽略大小写）或绑定同一目录（归一后）的空间归为同一组，
/// 把被合并方的目录并入规范项，其余从空间列表中移除（合并前已备份整个空间状态文件，
/// 可从备份回滚；不再软删进回收站，避免恢复时把重复空间复活）。冗余空间的会话按目录
/// 归属自动归入保留空间（不改写会话数据），返回值里的 `movedSessions` 统计因此改归到
/// 保留空间的会话数。
pub fn merge_duplicates(platform_id: &str) -> Result<Value, String> {
    let _guard = lock_store();
    let mut store = load_store();
    let backup = backup_store();
    let result = merge_duplicates_in_store(&mut store, platform_id);
    if result["mergedSpaces"].as_u64().unwrap_or(0) > 0 {
        save_store(&store)?;
    }
    let mut out = result;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("backup".to_string(), backup.map(Value::String).unwrap_or(Value::Null));
    }
    Ok(out)
}

/// 在内存 store 上合并重复空间（供单测直接验证聚类与保留项选择）。
fn merge_duplicates_in_store(store: &mut Store, platform_id: &str) -> Value {
    let sessions = scan_platform_sessions(platform_id).unwrap_or_default();
    let Some(list) = store.platforms.get_mut(platform_id) else {
        return json!({ "ok": true, "mergedGroups": 0, "mergedSpaces": 0, "movedSessions": 0 });
    };

    // 只处理活跃空间；按「同名」或「共享任一归一目录」做连通分量聚类。
    // 这样同名同目录、不同名但同目录（如自动登记的目录空间与用户命名的空间）都能合并。
    let active: Vec<usize> = list
        .iter()
        .enumerate()
        .filter(|(_, sp)| sp.deleted_at.is_none())
        .map(|(i, _)| i)
        .collect();
    let mut parent: HashMap<usize, usize> = active.iter().map(|&i| (i, i)).collect();
    fn find(parent: &mut HashMap<usize, usize>, x: usize) -> usize {
        let p = *parent.get(&x).unwrap_or(&x);
        if p == x {
            return x;
        }
        let root = find(parent, p);
        parent.insert(x, root);
        root
    }
    fn union(parent: &mut HashMap<usize, usize>, a: usize, b: usize) {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra != rb {
            parent.insert(rb, ra);
        }
    }
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_dir: HashMap<String, Vec<usize>> = HashMap::new();
    for &i in &active {
        let n = list[i].name.trim().to_lowercase();
        if !n.is_empty() {
            by_name.entry(n).or_default().push(i);
        }
        let mut seen: HashSet<String> = HashSet::new();
        for f in &list[i].folders {
            let key = norm_dir(f);
            if !key.is_empty() && seen.insert(key.clone()) {
                by_dir.entry(key).or_default().push(i);
            }
        }
    }
    for idxs in by_name.values().chain(by_dir.values()) {
        for &j in idxs.iter().skip(1) {
            union(&mut parent, idxs[0], j);
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for &i in &active {
        groups.entry(find(&mut parent, i)).or_default().push(i);
    }

    let mut merged_groups = 0usize;
    let mut merged_spaces = 0usize;
    let mut merged_indices: Vec<usize> = Vec::new();
    let mut moved_sessions: HashSet<String> = HashSet::new();
    let ts = now_ms();

    for (_root, idxs) in groups {
        if idxs.len() < 2 {
            continue;
        }
        // 规范项：目录数多 > 创建更早 > id 字典序（确定性选择）
        let mut order = idxs.clone();
        order.sort_by(|&a, &b| {
            let la = &list[a];
            let lb = &list[b];
            lb.folders
                .len()
                .cmp(&la.folders.len())
                .then(la.created_at.cmp(&lb.created_at))
                .then(la.id.cmp(&lb.id))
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
            merged_indices.push(i);
            merged_spaces += 1;
        }
        list[keep].folders = merged_folders;
        list[keep].updated_at = ts;
        merged_groups += 1;
    }
    // 倒序移除冗余空间定义：索引从大到小删除，不影响保留项与尚未删除项的索引。
    for i in merged_indices.into_iter().rev() {
        list.remove(i);
    }

    json!({
        "ok": true,
        "mergedGroups": merged_groups,
        "mergedSpaces": merged_spaces,
        "movedSessions": moved_sessions.len(),
    })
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
        assert_eq!(norm_dir("  /a/b/  "), "\\a\\b");
        assert_eq!(norm_dir(" /a/b/// "), "\\a\\b");
    }

    #[test]
    fn norm_dir_unifies_separators_and_case_on_all_platforms() {
        // 与前端 folderKey 口径一致（不区分平台）：同一目录的两种写法必须归一为同一个键，
        // 否则空间会被拆成两份，前后端对目录变化的判断也会撕裂。
        assert_eq!(norm_dir("E:/Project/KiCad-PCBpy/"), "e:\\project\\kicad-pcbpy");
        assert_eq!(norm_dir("e:\\project\\KiCad-PCBpy"), "e:\\project\\kicad-pcbpy");
        assert_eq!(norm_dir("E:/Project/X/"), norm_dir("e:\\project\\x"));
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
        migrates: Vec<(String, String)>,
    }

    /// 模拟平台会话模块：内存里的会话表 + 记录调用 + 可指定失败项。
    struct FakeSessions {
        state: Rc<RefCell<Vec<SpaceSession>>>,
        calls: Rc<RefCell<FakeCalls>>,
        fail_delete: Rc<RefCell<HashSet<String>>>,
        fail_restore: Rc<RefCell<HashSet<String>>>,
        fail_migrate: Rc<RefCell<HashSet<String>>>,
    }

    impl FakeSessions {
        fn new(sessions: Vec<SpaceSession>) -> Self {
            Self {
                state: Rc::new(RefCell::new(sessions)),
                calls: Rc::new(RefCell::new(FakeCalls::default())),
                fail_delete: Rc::new(RefCell::new(HashSet::new())),
                fail_restore: Rc::new(RefCell::new(HashSet::new())),
                fail_migrate: Rc::new(RefCell::new(HashSet::new())),
            }
        }

        fn ops(&self) -> SessionOps<'static> {
            let scan_state = self.state.clone();
            let del_state = self.state.clone();
            let res_state = self.state.clone();
            let mig_state = self.state.clone();
            let del_calls = self.calls.clone();
            let res_calls = self.calls.clone();
            let mig_calls = self.calls.clone();
            let fail_delete = self.fail_delete.clone();
            let fail_restore = self.fail_restore.clone();
            let fail_migrate = self.fail_migrate.clone();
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
                migrate: Box::new(move |id, target| {
                    mig_calls.borrow_mut().migrates.push((id.to_string(), target.to_string()));
                    if fail_migrate.borrow().contains(id) {
                        return Err(format!("{id}：模拟迁移失败"));
                    }
                    let mut st = mig_state.borrow_mut();
                    let Some(s) = st.iter_mut().find(|s| s.id == id) else {
                        return Err(format!("{id}：未找到会话"));
                    };
                    s.raw_dir = target.to_string();
                    s.dir = norm_dir(target);
                    Ok(json!({ "ok": true }))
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
    fn cascade_soft_delete_keeps_space_when_some_sessions_fail() {
        let fake = FakeSessions::new(vec![
            ss("a1", "/w/a", false),
            ss("a2", "/w/a", false),
            ss("b1", "/w/b", false),
        ]);
        let mut store = store_of("p", vec![sp("s1", "空间A", &["/w/a"])]);
        let ops = fake.ops();
        fake.fail_delete.borrow_mut().insert("a2".to_string());

        let (affected, failed) = run_delete(&mut store, "p", "s1", false, &ops).unwrap();
        assert_eq!(affected, 1);
        assert_eq!(failed.len(), 1);
        assert!(failed[0].contains("a2"));
        // 仍有活跃归属会话未移入回收站时，空间必须留在活跃列表（否则会话成隐形孤儿）
        assert!(store.platforms["p"][0].deleted_at.is_none());
        assert_eq!(store.platforms["p"][0].cascaded_sessions, vec!["a1"]);
        assert_eq!(
            fake.snapshot(),
            vec![
                ("a1".to_string(), true),
                ("a2".to_string(), false),
                ("b1".to_string(), false),
            ]
        );

        // 修掉坏会话后重试：全部删干净，空间才进回收站，且 cascaded_sessions 含完整集合。
        fake.fail_delete.borrow_mut().clear();
        let (affected, failed) = run_delete(&mut store, "p", "s1", false, &ops).unwrap();
        assert_eq!(affected, 1);
        assert!(failed.is_empty());
        assert!(store.platforms["p"][0].deleted_at.is_some());
        assert_eq!(store.platforms["p"][0].cascaded_sessions, vec!["a1", "a2"]);
    }

    #[test]
    fn cascade_purge_rejects_overlapping_active_space() {
        let fake = FakeSessions::new(vec![ss("a1", "/w/a", false)]);
        let deleted = Space {
            deleted_at: Some(9),
            cascaded_sessions: vec!["a0".to_string()],
            ..sp("sp1", "冗余空间", &["/w/a"])
        };
        let mut store = store_of("p", vec![deleted, sp("sp2", "保留空间", &["/W/A/"])]);
        let err = run_purge(&mut store, "p", "sp1", &fake.ops()).unwrap_err();
        assert!(err.contains("误删"), "{err}");
        assert_eq!(store.platforms["p"].len(), 2);
        assert_eq!(fake.calls.borrow().deletes.len(), 0);
        assert_eq!(fake.snapshot(), vec![("a1".to_string(), false)]);
    }

    #[test]
    fn cascade_purge_removes_stale_recycled_definition_without_touching_sessions() {
        // 旧版合并遗留：回收站里冗余空间与活跃空间绑定同一目录、且无自己的级联会话。
        // 必须允许清理这条定义，否则用户既不能恢复也不能彻底删除，回收站永久卡死；
        // 同时绝不能删掉活跃空间目录下的会话。
        let fake = FakeSessions::new(vec![ss("a1", "/w/a", false), ss("a2", "/w/a", true)]);
        let deleted = Space { deleted_at: Some(9), ..sp("sp1", "冗余空间", &["/w/a"]) };
        let mut store = store_of("p", vec![deleted, sp("sp2", "保留空间", &["/W/A/"])]);
        let ((affected, failed), removed) = run_purge(&mut store, "p", "sp1", &fake.ops()).unwrap();
        assert!(removed);
        assert_eq!(affected, 0);
        assert!(failed.is_empty());
        assert_eq!(store.platforms["p"].len(), 1);
        assert_eq!(store.platforms["p"][0].id, "sp2");
        assert_eq!(fake.calls.borrow().deletes.len(), 0);
        assert_eq!(
            fake.snapshot(),
            vec![("a1".to_string(), false), ("a2".to_string(), true)]
        );
    }

    #[test]
    fn render_view_deleted_space_shows_cascaded_sessions_not_active_dir_count() {
        let mut store = store_of(
            "p",
            vec![
                Space {
                    deleted_at: Some(9),
                    cascaded_sessions: vec!["a3".to_string()],
                    ..sp("sp1", "回收站空间", &["/w/a"])
                },
                sp("sp2", "活跃空间", &["/W/A/"]),
            ],
        );
        let stats: HashMap<String, DirStat> = [(
            norm_dir("/w/a"),
            DirStat { path: "/w/a".into(), label: "a".into(), sessions: 2, trash: 1 },
        )]
        .into_iter()
        .collect();
        let view = render_view("p", &store, &stats);
        assert_eq!(view["spaces"][0]["sessionCount"], 1);
        assert_eq!(view["spaces"][0]["folderViews"][0]["sessions"], 0);
        assert_eq!(view["spaces"][1]["sessionCount"], 2);
        // 改名不影响 deleted_at，不产生回收站项。
        store.platforms.get_mut("p").unwrap()[1].name = "新名字".to_string();
        let view = render_view("p", &store, &stats);
        assert_eq!(view["totals"]["deleted"], 1);
        assert_eq!(view["spaces"][1]["name"], "新名字");
        assert_eq!(view["spaces"][1]["deleted"], false);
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
    fn adopt_orphan_spaces_makes_unbound_dirs_real_and_claimed() {
        let mut store = store_of(
            "p",
            vec![
                sp("s1", "空间A", &["/w/a"]),
                Space {
                    deleted_at: Some(9),
                    ..sp("s2", "已删空间C", &["/w/c"])
                },
            ],
        );
        let dirs = |pairs: &[(&str, &str, usize)]| -> HashMap<String, DirStat> {
            pairs
                .iter()
                .map(|(path, label, sessions)| {
                    (
                        norm_dir(path),
                        DirStat { path: path.to_string(), label: label.to_string(), sessions: *sessions, trash: 0 },
                    )
                })
                .collect()
        };
        let stats = dirs(&[
            ("/w/a", "a", 2),      // 已在活跃空间
            ("/w/c", "c", 1),      // 属于回收站里的空间（不重新登记，避免删空间后被复活）
            ("/w/b", "b", 3),      // 未归属目录 → 自动登记
            ("/w/d", "", 1),       // label 为空时回退目录名
        ]);

        assert!(adopt_orphan_spaces(&mut store, "p", &stats, 123));
        let list = &store.platforms["p"];
        assert_eq!(list.len(), 4);
        // 会话多的目录先登记；新空间是普通持久化空间（未删除、只绑定该目录、名称取目录名）。
        assert_eq!(list[2].name, "b");
        assert_eq!(list[2].folders, vec!["/w/b"]);
        assert!(list[2].deleted_at.is_none());
        assert!(list[2].id.starts_with("sp-123-"));
        assert_eq!(list[3].name, "d");
        assert_eq!(list[3].folders, vec!["/w/d"]);

        // 幂等：再次扫描不重复登记，也不额外写盘。
        assert!(!adopt_orphan_spaces(&mut store, "p", &stats, 456));
        assert_eq!(store.platforms["p"].len(), 4);

        // 其它平台独立登记，不受影响。
        assert!(!adopt_orphan_spaces(&mut store, "other", &dirs(&[]), 789));
        assert!(!store.platforms.contains_key("other"));
    }

    #[test]
    fn adopt_orphan_spaces_registers_new_dir_after_folder_removed_from_space() {
        // 空间编辑后已不包含 /w/a（模拟把它从目录列表移除），该目录下的会话
        // 会被当作未归属目录重新登记成新空间。
        let mut store = store_of("p", vec![sp("s1", "空间A", &["/w/other"])]);
        let stats: HashMap<String, DirStat> = [(
            norm_dir("/w/a"),
            DirStat { path: "/w/a".into(), label: "a".into(), sessions: 1, trash: 0 },
        )]
        .into_iter()
        .collect();
        assert!(adopt_orphan_spaces(&mut store, "p", &stats, 10));
        let list = &store.platforms["p"];
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].folders, vec!["/w/a"]);

        // 当空间仍绑定 /w/a 时，该目录受保护，不会被重复登记。
        let mut store_with_claim = store_of("p", vec![sp("s1", "空间A", &["/w/a"])]);
        assert!(!adopt_orphan_spaces(&mut store_with_claim, "p", &stats, 10));
        assert_eq!(store_with_claim.platforms["p"].len(), 1);
    }

    #[test]
    fn agent_sid_of_splits_compound_key_and_rejects_mismatch() {
        assert_eq!(agent_sid_of("claude-code", "claude-code|sess-w"), Ok("sess-w"));
        assert_eq!(agent_sid_of("codex", "codex|abc|def"), Ok("abc|def"));
        assert!(agent_sid_of("claude-code", "sess-w").is_err());
        assert!(agent_sid_of("claude-code", "claude-code|").is_err());
        let err = agent_sid_of("claude-code", "codex|abc").unwrap_err();
        assert!(err.contains("平台不匹配"), "{err}");
    }

    #[test]
    fn update_with_ops_migrates_orphaned_members_to_new_dir() {
        let fake = FakeSessions::new(vec![
            ss("s1", "/w/a", false),
            ss("s2", "/w/A/", false),
            ss("s3", "/w/other", false),
            ss("s4", "/w/a", true), // 回收站里的会话不参与迁移
        ]);
        let mut store = store_of("p", vec![sp("sp1", "移动", &["/w/a"])]);
        let migrated = update_with_ops(
            &mut store,
            "p",
            "sp1",
            Some("移动".into()),
            Some(vec!["/w/b".into()]),
            None,
            &fake.ops(),
        )
        .unwrap();
        assert_eq!(migrated, 2);
        assert_eq!(store.platforms["p"][0].folders, vec!["/w/b"]);
        assert_eq!(
            fake.calls.borrow().migrates,
            vec![("s1".to_string(), "/w/b".to_string()), ("s2".to_string(), "/w/b".to_string())]
        );
        // 活跃归属会话的工作目录已更新，未归属与回收站会话保持原样
        let st = fake.state.borrow();
        assert_eq!(st[0].dir, norm_dir("/w/b"));
        assert_eq!(st[1].dir, norm_dir("/w/b"));
        assert_eq!(st[2].dir, norm_dir("/w/other"));
        assert_eq!(st[3].dir, norm_dir("/w/a"));
    }

    #[test]
    fn update_with_ops_blocks_when_migration_fails_or_target_missing() {
        let fake = FakeSessions::new(vec![ss("s1", "/w/a", false), ss("s2", "/w/a", false)]);
        fake.fail_migrate.borrow_mut().insert("s1".into());
        let mut store = store_of("p", vec![sp("sp1", "移动", &["/w/a"])]);
        let err = update_with_ops(
            &mut store,
            "p",
            "sp1",
            None,
            Some(vec!["/w/b".into()]),
            None,
            &fake.ops(),
        )
        .unwrap_err();
        assert!(err.contains("迁移到"), "{err}");
        assert!(err.contains("空间目录未修改"), "{err}");
        // 失败时空间目录保持原值，避免空间视图与会话实际归属错位
        assert_eq!(store.platforms["p"][0].folders, vec!["/w/a"]);

        // 清空目录但仍有活跃归属会话 → 报错并保持原状
        let err = update_with_ops(
            &mut store,
            "p",
            "sp1",
            None,
            Some(vec![]),
            None,
            &fake.ops(),
        )
        .unwrap_err();
        assert!(err.contains("请先指定至少一个新目录"), "{err}");
        assert_eq!(store.platforms["p"][0].folders, vec!["/w/a"]);
    }

    #[test]
    fn update_with_ops_rolls_back_partial_migrations_on_failure() {
        let fake = FakeSessions::new(vec![
            ss("s1", "/w/a", false),
            ss("s2", "/w/a", false),
            ss("s3", "/w/a", false),
        ]);
        fake.fail_migrate.borrow_mut().insert("s2".into());
        let mut store = store_of("p", vec![sp("sp1", "移动", &["/w/a"])]);
        let err = update_with_ops(
            &mut store,
            "p",
            "sp1",
            None,
            Some(vec!["/w/b".into()]),
            None,
            &fake.ops(),
        )
        .unwrap_err();
        assert!(err.contains("已回滚 2 条"), "{err}");
        assert!(err.contains("空间目录未修改"), "{err}");
        assert_eq!(store.platforms["p"][0].folders, vec!["/w/a"]);
        assert_eq!(
            fake.calls.borrow().migrates,
            vec![
                ("s1".to_string(), "/w/b".to_string()),
                ("s2".to_string(), "/w/b".to_string()),
                ("s3".to_string(), "/w/b".to_string()),
                ("s1".to_string(), "/w/a".to_string()),
                ("s3".to_string(), "/w/a".to_string()),
            ]
        );
        // 全部会话都回到原目录，不会留下半迁移数据被自动登记成幽灵空间
        let st = fake.state.borrow();
        assert!(st.iter().all(|s| s.dir == norm_dir("/w/a")));
    }

    #[test]
    fn update_with_ops_skips_migration_when_only_name_or_case_changes() {
        let fake = FakeSessions::new(vec![ss("s1", "/w/a", false)]);
        let mut store = store_of("p", vec![sp("sp1", "旧名", &["/w/a"])]);
        let migrated = update_with_ops(
            &mut store,
            "p",
            "sp1",
            Some("新名".into()),
            Some(vec!["/W/A/".into()]),
            Some(true),
            &fake.ops(),
        )
        .unwrap();
        assert_eq!(migrated, 0);
        assert!(fake.calls.borrow().migrates.is_empty());
        assert_eq!(store.platforms["p"][0].name, "新名");
        assert!(store.platforms["p"][0].pinned);
    }

    #[test]
    fn merge_duplicates_in_store_merges_same_dir_different_names() {
        let mut store = store_of(
            "p",
            vec![
                sp("sp1", "移动", &["/w/a"]),
                sp("sp2", "chinaMobile", &["/W/A/"]),
                sp("sp3", "别处空间", &["/w/other"]),
            ],
        );
        let out = merge_duplicates_in_store(&mut store, "p");
        assert_eq!(out["mergedGroups"], 1);
        assert_eq!(out["mergedSpaces"], 1);
        // 冗余空间直接移除，不留在回收站里等待被误恢复成重复空间。
        assert_eq!(store.platforms["p"].len(), 2);
        assert_eq!(store.platforms["p"][0].id, "sp1");
        assert_eq!(store.platforms["p"][1].id, "sp3");
        assert!(store.platforms["p"].iter().all(|s| s.deleted_at.is_none()));
    }

    #[test]
    fn cascade_restore_rejects_space_overlapping_active_space() {
        let fake = FakeSessions::new(vec![]);
        let deleted = Space { deleted_at: Some(9), ..sp("sp1", "移动", &["/w/a"]) };
        let mut store = store_of("p", vec![deleted, sp("sp2", "移动新", &["/W/A/"])]);
        let err = run_delete(&mut store, "p", "sp1", true, &fake.ops()).unwrap_err();
        assert!(err.contains("不能恢复"), "{err}");
        assert_eq!(store.platforms["p"][0].deleted_at, Some(9));

        // 名称与活跃空间重复（即使目录不同）同样拒绝
        let deleted2 = Space { deleted_at: Some(9), ..sp("sp3", "重名", &["/w/x"]) };
        let mut store2 = store_of("p", vec![deleted2, sp("sp4", "重名", &["/w/y"])]);
        let err = run_delete(&mut store2, "p", "sp3", true, &fake.ops()).unwrap_err();
        assert!(err.contains("不能恢复"), "{err}");
        assert_eq!(store2.platforms["p"][0].deleted_at, Some(9));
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
    #[test]
    fn ensure_space_for_folder_at_reuses_or_creates_and_keeps_source_name() {
        let dir = std::env::temp_dir().join(format!(
            "nexum-tool-spaces-ensure-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tool-spaces.json");

        // 新建：按来源空间名建空间并绑定目录
        let a = ensure_space_for_folder_at(&path, "codex", "项目组", "E:/work/demo", 1000).unwrap();
        assert_eq!(
            space_name_for_folder_at(&path, "codex", "e:\\WORK\\Demo\\").as_deref(),
            Some("项目组")
        );
        // 同目录复用已有空间，不因传入别名新建
        let b = ensure_space_for_folder_at(&path, "codex", "别名", "E:/work/demo", 2000).unwrap();
        assert_eq!(a, b);
        // 同名空间并入第二个目录，保持来源分组
        let c = ensure_space_for_folder_at(&path, "codex", "项目组", "E:/work/other", 3000).unwrap();
        assert_eq!(a, c);
        assert_eq!(
            space_name_for_folder_at(&path, "codex", "E:/work/other").as_deref(),
            Some("项目组")
        );
        // 不同名自动创建另一个空间
        let d = ensure_space_for_folder_at(&path, "codex", "别的项目", "E:/work/third", 4000).unwrap();
        assert_ne!(a, d);
        let store = load_store_at(&path);
        let list = &store.platforms["codex"];
        assert_eq!(list.len(), 2);
        assert_eq!(list.iter().find(|s| s.id == a).unwrap().folders.len(), 2);
        // 未配置的平台 / 未绑定目录不误报
        assert!(space_name_for_folder_at(&path, "claude-code", "E:/work/demo").is_none());
        assert!(space_name_for_folder_at(&path, "codex", "E:/work/none").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

}
