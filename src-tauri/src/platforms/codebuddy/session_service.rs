//! 其它工具平台（VS Code CodeBuddy 扩展 / CodeBuddy CLI / CodeBuddy IDE）的会话管理宿主。
//!
//! 本模块只保留工具来源适配器表、公共 API 门面、`ToolEnv` 环境注入与列表过滤等宿主编排；
//! 扩展（VS Code 插件 / CodeBuddy IDE）与 CodeBuddy CLI 的存储格式、旧版历史读取、5.1 JSONL
//! 转换 / 迁移与 CRUD 实现全部位于 `platforms::codebuddy` 平台切片：
//! - 扩展：`codebuddy::ext_ops`（列表 / 正文 / 更新 / 删除 / 恢复 / 迁移）
//! - CLI：`codebuddy::cli_ops`（列表 / 正文 / 更新 / 删除 / 恢复 / 迁移）
//! - 5.1 迁移：`codebuddy::migrate::migrate_to_v51`
//!
//! 数据布局与写入语义见 `platforms/codebuddy/` 各子模块文档。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::platforms::workbuddy::paths;
use crate::platforms::codebuddy;

pub const SOURCE_VSCODE_EXT: &str = "vscode-ext";
pub const SOURCE_CODEBUDDY_IDE: &str = "codebuddy-ide";
pub const SOURCE_CODEBUDDY_CLI: &str = "codebuddy-cli";

// ---------------------------------------------------------------------------
// 工具来源适配器表
//
// 每个工具来源（VS Code 插件 / CodeBuddy IDE / CodeBuddy CLI）都在这里声明一行：
// 展示标签，以及 list / transcript / update / delete / restore / migrate
// 六类操作的具体实现。新增来源 = 加一行 + 若干实现函数，上层命令与校验逻辑零改动。
// ---------------------------------------------------------------------------

type TranscriptFn = fn(&str, &str, Option<usize>, Option<usize>) -> Result<Value, String>;

struct ToolAdapter {
    source: &'static str,
    label: &'static str,
    list: fn(&str, &ToolEnv) -> Result<Value, String>,
    transcript: TranscriptFn,
    update: fn(&ToolEnv, &str, &str, &Value) -> Result<Value, String>,
    delete: fn(&ToolEnv, &str, &[String], bool) -> Result<Value, String>,
    restore: fn(&ToolEnv, &str, &[String]) -> Result<Value, String>,
    migrate: fn(&ToolEnv, &str, &str, &str) -> Result<Value, String>,
}

static ADAPTERS: &[ToolAdapter] = &[
    ToolAdapter {
        source: SOURCE_VSCODE_EXT,
        label: "VS Code CodeBuddy 插件",
        list: list_ext,
        transcript: transcript_ext_ad,
        update: update_ext_at,
        delete: delete_ext_ad,
        restore: restore_ext,
        migrate: migrate_ext,
    },
    ToolAdapter {
        source: SOURCE_CODEBUDDY_IDE,
        label: "CodeBuddy IDE",
        list: list_ext,
        transcript: transcript_ext_ad,
        update: update_ext_at,
        delete: delete_ext_ad,
        restore: restore_ext,
        migrate: migrate_ext,
    },
    ToolAdapter {
        source: SOURCE_CODEBUDDY_CLI,
        label: "CodeBuddy CLI",
        list: list_cli_ad,
        transcript: transcript_cli_ad,
        update: update_cli_ad,
        delete: delete_cli_ad,
        restore: restore_cli_ad,
        migrate: migrate_cli_ad,
    },
];

fn adapter_for(source: &str) -> Option<&'static ToolAdapter> {
    let s = source.trim();
    ADAPTERS.iter().find(|a| a.source == s)
}

// --- CLI 侧薄包装：把统一签名收敛到平台切片的 CLI 实现（CLI 实现本身不依赖 source） ---

fn list_cli_ad(_source: &str, env: &ToolEnv) -> Result<Value, String> {
    codebuddy::cli_ops::list_cli(&cli_ops_env(env))
}

fn update_cli_ad(
    env: &ToolEnv,
    _source: &str,
    session_key: &str,
    patch: &Value,
) -> Result<Value, String> {
    codebuddy::cli_ops::update_cli(&cli_ops_env(env), session_key, patch)
}

fn restore_cli_ad(env: &ToolEnv, _source: &str, session_keys: &[String]) -> Result<Value, String> {
    codebuddy::cli_ops::restore_cli(&cli_ops_env(env), session_keys)
}

fn migrate_cli_ad(
    env: &ToolEnv,
    _source: &str,
    session_id: &str,
    new_ws: &str,
) -> Result<Value, String> {
    codebuddy::cli_ops::migrate_cli(&cli_ops_env(env), session_id, new_ws)
}

// --- transcript 侧适配：会话 id 已由上层校验为 5 段，这里做来源特定的定位校验 ---

fn transcript_ext_ad(
    source: &str,
    session_key: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    let parts: Vec<&str> = session_key.split('|').collect();
    let (uid, ns, ws, conv_id) = (parts[1], parts[2], parts[3], parts[4]);
    if uid.is_empty() || ns.is_empty() || ws.is_empty() || conv_id.is_empty() {
        return Err("会话 id 缺少定位信息".to_string());
    }
    let env = ToolEnv::real();
    Ok(codebuddy::ext_ops::transcript_ext_at(
        &ext_ops_env(&env),
        source,
        uid,
        ns,
        ws,
        conv_id,
        before,
        limit,
    ))
}

fn transcript_cli_ad(
    _source: &str,
    session_key: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    let env = ToolEnv::real();
    codebuddy::cli_ops::transcript_cli(&cli_ops_env(&env), session_key, before, limit)
}

// --- delete 侧适配：解析 / 去重 + 软删或硬删由平台切片处理 ---

fn delete_ext_ad(
    env: &ToolEnv,
    source: &str,
    session_keys: &[String],
    hard: bool,
) -> Result<Value, String> {
    codebuddy::ext_ops::delete_ext(&ext_ops_env(env), source, session_keys, hard)
}

fn delete_cli_ad(
    env: &ToolEnv,
    _source: &str,
    session_keys: &[String],
    hard: bool,
) -> Result<Value, String> {
    codebuddy::cli_ops::delete_cli(&cli_ops_env(env), session_keys, hard)
}

fn source_label(source: &str) -> &'static str {
    adapter_for(source).map(|a| a.label).unwrap_or("工具会话")
}

/// 扩展数据根：Windows `%LOCALAPPDATA%\CodeBuddyExtension\Data`，
/// macOS `~/Library/Application Support/CodeBuddyExtension/Data`，Linux `~/.local/share/CodeBuddyExtension/Data`。
fn ext_data_root() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("CodeBuddyExtension").join("Data"))
}

/// 一次工具会话操作涉及的全部本机路径（真实环境或测试临时目录）。
struct ToolEnv {
    ext_root: Option<PathBuf>,
    cli_projects: PathBuf,
    state_path: PathBuf,
    cli_trash_root: PathBuf,
    backup_root: PathBuf,
}

impl ToolEnv {
    fn real() -> Self {
        let home = paths::home_dir();
        let nexum = home.join(".nexum");
        Self {
            ext_root: ext_data_root(),
            cli_projects: home.join(".codebuddy").join("projects"),
            state_path: nexum.join("tool-sessions-state.json"),
            cli_trash_root: nexum.join("trash").join("tool-sessions-cli"),
            backup_root: nexum.join("backups").join("tool-sessions"),
        }
    }

    fn ext_root(&self) -> Result<&Path, String> {
        self.ext_root
            .as_deref()
            .ok_or_else(|| "找不到本机数据目录".to_string())
    }
}

fn ext_ops_env(env: &ToolEnv) -> codebuddy::ext_ops::ExtOpsEnv {
    codebuddy::ext_ops::ExtOpsEnv::new(
        env.ext_root.clone(),
        env.cli_projects.clone(),
        env.state_path.clone(),
        env.backup_root.clone(),
        crate::application::settings::backup_enabled(),
    )
}

fn cli_ops_env(env: &ToolEnv) -> codebuddy::cli_ops::CliOpsEnv {
    codebuddy::cli_ops::CliOpsEnv::new(
        env.cli_projects.clone(),
        env.state_path.clone(),
        env.cli_trash_root.clone(),
        env.backup_root.clone(),
        crate::application::settings::backup_enabled(),
    )
}

fn list_ext(source: &str, env: &ToolEnv) -> Result<Value, String> {
    codebuddy::ext_ops::list_ext(&ext_ops_env(env), source)
}

/// 列出某个工具平台的本地会话（按置顶优先、最近消息时间倒序）。
pub fn list(source: &str) -> Result<Value, String> {
    let env = ToolEnv::real();
    let src = source.trim();
    match adapter_for(src) {
        Some(ad) => {
            let mut payload = (ad.list)(src, &env)?;
            // 展示标签以宿主 ADAPTERS 表为准（与平台切片内标签一致）。
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("sourceLabel".to_string(), json!(source_label(src)));
            }
            Ok(payload)
        }
        None => Err(format!("不支持的会话来源: {src}")),
    }
}

/// 归一化工作目录（与 `tool_spaces::norm_dir` / 前端 `folderKey` 同口径）。
fn norm_workspace_dir(raw: &str) -> String {
    let mut s = raw.trim().to_string();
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

/// 与会话列表前端 `matchesQuery` 同口径的字段匹配：标题、原始标题、工作目录、目录名、会话 ID、账号、模型。
fn session_matches_query(s: &Value, q: &str) -> bool {
    ["title", "rawTitle", "workspace", "cwdLabel", "convId", "accountLabel", "model"]
        .iter()
        .any(|k| {
            s.get(*k)
                .and_then(Value::as_str)
                .is_some_and(|text| text.to_lowercase().contains(q))
        })
}

fn session_dir_matches(s: &Value, dirs: &[String]) -> bool {
    let Some(ws) = s.get("workspace").and_then(Value::as_str) else {
        return false;
    };
    let key = norm_workspace_dir(ws);
    dirs.iter().any(|d| norm_workspace_dir(d) == key)
}

/// 对列表 payload 做后端过滤（搜索词 / 目录 / 分页），并附带全量口径的 `accounts` 与 `countsByUid`：
/// 页签计数与账号下拉始终按未过滤的全部会话计算；`total` 保持未过滤总数（区分「没有数据」与「没有匹配」）。
fn apply_session_filters(
    mut payload: Value,
    query: Option<&str>,
    limit: Option<usize>,
    offset: Option<usize>,
    dirs: Option<&[String]>,
) -> Value {
    let all: Vec<Value> = payload
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut accounts: Vec<Value> = Vec::new();
    let mut seen_accounts: HashSet<(String, String)> = HashSet::new();
    let mut by_uid: serde_json::Map<String, Value> = serde_json::Map::new();
    for s in &all {
        let uid = s.get("uid").and_then(Value::as_str).unwrap_or("").to_string();
        let label = s
            .get("accountLabel")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !label.is_empty() && seen_accounts.insert((uid.clone(), label.clone())) {
            accounts.push(json!({ "uid": uid, "label": label }));
        }
        let entry = by_uid
            .entry(uid)
            .or_insert_with(|| json!({ "active": 0, "deleted": 0 }));
        let key = if s.get("deletedAt").map(Value::is_null).unwrap_or(true) {
            "active"
        } else {
            "deleted"
        };
        let next = entry.get(key).and_then(Value::as_u64).unwrap_or(0) + 1;
        entry[key] = json!(next);
    }

    let q = query.map(str::trim).unwrap_or("").to_lowercase();
    let dirs_clean: Vec<String> = dirs
        .unwrap_or(&[])
        .iter()
        .map(|d| norm_workspace_dir(d))
        .filter(|d| !d.is_empty())
        .collect();
    let mut filtered: Vec<Value> = all
        .into_iter()
        .filter(|s| q.is_empty() || session_matches_query(s, &q))
        .filter(|s| dirs_clean.is_empty() || session_dir_matches(s, dirs.unwrap_or(&[])))
        .collect();
    if let Some(off) = offset {
        if off > 0 {
            filtered = filtered.into_iter().skip(off).collect();
        }
    }
    if let Some(lim) = limit {
        filtered.truncate(lim);
    }
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("sessions".to_string(), Value::Array(filtered));
        obj.insert("accounts".to_string(), Value::Array(accounts));
        obj.insert("countsByUid".to_string(), Value::Object(by_uid));
    }
    payload
}

/// 带后端过滤 / 分页的工具会话列表：`query` 匹配标题与目录等字段；`dirs` 按归一化工作目录精确匹配；
/// `limit` / `offset` 在过滤与排序之后截取。未传任何过滤条件时与 [`list`] 的 `sessions` 相同。
pub fn list_query(
    source: &str,
    query: Option<&str>,
    limit: Option<usize>,
    offset: Option<usize>,
    dirs: Option<&[String]>,
) -> Result<Value, String> {
    let payload = list(source)?;
    Ok(apply_session_filters(payload, query, limit, offset, dirs))
}

/// 只读查看某个工具平台会话的对话内容：默认返回最新一页，`before` 游标向前翻页。
/// 找不到时返回 `found = false`，不报错。
pub fn transcript(
    source: &str,
    session_key: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    let source = source.trim();
    let key = session_key.trim();
    if key.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != 5 {
        return Err("会话 id 格式无效".to_string());
    }
    let (key_source, _uid, _ns, _ws, _conv_id) = (parts[0], parts[1], parts[2], parts[3], parts[4]);
    if !key_source.is_empty() && key_source != source {
        return Err("会话来源与 id 不匹配".to_string());
    }
    match adapter_for(source) {
        Some(ad) => (ad.transcript)(source, key, before, limit),
        None => Err(format!("不支持的会话来源: {source}")),
    }
}

// ---------------------------------------------------------------------------
// 工具会话写操作：重命名 / 置顶 / 移入回收站 / 恢复 / 彻底删除
// 具体读写、备份与回滚由 platforms::codebuddy 切片实现，这里只保留适配器分发与校验。
// ---------------------------------------------------------------------------
fn unsupported_source_error(source: &str) -> String {
    format!("不支持的会话来源: {source}")
}

/// 修改会话：`patch` 支持 `title`（留空恢复默认标题）与 `pin`（置顶 / 取消置顶）。
pub fn update(source: &str, session_key: &str, patch: &Value) -> Result<Value, String> {
    let env = ToolEnv::real();
    update_with_env(&env, source.trim(), session_key, patch)
}

fn update_with_env(
    env: &ToolEnv,
    source: &str,
    session_key: &str,
    patch: &Value,
) -> Result<Value, String> {
    match adapter_for(source) {
        Some(ad) => (ad.update)(env, source, session_key, patch),
        None => Err(unsupported_source_error(source)),
    }
}

fn update_ext_at(
    env: &ToolEnv,
    source: &str,
    session_key: &str,
    patch: &Value,
) -> Result<Value, String> {
    codebuddy::ext_ops::update_ext(&ext_ops_env(env), source, session_key, patch)
}

/// 删除会话：`hard = false` 移入回收站（可恢复），`hard = true` 先备份再彻底删除。
pub fn delete(source: &str, session_keys: &[String], hard: bool) -> Result<Value, String> {
    let env = ToolEnv::real();
    delete_with_env(&env, source.trim(), session_keys, hard)
}

fn delete_with_env(
    env: &ToolEnv,
    source: &str,
    session_keys: &[String],
    hard: bool,
) -> Result<Value, String> {
    if session_keys.is_empty() {
        return Err("没有选中会话".to_string());
    }
    match adapter_for(source) {
        Some(ad) => (ad.delete)(env, source, session_keys, hard),
        None => Err(unsupported_source_error(source)),
    }
}

/// 从回收站恢复会话。
pub fn restore(source: &str, session_keys: &[String]) -> Result<Value, String> {
    let env = ToolEnv::real();
    restore_with_env(&env, source.trim(), session_keys)
}

fn restore_with_env(
    env: &ToolEnv,
    source: &str,
    session_keys: &[String],
) -> Result<Value, String> {
    if session_keys.is_empty() {
        return Err("没有选中会话".to_string());
    }
    match adapter_for(source) {
        Some(ad) => (ad.restore)(env, source, session_keys),
        None => Err(unsupported_source_error(source)),
    }
}

fn restore_ext(env: &ToolEnv, source: &str, session_keys: &[String]) -> Result<Value, String> {
    codebuddy::ext_ops::restore_ext(&ext_ops_env(env), source, session_keys)
}

// ---------------------------------------------------------------------------
// 工作目录迁移（真写平台原始数据，由 platforms::codebuddy 切片实现）
// ---------------------------------------------------------------------------
/// 迁移一条会话的工作目录。
pub fn migrate_workspace(
    source: &str,
    session_id: &str,
    new_workspace: &str,
) -> Result<Value, String> {
    let env = ToolEnv::real();
    migrate_workspace_with_env(&env, source.trim(), session_id, new_workspace.trim())
}

fn migrate_workspace_with_env(
    env: &ToolEnv,
    source: &str,
    session_id: &str,
    new_workspace: &str,
) -> Result<Value, String> {
    if new_workspace.is_empty() {
        return Err("新的工作目录不能为空".to_string());
    }
    match adapter_for(source) {
        Some(ad) => (ad.migrate)(env, source, session_id, new_workspace),
        None => Err(format!("暂不支持迁移该来源的会话：{source}")),
    }
}

fn migrate_ext(
    env: &ToolEnv,
    source: &str,
    session_id: &str,
    new_ws: &str,
) -> Result<Value, String> {
    codebuddy::ext_ops::migrate_ext(&ext_ops_env(env), source, session_id, new_ws)
}

fn codebuddy_v51_env(env: &ToolEnv) -> Result<codebuddy::migrate::V51Env, String> {
    Ok(codebuddy::migrate::V51Env::new(
        env.ext_root()?.to_path_buf(),
        env.cli_projects.clone(),
        env.state_path.clone(),
        env.backup_root.clone(),
        crate::application::settings::backup_enabled(),
    ))
}

/// 把旧版扩展历史会话批量迁移到插件 5.1 的 catalog 存储（`codebuddy.db` + jsonl 正文），
/// 迁移成功后备份并彻底删除旧副本（`history/<ws>/<convId>` 目录与 `index.json` 条目）。
pub fn migrate_to_v51(source: &str) -> Result<Value, String> {
    let env = ToolEnv::real();
    migrate_to_v51_with_env(&env, source.trim())
}

fn migrate_to_v51_with_env(env: &ToolEnv, source: &str) -> Result<Value, String> {
    codebuddy::migrate::migrate_to_v51(&codebuddy_v51_env(env)?, source)
}

/// 探测目标工作目录是否合法（存在、是目录、绝对路径）。
pub fn probe_workspace(path: &str) -> Value {
    let p = Path::new(path.trim());
    json!({
        "path": path,
        "exists": p.exists(),
        "isDir": p.is_dir(),
        "absolute": p.is_absolute(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composite_key_roundtrips_through_split() {
        let key = codebuddy::ext_ops::composite_key("vscode-ext", "uid-1", "ns-1", "ws-1", "conv-1");
        let parts: Vec<&str> = key.split('|').collect();
        assert_eq!(parts, vec!["vscode-ext", "uid-1", "ns-1", "ws-1", "conv-1"]);
        let cli_key = codebuddy::ext_ops::composite_key("codebuddy-cli", "", "proj", "", "sid");
        let parts: Vec<&str> = cli_key.split('|').collect();
        assert_eq!(parts, vec!["codebuddy-cli", "", "proj", "", "sid"]);
    }

    #[test]
    fn ext_workspace_hash_lowercases_drive_letter_like_extension() {
        // 扩展 hashIdeMainWorkspace = md5(path.normalize(URI.file(p).fsPath))，
        // 而 URI.file().fsPath 会把盘符转小写。用户输入的 `E:\...` 必须算出与 `e:\...`
        // 相同的哈希，否则迁移后的会话会落进扩展永远不会读取的目录（表现为「迁移后不显示」）。
        assert_eq!(
            codebuddy::paths::ext_workspace_hash("E:\\project\\KiCad-PCBpy"),
            "bf1b269c6c26e5d770816f8aba8283f1"
        );
        assert_eq!(
            codebuddy::paths::ext_workspace_hash("E:\\project\\qinglong\\MyTask\\tencentMaps"),
            "d50a3abdf02c3ffeac4d1fab8bba5b15"
        );
        assert_eq!(
            codebuddy::paths::ext_workspace_hash("E:/project/qinglong/MyTask/tencentMaps"),
            "d50a3abdf02c3ffeac4d1fab8bba5b15"
        );
    }

    #[test]
    fn cli_project_dir_name_lowercases_drive_letter_like_plugin() {
        assert_eq!(
            codebuddy::paths::cli_project_dir_name("e:/project/demo"),
            "e-project-demo"
        );
        assert_eq!(
            codebuddy::paths::cli_project_dir_name("E:\\project\\qinglong\\MyTask\\chinaMobile"),
            "e-project-qinglong-MyTask-chinaMobile"
        );
        assert_eq!(
            codebuddy::paths::cli_project_dir_name("E:/project/demo/"),
            "e-project-demo"
        );
    }

    #[test]
    fn adapter_table_registers_three_codebuddy_sources() {
        assert_eq!(ADAPTERS.len(), 3);
        assert!(adapter_for("vscode-ext").is_some());
        assert!(adapter_for("codebuddy-ide").is_some());
        assert!(adapter_for(" codebuddy-cli ").is_some());
        assert_eq!(source_label("vscode-ext"), "VS Code CodeBuddy 插件");
        assert_eq!(source_label("codebuddy-ide"), "CodeBuddy IDE");
        assert_eq!(source_label("codebuddy-cli"), "CodeBuddy CLI");
        assert_eq!(source_label("unknown"), "工具会话");
        assert!(adapter_for("unknown").is_none());
    }

    #[test]
    fn transcript_rejects_malformed_composite_keys_and_source_mismatch() {
        assert_eq!(
            transcript("vscode-ext", "", None, None).unwrap_err(),
            "缺少会话 id"
        );
        assert_eq!(
            transcript("vscode-ext", "vscode-ext|uid|ns", None, None).unwrap_err(),
            "会话 id 格式无效"
        );
        assert_eq!(
            transcript("vscode-ext", "codebuddy-cli||proj||sid", None, None).unwrap_err(),
            "会话来源与 id 不匹配"
        );
        assert_eq!(
            transcript("unknown", "unknown|u|n|w|c", None, None).unwrap_err(),
            "不支持的会话来源: unknown"
        );
        assert_eq!(
            transcript("vscode-ext", "vscode-ext||ns|ws|conv", None, None).unwrap_err(),
            "会话 id 缺少定位信息"
        );
    }
}
