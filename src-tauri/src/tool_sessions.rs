//! 其它工具平台（VS Code CodeBuddy 扩展 / CodeBuddy CLI / CodeBuddy IDE）的会话管理。
//!
//! 数据布局：
//! - VS Code 插件与 CodeBuddy IDE：`%LOCALAPPDATA%\CodeBuddyExtension\Data\<uid>\<VSCode|CodeBuddyIDE>\<ns>\history\<wsHash>\...`
//!   - 列表：`<wsHash>/index.json` 的 `conversations`（id / name / nameSource / type / createdAt / lastMessageAt）
//!   - 扩展自己的会话目录：`<uid>/<VSCode|CodeBuddyIDE>/codebuddy.db` 的 `conversations` 表
//!     （`custom_title` 重命名、`pinned` 置顶、`deleted_at` 软删、`revision` 乐观锁、`updated_by` 写入方）
//!   - 版本号：`catalog_metadata.head_revision`（每次写入前 `+1`，`conversations.revision` 写同一值）
//!   - 消息数：`<wsHash>/<convId>/index.json` 的 `messages`（跳过 `tool` 角色）
//!   - 正文：`<wsHash>/<convId>/messages/<msgId>.json`（`message` 为字符串化 JSON，`extra.isHelperMessage` 过滤辅助消息）
//! - CodeBuddy CLI：`~/.codebuddy/projects/<编码 cwd>/<sessionId>.jsonl`（`type == "message"` 行；
//!   `custom-title` 行为重命名记录；同目录还有 `<sid>.file-rollback.ndjson`、`<sid>/` 侧目录与
//!   `~/.codebuddy/file-history/<sid>/` 文件历史）
//!
//! 写入策略：
//! - 扩展类来源与扩展 catalog 命令保持一致（先递增 `head_revision`、按旧 `revision` 做条件更新、
//!   写 `updated_by`）；旧版只在历史索引里的会话在首次写入时按扩展导入格式补一条目录记录。
//!   既没有目录记录、也无法确定工作区路径的旧版空会话，直接改历史索引（`name` / `nameSource: "user"`）
//!   并把置顶 / 回收站状态记在 `~/.nexum/tool-sessions-state.json`。
//! - CLI 来源：重命名向 `.jsonl` 追加 `custom-title` 记录（清空标题时先备份再去掉旧记录）；
//!   软删把会话文件移入 `~/.nexum/trash/tool-sessions-cli/`，恢复时移回；彻底删除前备份到
//!   `~/.nexum/backups/tool-sessions/`；置顶与暂存元数据记在本地状态文件。
//! - 列表按置顶优先、最近消息时间倒序。

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose, Engine as _};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::db;
use crate::paths;
use crate::sessions::{
    clean_user_text, content_text, paginate_transcript, parse_transcript, strip_blocks,
};

pub const SOURCE_VSCODE_EXT: &str = "vscode-ext";
pub const SOURCE_CODEBUDDY_IDE: &str = "codebuddy-ide";
pub const SOURCE_CODEBUDDY_CLI: &str = "codebuddy-cli";

// ---------------------------------------------------------------------------
// 工具来源适配器表
//
// 每个工具来源（VS Code 插件 / CodeBuddy IDE / CodeBuddy CLI）都在这里声明一行：
// 展示标签、扩展目录段，以及 list / transcript / update / delete / restore / migrate
// 六类操作的具体实现。新增来源 = 加一行 + 若干实现函数，上层命令与校验逻辑零改动。
// ---------------------------------------------------------------------------

type TranscriptFn = fn(&str, &str, Option<usize>, Option<usize>) -> Result<Value, String>;

struct ToolAdapter {
    source: &'static str,
    label: &'static str,
    /// 扩展类来源在扩展数据根下的目录段（`VSCode` / `CodeBuddyIDE`），CLI 来源为 None。
    segment: Option<&'static str>,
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
        segment: Some("VSCode"),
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
        segment: Some("CodeBuddyIDE"),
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
        segment: None,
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

// --- CLI 侧薄包装：把统一签名收敛到既有实现（CLI 实现本身不依赖 source） ---

fn list_cli_ad(_source: &str, env: &ToolEnv) -> Result<Value, String> {
    list_cli(env)
}

fn update_cli_ad(
    env: &ToolEnv,
    _source: &str,
    session_key: &str,
    patch: &Value,
) -> Result<Value, String> {
    update_cli_at(env, session_key, patch)
}

fn restore_cli_ad(env: &ToolEnv, _source: &str, session_keys: &[String]) -> Result<Value, String> {
    restore_cli(env, session_keys)
}

fn migrate_cli_ad(
    env: &ToolEnv,
    _source: &str,
    session_id: &str,
    new_ws: &str,
) -> Result<Value, String> {
    migrate_cli(env, session_id, new_ws)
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
    Ok(transcript_ext(source, uid, ns, ws, conv_id, before, limit))
}

fn transcript_cli_ad(
    _source: &str,
    session_key: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    let parts: Vec<&str> = session_key.split('|').collect();
    let (ns, conv_id) = (parts[2], parts[4]);
    if ns.is_empty() || conv_id.is_empty() {
        return Err("会话 id 缺少定位信息".to_string());
    }
    let env = ToolEnv::real();
    Ok(transcript_cli_at(&env.cli_projects, ns, conv_id, before, limit))
}

// --- delete 侧适配：解析 / 去重 + 软删或硬删（备份标签来源不同） ---

fn delete_ext_ad(
    env: &ToolEnv,
    source: &str,
    session_keys: &[String],
    hard: bool,
) -> Result<Value, String> {
    let mut keys: Vec<ExtKey> = Vec::with_capacity(session_keys.len());
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_ext_key(source, raw)?;
        if seen.insert(format!("{}|{}|{}|{}", key.uid, key.ns, key.ws, key.conv_id)) {
            keys.push(key);
        }
    }
    if hard {
        let backup_dir = env.new_backup_dir("ext-delete");
        hard_delete_ext(env, source, &keys, &backup_dir)
    } else {
        soft_delete_ext(env, source, &keys)
    }
}

fn delete_cli_ad(
    env: &ToolEnv,
    _source: &str,
    session_keys: &[String],
    hard: bool,
) -> Result<Value, String> {
    let mut keys: Vec<CliKey> = Vec::with_capacity(session_keys.len());
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_cli_key(raw)?;
        if seen.insert(format!("{}|{}", key.proj, key.sid)) {
            keys.push(key);
        }
    }
    if hard {
        let backup_dir = env.new_backup_dir("cli-delete");
        hard_delete_cli(env, &keys, &backup_dir)
    } else {
        soft_delete_cli(env, &keys)
    }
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

    /// 每次操作独立的备份目录（时间戳 + 标签，避免同一秒内覆盖）。
    fn new_backup_dir(&self, tag: &str) -> PathBuf {
        let stamp = format!(
            "{}-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S"),
            db::now_ms().rem_euclid(1000)
        );
        self.backup_root.join(format!("{stamp}-{tag}"))
    }
}

/// 本地状态文件结构（`~/.nexum/tool-sessions-state.json`）：
/// - `sessions[<复合 id>]`：扩展旧版索引会话的 `customTitle` / `baseName` / `pinned` / `pinnedAt` /
///   `deletedAt` / `stash`（软删时从历史索引摘下来的原始条目），以及 CLI 会话的 `pinned` / `pinnedAt`；
/// - `cliTrash[<复合 id>]`：CLI 软删会话的元数据快照与在其回收站目录里的位置。
fn empty_local_state() -> Value {
    json!({ "version": 1, "sessions": {}, "cliTrash": {} })
}

fn load_local_state(path: &Path) -> Value {
    let mut state = read_json(path)
        .filter(|v| v.is_object())
        .unwrap_or_else(empty_local_state);
    if let Some(obj) = state.as_object_mut() {
        obj.entry("version".to_string()).or_insert(json!(1));
        for key in ["sessions", "cliTrash"] {
            if !obj.get(key).map(Value::is_object).unwrap_or(false) {
                obj.insert(key.to_string(), json!({}));
            }
        }
    }
    state
}

fn save_local_state(path: &Path, state: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建本地会话状态目录失败：{e}"))?;
    }
    write_json_atomic(path, state)
}

fn state_get<'a>(state: &'a Value, section: &str, key: &str) -> Option<&'a Value> {
    state.get(section).and_then(|m| m.get(key))
}

/// 取出（必要时创建）本地状态里的一个条目。
fn state_entry<'a>(state: &'a mut Value, section: &str, key: &str) -> &'a mut Value {
    let obj = state.as_object_mut().expect("state 必须是对象");
    let sec = obj
        .entry(section.to_string())
        .or_insert_with(|| json!({}));
    if !sec.is_object() {
        *sec = json!({});
    }
    let map = sec.as_object_mut().expect("section 必须是对象");
    map.entry(key.to_string()).or_insert_with(|| json!({}));
    map.get_mut(key).expect("条目必须存在")
}

fn state_remove(state: &mut Value, section: &str, key: &str) -> bool {
    state
        .get_mut(section)
        .and_then(|v| v.as_object_mut())
        .map(|m| m.remove(key).is_some())
        .unwrap_or(false)
}

fn ext_segment(source: &str) -> Option<&'static str> {
    adapter_for(source).and_then(|a| a.segment)
}

fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 取路径最后一段作为展示名（避免界面暴露完整路径）。
fn last_segment(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if last.is_empty() {
        trimmed.to_string()
    } else {
        last.to_string()
    }
}

/// 统一时间戳：兼容毫秒整数、数字字符串与 ISO 8601 字符串。
fn parse_ts(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => {
            let t = s.trim();
            if let Ok(n) = t.parse::<i64>() {
                n
            } else {
                chrono::DateTime::parse_from_rfc3339(t)
                    .map(|d| d.timestamp_millis())
                    .unwrap_or(0)
            }
        }
        _ => 0,
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// 账号（uid）展示名：`default` 是扩展未登录时的默认命名空间。
fn uid_label(uid: &str) -> String {
    if uid.eq_ignore_ascii_case("default") {
        "默认（未登录）".to_string()
    } else if uid.eq_ignore_ascii_case("Public") {
        "公共".to_string()
    } else {
        uid.to_string()
    }
}

/// 扩展的命名空间有时是 base64 编码的工作区路径（如 `default` 账号）。
fn decode_ns_workspace(ns: &str) -> Option<String> {
    if ns.is_empty() || ns.len() > 512 {
        return None;
    }
    let bytes = general_purpose::STANDARD
        .decode(ns)
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(ns))
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let text = text.trim().to_string();
    let looks_like_path = !text.is_empty()
        && text.len() < 400
        && !text.chars().any(|c| c.is_control())
        && (text.contains('/') || text.contains('\\') || text.contains(':'));
    looks_like_path.then_some(text)
}

/// 从扩展用户消息里提取 `Workspace Folder:` 提示（工作区路径缺失时兜底）。
fn extract_workspace_hint(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("Workspace Folder:") {
            let p = rest.trim();
            if !p.is_empty() {
                return Some(p.to_string());
            }
        }
    }
    None
}

/// 清洗扩展用户消息：去掉客户端注入的上下文块，优先取 `<user_query>` 里的真实提问。
fn clean_ext_user_text(raw: &str) -> String {
    let mut s = raw.to_string();
    for (open, close) in [
        ("<user_info>", "</user_info>"),
        ("<project_context>", "</project_context>"),
        ("<additional_data>", "</additional_data>"),
        ("<cb_summary>", "</cb_summary>"),
        (
            "<conversation_history_summary>",
            "</conversation_history_summary>",
        ),
        ("<previous_tool_call>", "</previous_tool_call>"),
        (
            "<previous_assistant_message>",
            "</previous_assistant_message>",
        ),
        ("<previous_user_message>", "</previous_user_message>"),
    ] {
        s = strip_blocks(&s, open, close);
    }
    clean_user_text(&s).trim().to_string()
}

/// 扩展 `codebuddy.db` 中一条会话的目录元数据。
#[derive(Clone)]
struct ExtDbMeta {
    workspace: Option<String>,
    #[allow(dead_code)]
    display_name: Option<String>,
    title: Option<String>,
    custom_title: Option<String>,
    pinned: bool,
    pinned_at: Option<i64>,
    deleted_at: Option<i64>,
    archived_at: Option<i64>,
    revision: i64,
    created_at: i64,
    last_message_at: i64,
    #[allow(dead_code)]
    runtime_provider: String,
}

/// 读取扩展 `codebuddy.db` 的会话元数据：`convId -> ExtDbMeta`。
/// 只读打开；数据库不存在 / 被占用 / 结构不同时静默返回空表。
fn load_ext_db_meta(db: &Path) -> HashMap<String, ExtDbMeta> {
    let mut out = HashMap::new();
    if !db.is_file() {
        return out;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db, flags) else {
        return out;
    };
    let full = conn.prepare(
        "SELECT id, workspace, workspace_display_name, title, custom_title, pinned, pinned_at, \
         deleted_at, archived_at, revision, created_at, last_message_at, runtime_provider \
         FROM conversations",
    );
    if let Ok(mut stmt) = full {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                ExtDbMeta {
                    workspace: r.get::<_, Option<String>>(1)?,
                    display_name: r.get::<_, Option<String>>(2)?,
                    title: r.get::<_, Option<String>>(3)?,
                    custom_title: r.get::<_, Option<String>>(4)?,
                    pinned: r.get::<_, i64>(5)? != 0,
                    pinned_at: r.get::<_, Option<i64>>(6)?,
                    deleted_at: r.get::<_, Option<i64>>(7)?,
                    archived_at: r.get::<_, Option<i64>>(8)?,
                    revision: r.get::<_, i64>(9)?,
                    created_at: r.get::<_, Option<i64>>(10)?.unwrap_or(0),
                    last_message_at: r.get::<_, Option<i64>>(11)?.unwrap_or(0),
                    runtime_provider: r
                        .get::<_, Option<String>>(12)?
                        .unwrap_or_else(|| EXT_IDE_MAIN_RUNTIME_PROVIDER.to_string()),
                },
            ))
        }) {
            for (id, meta) in rows.flatten() {
                out.insert(id, meta);
            }
        }
        return out;
    }
    // 旧版本数据库可能没有这些列，退回最小字段
    if let Ok(mut stmt) = conn.prepare("SELECT id, workspace FROM conversations") {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
            ))
        }) {
            for (id, workspace) in rows.flatten() {
                out.insert(
                    id,
                    ExtDbMeta {
                        workspace,
                        display_name: None,
                        title: None,
                        custom_title: None,
                        pinned: false,
                        pinned_at: None,
                        deleted_at: None,
                        archived_at: None,
                        revision: 0,
                        created_at: 0,
                        last_message_at: 0,
                        runtime_provider: EXT_IDE_MAIN_RUNTIME_PROVIDER.to_string(),
                    },
                );
            }
        }
    }
    out
}

/// 扩展单条消息文件解析结果。
struct ExtMessage {
    role: String,
    text: String,
    timestamp: i64,
    helper: bool,
}

/// 解析 `messages/<id>.json`：外层 JSON 的 `message` 是字符串化 JSON，需要二次解析。
fn read_ext_message(conv_dir: &Path, msg_id: &str) -> Option<ExtMessage> {
    let path = conv_dir.join("messages").join(format!("{msg_id}.json"));
    let outer = read_json(&path)?;
    let extra = match outer.get("extra") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok(),
        Some(v @ Value::Object(_)) => Some(v.clone()),
        _ => None,
    };
    let helper = extra
        .as_ref()
        .and_then(|e| e.get("isHelperMessage"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let outer_role = outer
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let inner = match outer.get("message") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok()?,
        Some(v @ Value::Object(_)) => v.clone(),
        _ => return None,
    };
    let role = inner
        .get("role")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or(outer_role);
    let text = match inner.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => {
            let mut parts: Vec<String> = Vec::new();
            for b in blocks {
                let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match ty {
                    "text" | "input_text" | "output_text" => {
                        if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                            if !t.trim().is_empty() {
                                parts.push(t.to_string());
                            }
                        }
                    }
                    "image" | "input_image" => parts.push("[图片]".to_string()),
                    // reasoning / tool-call / tool-result 等不进入只读对话视图
                    _ => {}
                }
            }
            parts.join("\n\n")
        }
        _ => String::new(),
    };
    Some(ExtMessage {
        role,
        text,
        timestamp: parse_ts(outer.get("createdAt")),
        helper,
    })
}

/// 会话 `index.json` 摘要：`(消息条数, 首条用户消息 id)`。
fn read_conv_index(conv_dir: &Path) -> (usize, Option<String>) {
    let Some(index) = read_json(&conv_dir.join("index.json")) else {
        return (0, None);
    };
    let Some(msgs) = index.get("messages").and_then(|v| v.as_array()) else {
        return (0, None);
    };
    let mut count = 0usize;
    let mut first_user: Option<String> = None;
    for m in msgs {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("");
        if role == "user" || role == "assistant" {
            count += 1;
        }
        if role == "user" && first_user.is_none() {
            if let Some(id) = m.get("id").and_then(|v| v.as_str()) {
                if !id.is_empty() {
                    first_user = Some(id.to_string());
                }
            }
        }
    }
    (count, first_user)
}

fn composite_key(source: &str, uid: &str, ns: &str, ws: &str, conv_id: &str) -> String {
    format!("{source}|{uid}|{ns}|{ws}|{conv_id}")
}

fn list_ext(source: &str, env: &ToolEnv) -> Result<Value, String> {
    let Some(root) = env.ext_root.as_deref() else {
        return Ok(json!({
            "source": source,
            "sourceLabel": source_label(source),
            "found": false,
            "root": null,
            "total": 0,
            "sessions": [],
        }));
    };
    list_ext_at(source, root, &env.cli_projects, &env.state_path)
}

fn list_ext_at(
    source: &str,
    root: &Path,
    cli_projects: &Path,
    state_path: &Path,
) -> Result<Value, String> {
    let segment = ext_segment(source).unwrap_or("VSCode");
    let state = load_local_state(state_path);
    let sessions_state = state.get("sessions").and_then(|v| v.as_object());
    let mut sessions: Vec<Value> = Vec::new();
    let mut total_convs = 0usize;

    if root.is_dir() {
        let mut uid_dirs: Vec<PathBuf> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        uid_dirs.sort();
        for uid_dir in uid_dirs {
            let uid = uid_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if uid.is_empty() || uid.eq_ignore_ascii_case("Public") {
                continue;
            }
            let seg_dir = uid_dir.join(segment);
            if !seg_dir.is_dir() {
                continue;
            }
            let db_meta = load_ext_db_meta(&seg_dir.join("codebuddy.db"));
            let mut ns_dirs: Vec<PathBuf> = std::fs::read_dir(&seg_dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            ns_dirs.sort();
            // 该账号下已有的命名空间目录（真实数据里 ns 就是 uid 本身）；db-only 会话复用第一个，
            // 保证 session_key 与后续写操作（编辑 / 删除 / 迁移）在同一套定位规则下。
            // 优先选「非工作区路径编码」的命名空间（如 uid 本身），避免多 ns 并存时
            // db-only 会话挂到 base64 工作区 ns，导致后续迁移重算 ns 出错。
            let ns_default = ns_dirs
                .iter()
                .find_map(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .filter(|s| decode_ns_workspace(s).is_none())
                        .map(str::to_string)
                })
                .or_else(|| {
                    ns_dirs
                        .iter()
                        .find_map(|p| p.file_name().and_then(|s| s.to_str()).map(str::to_string))
                })
                .unwrap_or_else(|| uid.clone());
            for ns_dir in ns_dirs {
                let ns = ns_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let history = ns_dir.join("history");
                if !history.is_dir() {
                    continue;
                }
                let ns_workspace = decode_ns_workspace(&ns);
                let mut ws_dirs: Vec<PathBuf> = std::fs::read_dir(&history)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                ws_dirs.sort();
                for ws_dir in ws_dirs {
                    let ws = ws_dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    let Some(index) = read_json(&ws_dir.join("index.json")) else {
                        continue;
                    };
                    let Some(convs) = index.get("conversations").and_then(|v| v.as_array()) else {
                        continue;
                    };
                    let mut conv_list: Vec<Value> = convs.clone();
                    // 追加本地暂存（软删）的旧版索引会话，便于在回收站里查看 / 恢复 / 彻底删除
                    let prefix = format!("{source}|{uid}|{ns}|{ws}|");
                    if let Some(map) = sessions_state {
                        for (k, ov) in map {
                            if !k.starts_with(&prefix) {
                                continue;
                            }
                            let Some(stash) = ov.get("stash").filter(|v| v.is_object()) else {
                                continue;
                            };
                            let stash_id = stash.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            if stash_id.is_empty() {
                                continue;
                            }
                            if conv_list
                                .iter()
                                .any(|c| c.get("id").and_then(|v| v.as_str()) == Some(stash_id))
                            {
                                continue;
                            }
                            conv_list.push(stash.clone());
                        }
                    }
                    for conv in &conv_list {
                        let Some(conv_id) = conv
                            .get("id")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        else {
                            continue;
                        };
                        total_convs += 1;
                        let meta = db_meta.get(conv_id);
                        let conv_dir = ws_dir.join(conv_id);
                        let (msg_count, first_user_id) = read_conv_index(&conv_dir);
                        let idx_name = conv
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let idx_is_custom = conv.get("nameSource").and_then(|v| v.as_str())
                            == Some("user")
                            && !idx_name.is_empty();
                        let mut db_title = meta
                            .and_then(|m| m.title.as_deref())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let mut workspace = meta
                            .and_then(|m| m.workspace.clone())
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| ns_workspace.clone());
                        let session_key = composite_key(source, &uid, &ns, &ws, conv_id);
                        let ov = sessions_state.and_then(|m| m.get(&session_key));
                        let mut first_user_text: Option<String> = None;
                        if (idx_name.is_empty() && db_title.is_none())
                            || workspace.is_none()
                            || idx_is_custom
                        {
                            if let Some(mid) = first_user_id.as_deref() {
                                if let Some(msg) = read_ext_message(&conv_dir, mid) {
                                    if workspace.is_none() {
                                        workspace = extract_workspace_hint(&msg.text);
                                    }
                                    let cleaned = clean_ext_user_text(&msg.text);
                                    if !cleaned.is_empty() {
                                        first_user_text = Some(cleaned);
                                    }
                                }
                            }
                        }
                        let first_line_title = first_user_text
                            .as_deref()
                            .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                            .filter(|t| !t.is_empty());
                        // 自动（默认）标题：历史索引的自动名 → 扩展目录标题 → 首条用户消息
                        let mut auto_title = if idx_is_custom {
                            None
                        } else if !idx_name.is_empty() {
                            Some(idx_name.clone())
                        } else {
                            db_title.clone()
                        };
                        if auto_title.is_none() {
                            auto_title = ov
                                .and_then(|v| v.get("baseName"))
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                        }
                        if auto_title.is_none() {
                            auto_title = db_title.take().or_else(|| first_line_title.clone());
                        }
                        let auto_title = auto_title.unwrap_or_else(|| "未命名会话".to_string());
                        let db_custom = meta
                            .and_then(|m| m.custom_title.as_deref())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let local_custom = ov
                            .and_then(|v| v.get("customTitle"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        // 目录记录中的 custom_title 优先；旧版仅索引会话使用索引 nameSource=user / 本地记录
                        let custom_title = if meta.is_some() {
                            db_custom
                        } else {
                            local_custom.or_else(|| idx_is_custom.then(|| idx_name.clone()))
                        };
                        let title = custom_title.clone().unwrap_or_else(|| auto_title.clone());
                        let created_at = parse_ts(conv.get("createdAt"));
                        let mut last_message_at = parse_ts(conv.get("lastMessageAt"));
                        if last_message_at <= 0 {
                            last_message_at = created_at;
                        }
                        let cwd_label = workspace.as_deref().map(last_segment);
                        let model = conv
                            .get("selectedModelId")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string);
                        let kind = conv
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("craft")
                            .to_string();
                        let (pinned, pinned_at, deleted_at, archived) = match meta {
                            Some(m) => (
                                m.pinned,
                                m.pinned_at,
                                m.deleted_at,
                                m.archived_at.is_some(),
                            ),
                            None => (
                                ov.and_then(|v| v.get("pinned"))
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false),
                                ov.and_then(|v| v.get("pinnedAt")).and_then(|v| v.as_i64()),
                                ov.and_then(|v| v.get("deletedAt")).and_then(|v| v.as_i64()),
                                false,
                            ),
                        };
                        sessions.push(json!({
                            "id": session_key,
                            "convId": conv_id,
                            "source": source,
                            "uid": uid,
                            "accountLabel": uid_label(&uid),
                            "title": title,
                            "rawTitle": auto_title,
                            "customTitle": custom_title,
                            "workspace": workspace,
                            "cwdLabel": cwd_label,
                            "workspaceHash": ws,
                            "createdAt": created_at,
                            "lastMessageAt": last_message_at,
                            "messageCount": msg_count,
                            "type": kind,
                            "model": model,
                            "pinned": pinned,
                            "pinnedAt": pinned_at,
                            "deletedAt": deleted_at,
                            "archived": archived,
                            "dbBacked": meta.is_some(),
                            "dirExists": conv_dir.is_dir(),
                            "canEdit": true,
                        }));
                    }
                }
            }

            // 插件 5.1（catalog 版）会话：目录记录只在 `codebuddy.db`，正文在
            // `~/.codebuddy/projects/<cwd 编码>/<convId>.jsonl`，旧版 `history` 索引里没有条目。
            // 按 db 行补录，保证 5.1 会话在会话管理 / 空间归属 / 去重里统一可见。
            if !db_meta.is_empty() {
                let mut known_ids: HashSet<String> = sessions
                    .iter()
                    .filter(|s| s.get("uid").and_then(Value::as_str) == Some(uid.as_str()))
                    .filter_map(|s| {
                        s.get("convId").and_then(Value::as_str).map(str::to_string)
                    })
                    .collect();
                let mut db_ids: Vec<&String> = db_meta.keys().collect();
                db_ids.sort();
                for conv_id in db_ids {
                    if !known_ids.insert(conv_id.clone()) {
                        continue;
                    }
                    let meta = &db_meta[conv_id];
                    let Some(workspace) = meta
                        .workspace
                        .clone()
                        .map(|w| w.trim().to_string())
                        .filter(|w| !w.is_empty())
                    else {
                        continue;
                    };
                    let ws = ext_workspace_hash(&workspace);
                    let ns = ns_default.clone();
                    let session_key = composite_key(source, &uid, &ns, &ws, conv_id);
                    let jsonl = ext_jsonl_path(cli_projects, &workspace, conv_id);
                    let jsonl_exists = jsonl.is_file();
                    let conv_dir = root
                        .join(&uid)
                        .join(segment)
                        .join(&ns)
                        .join("history")
                        .join(&ws)
                        .join(conv_id);
                    let cli = if jsonl_exists {
                        Some(scan_cli_session(&jsonl))
                    } else {
                        None
                    };
                    let (msg_count, first_line_title) = match &cli {
                        Some(info) => (
                            info.message_count,
                            info.first_user_text
                                .as_deref()
                                .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                                .filter(|t| !t.is_empty()),
                        ),
                        None => {
                            let (count, first_id) = read_conv_index(&conv_dir);
                            let title = first_id
                                .and_then(|mid| read_ext_message(&conv_dir, &mid))
                                .map(|m| clean_ext_user_text(&m.text))
                                .map(|t| {
                                    let first = t.lines().next().unwrap_or(t.as_str()).to_string();
                                    truncate_chars(&first, 60)
                                })
                                .filter(|t| !t.is_empty());
                            (count, title)
                        }
                    };
                    let custom_title = meta
                        .custom_title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let db_title = meta
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let cli_title = cli.as_ref().and_then(|i| i.title.clone());
                    let auto_title = db_title
                        .or(cli_title)
                        .or(first_line_title)
                        .unwrap_or_else(|| "未命名会话".to_string());
                    let title = custom_title.clone().unwrap_or_else(|| auto_title.clone());
                    let mut created_at = meta.created_at;
                    if created_at <= 0 {
                        created_at = cli.as_ref().map(|i| i.created_at).unwrap_or(0);
                    }
                    let mut last_message_at = meta.last_message_at;
                    if last_message_at <= 0 {
                        last_message_at = cli.as_ref().map(|i| i.last_ts).unwrap_or(created_at);
                    }
                    if last_message_at <= 0 {
                        last_message_at = created_at;
                    }
                    sessions.push(json!({
                        "id": session_key,
                        "convId": conv_id,
                        "source": source,
                        "uid": uid,
                        "accountLabel": uid_label(&uid),
                        "title": title,
                        "rawTitle": auto_title,
                        "customTitle": custom_title,
                        "workspace": workspace,
                        "cwdLabel": last_segment(&workspace),
                        "workspaceHash": ws,
                        "createdAt": created_at,
                        "lastMessageAt": last_message_at,
                        "messageCount": msg_count,
                        "type": "craft",
                        "model": Value::Null,
                        "pinned": meta.pinned,
                        "pinnedAt": meta.pinned_at,
                        "deletedAt": meta.deleted_at,
                        "archived": meta.archived_at.is_some(),
                        "dbBacked": true,
                        "dirExists": jsonl_exists || conv_dir.is_dir(),
                        "canEdit": true,
                    }));
                }
            }
        }
    }

    // 同一条会话可能因为历史迁移残留，同时挂在多个哈希目录的索引里（旧的那条往往
    // 读不到正文、也没有工作区）。按 convId 去重：优先保留「正文目录存在 > 有工作区 > 有目录记录」
    // 的那一份，避免列表里出现重复 / 空壳会话。
    fn rank(s: &Value) -> (bool, bool, bool) {
        (
            s.get("dirExists").and_then(Value::as_bool).unwrap_or(false),
            s.get("workspace")
                .and_then(Value::as_str)
                .map(|w| !w.trim().is_empty())
                .unwrap_or(false),
            s.get("dbBacked").and_then(Value::as_bool).unwrap_or(false),
        )
    }
    // P1：去重 key 必须带 uid（与上方按 uid 过滤的 known_ids 同源），避免多账号同 cid 被合并
    let mut best: HashMap<(String, String), Value> = HashMap::new();
    for s in sessions {
        let id = s
            .get("convId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            continue;
        }
        let uid = s
            .get("uid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match best.get(&(uid.clone(), id.clone())) {
            Some(prev) if rank(prev) >= rank(&s) => {}
            _ => {
                best.insert((uid, id), s);
            }
        }
    }
    let mut sessions: Vec<Value> = best.into_values().collect();

    sessions.sort_by(|a, b| {
        let pa = a["pinned"].as_bool().unwrap_or(false);
        let pb = b["pinned"].as_bool().unwrap_or(false);
        pb.cmp(&pa)
            .then_with(|| {
                let ta = a["lastMessageAt"].as_i64().unwrap_or(0);
                let tb = b["lastMessageAt"].as_i64().unwrap_or(0);
                tb.cmp(&ta)
            })
            .then_with(|| {
                a.get("uid")
                    .and_then(Value::as_str)
                    .cmp(&b.get("uid").and_then(Value::as_str))
            })
            .then_with(|| {
                a.get("id")
                    .and_then(Value::as_str)
                    .cmp(&b.get("id").and_then(Value::as_str))
            })
    });
    Ok(json!({
        "source": source,
        "sourceLabel": source_label(source),
        "found": !sessions.is_empty(),
        "root": root.to_string_lossy().to_string(),
        "total": sessions.len(),
        "conversationDirs": total_convs,
        "sessions": sessions,
    }))
}

struct CliInfo {
    title: Option<String>,
    custom_title: Option<String>,
    cwd: Option<String>,
    created_at: i64,
    last_ts: i64,
    message_count: usize,
    first_user_text: Option<String>,
}

/// 扫描单个 CLI 会话 jsonl：只解析 `session-meta` / `ai-title` / `custom-title` / `message` 行。
fn scan_cli_session(path: &Path) -> CliInfo {
    let mut info = CliInfo {
        title: None,
        custom_title: None,
        cwd: None,
        created_at: 0,
        last_ts: 0,
        message_count: 0,
        first_user_text: None,
    };
    let Ok(file) = std::fs::File::open(path) else {
        return info;
    };
    let mut reader = BufReader::with_capacity(256 * 1024, file);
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
        let maybe_custom = trimmed.contains("custom-title");
        let is_meta = trimmed.contains("\"type\":\"session-meta\"");
        let is_title = trimmed.contains("\"type\":\"ai-title\"");
        let is_msg = trimmed.contains("\"type\":\"message\"");
        if !is_meta && !is_title && !is_msg && !maybe_custom {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match obj.get("type").and_then(|v| v.as_str()) {
            Some("session-meta") => {
                if info.cwd.is_none() {
                    info.cwd = obj
                        .get("cwd")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                continue;
            }
            Some("custom-title") => {
                // 取最后一条非空的 custom-title（与扩展 / CLI 读取规则一致）
                if let Some(t) = obj
                    .get("customTitle")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    info.custom_title = Some(t.to_string());
                }
                if info.cwd.is_none() {
                    info.cwd = obj
                        .get("cwd")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                continue;
            }
            Some("ai-title") => {
                if info.title.is_none() {
                    let title = obj
                        .get("title")
                        .and_then(|v| v.as_str())
                        .or_else(|| obj.get("aiTitle").and_then(|v| v.as_str()))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    info.title = title;
                }
                if info.cwd.is_none() {
                    info.cwd = obj
                        .get("cwd")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                continue;
            }
            Some("message") => {}
            _ => continue,
        }
        // message 行
        let role = obj.get("role").and_then(|v| v.as_str()).unwrap_or("");
        let ts = parse_ts(obj.get("timestamp"));
        if ts > 0 {
            if info.created_at == 0 {
                info.created_at = ts;
            }
            info.last_ts = ts;
        }
        if role == "user" || role == "assistant" {
            info.message_count += 1;
        }
        if role == "user" && info.first_user_text.is_none() {
            let raw = obj.get("content").map(content_text).unwrap_or_default();
            let cleaned = clean_user_text(&raw);
            if !cleaned.trim().is_empty() {
                info.first_user_text = Some(cleaned.trim().to_string());
            }
        }
    }
    info
}

/// CLI 会话的自动标题：`ai-title` → 首条用户消息 → 未命名会话。
fn cli_auto_title(info: &CliInfo) -> String {
    info.title
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| {
            info.first_user_text
                .as_deref()
                .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
                .filter(|t| !t.is_empty())
        })
        .unwrap_or_else(|| "未命名会话".to_string())
}

fn list_cli(env: &ToolEnv) -> Result<Value, String> {
    let root = &env.cli_projects;
    let state = load_local_state(&env.state_path);
    let sessions_state = state.get("sessions").and_then(|v| v.as_object());
    let mut sessions: Vec<Value> = Vec::new();
    if root.is_dir() {
        let mut proj_dirs: Vec<PathBuf> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        proj_dirs.sort();
        for proj_dir in proj_dirs {
            let proj = proj_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let mut files: Vec<PathBuf> = std::fs::read_dir(&proj_dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .filter(|p| {
                    p.extension()
                        .and_then(|s| s.to_str())
                        .map(|e| e.eq_ignore_ascii_case("jsonl"))
                        .unwrap_or(false)
                })
                .filter(|p| {
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    !name.contains("file-rollback")
                })
                .collect();
            files.sort();
            for file in files {
                let Some(sid) = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let info = scan_cli_session(&file);
                if info.message_count == 0
                    && info.title.is_none()
                    && info.custom_title.is_none()
                {
                    continue;
                }
                let cwd_label = info.cwd.as_deref().map(last_segment);
                let auto_title = cli_auto_title(&info);
                let custom_title = info.custom_title.clone().filter(|t| !t.is_empty());
                let title = custom_title
                    .clone()
                    .unwrap_or_else(|| auto_title.clone());
                let created_at = if info.created_at > 0 {
                    info.created_at
                } else {
                    info.last_ts
                };
                let mtime = std::fs::metadata(&file)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let last_message_at = if info.last_ts > 0 {
                    info.last_ts
                } else {
                    mtime
                };
                let key = composite_key(SOURCE_CODEBUDDY_CLI, "", &proj, "", sid);
                let ov = sessions_state.and_then(|m| m.get(&key));
                let pinned = ov
                    .and_then(|v| v.get("pinned"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let pinned_at = ov.and_then(|v| v.get("pinnedAt")).and_then(|v| v.as_i64());
                sessions.push(json!({
                    "id": key,
                    "convId": sid,
                    "source": SOURCE_CODEBUDDY_CLI,
                    "uid": "",
                    "accountLabel": "本机",
                    "title": title,
                    "rawTitle": auto_title,
                    "customTitle": custom_title,
                    "workspace": info.cwd,
                    "cwdLabel": cwd_label,
                    "workspaceHash": proj,
                    "createdAt": created_at,
                    "lastMessageAt": last_message_at,
                    "messageCount": info.message_count,
                    "type": "craft",
                    "model": null,
                    "pinned": pinned,
                    "pinnedAt": pinned_at,
                    "deletedAt": null,
                    "archived": false,
                    "dbBacked": false,
                    "canEdit": true,
                }));
            }
        }
    }
    // 回收站里的 CLI 会话（文件已移入 Nexum 回收站目录，列表里用快照展示）
    if let Some(trash) = state.get("cliTrash").and_then(|v| v.as_object()) {
        for (key, t) in trash {
            let Some(sid) = t.get("sid").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(proj) = t.get("proj").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
            else {
                continue;
            };
            let custom_title = t
                .get("customTitle")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let raw_title = t
                .get("rawTitle")
                .and_then(|v| v.as_str())
                .unwrap_or("未命名会话")
                .to_string();
            let title = custom_title.clone().unwrap_or_else(|| raw_title.clone());
            let ov = sessions_state.and_then(|m| m.get(key));
            let workspace = t.get("workspace").and_then(|v| v.as_str());
            sessions.push(json!({
                "id": key,
                "convId": sid,
                "source": SOURCE_CODEBUDDY_CLI,
                "uid": "",
                "accountLabel": "本机",
                "title": title,
                "rawTitle": raw_title,
                "customTitle": custom_title,
                "workspace": workspace,
                "cwdLabel": workspace.map(last_segment),
                "workspaceHash": proj,
                "createdAt": t.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(0),
                "lastMessageAt": t.get("lastMessageAt").and_then(|v| v.as_i64()).unwrap_or(0),
                "messageCount": t.get("messageCount").and_then(|v| v.as_u64()).unwrap_or(0),
                "type": t.get("type").and_then(|v| v.as_str()).unwrap_or("craft"),
                "model": null,
                "pinned": ov.and_then(|v| v.get("pinned")).and_then(|v| v.as_bool()).unwrap_or(false),
                "pinnedAt": ov.and_then(|v| v.get("pinnedAt")).and_then(|v| v.as_i64()),
                "deletedAt": t.get("deletedAt").and_then(|v| v.as_i64()),
                "archived": false,
                "dbBacked": false,
                "canEdit": true,
            }));
        }
    }
    sessions.sort_by(|a, b| {
        let pa = a["pinned"].as_bool().unwrap_or(false);
        let pb = b["pinned"].as_bool().unwrap_or(false);
        pb.cmp(&pa).then_with(|| {
            let ta = a["lastMessageAt"].as_i64().unwrap_or(0);
            let tb = b["lastMessageAt"].as_i64().unwrap_or(0);
            tb.cmp(&ta)
        })
    });
    Ok(json!({
        "source": SOURCE_CODEBUDDY_CLI,
        "sourceLabel": source_label(SOURCE_CODEBUDDY_CLI),
        "found": !sessions.is_empty(),
        "root": root.to_string_lossy().to_string(),
        "total": sessions.len(),
        "sessions": sessions,
    }))
}

/// 列出某个工具平台的本地会话（按置顶优先、最近消息时间倒序）。
pub fn list(source: &str) -> Result<Value, String> {
    let env = ToolEnv::real();
    let src = source.trim();
    match adapter_for(src) {
        Some(ad) => (ad.list)(src, &env),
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

fn tool_transcript_payload(
    source: &str,
    session_id: &str,
    found: bool,
    all: Vec<Value>,
    before: Option<usize>,
    limit: Option<usize>,
) -> Value {
    let questions = if before.is_none() {
        crate::sessions::question_index(&all)
    } else {
        Vec::new()
    };
    let (messages, total, has_more, next_cursor) = paginate_transcript(all, before, limit);
    json!({
        "source": source,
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

/// 解析扩展会话正文（全量有效消息，分页交给 [`tool_transcript_payload`]）。
/// 兼容两代存储：插件 5.1 的 `~/.codebuddy/projects/<cwd>/<convId>.jsonl` 优先；
/// 老格式 `history/<ws>/<convId>/messages/*.json` 作为回退。
fn transcript_ext(
    source: &str,
    uid: &str,
    ns: &str,
    ws: &str,
    conv_id: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Value {
    let session_id = composite_key(source, uid, ns, ws, conv_id);
    let Some(root) = ext_data_root() else {
        return tool_transcript_payload(source, &session_id, false, Vec::new(), before, limit);
    };
    let cli_projects = ToolEnv::real().cli_projects;
    transcript_ext_at(&root, &cli_projects, source, uid, ns, ws, conv_id, before, limit)
}

#[allow(clippy::too_many_arguments)]
fn transcript_ext_at(
    root: &Path,
    cli_projects: &Path,
    source: &str,
    uid: &str,
    ns: &str,
    ws: &str,
    conv_id: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Value {
    let session_id = composite_key(source, uid, ns, ws, conv_id);
    // 5.1：正文已转为 jsonl（与 CLI 同一套解析器）；与 list_ext_at 同源按归属精确命中，
    // 避免同 cid 多份 jsonl（迁移残留 / 跨 uid / CLI 共享）串台。
    let workspace = ext_workspace_of_conv(root, source, uid, ns, ws, conv_id);
    if let Some(jsonl) = resolve_ext_jsonl(cli_projects, workspace.as_deref(), conv_id) {
        let all = match std::fs::File::open(&jsonl) {
            Ok(f) => crate::sessions::parse_transcript(BufReader::with_capacity(256 * 1024, f)),
            Err(_) => Vec::new(),
        };
        return tool_transcript_payload(source, &session_id, true, all, before, limit);
    }
    let segment = ext_segment(source).unwrap_or("VSCode");
    let conv_dir = root
        .join(uid)
        .join(segment)
        .join(ns)
        .join("history")
        .join(ws)
        .join(conv_id);
    if !conv_dir.is_dir() {
        return tool_transcript_payload(source, &session_id, false, Vec::new(), before, limit);
    }
    let index = read_json(&conv_dir.join("index.json"));
    let entries = index
        .as_ref()
        .and_then(|v| v.get("messages"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut all: Vec<Value> = Vec::new();
    for entry in &entries {
        let role_hint = entry.get("role").and_then(|v| v.as_str()).unwrap_or("");
        if role_hint == "tool" {
            continue;
        }
        let Some(mid) = entry
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(msg) = read_ext_message(&conv_dir, mid) else {
            continue;
        };
        if msg.helper || (msg.role != "user" && msg.role != "assistant") {
            continue;
        }
        let text = if msg.role == "user" {
            clean_ext_user_text(&msg.text)
        } else {
            msg.text.trim().to_string()
        };
        if text.is_empty() {
            continue;
        }
        let ts = (msg.timestamp > 0).then_some(msg.timestamp);
        all.push(json!({ "role": msg.role, "text": text, "timestamp": ts }));
    }
    tool_transcript_payload(source, &session_id, true, all, before, limit)
}

/// 解析 CodeBuddy CLI 会话正文（jsonl，复用 WorkBuddy 的 transcript 解析器）。
fn transcript_cli_at(
    projects_root: &Path,
    proj: &str,
    sid: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Value {
    let path = projects_root.join(proj).join(format!("{sid}.jsonl"));
    let all = match std::fs::File::open(&path) {
        Ok(f) => parse_transcript(BufReader::with_capacity(256 * 1024, f)),
        Err(_) => Vec::new(),
    };
    tool_transcript_payload(
        SOURCE_CODEBUDDY_CLI,
        &composite_key(SOURCE_CODEBUDDY_CLI, "", proj, "", sid),
        path.is_file(),
        all,
        before,
        limit,
    )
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
//
// 绝对控制：VS Code 扩展（含只在历史索引里的旧版会话）、CodeBuddy IDE 与 CodeBuddy CLI
// 的会话都可以在 Nexum 中重命名、置顶、软删、恢复与彻底删除。
//   - 扩展目录里有记录（或能确定工作区路径、可按扩展导入格式补建记录）时写入
//     `codebuddy.db`，与扩展 catalog 命令同一套语义（递增 `head_revision`、按旧
//     `revision` 条件更新、`updated_by = nexum`）；
//   - 扩展旧版仅索引会话（没有目录记录、也无法确定工作区路径）直接改 `<ws>/index.json`
//     （`name` / `nameSource: "user"`），自定义标题、置顶与回收站暂存记在
//     `~/.nexum/tool-sessions-state.json`；
//   - CLI 会话重命名向 `<sid>.jsonl` 追加 `custom-title` 记录（清空标题时先备份再移除旧记录），
//     置顶写本地状态，软删把会话文件移入 `~/.nexum/trash/tool-sessions-cli/`，恢复时移回，
//     彻底删除前备份到 `~/.nexum/backups/tool-sessions/`。
// ---------------------------------------------------------------------------

const EXT_UPDATED_BY: &str = "nexum";
/// 旧版 history 目录会话：插件按此 provider 触发 legacy 转换读取旧目录正文。
const EXT_IDE_MAIN_RUNTIME_PROVIDER: &str = "codebuddy-ide-4";
/// 插件 5.1 的 jsonl 正文（`~/.codebuddy/projects/<cwd>/<cid>.jsonl`）对应 `cbc`。
/// 若把 jsonl 正文的会话写成 `codebuddy-ide-4`，插件点开时会去旧 history 做
/// legacy materialization 而失败，列表能显示标题但正文渲染报错。
const EXT_V51_JSONL_RUNTIME_PROVIDER: &str = "cbc";
const MAX_EXT_TITLE_CHARS: usize = 120;
const MAX_CLI_TITLE_CHARS: usize = 200;

fn db_err(e: rusqlite::Error) -> String {
    format!("扩展会话库操作失败：{e}")
}

fn unsupported_source_error(source: &str) -> String {
    format!("不支持的会话来源: {source}")
}

/// 校验路径片段（工作区哈希 / 会话 id），避免拼接路径越出扩展数据目录。
fn safe_segment(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 200
        && !trimmed.starts_with('.')
        && !trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '|' | '*' | '?' | '"' | '<' | '>'))
}

struct ExtKey {
    uid: String,
    ns: String,
    ws: String,
    conv_id: String,
}

fn parse_ext_key(source: &str, session_key: &str) -> Result<ExtKey, String> {
    let key = session_key.trim();
    if key.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != 5 {
        return Err("会话 id 格式无效".to_string());
    }
    if !parts[0].is_empty() && parts[0] != source {
        return Err("会话来源与 id 不匹配".to_string());
    }
    let (uid, ns, ws, conv_id) = (parts[1], parts[2], parts[3], parts[4]);
    if uid.is_empty() || ns.is_empty() || ws.is_empty() || conv_id.is_empty() {
        return Err("会话 id 缺少定位信息".to_string());
    }
    if !safe_segment(uid) || !safe_segment(ws) || !safe_segment(conv_id) {
        return Err("会话 id 中的路径片段无效".to_string());
    }
    Ok(ExtKey {
        uid: uid.to_string(),
        ns: ns.to_string(),
        ws: ws.to_string(),
        conv_id: conv_id.to_string(),
    })
}

struct CliKey {
    proj: String,
    sid: String,
}

fn parse_cli_key(session_key: &str) -> Result<CliKey, String> {
    let key = session_key.trim();
    if key.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != 5 {
        return Err("会话 id 格式无效".to_string());
    }
    if !parts[0].is_empty() && parts[0] != SOURCE_CODEBUDDY_CLI {
        return Err("会话来源与 id 不匹配".to_string());
    }
    let (proj, sid) = (parts[2], parts[4]);
    if proj.is_empty() || sid.is_empty() {
        return Err("会话 id 缺少定位信息".to_string());
    }
    if !safe_segment(proj) || !safe_segment(sid) {
        return Err("会话 id 中的路径片段无效".to_string());
    }
    Ok(CliKey {
        proj: proj.to_string(),
        sid: sid.to_string(),
    })
}

/// 扩展数据库路径：`<root>/<uid>/<VSCode|CodeBuddyIDE>/codebuddy.db`。
fn ext_db_path(root: &Path, source: &str, uid: &str) -> Result<PathBuf, String> {
    let segment = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;
    Ok(root.join(uid).join(segment).join("codebuddy.db"))
}

/// 历史会话目录：`<root>/<uid>/<seg>/<ns>/history/<ws>/<convId>`。
fn ext_conv_dir(root: &Path, source: &str, key: &ExtKey) -> Result<PathBuf, String> {
    let segment = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;
    Ok(root
        .join(&key.uid)
        .join(segment)
        .join(&key.ns)
        .join("history")
        .join(&key.ws)
        .join(&key.conv_id))
}

fn ext_ws_dir(root: &Path, source: &str, key: &ExtKey) -> Result<PathBuf, String> {
    Ok(ext_conv_dir(root, source, key)?
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default())
}

fn ext_index_path(root: &Path, source: &str, key: &ExtKey) -> Result<PathBuf, String> {
    Ok(ext_ws_dir(root, source, key)?.join("index.json"))
}

/// 插件 5.1（catalog 版）正文路径：`~/.codebuddy/projects/<cwd 编码>/<convId>.jsonl`。
/// 与 CodeBuddy CLI 共用同一套 projects 根目录与目录命名规则（`cli_project_dir_name`）。
fn ext_jsonl_path(cli_projects: &Path, workspace: &str, conv_id: &str) -> PathBuf {
    cli_projects
        .join(cli_project_dir_name(workspace))
        .join(format!("{conv_id}.jsonl"))
}

/// 按 `uid / workspace` 归属精确定位一条扩展会话的 5.1 正文（P0：绝不允许仅凭 convId
/// 删除或读取别的来源 / 账号 / 工作区的同名 jsonl）。优先精确路径；仅当候选所在项目目录
/// 与预期目录名完全一致时才接受兜底命中（兼容插件写入的 cwd 写法差异）。
fn resolve_ext_jsonl(
    cli_projects: &Path,
    workspace: Option<&str>,
    conv_id: &str,
) -> Option<PathBuf> {
    let ws = workspace?.trim();
    if ws.is_empty() || conv_id.is_empty() {
        return None;
    }
    let expected = ext_jsonl_path(cli_projects, ws, conv_id);
    if expected.is_file() {
        return Some(expected);
    }
    let expected_dir = cli_project_dir_name(ws);
    let candidate = find_ext_jsonl(cli_projects, conv_id)?;
    let parent_ok = candidate
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|n| n == expected_dir)
        .unwrap_or(false);
    parent_ok.then_some(candidate)
}

/// 与 `list_ext_at` / `inspect_ext_conv` / `migrate_to_v51` 同源的工作区判定顺序：
/// db 行 `workspace` → 命名空间解码 → 首条用户消息的 `Workspace Folder:` 提示。
fn ext_workspace_of_conv(
    root: &Path,
    source: &str,
    uid: &str,
    ns: &str,
    ws: &str,
    conv_id: &str,
) -> Option<String> {
    let db_ws = ext_db_path(root, source, uid)
        .ok()
        .filter(|p| p.is_file())
        .and_then(|dbp| {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            Connection::open_with_flags(dbp, flags).ok()
        })
        .and_then(|conn| fetch_ext_row(&conn, uid, conv_id).ok().flatten())
        .and_then(|r| r.workspace);
    db_ws
        .filter(|w| !w.trim().is_empty())
        .or_else(|| decode_ns_workspace(ns))
        .or_else(|| {
            let key = ExtKey {
                uid: uid.to_string(),
                ns: ns.to_string(),
                ws: ws.to_string(),
                conv_id: conv_id.to_string(),
            };
            let conv_dir = ext_conv_dir(root, source, &key).ok()?;
            let (_count, first_id) = read_conv_index(&conv_dir);
            let mid = first_id?;
            let msg = read_ext_message(&conv_dir, &mid)?;
            extract_workspace_hint(&msg.text)
        })
}

/// 按 convId 在 `~/.codebuddy/projects` 下查找 5.1 正文文件（不依赖是否知道工作区路径）。
/// 仅用于候选探测；所有读写归属敏感的场景必须经 `resolve_ext_jsonl` 校验。
fn find_ext_jsonl(cli_projects: &Path, conv_id: &str) -> Option<PathBuf> {
    let file_name = format!("{conv_id}.jsonl");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let dirs = std::fs::read_dir(cli_projects).ok()?;
    for d in dirs.flatten() {
        let path = d.path().join(&file_name);
        if !path.is_file() {
            continue;
        }
        let mtime = path
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
            best = Some((mtime, path));
        }
    }
    best.map(|(_, p)| p)
}

/// 历史索引与正文里能拿到的会话信息（用于列表兜底与补建目录记录）。
struct ExtConvCtx {
    name: String,
    created_at: i64,
    last_message_at: i64,
    kind: String,
    workspace: Option<String>,
    conv_dir_exists: bool,
}

fn inspect_ext_conv(root: &Path, source: &str, key: &ExtKey) -> Result<ExtConvCtx, String> {
    let ws_dir = ext_ws_dir(root, source, key)?;
    let conv_dir = ws_dir.join(&key.conv_id);
    let ws_index = read_json(&ws_dir.join("index.json"));
    let entry = ws_index
        .as_ref()
        .and_then(|v| v.get("conversations"))
        .and_then(|v| v.as_array())
        .and_then(|convs| {
            convs
                .iter()
                .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()))
        })
        .cloned();
    let conv_dir_exists = conv_dir.is_dir();
    if entry.is_none() && !conv_dir.join("index.json").is_file() {
        // 插件 5.1（catalog 版）的会话只落在 `codebuddy.db` + `~/.codebuddy/projects/<cwd>/<cid>.jsonl`，
        // 历史目录下没有索引条目也没有正文目录；这里用目录记录兜底，让重命名 / 删除 / 迁移等写操作照常可用。
        if let Ok(dbp) = ext_db_path(root, source, &key.uid) {
            if dbp.is_file() {
                let flags =
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
                if let Ok(conn) = Connection::open_with_flags(&dbp, flags) {
                    if let Ok(Some(row)) = fetch_ext_row(&conn, &key.uid, &key.conv_id) {
                        let workspace = row
                            .workspace
                            .clone()
                            .filter(|w| !w.trim().is_empty())
                            .or_else(|| decode_ns_workspace(&key.ns));
                        let name = row
                            .custom_title
                            .clone()
                            .or_else(|| row.title.clone())
                            .unwrap_or_default();
                        let created_at = row.created_at;
                        let mut last_message_at = row.last_message_at;
                        if last_message_at <= 0 {
                            last_message_at = created_at;
                        }
                        return Ok(ExtConvCtx {
                            name,
                            created_at,
                            last_message_at,
                            kind: "craft".to_string(),
                            workspace,
                            conv_dir_exists: false,
                        });
                    }
                }
            }
        }
        return Err("会话不存在：扩展历史目录中没有找到这条会话".to_string());
    }
    let idx_name = entry
        .as_ref()
        .and_then(|c| c.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let created_at = parse_ts(entry.as_ref().and_then(|c| c.get("createdAt")));
    let mut last_message_at = parse_ts(entry.as_ref().and_then(|c| c.get("lastMessageAt")));
    let kind = entry
        .as_ref()
        .and_then(|c| c.get("type"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("craft")
        .to_string();
    let (_msg_count, first_user_id) = read_conv_index(&conv_dir);
    let mut workspace = decode_ns_workspace(&key.ns);
    let mut first_user_text: Option<String> = None;
    if let Some(mid) = first_user_id.as_deref() {
        if let Some(msg) = read_ext_message(&conv_dir, mid) {
            if workspace.is_none() {
                workspace = extract_workspace_hint(&msg.text);
            }
            let cleaned = clean_ext_user_text(&msg.text);
            if !cleaned.is_empty() {
                first_user_text = Some(cleaned);
            }
        }
    }
    let mut name = idx_name;
    if name.is_empty() {
        name = first_user_text
            .as_deref()
            .map(|t| truncate_chars(t.lines().next().unwrap_or(t), 60))
            .filter(|t| !t.is_empty())
            .unwrap_or_default();
    }
    if last_message_at <= 0 {
        last_message_at = created_at;
    }
    Ok(ExtConvCtx {
        name,
        created_at,
        last_message_at,
        kind,
        workspace,
        conv_dir_exists,
    })
}

fn fetch_ext_row(conn: &Connection, uid: &str, conv_id: &str) -> Result<Option<ExtDbMeta>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT workspace, workspace_display_name, title, custom_title, pinned, pinned_at, \
             deleted_at, archived_at, revision, created_at, last_message_at, runtime_provider \
             FROM conversations \
             WHERE id = ?1 AND user_id = ?2 LIMIT 1",
        )
        .map_err(db_err)?;
    let mut rows = stmt.query(params![conv_id, uid]).map_err(db_err)?;
    match rows.next().map_err(db_err)? {
        Some(r) => Ok(Some(ExtDbMeta {
            workspace: r.get(0).map_err(db_err)?,
            display_name: r.get(1).map_err(db_err)?,
            title: r.get(2).map_err(db_err)?,
            custom_title: r.get(3).map_err(db_err)?,
            pinned: r.get::<_, i64>(4).map_err(db_err)? != 0,
            pinned_at: r.get(5).map_err(db_err)?,
            deleted_at: r.get(6).map_err(db_err)?,
            archived_at: r.get(7).map_err(db_err)?,
            revision: r.get(8).map_err(db_err)?,
            created_at: r.get::<_, Option<i64>>(9).map_err(db_err)?.unwrap_or(0),
            last_message_at: r.get::<_, Option<i64>>(10).map_err(db_err)?.unwrap_or(0),
            runtime_provider: r
                .get::<_, Option<String>>(11)
                .map_err(db_err)?
                .unwrap_or_else(|| EXT_IDE_MAIN_RUNTIME_PROVIDER.to_string()),
        })),
        None => Ok(None),
    }
}

/// 与扩展 `nextRevision` 一致：`head_revision + 1` 并返回新值。
fn next_revision(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "UPDATE catalog_metadata SET head_revision = head_revision + 1 \
         WHERE singleton = 1 RETURNING head_revision",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map_err(|e| format!("无法更新扩展会话目录版本（catalog_metadata）：{e}"))
}

fn percent_encode_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.as_bytes() {
        let c = *b;
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn has_uri_scheme(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !b[0].is_ascii_alphabetic() {
        return false;
    }
    let mut i = 1usize;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'+' | b'-' | b'.')) {
        i += 1;
    }
    b.len() > i + 2 && &b[i..i + 3] == b"://"
}

/// 本地路径 → `file:///` URI（盘符大写、冒号编码为 `%3A`，与扩展 `legacyPathToUri` 一致）。
fn path_to_file_uri(path: &str) -> Result<String, String> {
    let normalized = path.trim().replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("//") {
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        let host = parts.next().ok_or_else(|| "工作区路径无效".to_string())?;
        let segs: Vec<String> = parts.map(percent_encode_segment).collect();
        if segs.is_empty() {
            return Err("工作区路径无效".to_string());
        }
        return Ok(format!("file://{host}/{}", segs.join("/")));
    }
    let bytes = normalized.as_bytes();
    let drive = if normalized.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        Some(bytes[0].to_ascii_uppercase() as char)
    } else {
        None
    };
    if drive.is_none() && !normalized.starts_with('/') {
        return Err("工作区路径必须是绝对路径".to_string());
    }
    let body = if drive.is_some() {
        &normalized[2..]
    } else {
        normalized.as_str()
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(d) = drive {
        parts.push(percent_encode_segment(&format!("{d}:")));
    }
    for seg in body.split('/').filter(|s| !s.is_empty()) {
        parts.push(percent_encode_segment(seg));
    }
    if parts.is_empty() {
        return Err("工作区路径无效".to_string());
    }
    Ok(format!("file:///{}", parts.join("/")))
}

/// 兼容扩展 `resolveCatalogWorkspaceIdentity` 的四个字段：
/// `(workspaceKey, workspaceUri, workspaceAuthority, workspaceDisplayName)`。
fn workspace_identity(workspace: &str) -> Result<(String, String, Option<String>, String), String> {
    let trimmed = workspace.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return Err("工作区路径无效".to_string());
    }
    let uri = if has_uri_scheme(trimmed) {
        trimmed.to_string()
    } else {
        path_to_file_uri(trimmed)?
    };
    let after = uri.split("://").nth(1).unwrap_or("");
    let host = after.split('/').next().unwrap_or("");
    let authority = if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        None
    } else {
        Some(host.to_string())
    };
    let last = uri
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(percent_decode)
        .unwrap_or_else(|| uri.clone());
    let display = if last.is_empty() { uri.clone() } else { last };
    Ok((format!("uri-v1:{uri}"), uri, authority, display))
}

/// 读取已有目录记录；旧版只在历史索引里的会话按扩展导入格式补一条（需要工作区路径）。
fn ensure_ext_row(
    conn: &Connection,
    key: &ExtKey,
    ctx: &ExtConvCtx,
    runtime_provider: &str,
) -> Result<ExtDbMeta, String> {
    if let Some(row) = fetch_ext_row(conn, &key.uid, &key.conv_id)? {
        return Ok(row);
    }
    let workspace = ctx
        .workspace
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            "无法确定这条会话的工作区路径（历史记录里缺少工作区信息），暂时不能写入扩展会话目录".to_string()
        })?;
    let (wkey, wuri, wauth, wdisplay) = workspace_identity(&workspace)?;
    let now = db::now_ms();
    let created = if ctx.created_at > 0 { ctx.created_at } else { now };
    let last = if ctx.last_message_at > 0 {
        ctx.last_message_at
    } else {
        created
    };
    let kind = if ctx.kind.trim().is_empty() {
        "craft"
    } else {
        ctx.kind.trim()
    };
    let name = truncate_chars(ctx.name.trim(), MAX_EXT_TITLE_CHARS);
    let rev = next_revision(conn)?;
    conn.execute(
        "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
         workspace_authority, workspace_display_name, type, title, custom_title, created_at, \
         last_message_at, pinned, pinned_at, status, is_playground, revision, updated_by, \
         runtime_provider, runtime_session_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?11, 0, NULL, 'Pending', 0, ?12, ?13, ?14, ?15)",
        params![
            key.conv_id,
            key.uid,
            workspace.trim(),
            wkey,
            wuri,
            wauth,
            wdisplay,
            kind,
            name,
            created,
            last,
            rev,
            EXT_UPDATED_BY,
            runtime_provider,
            key.conv_id,
        ],
    )
    .map_err(db_err)?;
    if runtime_provider == EXT_V51_JSONL_RUNTIME_PROVIDER {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO conversation_runtime_sources \
             (user_id, authority, provider, runtime_session_id, conversation_id, registered_at) \
             VALUES (?1, '', ?2, ?3, ?3, ?4)",
            params![key.uid, runtime_provider, key.conv_id, db::now_ms()],
        );
    }
    fetch_ext_row(conn, &key.uid, &key.conv_id)?
        .ok_or_else(|| "写入扩展会话目录后未能读回这条会话".to_string())
}

fn validate_title(title: &str, max_chars: usize) -> Result<String, String> {
    let trimmed = title.trim();
    if trimmed.chars().count() > max_chars {
        return Err(format!("标题不能超过 {max_chars} 个字符"));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("标题不能包含换行或控制字符".to_string());
    }
    Ok(trimmed.to_string())
}

fn parse_title_patch(patch: &Value, max_chars: usize) -> Result<Option<Option<String>>, String> {
    match patch.get("title") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => {
            let clean = validate_title(s, max_chars)?;
            Ok(Some((!clean.is_empty()).then_some(clean)))
        }
        Some(_) => Err("标题参数无效".to_string()),
    }
}

fn parse_pin_patch(patch: &Value) -> Result<Option<bool>, String> {
    match patch.get("pin") {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err("置顶参数无效".to_string()),
    }
}

/// 打开扩展目录并取得（必要时按导入格式补建）会话记录；无法使用扩展目录
/// （数据库文件不存在或无法确定工作区路径）时返回 `None`，改走历史索引 + 本地状态。
fn open_ext_write(
    root: &Path,
    source: &str,
    key: &ExtKey,
    ctx: &ExtConvCtx,
    cli_projects: &Path,
) -> Result<Option<(Connection, ExtDbMeta)>, String> {
    let dbp = ext_db_path(root, source, &key.uid)?;
    if !dbp.is_file() {
        return Ok(None);
    }
    let conn = db::open_rw(&dbp)?;
    if let Some(row) = fetch_ext_row(&conn, &key.uid, &key.conv_id)? {
        return Ok(Some((conn, row)));
    }
    let Some(workspace) = ctx
        .workspace
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if workspace_identity(workspace).is_err() {
        return Ok(None);
    }
    // P1：正文已在 5.1 jsonl 时补建的行必须绑 `cbc`；仍只有旧 history 目录才绑 `codebuddy-ide-4`
    let provider = if resolve_ext_jsonl(cli_projects, Some(workspace), &key.conv_id).is_some() {
        EXT_V51_JSONL_RUNTIME_PROVIDER
    } else {
        EXT_IDE_MAIN_RUNTIME_PROVIDER
    };
    let row = db::in_transaction(&conn, || ensure_ext_row(&conn, key, ctx, provider))?;
    Ok(Some((conn, row)))
}

/// 修改 `<ws>/index.json` 中指定会话条目的字段；返回是否找到该条目。
fn edit_index_entry(
    root: &Path,
    source: &str,
    key: &ExtKey,
    edit: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> Result<bool, String> {
    let index_path = ext_index_path(root, source, key)?;
    let Some(mut index) = read_json(&index_path) else {
        return Ok(false);
    };
    let Some(convs) = index.get_mut("conversations").and_then(|v| v.as_array_mut()) else {
        return Ok(false);
    };
    let Some(entry) = convs
        .iter_mut()
        .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()))
    else {
        return Ok(false);
    };
    let Some(obj) = entry.as_object_mut() else {
        return Ok(false);
    };
    edit(obj);
    write_json_atomic(&index_path, &index)?;
    Ok(true)
}

/// 旧版仅索引会话的重命名：改写历史索引（`name` / `nameSource: "user"`）并记录本地自定义标题。
fn legacy_rename(
    root: &Path,
    source: &str,
    key: &ExtKey,
    ctx: &ExtConvCtx,
    state: &mut Value,
    title_patch: &Option<Option<String>>,
) -> Result<(usize, Option<String>), String> {
    let session_key = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
    let current_custom = state_get(state, "sessions", &session_key)
        .and_then(|v| v.get("customTitle"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let Some(next_title) = title_patch else {
        return Ok((0, current_custom));
    };
    let fallback_base = (!ctx.name.trim().is_empty()).then(|| ctx.name.clone());
    match next_title {
        Some(title) => {
            let base_name = state_get(state, "sessions", &session_key)
                .and_then(|v| v.get("baseName"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or(fallback_base);
            edit_index_entry(root, source, key, |obj| {
                obj.insert("name".to_string(), Value::String(title.clone()));
                obj.insert("nameSource".to_string(), Value::String("user".to_string()));
            })?;
            let entry = state_entry(state, "sessions", &session_key);
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("customTitle".to_string(), Value::String(title.clone()));
                if let Some(base) = base_name {
                    obj.entry("baseName".to_string())
                        .or_insert(Value::String(base));
                }
            }
            Ok((1, Some(title.clone())))
        }
        None => {
            let base_name = state_get(state, "sessions", &session_key)
                .and_then(|v| v.get("baseName"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or(fallback_base);
            let restored = base_name.unwrap_or_default();
            edit_index_entry(root, source, key, |obj| {
                if restored.is_empty() {
                    obj.remove("name");
                } else {
                    obj.insert("name".to_string(), Value::String(restored.clone()));
                }
                obj.remove("nameSource");
            })?;
            let entry = state_entry(state, "sessions", &session_key);
            if let Some(obj) = entry.as_object_mut() {
                obj.remove("customTitle");
                obj.remove("baseName");
            }
            Ok((1, None))
        }
    }
}

fn set_state_pinned(state: &mut Value, session_key: &str, pinned: bool) {
    let entry = state_entry(state, "sessions", session_key);
    let Some(obj) = entry.as_object_mut() else {
        return;
    };
    obj.insert("pinned".to_string(), Value::Bool(pinned));
    if pinned {
        if !obj.get("pinnedAt").map(Value::is_i64).unwrap_or(false) {
            obj.insert("pinnedAt".to_string(), json!(db::now_ms()));
        }
    } else {
        obj.remove("pinnedAt");
    }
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
    let key = parse_ext_key(source, session_key)?;
    let title_patch = parse_title_patch(patch, MAX_EXT_TITLE_CHARS)?;
    let pin_patch = parse_pin_patch(patch)?;
    if title_patch.is_none() && pin_patch.is_none() {
        return Err("没有可更新的字段".to_string());
    }
    let root = env.ext_root()?;
    let id = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
    let mut state = load_local_state(&env.state_path);
    let legacy_deleted = state_get(&state, "sessions", &id)
        .and_then(|v| v.get("deletedAt"))
        .and_then(|v| v.as_i64())
        .is_some();
    if legacy_deleted {
        if title_patch.is_some() {
            return Err("这条会话已在回收站中，请先恢复后再重命名".to_string());
        }
        if pin_patch.is_some() {
            return Err("这条会话已在回收站中，请先恢复后再置顶".to_string());
        }
    }
    let ctx = inspect_ext_conv(root, source, &key)?;
    if let Some((conn, row)) = open_ext_write(root, source, &key, &ctx, &env.cli_projects)? {
        let out = db::in_transaction(&conn, || {
            let mut row = row;
            let mut updated = 0usize;
            let mut custom_title = row.custom_title.clone();
            if let Some(next_title) = &title_patch {
                if row.deleted_at.is_some() {
                    return Err("这条会话已在回收站中，请先恢复后再重命名".to_string());
                }
                let rev = next_revision(&conn)?;
                let changes = conn
                    .execute(
                        "UPDATE conversations SET custom_title = ?1, discovery_empty = 0, \
                         revision = ?2, updated_by = ?3 \
                         WHERE id = ?4 AND user_id = ?5 AND deleted_at IS NULL AND revision = ?6",
                        params![next_title, rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                    )
                    .map_err(db_err)?;
                if changes != 1 {
                    return Err("会话已被其它程序修改，请刷新后重试".to_string());
                }
                row.revision = rev;
                row.custom_title = next_title.clone();
                custom_title = next_title.clone();
                updated += 1;
            }
            if let Some(pinned) = pin_patch {
                if row.deleted_at.is_some() {
                    return Err("这条会话已在回收站中，请先恢复后再置顶".to_string());
                }
                let now = db::now_ms();
                let pinned_at = if pinned {
                    Some(row.pinned_at.unwrap_or(now))
                } else {
                    None
                };
                let rev = next_revision(&conn)?;
                let changes = conn
                    .execute(
                        "UPDATE conversations SET pinned = ?1, pinned_at = ?2, pinned_changed_at = ?3, \
                         revision = ?4, updated_by = ?5 \
                         WHERE id = ?6 AND user_id = ?7 AND deleted_at IS NULL AND revision = ?8",
                        params![
                            i64::from(pinned),
                            pinned_at,
                            now,
                            rev,
                            EXT_UPDATED_BY,
                            key.conv_id,
                            key.uid,
                            row.revision
                        ],
                    )
                    .map_err(db_err)?;
                if changes != 1 {
                    return Err("会话已被其它程序修改，请刷新后重试".to_string());
                }
                row.revision = rev;
                row.pinned = pinned;
                row.pinned_at = pinned_at;
                updated += 1;
            }
            Ok((updated, custom_title, row.pinned, row.revision))
        })?;
        return Ok(json!({
            "ok": true,
            "id": id,
            "updated": out.0,
            "customTitle": out.1,
            "pinned": out.2,
            "revision": out.3,
            "storage": "catalog",
        }));
    }

    // 旧版仅索引会话：改写历史索引 + 本地状态
    let mut updated = 0usize;
    let (u, custom_title) = legacy_rename(root, source, &key, &ctx, &mut state, &title_patch)?;
    updated += u;
    if let Some(pinned) = pin_patch {
        set_state_pinned(&mut state, &id, pinned);
        updated += 1;
    }
    save_local_state(&env.state_path, &state)?;
    let pinned = state_get(&state, "sessions", &id)
        .and_then(|v| v.get("pinned"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Ok(json!({
        "ok": true,
        "id": id,
        "updated": updated,
        "customTitle": custom_title,
        "pinned": pinned,
        "revision": null,
        "storage": "index",
    }))
}

fn now_or_epoch() -> i64 {
    db::now_ms()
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

fn soft_delete_ext(env: &ToolEnv, source: &str, keys: &[ExtKey]) -> Result<Value, String> {
    let root = env.ext_root()?;
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let mut failed: Vec<String> = Vec::new();
    let now = now_or_epoch();
    for key in keys {
        // P1：逐条容错，单条异常不得中断整批导致「前面已改 db、本地状态未落盘」的部分生效
        let one: Result<(), String> = (|| {
            let ctx = inspect_ext_conv(root, source, key)?;
            if let Some((conn, row)) = open_ext_write(root, source, key, &ctx, &env.cli_projects)? {
                if row.deleted_at.is_some() {
                    return Ok(());
                }
                let did = db::in_transaction(&conn, || {
                    let rev = next_revision(&conn)?;
                    let changes = conn
                        .execute(
                            "UPDATE conversations SET deleted_at = ?1, revision = ?2, updated_by = ?3 \
                             WHERE id = ?4 AND user_id = ?5 AND deleted_at IS NULL AND revision = ?6",
                            params![now, rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                        )
                        .map_err(db_err)?;
                    if changes != 1 {
                        return Err("会话已被其他程序修改，请刷新后重试".to_string());
                    }
                    Ok(true)
                })?;
                if did {
                    changed += 1;
                }
                return Ok(());
            }
            // 旧版仅索引会话：从历史索引摘除，原始条目暂存到本地状态
            let session_key = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
            let already_deleted = state_get(&state, "sessions", &session_key)
                .and_then(|v| v.get("deletedAt"))
                .and_then(|v| v.as_i64())
                .is_some();
            if already_deleted {
                return Ok(());
            }
            let stash = remove_conv_entry_from_index(root, source, key)?;
            let stash = stash.unwrap_or_else(|| {
                json!({
                    "id": key.conv_id,
                    "name": ctx.name,
                    "createdAt": ctx.created_at,
                    "lastMessageAt": ctx.last_message_at,
                    "type": ctx.kind,
                })
            });
            let entry = state_entry(&mut state, "sessions", &session_key);
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("stash".to_string(), stash);
                obj.insert("deletedAt".to_string(), json!(now));
            }
            state_dirty = true;
            changed += 1;
            Ok(())
        })();
        if let Err(e) = one {
            failed.push(format!("{}: {}", key.conv_id, e));
        }
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({
        "ok": failed.is_empty(),
        "changed": changed,
        "failed": failed,
    }))
}

fn backup_ext_db(
    root: &Path,
    source: &str,
    uid: &str,
    backup_dir: &Path,
) -> Result<Option<PathBuf>, String> {
    if !crate::settings::backup_enabled() {
        return Ok(None);
    }
    let dbp = ext_db_path(root, source, uid)?;
    let name = format!("codebuddy-{uid}.db");
    db::backup_sqlite(&dbp, backup_dir, &name).map(Some)
}

fn backup_file(src: &Path, backup_dir: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    if !crate::settings::backup_enabled() {
        return Ok(None);
    }
    std::fs::create_dir_all(backup_dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    let dest = backup_dir.join(name);
    std::fs::copy(src, &dest).map_err(|e| format!("备份文件失败：{e}"))?;
    Ok(Some(dest))
}

/// 删除某条会话在各关联表里的记录（`conversation_runtime_sources` /
/// `catalog_applied_events` / 以及任何带 `conversation_id` 列的表）。
fn purge_ext_references(conn: &Connection, uid: &str, conv_id: &str) -> Result<(), String> {
    let mut tables: Vec<String> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(db_err)?;
        for name in rows.flatten() {
            if name != "conversations" {
                tables.push(name);
            }
        }
    }
    for table in tables {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({quoted})")) else {
            continue;
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
            continue;
        };
        let cols: Vec<String> = rows.flatten().collect();
        if !cols.iter().any(|c| c == "conversation_id") {
            continue;
        }
        let sql = if cols.iter().any(|c| c == "user_id") {
            format!("DELETE FROM {quoted} WHERE conversation_id = ?1 AND user_id = ?2")
        } else {
            format!("DELETE FROM {quoted} WHERE conversation_id = ?1")
        };
        if cols.iter().any(|c| c == "user_id") {
            let _ = conn.execute(&sql, params![conv_id, uid]).map_err(db_err)?;
        } else {
            let _ = conn.execute(&sql, params![conv_id]).map_err(db_err)?;
        }
    }
    conn.execute(
        "DELETE FROM conversations WHERE id = ?1 AND user_id = ?2",
        params![conv_id, uid],
    )
    .map_err(db_err)?;
    Ok(())
}

fn hard_delete_ext(
    env: &ToolEnv,
    source: &str,
    keys: &[ExtKey],
    backup_dir: &Path,
) -> Result<Value, String> {
    let root = env.ext_root()?;
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut backed_up: HashSet<String> = HashSet::new();
    let mut backup_path: Option<String> = None;
    let mut changed = 0usize;
    let mut files_removed = 0usize;
    let mut warnings: Vec<String> = Vec::new();

    for key in keys {
        let ctx = inspect_ext_conv(root, source, key);
        let dbp = ext_db_path(root, source, &key.uid)?;
        let conv_dir = ext_conv_dir(root, source, key)?;
        let session_key = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
        let state_entry_exists = state_get(&state, "sessions", &session_key)
            .map(|v| v.as_object().map(|o| !o.is_empty()).unwrap_or(false))
            .unwrap_or(false);
        // P0：5.1 正文必须按当前 uid / workspace 归属定位，防止同 cid 的 CLI 或其它工作区文件被误删
        let db_workspace = if dbp.is_file() {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            Connection::open_with_flags(&dbp, flags).ok()
        } else {
            None
        }
        .and_then(|conn| fetch_ext_row(&conn, &key.uid, &key.conv_id).ok().flatten())
        .and_then(|row| row.workspace);
        let jsonl = resolve_ext_jsonl(
            &env.cli_projects,
            db_workspace
                .as_deref()
                .or_else(|| ctx.as_ref().ok().and_then(|c| c.workspace.as_deref())),
            &key.conv_id,
        );
        if ctx.is_err()
            && !dbp.is_file()
            && !conv_dir.is_dir()
            && jsonl.is_none()
            && !state_entry_exists
        {
            return Err("会话不存在：扩展历史目录中没有找到这条会话".to_string());
        }
        let mut existed = false;
        if dbp.is_file() {
            let conn = db::open_rw(&dbp)?;
            if fetch_ext_row(&conn, &key.uid, &key.conv_id)?.is_some() {
                if backed_up.insert(key.uid.clone()) {
                    if let Some(path) = backup_ext_db(root, source, &key.uid, backup_dir)? {
                        backup_path = Some(path.to_string_lossy().to_string());
                    }
                }
                db::in_transaction(&conn, || {
                    purge_ext_references(&conn, &key.uid, &key.conv_id)
                })?;
                existed = true;
            }
        }
        // 备份并清理历史索引条目
        let index_path = ext_index_path(root, source, key)?;
        if index_path.is_file() {
            let name = format!("index-{}-{}.json", key.ws, key.conv_id);
            match backup_file(&index_path, backup_dir, &name) {
                Ok(Some(path)) => {
                    if backup_path.is_none() {
                        backup_path = Some(path.to_string_lossy().to_string());
                    }
                }
                Ok(None) => {}
                Err(e) => warnings.push(format!("会话 {} 的历史索引备份失败：{e}", key.conv_id)),
            }
        }
        match remove_conv_from_index(root, source, key) {
            Ok(true) => existed = true,
            Ok(false) => {}
            Err(e) => warnings.push(format!("会话 {} 的索引清理失败：{e}", key.conv_id)),
        }
        // 清理本地状态（自定义标题 / 置顶 / 回收站暂存）
        if state_remove(&mut state, "sessions", &session_key) {
            state_dirty = true;
            if state_entry_exists {
                existed = true;
            }
        }
        // 删除本地历史会话目录
        let dir_exists = ctx.as_ref().map(|c| c.conv_dir_exists).unwrap_or(false) || conv_dir.is_dir();
        if dir_exists {
            match std::fs::symlink_metadata(&conv_dir) {
                Ok(meta) if meta.file_type().is_dir() && !meta.file_type().is_symlink() => {
                    match std::fs::remove_dir_all(&conv_dir) {
                        Ok(()) => {
                            files_removed += 1;
                            existed = true;
                        }
                        Err(e) => warnings.push(format!(
                            "会话 {} 的本地历史目录删除失败：{e}",
                            key.conv_id
                        )),
                    }
                }
                Ok(_) => warnings.push(format!("会话 {} 的本地历史路径不是普通目录，已跳过", key.conv_id)),
                Err(_) => {}
            }
        }
        // 5.1 正文：`~/.codebuddy/projects/<cwd 编码>/<convId>.jsonl` 及其配套文件
        if let Some(jsonl) = jsonl {
            if crate::settings::backup_enabled() {
                let dst = backup_dir.join("cli").join(format!("{}.jsonl", key.conv_id));
                if let Err(e) = copy_path(&jsonl, &dst) {
                    warnings.push(format!("会话 {} 的 5.1 正文备份失败：{e}", key.conv_id));
                }
            }
            match remove_path(&jsonl) {
                Ok(()) => {
                    files_removed += 1;
                    existed = true;
                }
                Err(e) => warnings.push(format!("会话 {} 的 5.1 正文删除失败：{e}", key.conv_id)),
            }
            let rollback = jsonl.with_file_name(format!("{}.file-rollback.ndjson", key.conv_id));
            if rollback.is_file() {
                let _ = remove_path(&rollback);
            }
            if let Some(parent) = jsonl.parent() {
                let side = parent.join(&key.conv_id);
                if side.is_dir() {
                    let _ = remove_path(&side);
                }
            }
        }
        if existed {
            changed += 1;
        }
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({
        "ok": true,
        "changed": changed,
        "filesRemoved": files_removed,
        "backup": backup_path,
        "warnings": warnings,
    }))
}

/// 从 `<ws>/index.json` 摘除指定会话条目并返回原条目；`current` 指向它时顺延到剩余第一条。
fn remove_conv_entry_from_index(
    root: &Path,
    source: &str,
    key: &ExtKey,
) -> Result<Option<Value>, String> {
    let index_path = ext_index_path(root, source, key)?;
    let Some(mut index) = read_json(&index_path) else {
        return Ok(None);
    };
    let Some(convs) = index.get_mut("conversations").and_then(|v| v.as_array_mut()) else {
        return Ok(None);
    };
    let Some(pos) = convs
        .iter()
        .position(|c| c.get("id").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()))
    else {
        return Ok(None);
    };
    let removed = convs.remove(pos);
    let next_current = convs
        .first()
        .and_then(|c| c.get("id"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if index.get("current").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()) {
        let replacement = next_current.unwrap_or_default();
        if let Some(obj) = index.as_object_mut() {
            obj.insert("current".to_string(), Value::String(replacement));
        }
    }
    write_json_atomic(&index_path, &index)?;
    Ok(Some(removed))
}

/// 从 `<ws>/index.json` 的 `conversations` 里移除指定会话；`current` 指向它时顺延到剩余第一条。
fn remove_conv_from_index(root: &Path, source: &str, key: &ExtKey) -> Result<bool, String> {
    Ok(remove_conv_entry_from_index(root, source, key)?.is_some())
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let tmp = path.with_extension("json.nexum-tmp");
    let text = serde_json::to_string(value).map_err(|e| format!("序列化索引失败：{e}"))?;
    std::fs::write(&tmp, text).map_err(|e| format!("写入索引失败：{e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换索引文件失败：{e}")
    })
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
    let root = env.ext_root()?;
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_ext_key(source, raw)?;
        if !seen.insert(format!("{}|{}|{}|{}", key.uid, key.ns, key.ws, key.conv_id)) {
            continue;
        }
        let dbp = ext_db_path(root, source, &key.uid)?;
        if dbp.is_file() {
            let conn = db::open_rw(&dbp)?;
            if let Some(row) = fetch_ext_row(&conn, &key.uid, &key.conv_id)? {
                if row.deleted_at.is_none() {
                    continue;
                }
                let did = db::in_transaction(&conn, || {
                    let rev = next_revision(&conn)?;
                    let changes = conn
                        .execute(
                            "UPDATE conversations SET deleted_at = NULL, archived_at = NULL, \
                             revision = ?1, updated_by = ?2 \
                             WHERE id = ?3 AND user_id = ?4 AND deleted_at IS NOT NULL \
                             AND revision = ?5",
                            params![rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                        )
                        .map_err(db_err)?;
                    if changes != 1 {
                        return Err("会话已被其它程序修改，请刷新后重试".to_string());
                    }
                    Ok(true)
                })?;
                if did {
                    changed += 1;
                }
                continue;
            }
        }
        // 旧版仅索引会话：从本地状态取回暂存条目写回历史索引
        let session_key = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
        let deleted = state_get(&state, "sessions", &session_key)
            .and_then(|v| v.get("deletedAt"))
            .and_then(|v| v.as_i64());
        if deleted.is_none() {
            continue;
        }
        let stash = state_get(&state, "sessions", &session_key)
            .and_then(|v| v.get("stash"))
            .cloned();
        if let Some(stash) = stash {
            let index_path = ext_index_path(root, source, &key)?;
            let Some(mut index) = read_json(&index_path) else {
                return Err("找不到扩展历史索引文件，无法恢复会话".to_string());
            };
            let Some(convs) = index.get_mut("conversations").and_then(|v| v.as_array_mut()) else {
                return Err("扩展历史索引格式无效，无法恢复会话".to_string());
            };
            if !convs
                .iter()
                .any(|c| c.get("id").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()))
            {
                convs.push(stash);
            }
            let current_empty = index
                .get("current")
                .and_then(|v| v.as_str())
                .map(|s| s.is_empty())
                .unwrap_or(true);
            if current_empty {
                if let Some(obj) = index.as_object_mut() {
                    obj.insert("current".to_string(), Value::String(key.conv_id.clone()));
                }
            }
            write_json_atomic(&index_path, &index)?;
        }
        let entry = state_entry(&mut state, "sessions", &session_key);
        if let Some(obj) = entry.as_object_mut() {
            obj.remove("deletedAt");
            obj.remove("stash");
        }
        state_dirty = true;
        changed += 1;
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({ "ok": true, "changed": changed }))
}

// ---- CodeBuddy CLI 会话写操作 ----

fn cli_session_path(env: &ToolEnv, key: &CliKey) -> PathBuf {
    env.cli_projects
        .join(&key.proj)
        .join(format!("{}.jsonl", key.sid))
}

fn cli_rollback_path(env: &ToolEnv, key: &CliKey) -> PathBuf {
    env.cli_projects
        .join(&key.proj)
        .join(format!("{}.file-rollback.ndjson", key.sid))
}

fn cli_side_dir(env: &ToolEnv, key: &CliKey) -> PathBuf {
    env.cli_projects.join(&key.proj).join(&key.sid)
}

fn cli_file_history_dir(env: &ToolEnv, sid: &str) -> Option<PathBuf> {
    env.cli_projects
        .parent()
        .map(|p| p.join("file-history").join(sid))
}

/// 删除文件或目录（不跟随符号链接）。
fn remove_path(path: &Path) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("读取路径失败：{e}")),
    };
    if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
        std::fs::remove_dir_all(path).map_err(|e| format!("删除目录失败：{e}"))
    } else {
        std::fs::remove_file(path).map_err(|e| format!("删除文件失败：{e}"))
    }
}

/// 复制文件或目录用于备份（跳过符号链接，避免越界或循环）。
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

/// 移动文件或目录；跨卷失败时退回复制后删除。
fn move_path(src: &Path, dst: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(src).is_err() {
        return Ok(());
    }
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

/// 向 CLI 会话 jsonl 追加一条 `custom-title` 记录（与扩展 / CLI 自身格式一致）。
fn append_cli_custom_title(
    file: &Path,
    sid: &str,
    title: &str,
    cwd: Option<&str>,
) -> Result<(), String> {
    let needs_newline = match std::fs::metadata(file) {
        Ok(m) if m.len() > 0 => {
            let mut f = File::open(file).map_err(|e| format!("读取会话文件失败：{e}"))?;
            f.seek(SeekFrom::End(-1))
                .map_err(|e| format!("读取会话文件失败：{e}"))?;
            let mut b = [0u8; 1];
            f.read_exact(&mut b)
                .map_err(|e| format!("读取会话文件失败：{e}"))?;
            b[0] != b'\n'
        }
        _ => false,
    };
    let mut rec = json!({
        "type": "custom-title",
        "id": uuid::Uuid::new_v4().to_string(),
        "timestamp": db::now_ms(),
        "customTitle": title,
        "sessionId": sid,
    });
    if let Some(cwd) = cwd.filter(|s| !s.trim().is_empty()) {
        rec["cwd"] = Value::String(cwd.to_string());
    }
    let mut line = serde_json::to_string(&rec).map_err(|e| format!("序列化标题记录失败：{e}"))?;
    line.push('\n');
    let mut f = OpenOptions::new()
        .append(true)
        .open(file)
        .map_err(|e| format!("写入会话文件失败：{e}"))?;
    if needs_newline {
        f.write_all(b"\n")
            .map_err(|e| format!("写入会话文件失败：{e}"))?;
    }
    f.write_all(line.as_bytes())
        .map_err(|e| format!("写入会话文件失败：{e}"))?;
    f.sync_all().map_err(|e| format!("保存会话文件失败：{e}"))?;
    Ok(())
}

/// 移除 jsonl 里所有 `custom-title` 记录（清空自定义标题），其它行原样保留。
fn strip_cli_custom_title(file: &Path) -> Result<(), String> {
    let input = File::open(file).map_err(|e| format!("读取会话文件失败：{e}"))?;
    let mut reader = BufReader::with_capacity(256 * 1024, input);
    let tmp = file.with_extension("jsonl.nexum-tmp");
    let out = File::create(&tmp).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut writer = BufWriter::new(out);
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取会话文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.contains("custom-title") {
            if let Ok(obj) = serde_json::from_str::<Value>(trimmed) {
                if obj.get("type").and_then(|v| v.as_str()) == Some("custom-title") {
                    continue;
                }
            }
        }
        writer
            .write_all(line.as_bytes())
            .map_err(|e| format!("写入临时文件失败：{e}"))?;
    }
    writer
        .flush()
        .map_err(|e| format!("写入临时文件失败：{e}"))?;
    drop(writer);
    std::fs::rename(&tmp, file).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换会话文件失败：{e}")
    })
}

fn update_cli_at(env: &ToolEnv, session_key: &str, patch: &Value) -> Result<Value, String> {
    let key = parse_cli_key(session_key)?;
    let title_patch = parse_title_patch(patch, MAX_CLI_TITLE_CHARS)?;
    let pin_patch = parse_pin_patch(patch)?;
    if title_patch.is_none() && pin_patch.is_none() {
        return Err("没有可更新的字段".to_string());
    }
    let id = composite_key(SOURCE_CODEBUDDY_CLI, "", &key.proj, "", &key.sid);
    let mut state = load_local_state(&env.state_path);
    if state.get("cliTrash").and_then(|m| m.get(&id)).is_some() {
        return Err("这条会话已在回收站中，请先恢复后再修改".to_string());
    }
    let file = cli_session_path(env, &key);
    if !file.is_file() {
        return Err("会话不存在：CLI 会话记录文件不存在".to_string());
    }
    let info = scan_cli_session(&file);
    let mut updated = 0usize;
    if let Some(next_title) = &title_patch {
        // 修改前先备份原始 jsonl（受全局自动备份开关控制）
        if crate::settings::backup_enabled() {
            let backup_dir = env.new_backup_dir("cli-rename");
            let _ = backup_file(&file, &backup_dir, &format!("{}.jsonl", key.sid))?;
        }
        match next_title {
            Some(title) => {
                append_cli_custom_title(&file, &key.sid, title, info.cwd.as_deref())?
            }
            None => strip_cli_custom_title(&file)?,
        }
        updated += 1;
    }
    if let Some(pinned) = pin_patch {
        set_state_pinned(&mut state, &id, pinned);
        updated += 1;
    }
    if pin_patch.is_some() {
        save_local_state(&env.state_path, &state)?;
    }
    let info = scan_cli_session(&file);
    let custom_title = info.custom_title.clone().filter(|t| !t.is_empty());
    let pinned = state_get(&state, "sessions", &id)
        .and_then(|v| v.get("pinned"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Ok(json!({
        "ok": true,
        "id": id,
        "updated": updated,
        "customTitle": custom_title,
        "pinned": pinned,
        "revision": null,
        "storage": "jsonl",
    }))
}

fn cli_trash_snapshot(key: &CliKey, info: &CliInfo, file: &Path, now: i64) -> Value {
    let auto_title = cli_auto_title(info);
    let custom_title = info.custom_title.clone().filter(|t| !t.is_empty());
    let created_at = if info.created_at > 0 {
        info.created_at
    } else {
        info.last_ts
    };
    let mtime = std::fs::metadata(file)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let last_message_at = if info.last_ts > 0 {
        info.last_ts
    } else {
        mtime
    };
    json!({
        "sid": key.sid,
        "proj": key.proj,
        "customTitle": custom_title,
        "rawTitle": auto_title,
        "workspace": info.cwd,
        "createdAt": created_at,
        "lastMessageAt": last_message_at,
        "messageCount": info.message_count,
        "type": "craft",
        "deletedAt": now,
    })
}

fn soft_delete_cli(env: &ToolEnv, keys: &[CliKey]) -> Result<Value, String> {
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let now = now_or_epoch();
    for key in keys {
        let id = composite_key(SOURCE_CODEBUDDY_CLI, "", &key.proj, "", &key.sid);
        if state.get("cliTrash").and_then(|m| m.get(&id)).is_some() {
            continue;
        }
        let file = cli_session_path(env, key);
        if !file.is_file() {
            return Err("会话不存在：CLI 会话记录文件不存在".to_string());
        }
        let info = scan_cli_session(&file);
        let mut snapshot = cli_trash_snapshot(key, &info, &file, now);
        let dir_name = format!("{}--{}--{}", key.proj, key.sid, now);
        let trash_dir = env.cli_trash_root.join(&dir_name);
        let mut moves: Vec<(PathBuf, PathBuf)> = vec![(file.clone(), trash_dir.join("session.jsonl"))];
        let rollback = cli_rollback_path(env, key);
        if rollback.is_file() {
            moves.push((rollback, trash_dir.join("session.file-rollback.ndjson")));
        }
        let side = cli_side_dir(env, key);
        if std::fs::symlink_metadata(&side).is_ok() {
            moves.push((side, trash_dir.join("side")));
        }
        if let Some(fh) = cli_file_history_dir(env, &key.sid) {
            if std::fs::symlink_metadata(&fh).is_ok() {
                moves.push((fh, trash_dir.join("file-history")));
            }
        }
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut failed: Option<String> = None;
        for (src, dst) in &moves {
            match move_path(src, dst) {
                Ok(()) => done.push((src.clone(), dst.clone())),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failed {
            for (src, dst) in done.into_iter().rev() {
                let _ = move_path(&dst, &src);
            }
            let _ = remove_path(&trash_dir);
            return Err(format!("移入回收站失败：{e}"));
        }
        snapshot["dir"] = Value::String(dir_name);
        *state_entry(&mut state, "cliTrash", &id) = snapshot;
        state_dirty = true;
        changed += 1;
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({ "ok": true, "changed": changed }))
}

fn restore_cli(env: &ToolEnv, session_keys: &[String]) -> Result<Value, String> {
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_cli_key(raw)?;
        let id = composite_key(SOURCE_CODEBUDDY_CLI, "", &key.proj, "", &key.sid);
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(entry) = state
            .get("cliTrash")
            .and_then(|m| m.get(&id))
            .cloned()
        else {
            return Err("回收站里没有这条 CLI 会话，无法恢复".to_string());
        };
        let dir_name = entry.get("dir").and_then(|v| v.as_str()).unwrap_or("");
        if dir_name.is_empty() || !safe_segment(dir_name) {
            return Err("回收站记录损坏，无法恢复".to_string());
        }
        let trash_dir = env.cli_trash_root.join(dir_name);
        let target_file = cli_session_path(env, &key);
        if target_file.exists() {
            return Err(format!(
                "无法恢复：原位置已存在同名会话文件（{}）",
                target_file.display()
            ));
        }
        let mut moves: Vec<(PathBuf, PathBuf)> = vec![
            (trash_dir.join("session.jsonl"), target_file),
            (
                trash_dir.join("session.file-rollback.ndjson"),
                cli_rollback_path(env, &key),
            ),
            (trash_dir.join("side"), cli_side_dir(env, &key)),
        ];
        if let Some(fh) = cli_file_history_dir(env, &key.sid) {
            moves.push((trash_dir.join("file-history"), fh));
        }
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut failed: Option<String> = None;
        for (src, dst) in &moves {
            if std::fs::symlink_metadata(src).is_err() {
                continue;
            }
            match move_path(src, dst) {
                Ok(()) => done.push((src.clone(), dst.clone())),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failed {
            for (src, dst) in done.into_iter().rev() {
                let _ = move_path(&dst, &src);
            }
            return Err(format!("恢复会话文件失败：{e}"));
        }
        let _ = remove_path(&trash_dir);
        state_remove(&mut state, "cliTrash", &id);
        state_dirty = true;
        changed += 1;
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({ "ok": true, "changed": changed }))
}

fn hard_delete_cli(env: &ToolEnv, keys: &[CliKey], backup_dir: &Path) -> Result<Value, String> {
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let mut files_removed = 0usize;
    let mut warnings: Vec<String> = Vec::new();
    let mut backup_path: Option<String> = None;
    let do_backup = crate::settings::backup_enabled();
    for key in keys {
        let id = composite_key(SOURCE_CODEBUDDY_CLI, "", &key.proj, "", &key.sid);
        let trashed = state.get("cliTrash").and_then(|m| m.get(&id)).cloned();
        let file = cli_session_path(env, key);
        if trashed.is_none() && !file.is_file() {
            if state_get(&state, "sessions", &id).is_some() {
                state_remove(&mut state, "sessions", &id);
                state_dirty = true;
                changed += 1;
                continue;
            }
            return Err("会话不存在：CLI 会话记录文件不存在".to_string());
        }
        let dest = backup_dir.join(format!("{}--{}", key.proj, key.sid));
        if do_backup {
            std::fs::create_dir_all(backup_dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
            if backup_path.is_none() {
                backup_path = Some(dest.to_string_lossy().to_string());
            }
        }
        if let Some(t) = &trashed {
            let dir_name = t.get("dir").and_then(|v| v.as_str()).unwrap_or("");
            if !dir_name.is_empty() && safe_segment(dir_name) {
                let trash_dir = env.cli_trash_root.join(dir_name);
                if trash_dir.exists() {
                    if do_backup {
                        if let Err(e) = copy_path(&trash_dir, &dest) {
                            warnings.push(format!("会话 {} 备份失败：{e}", key.sid));
                        }
                    }
                    match remove_path(&trash_dir) {
                        Ok(()) => files_removed += 1,
                        Err(e) => warnings.push(format!(
                            "会话 {} 的回收站文件删除失败：{e}",
                            key.sid
                        )),
                    }
                }
            }
            state_remove(&mut state, "cliTrash", &id);
            state_dirty = true;
        } else {
            let rollback = cli_rollback_path(env, key);
            let side = cli_side_dir(env, key);
            let mut items: Vec<(PathBuf, &str)> = vec![
                (file.clone(), "session.jsonl"),
                (rollback, "session.file-rollback.ndjson"),
                (side, "side"),
            ];
            let fh = cli_file_history_dir(env, &key.sid);
            if let Some(fh) = &fh {
                items.push((fh.clone(), "file-history"));
            }
            for (src, name) in items {
                if std::fs::symlink_metadata(&src).is_err() {
                    continue;
                }
                if do_backup {
                    let dst = dest.join(name);
                    if let Err(e) = copy_path(&src, &dst) {
                        warnings.push(format!("会话 {} 的 {} 备份失败：{e}", key.sid, name));
                    }
                }
                match remove_path(&src) {
                    Ok(()) => files_removed += 1,
                    Err(e) => warnings.push(format!(
                        "会话 {} 的 {} 删除失败：{e}",
                        key.sid, name
                    )),
                }
            }
        }
        if state_remove(&mut state, "sessions", &id) {
            state_dirty = true;
        }
        changed += 1;
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({
        "ok": true,
        "changed": changed,
        "filesRemoved": files_removed,
        "backup": backup_path,
        "warnings": warnings,
    }))
}

// ---------------------------------------------------------------------------
// 工作目录迁移（真写平台原始数据）
// ---------------------------------------------------------------------------
//
// 目的：把某条会话的「工作目录」从旧路径迁到新路径，真正改写平台自身存储，
// 而不是只改 Nexum 元数据。这是跨平台迁移的底座。
//
// 扩展（VS Code 插件 / CodeBuddy IDE）格式：
//   - 正文目录 `<root>/<uid>/<seg>/<ns>/history/<wsHash>/<convId>`，`wsHash = md5(fsPath)`
//   - 工作区在 `codebuddy.db.conversations` 的 workspace / workspace_key / workspace_uri /
//     workspace_authority / workspace_display_name 五列（乐观锁 revision + head_revision）
//   - `default` 账号的 `ns` 本身是 base64(工作区路径)，迁移时需同步重算
// CLI 格式：
//   - `~/.codebuddy/projects/<编码cwd>/<sid>.jsonl`，目录名 = cwd 去 `:` 换 `-`；每行内嵌 `cwd`

/// 扩展历史目录的 `wsHash`：`md5(path.normalize(URI.file(ws).fsPath))`。
/// 与扩展 `hashIdeMainWorkspace` 逐字节一致。
pub fn ext_workspace_hash(workspace: &str) -> String {
    crate::md5::md5_hex(fs_path_norm(workspace).as_bytes())
}

/// 对齐 VS Code `path.normalize(URI.file(p).fsPath)`：反斜杠、折叠重复分隔符、去尾部 `\`。
///
/// 关键：`URI.file(p).fsPath` 在 Windows 上会把盘符转小写（`E:\x` → `e:\x`），扩展的
/// `hashIdeMainWorkspace` 正是拿它的 md5 当历史目录名。若这里保留大写盘符，用户输入的
/// `E:\project\X` 会算出另一个哈希，迁移后的会话就落进扩展永远不会读取的目录里
/// ——表现就是「迁移成功但原平台 / 空间里看不到这条会话」。
fn fs_path_norm(workspace: &str) -> String {
    let mut s = workspace.trim().replace('/', "\\");
    while s.contains("\\\\") {
        s = s.replace("\\\\", "\\");
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let lower = (bytes[0] as char).to_ascii_lowercase();
        s.replace_range(0..1, &lower.to_string());
    }
    s
}

/// CLI 项目目录名：cwd 去掉 `:`，`\` 与 `/` 换成 `-`。
///
/// 先按 `fs_path_norm` 归一（盘符转小写、去尾分隔符），与插件 5.1 实际写出的目录名
/// （`e-project-...` 而非 `E-project-...`）保持一致；否则大写盘符的路径在区分大小写的
/// 文件系统上会算出另一个项目目录，插件读不到迁移过去 / 改写后的正文。
pub fn cli_project_dir_name(cwd: &str) -> String {
    fs_path_norm(cwd).replace(':', "").replace(['\\', '/'], "-")
}

/// 迁移结果。
fn migrate_backup_dir(env: &ToolEnv) -> PathBuf {
    env.new_backup_dir("workspace-migrate")
}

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
    let key = parse_ext_key(source, session_id)?;
    let root = env.ext_root()?;
    let seg = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;

    let old_ws_dir = ext_ws_dir(root, source, &key)?;
    let old_conv_dir = old_ws_dir.join(&key.conv_id);
    let new_hash = ext_workspace_hash(new_ws);
    let ns_is_ws = decode_ns_workspace(&key.ns).is_some();
    let new_ns = if ns_is_ws {
        // default 账号：ns = base64(旧工作区路径)，需按新路径重算。
        // 与扩展一致：小写盘符 + 正斜杠（真实数据如 `ZTovcHJvamVjdC9ibGVuZGVyLTNEcHk=` → `e:/project/blender-3Dpy`）。
        use base64::{engine::general_purpose, Engine as _};
        let ns_path = fs_path_norm(new_ws).replace('\\', "/");
        general_purpose::STANDARD.encode(ns_path.as_bytes())
    } else {
        key.ns.clone()
    };
    let new_ws_dir = root
        .join(&key.uid)
        .join(seg)
        .join(&new_ns)
        .join("history")
        .join(&new_hash);
    let new_conv_dir = new_ws_dir.join(&key.conv_id);

    let ctx = inspect_ext_conv(root, source, &key).ok();
    let old_workspace = ctx.as_ref().and_then(|c| c.workspace.clone());

    // P1：先按归属预检 5.1 正文目标冲突，避免在旧目录 / 索引已搬移后才报错造成半迁移
    let jsonl_workspace = old_workspace.clone().or_else(|| {
        ext_workspace_of_conv(root, source, &key.uid, &key.ns, &key.ws, &key.conv_id)
    });
    let old_jsonl = resolve_ext_jsonl(&env.cli_projects, jsonl_workspace.as_deref(), &key.conv_id);
    let new_jsonl_path = env
        .cli_projects
        .join(cli_project_dir_name(new_ws))
        .join(format!("{}.jsonl", key.conv_id));
    if let Some(ref old) = old_jsonl {
        if old != &new_jsonl_path && new_jsonl_path.exists() {
            return Err(format!(
                "目标工作区已存在同名 5.1 会话文件：{}",
                new_jsonl_path.display()
            ));
        }
    }

    // 工作区、旧目录、ns 与 5.1 正文都已经在目标位置时，才直接返回。
    // 注意：必须同时满足「目录一致 / ns 一致 / jsonl 一致」——否则第一次迁移落进
    // 错误位置时，再次迁移会因为「工作区没变」被提前挡回，永远修不好（P2）。
    let same_workspace = old_workspace
        .as_deref()
        .map(|w| fs_path_norm(w).eq_ignore_ascii_case(&fs_path_norm(new_ws)))
        .unwrap_or(false);
    let ns_ok = if ns_is_ws {
        decode_ns_workspace(&key.ns)
            .map(|w| fs_path_norm(&w).eq_ignore_ascii_case(&fs_path_norm(new_ws)))
            .unwrap_or(false)
    } else {
        true
    };
    let jsonl_ok = old_jsonl
        .as_deref()
        .map(|p| p == new_jsonl_path)
        .unwrap_or(true);
    if same_workspace && ns_ok && jsonl_ok && old_ws_dir == new_ws_dir {
        return Ok(json!({
            "ok": true, "changed": false,
            "source": source, "sessionId": session_id,
            "from": old_workspace, "to": new_ws,
            "steps": ["工作目录未变化，无需迁移"],
            "warnings": [],
            "backup": Value::Null,
        }));
    }

    let do_backup = crate::settings::backup_enabled();
    let backup_dir = migrate_backup_dir(env);
    if do_backup {
        std::fs::create_dir_all(&backup_dir).map_err(|e| format!("创建迁移备份目录失败：{e}"))?;
    }
    let mut steps: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // 1) 备份数据库与会话正文目录
    let db_path = ext_db_path(root, source, &key.uid)?;
    if do_backup {
        if db_path.is_file() {
            let _ = backup_ext_db(root, source, &key.uid, &backup_dir)?;
            steps.push("已备份 codebuddy.db".to_string());
        }
        if old_conv_dir.is_dir() {
            let dst = backup_dir.join("conv").join(&key.conv_id);
            copy_path(&old_conv_dir, &dst)?;
            steps.push("已备份会话正文目录".to_string());
        }
    }

    // 2) 搬会话正文目录并合并历史索引（源=重命名后的哈希目录，目标=用户要迁到的新目录，
    //    两者都可能有 data，按「读→合并→清理源」进行，绝不直接报错覆盖）
    let mut physically_moved = false;
    let mut index_changed = false;
    if old_conv_dir.is_dir() || old_ws_dir.is_dir() {
        if old_ws_dir == new_ws_dir {
            steps.push("正文目录位置未变，跳过搬移".to_string());
        } else {
            let (moved, idx_changed) =
                move_ext_dir(&old_ws_dir, &new_ws_dir, &key.conv_id, &new_hash)?;
            physically_moved = moved;
            index_changed = idx_changed;
            if physically_moved {
                steps.push(format!("会话正文目录已搬至 / 合并到 {}", new_ws_dir.display()));
            } else {
                steps.push(format!(
                    "会话正文已在目标工作区目录中，无需搬移（{}）",
                    new_ws_dir.display()
                ));
            }
        }
    } else {
        warnings.push("未找到旧会话正文目录，仅更新索引 / 数据库".to_string());
    }

    // 2.2) 插件 5.1 正文：`~/.codebuddy/projects/<cwd编码>/<convId>.jsonl`。
    //      换工作区时与 db 行一起搬到新工作区对应的项目目录，并逐行改写 cwd；
    //      两代正文并存时（旧 history 目录 + 5.1 jsonl）两边都迁，保证任一读取方都能找到。
    let mut jsonl_moved = false;
    if let Some(old_jsonl) = old_jsonl {
        let new_proj_dir = env.cli_projects.join(cli_project_dir_name(new_ws));
        let new_jsonl = new_proj_dir.join(format!("{}.jsonl", key.conv_id));
        if old_jsonl != new_jsonl {
            if new_jsonl.exists() {
                return Err(format!(
                    "目标工作区已存在同名 5.1 会话文件：{}",
                    new_jsonl.display()
                ));
            }
            let backup_cli = backup_dir.join("cli");
            if do_backup {
                std::fs::create_dir_all(&backup_cli)
                    .map_err(|e| format!("创建迁移备份目录失败：{e}"))?;
                copy_path(&old_jsonl, &backup_cli.join(format!("{}.jsonl", key.conv_id)))?;
            }
            std::fs::create_dir_all(&new_proj_dir)
                .map_err(|e| format!("创建目标项目目录失败：{e}"))?;
            if let Err(e) = rewrite_cli_cwd(&old_jsonl, &new_jsonl, new_ws) {
                let _ = remove_path(&new_jsonl);
                return Err(e);
            }
            let old_rollback = old_jsonl.with_file_name(format!(
                "{}.file-rollback.ndjson",
                key.conv_id
            ));
            if old_rollback.is_file() {
                let _ = move_path(
                    &old_rollback,
                    &new_proj_dir.join(format!("{}.file-rollback.ndjson", key.conv_id)),
                );
            }
            if let Some(old_parent) = old_jsonl.parent() {
                let old_side = old_parent.join(&key.conv_id);
                if old_side.is_dir() {
                    if do_backup {
                        let _ = copy_path(&old_side, &backup_cli.join(&key.conv_id));
                    }
                    let _ = move_path(&old_side, &new_proj_dir.join(&key.conv_id));
                }
            }
            let _ = remove_path(&old_jsonl);
            jsonl_moved = true;
            steps.push(format!("5.1 会话正文已迁到 {}", new_jsonl.display()));
        }
    }

    // 2.5) 清理其它哈希目录里残留的同一条索引条目。
    //      历史迁移（或旧版本只搬目录没删旧索引）会让同一条会话同时挂在旧、新两个哈希目录里，
    //      列表里就会出现两条（旧的那条还读不到正文 / 工作区），这里顺手清干净。
    let mut stale_indexes_cleaned = 0usize;
    for dir in find_ext_ws_dirs_with_conv(root, source, &key.uid, &key.conv_id) {
        if dir == new_ws_dir {
            continue;
        }
        if remove_ext_index_entry(&dir.join("index.json"), &key.conv_id).unwrap_or(false) {
            stale_indexes_cleaned += 1;
        }
    }
    if stale_indexes_cleaned > 0 {
        steps.push(format!(
            "已清理 {stale_indexes_cleaned} 个旧哈希目录里残留的索引条目"
        ));
    }

    // 3) 改写数据库工作区列
    let mut db_updated = false;
    if db_path.is_file() {
        match update_ext_workspace_columns(&db_path, &key, new_ws) {
            Ok(0) => {
                // 会话只存在于历史索引、数据库没有对应行：这是正常的「旧版索引」会话。
                warnings.push(
                    "这条会话只存在于历史索引，codebuddy.db 里没有对应记录，已改好索引与目录（原平台按工作区重新扫描即可）"
                        .to_string(),
                );
                steps.push("已更新历史索引与目录（数据库无对应行，跳过）".to_string());
            }
            Ok(_) => {
                db_updated = true;
                steps.push("已改写 codebuddy.db 工作区列并递增 revision".to_string());
            }
            Err(e) => return Err(e),
        }
    } else {
        warnings.push("该账号没有 codebuddy.db，仅处理历史目录与索引".to_string());
    }

    // 4) 改写会话正文里内嵌的「Workspace Folder:」工作区提示（列表正是从这里兜底读工作区）。
    //    在「所有出现过这条会话的哈希目录」里找正文，避免旧目录被搬走 / 改名后漏改。
    let from_ws_for_hint: Option<String> = old_workspace
        .clone()
        .filter(|w| !w.trim().is_empty());
    let mut hint_targets: Vec<PathBuf> = Vec::new();
    for ws_dir in find_ext_ws_dirs_with_conv(root, source, &key.uid, &key.conv_id) {
        let cd = ws_dir.join(&key.conv_id);
        if cd.is_dir() && !hint_targets.contains(&cd) {
            hint_targets.push(cd);
        }
    }
    if new_conv_dir.is_dir() && !hint_targets.contains(&new_conv_dir) {
        hint_targets.push(new_conv_dir.clone());
    }
    if old_conv_dir.is_dir() && !hint_targets.contains(&old_conv_dir) {
        hint_targets.push(old_conv_dir.clone());
    }
    let mut msg_files_rewritten = 0usize;
    for dir in &hint_targets {
        msg_files_rewritten +=
            rewrite_conv_message_workspace(dir, from_ws_for_hint.as_deref(), new_ws);
    }
    if msg_files_rewritten > 0 {
        steps.push(format!("已改写 {} 个消息文件里的工作区提示", msg_files_rewritten));
    }

    // 5) 本地状态里的该会话复合键若引用了旧 ns，清理旧键（如果有 stash 等）
    let _ = source;

    let changed = physically_moved
        || index_changed
        || stale_indexes_cleaned > 0
        || db_updated
        || msg_files_rewritten > 0
        || jsonl_moved;
    Ok(json!({
        "ok": true,
        "changed": changed,
        "source": source,
        "sessionId": session_id,
        "from": old_workspace,
        "to": new_ws,
        "oldDir": old_conv_dir.display().to_string(),
        "newDir": new_conv_dir.display().to_string(),
        "backup": do_backup.then(|| backup_dir.display().to_string()),
        "steps": steps,
        "warnings": warnings,
    }))
}

// ---------------------------------------------------------------------------
// 旧版扩展历史会话 → 插件 5.1（catalog）格式的批量迁移
// ---------------------------------------------------------------------------

/// 解析旧消息时间戳（毫秒整数、毫秒字符串或 RFC3339/ISO8601 字符串）。
fn ext_ts_ms(v: &Value, fallback: i64) -> i64 {
    if let Some(n) = v.as_i64() {
        return if n > 0 { n } else { fallback };
    }
    if let Some(n) = v.as_u64() {
        let n = n.min(i64::MAX as u64) as i64;
        return if n > 0 { n } else { fallback };
    }
    if let Some(s) = v.as_str() {
        if let Ok(n) = s.parse::<i64>() {
            return if n > 0 { n } else { fallback };
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            let ms = dt.timestamp_millis();
            return if ms > 0 { ms } else { fallback };
        }
    }
    fallback
}

fn ext_json_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// 提取工具结果的可读文本，供 `output` 与 `providerData.toolResult` 使用。
fn ext_tool_output_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => {
            if let Some(s) = ext_json_str(v, "text").or_else(|| ext_json_str(v, "content")) {
                return s.to_string();
            }
            serde_json::to_string(v).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// 对齐插件 5.1 的 `createHistoryProviderData(extra)`：只输出 5.1 认识的字段，
/// 不把旧版 extra（含庞大的 toolStatus 等）原样塞进 providerData。
fn ext_history_provider_data(extra: &Value, message_id: Option<&str>) -> Value {
    let mut pd = serde_json::Map::new();
    pd.insert("agent".into(), json!("codebuddy-ide-4.x"));
    if let Some(rid) = ext_json_str(extra, "requestId") {
        pd.insert("conversationRequestId".into(), json!(rid));
        pd.insert("rootRequestId".into(), json!(rid));
    }
    if let Some(m) = ext_json_str(extra, "modelId") {
        pd.insert("model".into(), json!(m));
        pd.insert("requestModelId".into(), json!(m));
    }
    if let Some(mn) = ext_json_str(extra, "modelName") {
        pd.insert("requestModelName".into(), json!(mn));
    }
    if let Some(tid) = ext_json_str(extra, "traceId") {
        pd.insert("traceId".into(), json!(tid));
    }
    let usage = extra.get("usage").filter(|v| v.is_object());
    let mid = message_id
        .or_else(|| ext_json_str(extra, "messageId"))
        .or_else(|| usage.and_then(|u| ext_json_str(u, "messageId")));
    if let Some(mid) = mid {
        pd.insert("messageId".into(), json!(mid));
    }
    let stats = usage
        .and_then(|u| u.get("stats"))
        .or_else(|| extra.get("statsSnapshot"));
    if let Some(st) = stats.filter(|v| v.is_object()) {
        let mut raw = serde_json::Map::new();
        for (src, dst) in [
            ("inputTokens", "prompt_tokens"),
            ("outputTokens", "completion_tokens"),
            ("cachedInputTokens", "prompt_cache_hit_tokens"),
            ("cacheWriteTokens", "prompt_cache_write_tokens"),
            ("cacheMissTokens", "prompt_cache_miss_tokens"),
            ("thinkingTokens", "completion_thinking_tokens"),
            ("credit", "credit"),
        ] {
            if let Some(v) = st.get(src) {
                raw.insert(dst.into(), v.clone());
            }
        }
        if let (Some(i), Some(o)) = (
            st.get("inputTokens").and_then(Value::as_i64),
            st.get("outputTokens").and_then(Value::as_i64),
        ) {
            raw.insert("total_tokens".into(), json!(i + o));
        }
        if !raw.is_empty() {
            pd.insert("rawUsage".into(), Value::Object(raw));
        }
    }
    for key in [
        "agentMessageCount",
        "lastStepInputTokens",
        "lastStepOutputTokens",
        "lastStepCachedInputTokens",
    ] {
        if let Some(v) = extra.get(key) {
            pd.insert(key.into(), v.clone());
        }
    }
    Value::Object(pd)
}

type ExtTurn = (String, String, i64); // requestId, lastRecordId, lastTimestamp

#[allow(clippy::too_many_arguments)]
fn push_ext_jsonl_row(
    out: &mut Vec<String>,
    prev_id: &mut Option<String>,
    turn: &mut Option<ExtTurn>,
    last_ts: &mut i64,
    conv_id: &str,
    cwd: &str,
    mut row: Value,
    ts: i64,
) -> Result<String, String> {
    // 旧版消息偶有毫秒级时间倒挂；强制单调以免插件按 timestamp 排序后打乱轮次
    let ts = ts.max(*last_ts);
    *last_ts = ts;
    let id = row
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(prev) = prev_id.clone() {
        row["parentId"] = json!(prev);
    } else if let Some(obj) = row.as_object_mut() {
        obj.remove("parentId");
    }
    row["sessionId"] = json!(conv_id);
    row["cwd"] = json!(cwd);
    row["timestamp"] = json!(ts);
    let line = serde_json::to_string(&row).map_err(|e| format!("序列化 jsonl 行失败：{e}"))?;
    out.push(line);
    *prev_id = Some(id.clone());
    if let Some(t) = turn.as_mut() {
        t.1 = id.clone();
        t.2 = ts;
    }
    Ok(id)
}

fn close_ext_jsonl_turn(
    out: &mut Vec<String>,
    prev_id: &mut Option<String>,
    turn: &mut Option<ExtTurn>,
    conv_id: &str,
    cwd: &str,
) -> Result<(), String> {
    let Some((rid, last_id, ts)) = turn.take() else {
        return Ok(());
    };
    let line = serde_json::to_string(&json!({
        "type": "acp-terminal-state",
        "id": format!("{rid}:acp-terminal-state"),
        "parentId": last_id,
        "timestamp": ts,
        "requestId": rid,
        "rootRequestId": rid,
        "stopReason": "end_turn",
        "providerData": { "skipRun": true, "acpTerminalState": true },
        "sessionId": conv_id,
        "cwd": cwd,
    }))
    .map_err(|e| format!("序列化 turn 结束标记失败：{e}"))?;
    out.push(line);
    *prev_id = Some(format!("{rid}:acp-terminal-state"));
    Ok(())
}

/// 把旧版扩展历史会话（`history/<ws>/<convId>/messages/*.json` + `index.json`）
/// 转换为插件 5.1 的 jsonl 正文（`~/.codebuddy/projects/<cwd编码>/<convId>.jsonl`）。
///
/// 字段结构严格对齐插件 5.1 自带的 `createHistoryProviderData` /
/// `createMessageRecord` / `createReasoningRecord` / `createFunctionCallRecord` /
/// `createFunctionCallResultRecord` / `createAcpTerminalStateRecord`，
/// 保证插件侧能完整渲染用户提问、助手回复、推理与工具调用。返回写入的 `message` 行数。
#[allow(clippy::too_many_arguments)]
fn convert_ext_conv_to_jsonl(
    conv_dir: &Path,
    conv_id: &str,
    workspace: &str,
    title: &str,
    created_at: i64,
    target: &Path,
) -> Result<usize, String> {
    let index = read_json(&conv_dir.join("index.json"))
        .ok_or_else(|| "旧会话缺少 index.json，无法转换正文".to_string())?;
    let entries = index
        .get("messages")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let cwd = fs_path_norm(workspace).replace('\\', "/");
    let fallback_created = if created_at > 0 {
        created_at
    } else {
        db::now_ms()
    };
    // 会话元信息/标题的时间戳取最早一条消息的时间，避免与正文时间倒挂
    let created = entries
        .iter()
        .filter_map(|e| e.get("id").and_then(Value::as_str))
        .filter_map(|mid| read_json(&conv_dir.join("messages").join(format!("{mid}.json"))))
        .map(|o| ext_ts_ms(&o["createdAt"], 0))
        .filter(|t| *t > 0)
        .min()
        .unwrap_or(fallback_created);
    let mut out: Vec<String> = Vec::new();
    let mut prev_id: Option<String> = None;
    let mut turn: Option<ExtTurn> = None;
    let mut last_ts = created;
    out.push(
        serde_json::to_string(&json!({
            "type": "session-meta",
            "id": format!("{conv_id}-session-meta"),
            "sessionId": conv_id,
            "timestamp": created,
            "meta": {
                "codebuddy.ai/hostKind": "codebuddy-ide-4.x",
                "codebuddy.ai/converterVersion": "ide-main-craft-jsonl/34",
            },
            "cwd": cwd,
        }))
        .map_err(|e| format!("序列化会话元信息失败：{e}"))?,
    );
    if !title.trim().is_empty() {
        out.push(
            serde_json::to_string(&json!({
                "type": "ai-title",
                "id": format!("{conv_id}-ai-title"),
                "timestamp": created,
                "title": title.trim(),
                "aiTitle": title.trim(),
                "sessionId": conv_id,
                "cwd": cwd,
            }))
            .map_err(|e| format!("序列化会话标题失败：{e}"))?,
        );
    }
    let text_of = |c: &Value| -> String {
        match c {
            Value::String(s) => s.clone(),
            Value::Array(arr) => arr
                .iter()
                .filter_map(|b| b.get("text").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join("\n\n"),
            _ => String::new(),
        }
    };
    let mut message_rows = 0usize;
    for entry in &entries {
        let Some(mid) = entry
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(outer) = read_json(&conv_dir.join("messages").join(format!("{mid}.json"))) else {
            continue;
        };
        let extra = match outer.get("extra") {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        if extra
            .get("isHelperMessage")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        let inner = match outer.get("message") {
            Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
                Ok(v) => v,
                Err(_) => continue,
            },
            Some(v @ Value::Object(_)) => v.clone(),
            _ => continue,
        };
        let role = inner
            .get("role")
            .and_then(|v| v.as_str())
            .or_else(|| outer.get("role").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        let ts = ext_ts_ms(&outer["createdAt"], fallback_created);
        let content = inner.get("content").cloned().unwrap_or(Value::Null);
        match role.as_str() {
            "user" => {
                close_ext_jsonl_turn(&mut out, &mut prev_id, &mut turn, conv_id, &cwd)?;
                let raw = text_of(&content);
                let cleaned = clean_ext_user_text(&raw);
                let mut blocks: Vec<Value> = Vec::new();
                if !cleaned.is_empty() {
                    blocks.push(json!({ "type": "input_text", "text": cleaned }));
                }
                if let Value::Array(arr) = &content {
                    for b in arr {
                        let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        if ty.contains("image") {
                            // 保留原始图片引用（codebuddy-asset://...），只把类型名对齐 5.1 的 input_image
                            let mut img = b.clone();
                            img["type"] = json!("input_image");
                            blocks.push(img);
                        }
                    }
                }
                if blocks.is_empty() {
                    continue;
                }
                let id = push_ext_jsonl_row(
                    &mut out,
                    &mut prev_id,
                    &mut turn,
                    &mut last_ts,
                    conv_id,
                    &cwd,
                    json!({
                        "id": mid,
                        "type": "message",
                        "role": "user",
                        "content": blocks,
                        "providerData": ext_history_provider_data(&extra, None),
                    }),
                    ts,
                )?;
                let rid = ext_json_str(&extra, "requestId").unwrap_or(mid).to_string();
                turn = Some((rid, id, ts));
                message_rows += 1;
            }
            "assistant" => {
                let mut text_blocks: Vec<Value> = Vec::new();
                let mut calls: Vec<Value> = Vec::new();
                let mut reasonings: Vec<String> = Vec::new();
                let mut tool_results: Vec<Value> = Vec::new();
                match &content {
                    Value::String(s) => {
                        if !s.trim().is_empty() {
                            text_blocks.push(json!({ "type": "output_text", "text": s.trim() }));
                        }
                    }
                    Value::Array(arr) => {
                        for b in arr {
                            let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                            match ty {
                                "reasoning" => {
                                    if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                                        if !t.trim().is_empty() {
                                            reasonings.push(t.to_string());
                                        }
                                    }
                                }
                                "tool-call" => calls.push(b.clone()),
                                "tool-result" => tool_results.push(b.clone()),
                                _ => {
                                    if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                                        if !t.trim().is_empty() {
                                            text_blocks.push(json!({
                                                "type": "output_text",
                                                "text": t
                                            }));
                                        }
                                    } else if ty.contains("image") {
                                        let mut img = b.clone();
                                        img["type"] = json!("input_image");
                                        text_blocks.push(img);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if !text_blocks.is_empty() {
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": mid,
                            "type": "message",
                            "role": "assistant",
                            "content": text_blocks,
                            "providerData": ext_history_provider_data(&extra, Some(mid)),
                            "status": "completed",
                        }),
                        ts,
                    )?;
                    message_rows += 1;
                }
                for (i, r) in reasonings.iter().enumerate() {
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": format!("{mid}:reasoning:{i}"),
                            "type": "reasoning",
                            "rawContent": [{ "type": "reasoning_text", "text": r }],
                            "content": [],
                            "providerData": ext_history_provider_data(&extra, None),
                        }),
                        ts,
                    )?;
                }
                for (i, c) in calls.iter().enumerate() {
                    let args = match c.get("args") {
                        Some(Value::String(s)) => s.clone(),
                        Some(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".to_string()),
                        None => "{}".to_string(),
                    };
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": format!("{mid}:call:{i}"),
                            "type": "function_call",
                            "callId": c.get("toolCallId").and_then(|v| v.as_str()).unwrap_or(""),
                            "name": c.get("toolName").and_then(|v| v.as_str()).unwrap_or(""),
                            "arguments": args,
                            "providerData": ext_history_provider_data(&extra, None),
                        }),
                        ts,
                    )?;
                }
                for (i, r) in tool_results.iter().enumerate() {
                    let text = ext_tool_output_text(&r["result"]);
                    let mut pd = ext_history_provider_data(&extra, None);
                    pd["toolResult"] = json!({ "content": text });
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": format!("{mid}:result:{i}"),
                            "type": "function_call_result",
                            "name": r.get("toolName").and_then(|v| v.as_str()).unwrap_or(""),
                            "callId": r.get("toolCallId").and_then(|v| v.as_str()).unwrap_or(""),
                            "status": "completed",
                            "output": { "type": "text", "text": text },
                            "providerData": pd,
                        }),
                        ts,
                    )?;
                }
            }
            "tool" => {
                let mut results: Vec<Value> = Vec::new();
                if let Value::Array(arr) = &content {
                    for b in arr {
                        if b.get("type").and_then(|v| v.as_str()) == Some("tool-result") {
                            results.push(b.clone());
                        }
                    }
                }
                if results.is_empty() {
                    let raw = text_of(&content);
                    if !raw.trim().is_empty() {
                        results.push(json!({
                            "toolCallId": "",
                            "toolName": "",
                            "result": raw.trim()
                        }));
                    }
                }
                for (i, r) in results.iter().enumerate() {
                    let text = ext_tool_output_text(&r["result"]);
                    let mut pd = ext_history_provider_data(&extra, None);
                    pd["toolResult"] = json!({ "content": text });
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": if results.len() == 1 {
                                mid.to_string()
                            } else {
                                format!("{mid}:result:{i}")
                            },
                            "type": "function_call_result",
                            "name": r.get("toolName").and_then(|v| v.as_str()).unwrap_or(""),
                            "callId": r.get("toolCallId").and_then(|v| v.as_str()).unwrap_or(""),
                            "status": "completed",
                            "output": { "type": "text", "text": text },
                            "providerData": pd,
                        }),
                        ts,
                    )?;
                }
            }
            _ => {}
        }
    }
    close_ext_jsonl_turn(&mut out, &mut prev_id, &mut turn, conv_id, &cwd)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目标项目目录失败：{e}"))?;
    }
    let tmp = target.with_extension("jsonl.nexum-tmp");
    {
        let f = std::fs::File::create(&tmp).map_err(|e| format!("创建 jsonl 失败：{e}"))?;
        let mut w = BufWriter::new(f);
        for line in &out {
            w.write_all(line.as_bytes())
                .and_then(|_| w.write_all(b"\n"))
                .map_err(|e| format!("写入 jsonl 失败：{e}"))?;
        }
        w.flush().map_err(|e| format!("刷新 jsonl 失败：{e}"))?;
    }
    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("保存 jsonl 失败：{e}")
    })?;
    Ok(message_rows)
}

/// 按插件 5.1 catalog 的列语义插入一条会话目录记录（与插件自带 legacy 导入器一致）。
#[allow(clippy::too_many_arguments)]
fn insert_ext_catalog_row(
    conn: &Connection,
    uid: &str,
    conv_id: &str,
    workspace: &str,
    kind: &str,
    title: &str,
    custom_title: Option<&str>,
    created_at: i64,
    last_message_at: i64,
    pinned: bool,
    pinned_at: Option<i64>,
    deleted_at: Option<i64>,
) -> Result<(), String> {
    let (wkey, wuri, wauth, wdisplay) = workspace_identity(workspace)?;
    let now = db::now_ms();
    let created = if created_at > 0 { created_at } else { now };
    let last = if last_message_at > 0 {
        last_message_at
    } else {
        created
    };
    let kind = if kind.trim().is_empty() {
        "craft"
    } else {
        kind.trim()
    };
    let title = truncate_chars(title.trim(), MAX_EXT_TITLE_CHARS);
    let custom = custom_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, MAX_EXT_TITLE_CHARS));
    let rev = next_revision(conn)?;
    conn.execute(
        "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
         workspace_authority, workspace_display_name, type, title, custom_title, created_at, \
         last_message_at, pinned, pinned_at, deleted_at, status, is_playground, revision, \
         updated_by, runtime_provider, runtime_session_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 'Pending', 0, \
         ?16, ?17, ?18, ?19)",
        params![
            conv_id,
            uid,
            workspace.trim(),
            wkey,
            wuri,
            wauth,
            wdisplay,
            kind,
            title,
            custom,
            created,
            last,
            i64::from(pinned),
            pinned_at,
            deleted_at,
            rev,
            EXT_UPDATED_BY,
            EXT_V51_JSONL_RUNTIME_PROVIDER,
            conv_id,
        ],
    )
    .map_err(db_err)?;
    // 与插件 5.1 原生 cbc 会话一致：登记 runtime source（表不存在时忽略，不阻塞迁移）
    let _ = conn.execute(
        "INSERT OR IGNORE INTO conversation_runtime_sources \
         (user_id, authority, provider, runtime_session_id, conversation_id, registered_at) \
         VALUES (?1, '', ?2, ?3, ?3, ?4)",
        params![uid, EXT_V51_JSONL_RUNTIME_PROVIDER, conv_id, db::now_ms()],
    );
    Ok(())
}

/// 把旧版扩展历史会话批量迁移到插件 5.1 的 catalog 存储（`codebuddy.db` + jsonl 正文），
/// 迁移成功后备份并彻底删除旧副本（`history/<ws>/<convId>` 目录与 `index.json` 条目）。
pub fn migrate_to_v51(source: &str) -> Result<Value, String> {
    let env = ToolEnv::real();
    migrate_to_v51_with_env(&env, source.trim())
}

fn migrate_to_v51_with_env(env: &ToolEnv, source: &str) -> Result<Value, String> {
    let root = env.ext_root()?;
    let segment = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;
    let do_backup = crate::settings::backup_enabled();
    let backup_dir = env.new_backup_dir("v51-migrate");
    if do_backup {
        std::fs::create_dir_all(&backup_dir).map_err(|e| format!("创建迁移备份目录失败：{e}"))?;
    }
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;

    let mut migrated = 0usize;
    let mut cleaned_only = 0usize;
    let mut jsonl_written = 0usize;
    let mut rows_inserted = 0usize;
    let mut legacy_cleaned = 0usize;
    let mut skipped: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    let mut backed_up_uids: HashSet<String> = HashSet::new();
    // P0：按 (uid, convId) 去重，避免不同账号同 cid 时误判「已有 db 行」而跳过插入并删旧副本
    let mut inserted_ids: HashSet<(String, String)> = HashSet::new();

    let mut uid_dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    uid_dirs.sort();

    for uid_dir in uid_dirs {
        let uid = uid_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if uid.is_empty() || uid.eq_ignore_ascii_case("Public") {
            continue;
        }
        let seg_dir = uid_dir.join(segment);
        if !seg_dir.is_dir() {
            continue;
        }
        let dbp = seg_dir.join("codebuddy.db");
        let db_meta = load_ext_db_meta(&dbp);
        let mut ns_dirs: Vec<PathBuf> = std::fs::read_dir(&seg_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        ns_dirs.sort();
        for ns_dir in ns_dirs {
            let ns = ns_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let history = ns_dir.join("history");
            if !history.is_dir() {
                continue;
            }
            let mut ws_dirs: Vec<PathBuf> = std::fs::read_dir(&history)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            ws_dirs.sort();
            for ws_dir in ws_dirs {
                let ws = ws_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let index_path = ws_dir.join("index.json");
                let ws_backup = do_backup.then(|| {
                    backup_dir.join("legacy").join(&uid).join(&ns).join(&ws)
                });
                let Some(index_doc) = read_json(&index_path) else {
                    // 索引已不在、只残留插件索引备份或空壳的目录顺手回收（先备份再删）
                    if !cleanup_empty_history_ws(&ws_dir, ws_backup.as_deref()) && ws_dir.is_dir() {
                        skipped.push(json!({
                            "id": format!("ws:{ws}"),
                            "reason": "历史工作区索引已缺失，但目录里仍有未索引的正文，保守跳过"
                        }));
                    }
                    continue;
                };
                let convs = index_doc
                    .get("conversations")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if convs.is_empty() {
                    if !cleanup_empty_history_ws(&ws_dir, ws_backup.as_deref()) {
                        skipped.push(json!({
                            "id": format!("ws:{ws}"),
                            "reason": "历史工作区索引为空，但目录里仍有未索引的正文，保守跳过"
                        }));
                    }
                    continue;
                }
                for conv in &convs {
                    let Some(cid) = conv
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                    else {
                        continue;
                    };
                    let idx_name = conv
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let idx_is_custom = conv.get("nameSource").and_then(|v| v.as_str())
                        == Some("user")
                        && !idx_name.is_empty();
                    let created_at = parse_ts(conv.get("createdAt"));
                    let last_message_at = parse_ts(conv.get("lastMessageAt")).max(created_at);
                    let kind = conv
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("craft")
                        .to_string();
                    let conv_dir = ws_dir.join(&cid);
                    let session_key = composite_key(source, &uid, &ns, &ws, &cid);
                    let st = state_get(&state, "sessions", &session_key).cloned();
                    let local_custom = st
                        .as_ref()
                        .and_then(|v| v.get("customTitle"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let local_pinned = st
                        .as_ref()
                        .and_then(|v| v.get("pinned"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let local_pinned_at = st
                        .as_ref()
                        .and_then(|v| v.get("pinnedAt"))
                        .and_then(|v| v.as_i64());
                    let local_deleted = st
                        .as_ref()
                        .and_then(|v| v.get("deletedAt"))
                        .and_then(|v| v.as_i64());
                    let meta_opt = db_meta.get(&cid);
                    let hint_ws = || -> Option<String> {
                        if !conv_dir.is_dir() {
                            return None;
                        }
                        let (_count, first_id) = read_conv_index(&conv_dir);
                        let mid = first_id?;
                        let msg = read_ext_message(&conv_dir, &mid)?;
                        extract_workspace_hint(&msg.text)
                    };
                    let workspace = meta_opt
                        .and_then(|m| m.workspace.clone())
                        .filter(|w| !w.trim().is_empty())
                        .or_else(|| decode_ns_workspace(&ns))
                        .or_else(hint_ws);
                    let Some(workspace) = workspace else {
                        // 没有工作区信息：若旧正文目录与 5.1 正文都不存在（如插件迁移中断
                        // 留下的空壳条目），既打不开也无从迁移，直接清掉索引残留；
                        // 正文还在的保守跳过，不动数据。
                        let jsonl_owned = ext_workspace_of_conv(root, source, &uid, &ns, &ws, &cid)
                            .and_then(|w| {
                                resolve_ext_jsonl(&env.cli_projects, Some(&w), &cid)
                            });
                        let has_body = conv_dir.is_dir() || jsonl_owned.is_some();
                        if !has_body && meta_opt.is_none() {
                            let key = ExtKey {
                                uid: uid.clone(),
                                ns: ns.clone(),
                                ws: ws.clone(),
                                conv_id: cid.clone(),
                            };
                            match remove_conv_entry_from_index(root, source, &key) {
                                Ok(_) => {
                                    cleaned_only += 1;
                                    legacy_cleaned += 1;
                                    if state_remove(&mut state, "sessions", &session_key) {
                                        state_dirty = true;
                                    }
                                }
                                Err(e) => failed.push(json!({ "id": cid, "error": e })),
                            }
                        } else {
                            skipped.push(json!({
                                "id": cid,
                                "reason": "无法确定工作区路径（历史索引与消息里都没有）"
                            }));
                        }
                        continue;
                    };
                    let db_custom = meta_opt
                        .and_then(|m| m.custom_title.clone())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let db_title = meta_opt
                        .and_then(|m| m.title.clone())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let custom_title = db_custom
                        .or(local_custom)
                        .or_else(|| idx_is_custom.then(|| idx_name.clone()));
                    let auto_title = db_title.unwrap_or_else(|| idx_name.clone());
                    let target_jsonl = ext_jsonl_path(&env.cli_projects, &workspace, &cid);
                    let had_jsonl = target_jsonl.is_file();
                    let had_row = meta_opt.is_some()
                        || inserted_ids.contains(&(uid.clone(), cid.clone()));
                    let key = ExtKey {
                        uid: uid.clone(),
                        ns: ns.clone(),
                        ws: ws.clone(),
                        conv_id: cid.clone(),
                    };

                    // 正文已两处都找不到、但 db 里已有目录记录：只清理僵尸索引条目（如插件迁移中断留下的）
                    if !conv_dir.is_dir() && !had_jsonl {
                        if !had_row {
                            skipped.push(json!({
                                "id": cid,
                                "reason": "旧正文目录已不存在，也没有 5.1 正文文件"
                            }));
                            continue;
                        }
                        match remove_conv_entry_from_index(root, source, &key) {
                            Ok(_) => {
                                cleaned_only += 1;
                                legacy_cleaned += 1;
                                if state_remove(&mut state, "sessions", &session_key) {
                                    state_dirty = true;
                                }
                            }
                            Err(e) => failed.push(json!({ "id": cid, "error": e })),
                        }
                        continue;
                    }

                    // P2：记录本条已完成的写入，失败时完整回滚（新 jsonl / 新 db 行 / 已删旧目录）
                    let mut inserted_this_round = false;
                    let mut copied_conv_backup: Option<PathBuf> = None;
                    let outcome: Result<(bool, bool), String> = (|| {
                        let mut wrote = false;
                        if !had_jsonl {
                            convert_ext_conv_to_jsonl(
                                &conv_dir,
                                &cid,
                                &workspace,
                                &auto_title,
                                created_at,
                                &target_jsonl,
                            )?;
                            wrote = true;
                        }
                        let mut inserted = false;
                        if !had_row {
                            let conn = db::open_rw(&dbp)?;
                            if backed_up_uids.insert(uid.clone()) {
                                backup_ext_db(root, source, &uid, &backup_dir)?;
                            }
                            db::in_transaction(&conn, || {
                                insert_ext_catalog_row(
                                    &conn,
                                    &uid,
                                    &cid,
                                    &workspace,
                                    &kind,
                                    &auto_title,
                                    custom_title.as_deref(),
                                    created_at,
                                    last_message_at,
                                    local_pinned,
                                    local_pinned_at,
                                    local_deleted,
                                )
                            })?;
                            inserted = true;
                            inserted_this_round = true;
                        }
                        // 旧副本：开启备份时先备份整个旧会话目录，再删除目录与索引条目
                        if conv_dir.is_dir() {
                            if do_backup {
                                let dst = backup_dir
                                    .join("legacy")
                                    .join(&uid)
                                    .join(&ns)
                                    .join(&ws)
                                    .join(&cid);
                                copy_path(&conv_dir, &dst)?;
                                copied_conv_backup = Some(dst);
                            }
                            std::fs::remove_dir_all(&conv_dir)
                                .map_err(|e| format!("删除旧会话目录失败：{e}"))?;
                        }
                        remove_conv_entry_from_index(root, source, &key)?;
                        if state_remove(&mut state, "sessions", &session_key) {
                            state_dirty = true;
                        }
                        Ok((wrote, inserted))
                    })();

                    match outcome {
                        Ok((wrote, inserted)) => {
                            migrated += 1;
                            legacy_cleaned += 1;
                            if wrote {
                                jsonl_written += 1;
                            }
                            if inserted {
                                rows_inserted += 1;
                                inserted_ids.insert((uid.clone(), cid.clone()));
                            }
                        }
                        Err(e) => {
                            // 失败完整回滚：删掉本次新建的 jsonl 与目录行，并从备份恢复已删旧副本
                            if !had_jsonl && target_jsonl.is_file() {
                                let _ = std::fs::remove_file(&target_jsonl);
                            }
                            if inserted_this_round {
                                if let Ok(conn) = db::open_rw(&dbp) {
                                    let _ = db::in_transaction(&conn, || {
                                        purge_ext_references(&conn, &uid, &cid)
                                    });
                                }
                            }
                            if let Some(dst) = copied_conv_backup.as_ref() {
                                if !conv_dir.is_dir() && dst.is_dir() {
                                    if let Some(parent) = conv_dir.parent() {
                                        let _ = std::fs::create_dir_all(parent);
                                    }
                                    let _ = copy_path(dst, &conv_dir);
                                }
                            }
                            failed.push(json!({ "id": cid, "error": e }));
                        }
                    }
                }
                // 该工作区旧索引已清空且没有其它文件时回收空目录（避免旧 history 残留一堆空壳）
                cleanup_empty_history_ws(&ws_dir, ws_backup.as_deref());
            }
        }
    }

    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    // 自愈：已迁移 / 插件历史导入产生但正文已在 5.1 jsonl 的会话，若 provider 仍指向
    // 旧版 history 目录，插件打开时会触发 legacy materialization 失败，统一切回 cbc。
    let runtime_repaired = repair_v51_runtime_links(
        env,
        source,
        do_backup.then_some(backup_dir.as_path()),
    );
    Ok(json!({
        "ok": failed.is_empty(),
        "source": source,
        "migrated": migrated,
        "cleanedOnly": cleaned_only,
        "jsonlWritten": jsonl_written,
        "rowsInserted": rows_inserted,
        "runtimeRepaired": runtime_repaired,
        "legacyCleaned": legacy_cleaned,
        "skipped": skipped,
        "failed": failed,
        // P2：返回整个备份目录，覆盖所有 uid 的数据库与旧会话副本
        "backup": do_backup.then(|| backup_dir.to_string_lossy().to_string()),
    }))
}

/// 旧工作区索引清空后回收目录：把插件自己的 `.index_bak.json`（索引备份，留着可能被
/// 插件当成恢复源让已迁移的会话「复活」）复制到备份目录后删掉，再移除 index.json 与目录。
///
/// 安全约束（P0）：只有目录里除 `index.json` / `.index_bak.json` 外**没有任何条目**才允许
/// 删除 `index.json`；否则这些未列入索引的正文目录会在插件与 Nexum 两侧同时「隐身」，
/// 且不会被备份。`.index_bak.json` 备份失败时同样中止，不删原始文件。
/// 返回是否做了回收。
fn cleanup_empty_history_ws(ws_dir: &Path, ws_backup_dir: Option<&Path>) -> bool {
    if !ws_dir.is_dir() {
        return false;
    }
    let index_path = ws_dir.join("index.json");
    let bak = ws_dir.join(".index_bak.json");
    let Ok(rd) = std::fs::read_dir(ws_dir) else {
        return false;
    };
    // 目录里仍有会话正文目录或其它文件时，保守跳过，绝不删索引
    let has_other_entries = rd.flatten().any(|e| {
        let name = e.file_name();
        name != "index.json" && name != ".index_bak.json"
    });
    if has_other_entries {
        return false;
    }
    if index_path.is_file() {
        let empty = read_json(&index_path)
            .and_then(|d| {
                d.get("conversations")
                    .and_then(|v| v.as_array())
                    .map(|a| a.is_empty())
            })
            .unwrap_or(false);
        if !empty {
            return false;
        }
    } else if !bak.is_file() {
        return false;
    }
    // 开启备份时先确保索引备份落盘，再删原文件；关闭备份时仅清理不落盘
    if bak.is_file() {
        if let Some(ws_backup_dir) = ws_backup_dir {
            if std::fs::create_dir_all(ws_backup_dir).is_err()
                || copy_path(&bak, &ws_backup_dir.join(".index_bak.json")).is_err()
            {
                return false;
            }
        }
        let _ = std::fs::remove_file(&bak);
    }
    if index_path.is_file() && std::fs::remove_file(&index_path).is_err() {
        return false;
    }
    std::fs::remove_dir(ws_dir).is_ok()
}

/// 修复已迁移会话的运行时绑定：插件 5.1 按 `runtime_provider` 选择正文读取方式——
/// `codebuddy-ide-4` 会去旧版 `history/<ws>/<convId>/messages` 做 legacy 转换，
/// 而 `cbc` 才读 `~/.codebuddy/projects/<cwd>/<convId>.jsonl`。
/// 对正文已在 jsonl、但 provider 仍指向旧版的目录行（含插件自己 `ide-main-history-import`
/// 写入的行）切到 `cbc` 并登记 `conversation_runtime_sources`。返回修复条数。
fn repair_v51_runtime_links(
    env: &ToolEnv,
    source: &str,
    backup_dir: Option<&Path>,
) -> usize {
    let Ok(root) = env.ext_root() else {
        return 0;
    };
    let Some(segment) = ext_segment(source) else {
        return 0;
    };
    let mut repaired = 0usize;
    let mut uid_dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    uid_dirs.sort();
    for uid_dir in uid_dirs {
        let uid = uid_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if uid.is_empty() || uid.eq_ignore_ascii_case("Public") {
            continue;
        }
        let dbp = uid_dir.join(segment).join("codebuddy.db");
        if !dbp.is_file() {
            continue;
        }
        // 只读挑出候选，避免长时间占用写锁
        let candidates: Vec<(String, Option<String>)> = {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let Ok(ro) = Connection::open_with_flags(&dbp, flags) else {
                continue;
            };
            let Ok(mut stmt) = ro.prepare(
                "SELECT id, workspace FROM conversations WHERE deleted_at IS NULL \
                 AND (runtime_provider IS NULL OR runtime_provider <> ?1)",
            ) else {
                continue;
            };
            stmt.query(params![EXT_V51_JSONL_RUNTIME_PROVIDER])
                .ok()
                .map(|mut rows| {
                    let mut items = Vec::new();
                    while let Ok(Some(r)) = rows.next() {
                        if let (Ok(id), Ok(workspace)) =
                            (r.get::<_, String>(0), r.get::<_, Option<String>>(1))
                        {
                            items.push((id, workspace));
                        }
                    }
                    items
                })
                .unwrap_or_default()
        };
        // P1/P2：只修「本 uid / workspace 归属的 5.1 正文确实存在且非空合法」的行，
        // 避免按裸 cid 误切仍依赖旧 history 的会话，或把 0 字节文件当成有效正文。
        let with_jsonl: Vec<String> = candidates
            .into_iter()
            .filter(|(cid, workspace)| {
                resolve_ext_jsonl(&env.cli_projects, workspace.as_deref(), cid)
                    .filter(|p| {
                        std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
                            && std::fs::File::open(p)
                                .ok()
                                .and_then(|f| BufReader::new(f).lines().next())
                                .and_then(|l| l.ok())
                                .and_then(|l| serde_json::from_str::<Value>(&l).ok())
                                .is_some()
                    })
                    .is_some()
            })
            .map(|(cid, _)| cid)
            .collect();
        if with_jsonl.is_empty() {
            continue;
        }
        if let Some(dir) = backup_dir {
            if backup_ext_db(root, source, &uid, dir).is_err() {
                continue;
            }
        }
        let Ok(conn) = db::open_rw(&dbp) else {
            continue;
        };
        for cid in with_jsonl {
            let res = db::in_transaction(&conn, || {
                let rev = next_revision(&conn)?;
                conn.execute(
                    "UPDATE conversations \
                     SET runtime_provider = ?1, runtime_session_id = ?2, revision = ?3 \
                     WHERE id = ?4 AND user_id = ?5 AND deleted_at IS NULL \
                     AND (runtime_provider IS NULL OR runtime_provider <> ?1)",
                    params![
                        EXT_V51_JSONL_RUNTIME_PROVIDER,
                        cid,
                        rev,
                        cid,
                        uid
                    ],
                )
                .map_err(db_err)?;
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO conversation_runtime_sources \
                     (user_id, authority, provider, runtime_session_id, conversation_id, registered_at) \
                     VALUES (?1, '', ?2, ?3, ?3, ?4)",
                    params![uid, EXT_V51_JSONL_RUNTIME_PROVIDER, cid, db::now_ms()],
                );
                Ok(())
            });
            if res.is_ok() {
                repaired += 1;
            }
        }
    }
    repaired
}

/// 把一个 ws 的 `index.json` 里的会话条目取出（`want` 为空表示全部取出）。
///
/// 返回 `(被取出的条目, 该条目原本是否为 current, 取出后剩余的索引文档)`。
/// 只读，不改动原文件——调用方负责把剩余文档写回源索引（写回前先维护 `current`）。
/// 注意：必须写回这里返回的剩余文档，不能重新 `read_json` 原文件，否则被取出的条目
/// 会被原样写回去（旧条目删不掉 → 同一条会话在旧、新两个哈希目录里各出现一次）。
fn take_ext_index_entries(
    index: &Path,
    want: &HashSet<String>,
) -> (Vec<Value>, bool, Option<Value>) {
    let Some(mut doc) = read_json(index) else {
        return (Vec::new(), false, None);
    };
    let current = doc
        .get("current")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut taken: Vec<Value> = Vec::new();
    let mut current_taken = false;
    if let Some(convs) = doc.get_mut("conversations").and_then(Value::as_array_mut) {
        let mut keep: Vec<Value> = Vec::with_capacity(convs.len());
        for c in convs.drain(..) {
            let id = c.get("id").and_then(Value::as_str).unwrap_or("");
            let hit = want.is_empty() || want.contains(id);
            if hit {
                if id == current {
                    current_taken = true;
                }
                taken.push(c);
            } else {
                keep.push(c);
            }
        }
        *convs = keep;
    }
    (taken, current_taken, Some(doc))
}

/// 从某个 ws 的 `index.json` 里移除一条会话（并维护 `current`）。返回是否真的移除了。
fn remove_ext_index_entry(index: &Path, conv_id: &str) -> Result<bool, String> {
    if !index.is_file() {
        return Ok(false);
    }
    let want: HashSet<String> = HashSet::from([conv_id.to_string()]);
    let (taken, current_taken, doc) = take_ext_index_entries(index, &want);
    if taken.is_empty() {
        return Ok(false);
    }
    let Some(mut doc) = doc else {
        return Ok(false);
    };
    if current_taken {
        let next = doc
            .get("conversations")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|c| c.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();
        if let Some(obj) = doc.as_object_mut() {
            obj.insert("current".to_string(), Value::String(next));
        }
    }
    write_json_atomic(index, &doc)?;
    Ok(true)
}

/// 列出某 uid 下所有「出现过该会话」的 ws 目录：正文目录在、或索引里登记了它。
///
/// 同一条会话可能因为历史迁移失败 / 只搬了目录没删旧索引而散落在多个 ns 或哈希目录里；
/// 迁移时用它定位全部副本（改提示、清旧条目），避免只认会话 id 里那一个 `ws`。
fn find_ext_ws_dirs_with_conv(
    root: &Path,
    source: &str,
    uid: &str,
    conv_id: &str,
) -> Vec<PathBuf> {
    let Some(seg) = ext_segment(source) else {
        return Vec::new();
    };
    let uid_dir = root.join(uid).join(seg);
    let mut out: Vec<PathBuf> = Vec::new();
    let Ok(ns_entries) = std::fs::read_dir(&uid_dir) else {
        return out;
    };
    for ns_entry in ns_entries.flatten() {
        let history = ns_entry.path().join("history");
        if !history.is_dir() {
            continue;
        }
        let Ok(ws_entries) = std::fs::read_dir(&history) else {
            continue;
        };
        for ws_entry in ws_entries.flatten() {
            let ws_dir = ws_entry.path();
            if !ws_dir.is_dir() {
                continue;
            }
            let has_dir = ws_dir.join(conv_id).is_dir();
            let in_index = read_json(&ws_dir.join("index.json"))
                .as_ref()
                .and_then(|v| v.get("conversations"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .any(|c| c.get("id").and_then(Value::as_str) == Some(conv_id))
                })
                .unwrap_or(false);
            if has_dir || in_index {
                out.push(ws_dir);
            }
        }
    }
    out.sort();
    out
}

/// 把 `entries` 合并进目标 `index.json`（去重；必要时维护 `current`）。
fn put_ext_index_entries(
    index: &Path,
    entries: &[Value],
    set_current: Option<&str>,
) -> Result<(), String> {
    if let Some(parent) = index.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目标 ws 目录失败：{e}"))?;
    }
    let mut doc = read_json(index)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({ "conversations": [], "current": "" }));
    if !doc.get("conversations").map(Value::is_array).unwrap_or(false) {
        doc["conversations"] = json!([]);
    }
    if !entries.is_empty() {
        let convs = doc["conversations"].as_array_mut().unwrap();
        for e in entries {
            let id = e.get("id").and_then(Value::as_str).unwrap_or("");
            if id.is_empty() {
                continue;
            }
            if !convs.iter().any(|c| c.get("id").and_then(Value::as_str) == Some(id)) {
                convs.push(e.clone());
            }
        }
        if doc.get("current").and_then(Value::as_str).unwrap_or("").is_empty() {
            if let Some(cur) = set_current.or_else(|| entries.first().and_then(|e| e.get("id")).and_then(Value::as_str)) {
                doc["current"] = Value::String(cur.to_string());
            }
        }
    }
    write_json_atomic(index, &doc)
}

/// 递归改写 JSON 字符串值里的 `Workspace Folder:` 行（其余内容原样保留）。
///
/// 扩展把会话的工作目录以 `Workspace Folder: <path>` 的形式嵌在消息正文的
/// `<user_info>` 上下文块里（`message` 字段还被二次 JSON 编码成字符串），
/// Nexum 列表正是从这里兜底读取工作区。迁移时同步改写它，才能真正让「原平台
/// 再次打开这条会话」时看到新的工作目录。只替换该行，绝不触碰其他内容。
fn rewrite_workspace_hint_in_json(value: &mut Value, from_norm: Option<&str>, to: &str) -> bool {
    match value {
        Value::String(s) => {
            // 扩展把 message 二次编码成字符串（`"message": "{\"content\":...}"`），
            // 先尝试把它当内嵌 JSON 递归展开，里面的 text 才会露出真实换行。
            let trimmed = s.trim_start();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                if let Ok(mut inner) = serde_json::from_str::<Value>(s) {
                    if rewrite_workspace_hint_in_json(&mut inner, from_norm, to) {
                        if let Ok(ser) = serde_json::to_string(&inner) {
                            *s = ser;
                            return true;
                        }
                    }
                }
            }
            if let Some(ns) = rewrite_workspace_hint_in_str(s, from_norm, to) {
                *s = ns;
                return true;
            }
            false
        }
        Value::Array(arr) => {
            let mut changed = false;
            for v in arr.iter_mut() {
                changed |= rewrite_workspace_hint_in_json(v, from_norm, to);
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for (_, v) in map.iter_mut() {
                changed |= rewrite_workspace_hint_in_json(v, from_norm, to);
            }
            changed
        }
        _ => false,
    }
}

/// 字符串级改写：把 `Workspace Folder:` 行的值换成新路径。
/// `from_norm` 为 Some 时仅当当前值等于旧工作区才改写；None 时该行统一改为新路径。
/// 行终止符兼容真实换行 `\n` 与字面量 `\n`（双引号转义后的两字符）。
fn rewrite_workspace_hint_in_str(s: &str, from_norm: Option<&str>, to: &str) -> Option<String> {
    let needle = "Workspace Folder:";
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut changed = false;
    while let Some(pos) = rest.find(needle) {
        out.push_str(&rest[..pos + needle.len()]);
        let after = &rest[pos + needle.len()..];
        let spaces = after.len() - after.trim_start_matches(' ').len();
        out.push_str(&after[..spaces]);
        let val_rest = &after[spaces..];
        let (val, term, consumed) = split_value_line(val_rest);
        let matches = !val.is_empty()
            && fs_path_norm(val) != fs_path_norm(to)
            && from_norm
                .map(|f| fs_path_norm(val).eq_ignore_ascii_case(f))
                .unwrap_or(true);
        if matches {
            out.push_str(to);
            changed = true;
        } else {
            out.push_str(val);
        }
        out.push_str(term);
        rest = &val_rest[consumed..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// 从 `Workspace Folder:` 之后切出 (值, 终止符, 已消费长度)。
/// 终止符可为真实换行 `\n`、字面量 `\n`（反斜杠+n）或空（到结尾）。
fn split_value_line(s: &str) -> (&str, &str, usize) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            return (&s[..i], "\n", i + 1);
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == b'n' {
            return (&s[..i], &s[i..i + 2], i + 2);
        }
        i += 1;
    }
    (s, "", s.len())
}

/// 改写某条会话正文目录里所有消息文件的工作区提示（`Workspace Folder:`）。
/// 返回改写的文件数。只处理能解析为 JSON 的 `*.json`，出错的文件跳过不阻塞迁移。
fn rewrite_conv_message_workspace(conv_dir: &Path, from_ws: Option<&str>, to_ws: &str) -> usize {
    if !conv_dir.is_dir() {
        return 0;
    }
    let from_norm = from_ws.map(fs_path_norm);
    let msgs_dir = conv_dir.join("messages");
    let dir = if msgs_dir.is_dir() { msgs_dir } else { conv_dir.to_path_buf() };
    let mut count = 0usize;
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if rewrite_workspace_hint_in_json(&mut value, from_norm.as_deref(), to_ws) {
            let serialized = match serde_json::to_string(&value) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let tmp = path.with_extension("json.nexum-tmp");
            if std::fs::write(&tmp, serialized).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                count += 1;
            }
        }
    }
    count
}

/// 把**单条会话**从源 ws 目录迁到目标 ws 目录（只搬这一条，不动同工作区的其他会话）。
///
/// 现实里常见「用户先把物理目录改名」的情况：源哈希目录（旧路径）可能只剩一个陈旧
/// index.json、真正的会话正文其实已经躺在目标哈希目录里了。因此这里步步为营：
/// - 正文目录：源有、目标无 → 搬；目标已有 → 保留（视为同一份数据，不覆盖）；
///   源也没有 → 跳过（数据可能早已在目标）。
/// - 索引：把该会话条目从源 index 取出并入目标 index（去重、维护 current），
///   源 index 里的这一条被移除，其余会话原样保留。
///
/// 全程不删除源工作区目录、不覆盖目标已有数据，绝不因为「目标已存在」而丢数据或报错。
/// 返回 `(是否真的搬了正文目录, 是否改动了索引)`，供调用方如实说明「无需搬移」。
fn move_ext_dir(
    old_ws_dir: &Path,
    new_ws_dir: &Path,
    conv_id: &str,
    _new_hash: &str,
) -> Result<(bool, bool), String> {
    if old_ws_dir == new_ws_dir {
        return Ok((false, false));
    }
    std::fs::create_dir_all(new_ws_dir).map_err(|e| format!("创建目标 ws 目录失败：{e}"))?;

    // 1) 正文目录
    let old_conv = old_ws_dir.join(conv_id);
    let new_conv = new_ws_dir.join(conv_id);
    let mut moved = false;
    if old_conv.is_dir() && !new_conv.exists() {
        move_path(&old_conv, &new_conv)?;
        moved = true;
    }

    // 2) 索引条目：从源取出该会话，并入目标
    let src_index = old_ws_dir.join("index.json");
    let dst_index = new_ws_dir.join("index.json");
    let want: HashSet<String> = HashSet::from([conv_id.to_string()]);
    let (src_entry, src_current_taken, src_doc) = take_ext_index_entries(&src_index, &want);
    let mut index_changed = src_current_taken || !src_entry.is_empty();

    // 源 index 里这一条已被 take 移除：回写「剩余文档」（保留其余会话），不能重新读原文件，
    // 否则被取出的条目又会被原样写回去。若原本是 current 则回退到剩下第一条。
    if let Some(mut doc) = src_doc {
        if src_current_taken {
            let next = doc
                .get("conversations")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|c| c.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_default();
            if let Some(obj) = doc.as_object_mut() {
                obj.insert("current".to_string(), Value::String(next));
            }
        }
        write_json_atomic(&src_index, &doc)?;
    }

    // 目标 index：登记该会话（无条目则确保文件存在）
    let registered_before = read_json(&dst_index)
        .as_ref()
        .and_then(|v| v.get("conversations"))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().any(|c| c.get("id").and_then(Value::as_str) == Some(conv_id)))
        .unwrap_or(false);
    let set_current = Some(conv_id);
    put_ext_index_entries(&dst_index, &src_entry, set_current)?;
    if !registered_before && !src_entry.is_empty() {
        index_changed = true;
    }

    // 兜底：目标有该会话目录但索引仍没登记（例如数据早已在目标、源索引也是空的）
    if new_conv.is_dir() {
        let registered = read_json(&dst_index)
            .as_ref()
            .and_then(|v| v.get("conversations"))
            .and_then(|v| v.as_array())
            .map(|a| a.iter().any(|c| c.get("id").and_then(Value::as_str) == Some(conv_id)))
            .unwrap_or(false);
        if !registered {
            let minimal = json!({ "id": conv_id, "type": "craft" });
            let _ = put_ext_index_entries(&dst_index, &[minimal], Some(conv_id));
            index_changed = true;
        }
    }
    Ok((moved, index_changed))
}

/// 改写 `conversations` 的工作区五列，保持乐观锁语义（head_revision +1）。
///
/// 返回受影响行数。`affected == 0` 表示这条会话只存在于历史索引、`codebuddy.db`
/// 里并没有对应行（例如「旧版索引」会话）——这是正常情况，不是错误，调用方据此
/// 给出提示即可，不应中断迁移。
fn update_ext_workspace_columns(
    db_path: &Path,
    key: &ExtKey,
    new_ws: &str,
) -> Result<usize, String> {
    let conn = db::open_rw(db_path)?;
    let (wkey, wuri, wauth, wdisplay) = workspace_identity(new_ws)?;
    db::in_transaction(&conn, || {
        let rev = next_revision(&conn)?;
        let affected = conn
            .execute(
                "UPDATE conversations SET workspace = ?1, workspace_key = ?2, workspace_uri = ?3, \
                 workspace_authority = ?4, workspace_display_name = ?5, revision = ?6, \
                 updated_by = ?7 WHERE id = ?8 AND user_id = ?9",
                params![
                    new_ws,
                    wkey,
                    wuri,
                    wauth,
                    wdisplay,
                    rev,
                    EXT_UPDATED_BY,
                    key.conv_id,
                    key.uid
                ],
            )
            .map_err(db_err)?;
        Ok(affected)
    })
}

fn migrate_cli(env: &ToolEnv, session_id: &str, new_ws: &str) -> Result<Value, String> {
    let key = parse_cli_key(session_id)?;
    let old_file = cli_session_path(env, &key);
    if !old_file.is_file() {
        return Err(format!("未找到会话文件：{}", old_file.display()));
    }
    let old_rollback = cli_rollback_path(env, &key);
    let old_side = cli_side_dir(env, &key);

    let new_proj = cli_project_dir_name(new_ws);
    let new_dir = env.cli_projects.join(&new_proj);
    let new_file = new_dir.join(format!("{}.jsonl", key.sid));

    let do_backup = crate::settings::backup_enabled();
    let backup_dir = migrate_backup_dir(env);
    let dst = backup_dir.join("cli");
    if do_backup {
        copy_path(&old_file, &dst.join(format!("{}.jsonl", key.sid)))?;
        if old_rollback.is_file() {
            let _ = copy_path(&old_rollback, &dst.join(format!("{}.file-rollback.ndjson", key.sid)));
        }
        if old_side.is_dir() {
            let _ = copy_path(&old_side, &dst.join(&key.sid));
        }
    }

    std::fs::create_dir_all(&new_dir).map_err(|e| format!("创建目标项目目录失败：{e}"))?;
    if new_file.exists() && new_file != old_file {
        return Err(format!("目标位置已存在同名会话文件：{}", new_file.display()));
    }
    rewrite_cli_cwd(&old_file, &new_file, new_ws)?;

    if old_file != new_file {
        if old_rollback.is_file() {
            let _ = move_path(&old_rollback, &new_dir.join(format!("{}.file-rollback.ndjson", key.sid)));
        }
        if old_side.is_dir() {
            let _ = move_path(&old_side, &new_dir.join(&key.sid));
        }
        let _ = remove_path(&old_file);
        let old_proj_dir = env.cli_projects.join(&key.proj);
        if old_proj_dir.is_dir()
            && std::fs::read_dir(&old_proj_dir)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false)
        {
            let _ = std::fs::remove_dir(&old_proj_dir);
        }
    }

    Ok(json!({
        "ok": true,
        "changed": true,
        "source": SOURCE_CODEBUDDY_CLI,
        "sessionId": session_id,
        "from": key.proj,
        "to": new_proj,
        "oldDir": old_file.display().to_string(),
        "newDir": new_file.display().to_string(),
        "backup": do_backup.then(|| backup_dir.display().to_string()),
        "steps": if do_backup {
            vec!["已备份 CLI 会话文件", "已改写每行 cwd 并搬移文件"]
        } else {
            vec!["已改写每行 cwd 并搬移文件"]
        },
        "warnings": [],
    }))
}

/// 逐行改写 CLI jsonl 里的 `cwd` 字段并写到 `dst`。
fn rewrite_cli_cwd(src: &Path, dst: &Path, new_ws: &str) -> Result<(), String> {
    let file = std::fs::File::open(src).map_err(|e| format!("读取会话文件失败：{e}"))?;
    let reader = BufReader::with_capacity(256 * 1024, file);
    let tmp = dst.with_extension("jsonl.nexum-tmp");
    let out = std::fs::File::create(&tmp).map_err(|e| format!("创建目标文件失败：{e}"))?;
    let mut writer = BufWriter::new(out);
    for line in reader.lines() {
        let line = line.map_err(|e| format!("读取行失败：{e}"))?;
        if line.trim().is_empty() {
            writer.write_all(b"\n").map_err(|e| format!("写入失败：{e}"))?;
            continue;
        }
        let out_line = match serde_json::from_str::<Value>(&line) {
            Ok(mut v) if v.get("cwd").map(Value::is_string).unwrap_or(false) => {
                v["cwd"] = Value::String(new_ws.to_string());
                serde_json::to_string(&v).map_err(|e| format!("序列化行失败：{e}"))?
            }
            _ => line,
        };
        writer
            .write_all(out_line.as_bytes())
            .and_then(|_| writer.write_all(b"\n"))
            .map_err(|e| format!("写入失败：{e}"))?;
    }
    writer.flush().map_err(|e| format!("刷新失败：{e}"))?;
    drop(writer);
    std::fs::rename(&tmp, dst).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换会话文件失败：{e}")
    })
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
        let key = composite_key("vscode-ext", "uid-1", "ns-1", "ws-1", "conv-1");
        let parts: Vec<&str> = key.split('|').collect();
        assert_eq!(parts, vec!["vscode-ext", "uid-1", "ns-1", "ws-1", "conv-1"]);
        let cli_key = composite_key("codebuddy-cli", "", "proj", "", "sid");
        let parts: Vec<&str> = cli_key.split('|').collect();
        assert_eq!(parts, vec!["codebuddy-cli", "", "proj", "", "sid"]);
    }

    #[test]
    fn clean_ext_user_text_extracts_user_query() {
        let raw = "<user_info>\nOS Version: win32\nWorkspace Folder: e:/project/demo\n</user_info>\n\n<project_context>abc</project_context>\n\n<additional_data>\ncurrent_date: today\n</additional_data>\n\n<user_query>\n这个项目是干嘛的\n</user_query>";
        assert_eq!(clean_ext_user_text(raw), "这个项目是干嘛的");
        assert_eq!(
            extract_workspace_hint(raw).as_deref(),
            Some("e:/project/demo")
        );
    }

    #[test]
    fn decode_ns_workspace_reads_base64_path() {
        let encoded = general_purpose::STANDARD.encode("e:/project/blender-3Dpy");
        assert_eq!(
            decode_ns_workspace(&encoded).as_deref(),
            Some("e:/project/blender-3Dpy")
        );
        // 普通 uid 不应被误解码为路径
        assert!(decode_ns_workspace("ad6457ac-9192-442e-b626-73bf1ca0079d").is_none());
    }

    #[test]
    fn parse_ts_accepts_iso_and_millis() {
        assert_eq!(parse_ts(Some(&json!("1798029010370"))), 1_798_029_010_370);
        assert_eq!(parse_ts(Some(&json!(1798029010370i64))), 1_798_029_010_370);
        let iso = parse_ts(Some(&json!("2026-12-01T14:26:00.155Z")));
        assert!(iso > 1_700_000_000_000);
    }

    #[test]
    fn last_segment_handles_windows_and_unix() {
        assert_eq!(last_segment("e:\\project\\KiCad-PCBpy"), "KiCad-PCBpy");
        assert_eq!(last_segment("e:/project/KiCad-PCBpy/"), "KiCad-PCBpy");
        assert_eq!(last_segment("plain"), "plain");
    }
    // ---- 扩展会话 CRUD（临时数据目录夹具） ----

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct TempRoot(PathBuf);
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_env(base: &Path, ext_root: PathBuf) -> ToolEnv {
        ToolEnv {
            ext_root: Some(ext_root),
            cli_projects: base.join("cli-projects"),
            state_path: base.join("state.json"),
            cli_trash_root: base.join("cli-trash"),
            backup_root: base.join("backups"),
        }
    }

    struct ExtFixture {
        _tmp: Arc<TempRoot>,
        root: PathBuf,
        backup: PathBuf,
        env: ToolEnv,
        uid: &'static str,
        ns: &'static str,
        ws: &'static str,
        conv_a: &'static str,
        conv_legacy: &'static str,
    }

    impl ExtFixture {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let base = std::env::temp_dir().join(format!(
                "nexum-tool-sessions-{tag}-{}-{}-{n}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&base);
            let root = base.join("data");
            let backup = base.join("backups");
            let env = test_env(&base, root.clone());
            let fx = Self {
                _tmp: Arc::new(TempRoot(base)),
                root,
                backup,
                env,
                uid: "uid-test",
                ns: "ns-test",
                ws: "wshash",
                conv_a: "conva0001",
                conv_legacy: "convlegacy01",
            };
            fx.seed();
            fx
        }

        fn seg_dir(&self) -> PathBuf {
            self.root.join(self.uid).join("VSCode")
        }

        fn db_path(&self) -> PathBuf {
            self.seg_dir().join("codebuddy.db")
        }

        fn ws_dir(&self) -> PathBuf {
            self.seg_dir().join(self.ns).join("history").join(self.ws)
        }

        fn key(&self, conv: &str) -> String {
            format!("vscode-ext|{}|{}|{}|{}", self.uid, self.ns, self.ws, conv)
        }

        fn seed(&self) {
            let ws_dir = self.ws_dir();
            std::fs::create_dir_all(&ws_dir).unwrap();
            for (conv, name) in [(self.conv_a, "原始标题"), (self.conv_legacy, "旧会话")] {
                let conv_dir = ws_dir.join(conv);
                std::fs::create_dir_all(conv_dir.join("messages")).unwrap();
                let msg_text = format!(
                    "<user_info>\nOS Version: win32\nWorkspace Folder: e:/project/demo\n</user_info>\n\n<user_query>\n你好 {conv}\n</user_query>"
                );
                let inner = json!({
                    "role": "user",
                    "content": [{ "type": "text", "text": msg_text }],
                });
                let outer = json!({
                    "createdAt": "2026-12-01T14:26:31.069Z",
                    "extra": "{\"isHelperMessage\":false}",
                    "id": "m1",
                    "message": serde_json::to_string(&inner).unwrap(),
                    "role": "user",
                });
                std::fs::write(
                    conv_dir.join("messages").join("m1.json"),
                    serde_json::to_string(&outer).unwrap(),
                )
                .unwrap();
                let conv_index = json!({
                    "messages": [{ "id": "m1", "role": "user", "isComplete": true, "type": "text" }],
                    "requests": [],
                });
                std::fs::write(
                    conv_dir.join("index.json"),
                    serde_json::to_string(&conv_index).unwrap(),
                )
                .unwrap();
                let _ = name;
            }
            let ws_index = json!({
                "conversations": [
                    {
                        "chatMode": "craft",
                        "createdAt": "2026-12-01T14:26:00.155Z",
                        "id": self.conv_a,
                        "lastMessageAt": "2026-12-01T15:06:44.428Z",
                        "name": "原始标题",
                        "selectedModelId": "default-model",
                        "selectionRevision": 1,
                        "type": "craft",
                    },
                    {
                        "chatMode": "craft",
                        "createdAt": "2026-12-02T10:00:00.000Z",
                        "id": self.conv_legacy,
                        "lastMessageAt": "2026-12-02T11:00:00.000Z",
                        "name": "旧会话",
                        "type": "craft",
                    }
                ],
                "current": self.conv_a,
            });
            std::fs::write(
                ws_dir.join("index.json"),
                serde_json::to_string(&ws_index).unwrap(),
            )
            .unwrap();

            let conn = Connection::open(self.db_path()).unwrap();
            conn.execute_batch(
                "CREATE TABLE conversations (
                    id TEXT PRIMARY KEY, user_id TEXT NOT NULL, workspace TEXT NOT NULL,
                    display_cwd TEXT, workspace_key TEXT, workspace_uri TEXT, workspace_authority TEXT,
                    workspace_display_name TEXT, type TEXT NOT NULL DEFAULT 'craft',
                    title TEXT NOT NULL DEFAULT '', custom_title TEXT,
                    created_at INTEGER NOT NULL, last_message_at INTEGER NOT NULL,
                    pinned INTEGER NOT NULL DEFAULT 0, pinned_at INTEGER, pinned_changed_at INTEGER,
                    deleted_at INTEGER, archived_at INTEGER, status TEXT NOT NULL DEFAULT 'Pending',
                    is_playground INTEGER NOT NULL DEFAULT 0, revision INTEGER NOT NULL DEFAULT 0,
                    updated_by TEXT, runtime_provider TEXT, runtime_session_id TEXT,
                    fork_source_id TEXT, fork_source_request_id TEXT,
                    discovery_empty INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE conversation_runtime_sources (
                    user_id TEXT NOT NULL, authority TEXT NOT NULL, provider TEXT NOT NULL,
                    runtime_session_id TEXT NOT NULL, conversation_id TEXT NOT NULL,
                    registered_at INTEGER NOT NULL,
                    PRIMARY KEY (user_id, authority, provider, runtime_session_id)
                );
                CREATE TABLE catalog_applied_events (
                    user_id TEXT NOT NULL, conversation_id TEXT NOT NULL, event_id TEXT NOT NULL,
                    event_type TEXT NOT NULL, applied_at INTEGER NOT NULL,
                    PRIMARY KEY (user_id, conversation_id, event_id)
                );
                CREATE TABLE catalog_metadata (
                    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                    epoch TEXT NOT NULL, head_revision INTEGER NOT NULL CHECK (head_revision >= 0),
                    schema_version INTEGER NOT NULL CHECK (schema_version >= 1)
                );
                INSERT INTO catalog_metadata (singleton, epoch, head_revision, schema_version)
                    VALUES (1, 'epoch-1', 10, 1);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
                 workspace_display_name, type, title, created_at, last_message_at, status, revision, \
                 updated_by, runtime_provider, runtime_session_id, discovery_empty) \
                 VALUES (?1, ?2, 'e:/project/demo', 'uri-v1:file:///E%3A/project/demo', \
                 'file:///E%3A/project/demo', 'demo', 'craft', '原始标题', 1796135160155, \
                 1796137604428, 'Completed', 2, 'ide', 'cbc', 'runtime-1', 0)",
                params![self.conv_a, self.uid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversation_runtime_sources (user_id, authority, provider, \
                 runtime_session_id, conversation_id, registered_at) \
                 VALUES (?1, '', 'cbc', 'runtime-1', ?2, 1)",
                params![self.uid, self.conv_a],
            )
            .unwrap();
        }

        fn row(&self, conv: &str) -> Option<ExtDbMeta> {
            let conn = Connection::open(self.db_path()).unwrap();
            fetch_ext_row(&conn, self.uid, conv).unwrap()
        }

        fn meta(&self) -> (i64, i64) {
            let conn = Connection::open(self.db_path()).unwrap();
            let head: i64 = conn
                .query_row(
                    "SELECT head_revision FROM catalog_metadata WHERE singleton = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let updated: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM conversations WHERE updated_by = 'nexum'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            (head, updated)
        }

        fn list(&self) -> Value {
            list_ext_at("vscode-ext", &self.root, &self.env.cli_projects, &self.env.state_path).unwrap()
        }

        fn session(&self, conv: &str) -> Value {
            self.list()
                .get("sessions")
                .and_then(|v| v.as_array())
                .and_then(|a| {
                    a.iter()
                        .find(|s| s.get("convId").and_then(|v| v.as_str()) == Some(conv))
                        .cloned()
                })
                .expect("会话应在列表中")
        }
    }

    #[test]
    fn codebuddy_ide_segment_list_update_delete_restore_and_migrate() {
        // 复用同一套扩展夹具，只把目录段从 VSCode 改名为 CodeBuddyIDE：
        // 验证 codebuddy-ide 来源同样走通 list / 正文 / 编辑 / 软删恢复 / 迁移工作区，且与 vscode-ext 目录段隔离。
        let fx = ExtFixture::new("ide-seg");
        let vscode_seg = fx.root.join(fx.uid).join("VSCode");
        let ide_seg = fx.root.join(fx.uid).join("CodeBuddyIDE");
        std::fs::rename(&vscode_seg, &ide_seg).unwrap();

        // 目录段隔离：vscode-ext 读取不到 CodeBuddyIDE 段；codebuddy-ide 能列出全部会话
        let vs_list = list_ext_at("vscode-ext", &fx.root, &fx.env.cli_projects, &fx.env.state_path).unwrap();
        assert!(vs_list["sessions"].as_array().unwrap().is_empty());
        let ide_list = list_ext_at("codebuddy-ide", &fx.root, &fx.env.cli_projects, &fx.env.state_path).unwrap();
        let sessions = ide_list["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 2);
        let s = sessions
            .iter()
            .find(|s| s["convId"] == fx.conv_a)
            .expect("应列出 conv_a");
        assert_eq!(s["source"], "codebuddy-ide");
        assert_eq!(s["title"], "原始标题");

        let key = format!("codebuddy-ide|{}|{}|{}|{}", fx.uid, fx.ns, fx.ws, fx.conv_a);
        // 正文读取走 CodeBuddyIDE 目录段
        let page = transcript_ext_at(
            &fx.root,
            &fx.env.cli_projects,
            "codebuddy-ide",
            fx.uid,
            fx.ns,
            fx.ws,
            fx.conv_a,
            None,
            None,
        );
        assert!(
            serde_json::to_string(&page).unwrap().contains("你好 conva0001"),
            "应能从 CodeBuddyIDE 段读取正文"
        );

        // 重命名 + 置顶写入扩展数据库并递增 revision
        let r = update_ext_at(
            &fx.env,
            "codebuddy-ide",
            &key,
            &json!({ "title": "IDE 新标题", "pin": true }),
        )
        .unwrap();
        // 同时改标题与置顶：updated 为实际改写项数（2）
        assert_eq!(r["updated"], 2);
        assert_eq!(r["customTitle"], "IDE 新标题");
        let conn = Connection::open(ide_seg.join("codebuddy.db")).unwrap();
        let (title, pinned): (Option<String>, i64) = conn
            .query_row(
                "SELECT custom_title, pinned FROM conversations WHERE id = ?1",
                params![fx.conv_a],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(title.as_deref(), Some("IDE 新标题"));
        assert_eq!(pinned, 1);
        drop(conn);
        let ide_list = list_ext_at("codebuddy-ide", &fx.root, &fx.env.cli_projects, &fx.env.state_path).unwrap();
        let s = ide_list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["convId"] == fx.conv_a)
            .unwrap();
        assert_eq!(s["title"], "IDE 新标题");
        assert_eq!(s["pinned"], true);

        // 软删 → 恢复
        let r = delete_with_env(&fx.env, "codebuddy-ide", std::slice::from_ref(&key), false)
            .unwrap();
        assert_eq!(r["changed"], 1);
        let r = restore_with_env(&fx.env, "codebuddy-ide", std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);

        // 迁移工作区：目录搬到 CodeBuddyIDE 段下的新 hash 目录，数据库 workspace 列同步改写
        let new_ws = "e:/project/ide-moved";
        let r = migrate_workspace_with_env(&fx.env, "codebuddy-ide", &key, new_ws).unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(r["changed"], true);
        let new_dir = ide_seg
            .join(fx.ns)
            .join("history")
            .join(ext_workspace_hash(new_ws))
            .join(fx.conv_a);
        assert!(new_dir.is_dir(), "应搬到 CodeBuddyIDE 段的新工作区目录");
        assert!(new_dir.join("messages").join("m1.json").is_file());
        let ide_list = list_ext_at("codebuddy-ide", &fx.root, &fx.env.cli_projects, &fx.env.state_path).unwrap();
        let s = ide_list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["convId"] == fx.conv_a)
            .unwrap();
        assert_eq!(s["workspace"], new_ws);
    }

    #[test]
    fn workspace_identity_matches_extension_format() {
        assert_eq!(
            path_to_file_uri("e:/project/KiCad-PCBpy").unwrap(),
            "file:///E%3A/project/KiCad-PCBpy"
        );
        let (key, uri, auth, display) = workspace_identity("e:/project/KiCad-PCBpy").unwrap();
        assert_eq!(key, "uri-v1:file:///E%3A/project/KiCad-PCBpy");
        assert_eq!(uri, "file:///E%3A/project/KiCad-PCBpy");
        assert!(auth.is_none());
        assert_eq!(display, "KiCad-PCBpy");
        assert_eq!(
            path_to_file_uri("C:/Users/a b/demo").unwrap(),
            "file:///C%3A/Users/a%20b/demo"
        );
        assert!(path_to_file_uri("relative/path").is_err());
    }

    #[test]
    fn ext_rename_and_pin_write_catalog_like_extension() {
        let fx = ExtFixture::new("rename");
        let key = fx.key(fx.conv_a);

        // 重命名
        let r = update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "title": "  新标题  " })).unwrap();
        assert_eq!(r["updated"], 1);
        assert_eq!(r["customTitle"], "新标题");
        let row = fx.row(fx.conv_a).unwrap();
        assert_eq!(row.custom_title.as_deref(), Some("新标题"));
        assert_eq!(row.revision, 11);
        let (head, updated_rows) = fx.meta();
        assert_eq!(head, 11);
        assert_eq!(updated_rows, 1);
        let s = fx.session(fx.conv_a);
        assert_eq!(s["title"], "新标题");
        assert_eq!(s["rawTitle"], "原始标题");
        assert_eq!(s["customTitle"], "新标题");
        assert_eq!(s["dbBacked"], true);

        // 置顶
        update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "pin": true })).unwrap();
        let row = fx.row(fx.conv_a).unwrap();
        assert!(row.pinned);
        assert!(row.pinned_at.is_some());
        assert_eq!(row.revision, 12);
        assert_eq!(fx.meta().0, 12);
        let s = fx.session(fx.conv_a);
        assert_eq!(s["pinned"], true);
        // 置顶会话排在列表最前
        assert_eq!(fx.list()["sessions"][0]["convId"], fx.conv_a);

        // 清空自定义标题 → 恢复默认标题
        update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "title": "   " })).unwrap();
        let row = fx.row(fx.conv_a).unwrap();
        assert!(row.custom_title.is_none());
        assert_eq!(fx.session(fx.conv_a)["title"], "原始标题");

        // 取消置顶
        update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "pin": false })).unwrap();
        let row = fx.row(fx.conv_a).unwrap();
        assert!(!row.pinned);
        assert!(row.pinned_at.is_none());
        assert_eq!(row.revision, 14);
    }

    #[test]
    fn ext_update_rejects_bad_input() {
        let fx = ExtFixture::new("bad");
        let key = fx.key(fx.conv_a);
        assert!(update_ext_at(&fx.env, "vscode-ext", &key, &json!({})).is_err());
        assert!(update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "title": "x".repeat(121) })).is_err());
        assert!(update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "title": "a\nb" })).is_err());
        assert!(parse_cli_key(&fx.key(fx.conv_a)).is_err());
        assert!(update_ext_at(&fx.env, "vscode-ext", "bad-key", &json!({ "pin": true })).is_err());
    }

    #[test]
    fn ext_soft_delete_and_restore() {
        let fx = ExtFixture::new("soft");
        let key = fx.key(fx.conv_a);
        let r = delete_with_env(&fx.env, "vscode-ext", std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        let row = fx.row(fx.conv_a).unwrap();
        assert!(row.deleted_at.is_some());
        assert_eq!(row.revision, 11);
        let s = fx.session(fx.conv_a);
        assert!(s["deletedAt"].is_i64());

        // 重复软删不报错也不重复改版本
        let r = delete_with_env(&fx.env, "vscode-ext", std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 0);
        assert_eq!(fx.meta().0, 11);

        // 回收站中的会话不能重命名
        assert!(update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "title": "x" })).is_err());

        let r = restore_with_env(&fx.env, "vscode-ext", std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(fx.row(fx.conv_a).unwrap().deleted_at.is_none());
        let r = restore_with_env(&fx.env, "vscode-ext", &[key]).unwrap();
        assert_eq!(r["changed"], 0);
        assert!(fx.session(fx.conv_a)["deletedAt"].is_null());
    }

    #[test]
    fn ext_hard_delete_purges_rows_files_and_index_with_backup() {
        let fx = ExtFixture::new("hard");
        let key = fx.key(fx.conv_a);
        let r = hard_delete_ext(&fx.env, "vscode-ext", &[parse_ext_key("vscode-ext", &key).unwrap()], &fx.backup).unwrap();
        assert_eq!(r["changed"], 1);
        assert_eq!(r["filesRemoved"], 1);
        let backup = r["backup"].as_str().unwrap().to_string();
        assert!(Path::new(&backup).is_file(), "应先生成数据库备份");
        assert!(r["warnings"].as_array().unwrap().is_empty());

        // 数据库记录与关联表已清理
        assert!(fx.row(fx.conv_a).is_none());
        let conn = Connection::open(fx.db_path()).unwrap();
        let sources: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1",
                [fx.conv_a],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sources, 0);

        // 历史目录与索引条目已删除，current 顺延
        assert!(!fx.ws_dir().join(fx.conv_a).exists());
        let idx = read_json(&fx.ws_dir().join("index.json")).unwrap();
        let convs = idx["conversations"].as_array().unwrap();
        assert_eq!(convs.len(), 1);
        assert_eq!(convs[0]["id"], fx.conv_legacy);
        assert_eq!(idx["current"], fx.conv_legacy);
        assert!(!fx.list()["sessions"].as_array().unwrap().iter().any(|s| s["convId"] == fx.conv_a));
    }

    #[test]
    fn ext_legacy_index_only_session_is_materialized_on_first_write() {
        let fx = ExtFixture::new("legacy");
        assert!(fx.row(fx.conv_legacy).is_none());
        let s = fx.session(fx.conv_legacy);
        assert_eq!(s["dbBacked"], false);
        assert_eq!(s["canEdit"], true);
        assert_eq!(s["workspace"], "e:/project/demo");

        let key = fx.key(fx.conv_legacy);
        update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "title": "改名了", "pin": true })).unwrap();
        let row = fx.row(fx.conv_legacy).unwrap();
        assert_eq!(row.custom_title.as_deref(), Some("改名了"));
        assert!(row.pinned);
        assert_eq!(row.revision, 13); // 补建记录 +1、改名 +1、置顶 +1（head 从 10 起）
        let conn = Connection::open(fx.db_path()).unwrap();
        let (workspace, wkey, wuri, wdisplay, provider, runtime_id): (
            String,
            String,
            String,
            String,
            String,
            String,
        ) = conn
            .query_row(
                "SELECT workspace, workspace_key, workspace_uri, workspace_display_name, \
                 runtime_provider, runtime_session_id FROM conversations WHERE id = ?1",
                [fx.conv_legacy],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(workspace, "e:/project/demo");
        assert_eq!(wkey, "uri-v1:file:///E%3A/project/demo");
        assert_eq!(wuri, "file:///E%3A/project/demo");
        assert_eq!(wdisplay, "demo");
        assert_eq!(provider, EXT_IDE_MAIN_RUNTIME_PROVIDER);
        assert_eq!(runtime_id, fx.conv_legacy);
        let s = fx.session(fx.conv_legacy);
        assert_eq!(s["title"], "改名了");
        assert_eq!(s["dbBacked"], true);
    }



    #[test]
    fn transcript_ext_at_paginates_latest_first_without_truncation() {
        let fx = ExtFixture::new("transcript-page");
        let ws_dir = fx.ws_dir();
        std::fs::create_dir_all(&ws_dir).unwrap();
        // 构造 130 条消息，最后一条超长
        let mut entries = Vec::new();
        for i in 0..130 {
            let text = if i == 129 {
                "长".repeat(35_000)
            } else {
                format!("第 {i} 条消息")
            };
            let inner = json!({ "role": "assistant", "content": [{ "type": "text", "text": text }] });
            let outer = json!({
                "createdAt": "2026-12-01T14:26:31.069Z",
                "extra": "{\"isHelperMessage\":false}",
                "id": format!("m{i}"),
                "message": serde_json::to_string(&inner).unwrap(),
                "role": "assistant",
            });
            let conv = "paginated01";
            let conv_dir = ws_dir.join(conv);
            std::fs::create_dir_all(conv_dir.join("messages")).unwrap();
            std::fs::write(
                conv_dir.join("messages").join(format!("m{i}.json")),
                serde_json::to_string(&outer).unwrap(),
            )
            .unwrap();
            entries.push(json!({ "id": format!("m{i}"), "role": "assistant", "isComplete": true, "type": "text" }));
        }
        let mut ws_index = json!({
            "conversations": [{
                "createdAt": "2026-12-01T14:26:00.155Z",
                "id": "paginated01",
                "lastMessageAt": "2026-12-01T15:06:44.428Z",
                "name": "分页会话",
                "type": "craft",
            }],
            "current": "paginated01",
        });
        ws_index["conversations"][0]["messageCount"] = json!(entries.len());
        std::fs::write(
            ws_dir.join("paginated01").join("index.json"),
            serde_json::to_string(&json!({ "messages": entries, "requests": [] })).unwrap(),
        )
        .unwrap();
        std::fs::write(
            ws_dir.join("index.json"),
            serde_json::to_string(&ws_index).unwrap(),
        )
        .unwrap();

        // 首屏：默认只取最新一页，不含超长截断
        let page = transcript_ext_at(&fx.root, &fx.env.cli_projects, "vscode-ext", fx.uid, fx.ns, fx.ws, "paginated01", None, Some(5));
        assert_eq!(page["totalMessages"], 130);
        assert_eq!(page["hasMore"], true);
        assert_eq!(page["nextCursor"], 125);
        let msgs = page["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 5);
        assert_eq!(msgs[0]["seq"], 125);
        assert_eq!(msgs[4]["seq"], 129);
        assert_eq!(msgs[4]["text"].as_str().unwrap().chars().count(), 35_000);

        // 往前翻页
        let older = transcript_ext_at(&fx.root, &fx.env.cli_projects, "vscode-ext", fx.uid, fx.ns, fx.ws, "paginated01", Some(125), Some(5));
        assert_eq!(older["hasMore"], true);
        assert_eq!(older["nextCursor"], 120);
        assert_eq!(older["messages"][0]["seq"], 120);
    }

    #[test]
    fn ext_legacy_session_without_workspace_uses_index_and_state() {
        let fx = ExtFixture::new("legacy-nodb");
        // 造一条既没有目录记录、也解析不出工作区路径的旧版仅索引会话
        let conv = "convnowork01";
        let conv_dir = fx.ws_dir().join(conv);
        std::fs::create_dir_all(&conv_dir).unwrap();
        let idx_path = fx.ws_dir().join("index.json");
        let mut idx = read_json(&idx_path).unwrap();
        idx["conversations"].as_array_mut().unwrap().push(json!({
            "id": conv,
            "name": "无工作区会话",
            "createdAt": "2026-12-03T10:00:00.000Z",
            "lastMessageAt": "2026-12-03T11:00:00.000Z",
            "type": "craft",
        }));
        std::fs::write(&idx_path, serde_json::to_string(&idx).unwrap()).unwrap();

        let s = fx.session(conv);
        assert_eq!(s["dbBacked"], false);
        assert_eq!(s["canEdit"], true);
        assert!(s["workspace"].is_null());

        let key = fx.key(conv);
        // 重命名 → 写入历史索引
        update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "title": "本地改名" })).unwrap();
        let idx = read_json(&idx_path).unwrap();
        let entry = idx["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == conv)
            .cloned()
            .unwrap();
        assert_eq!(entry["name"], "本地改名");
        assert_eq!(entry["nameSource"], "user");
        let s = fx.session(conv);
        assert_eq!(s["title"], "本地改名");
        assert_eq!(s["rawTitle"], "无工作区会话");
        assert_eq!(s["dbBacked"], false);

        // 置顶 → 写本地状态
        update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "pin": true })).unwrap();
        assert_eq!(fx.session(conv)["pinned"], true);

        // 软删 → 从索引摘除并进入回收站
        let r = delete_with_env(&fx.env, "vscode-ext", std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(fx.session(conv)["deletedAt"].is_i64());
        let idx = read_json(&idx_path).unwrap();
        assert!(!idx["conversations"].as_array().unwrap().iter().any(|c| c["id"] == conv));
        // 回收站中的会话不能重命名
        assert!(update_ext_at(&fx.env, "vscode-ext", &key, &json!({ "title": "x" })).is_err());

        // 恢复 → 写回索引，自定义标题保持
        let r = restore_with_env(&fx.env, "vscode-ext", std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        let idx = read_json(&idx_path).unwrap();
        assert!(idx["conversations"].as_array().unwrap().iter().any(|c| c["id"] == conv));
        let s = fx.session(conv);
        assert!(s["deletedAt"].is_null());
        assert_eq!(s["title"], "本地改名");

        // 彻底删除 → 索引条目与本地状态一起清理
        let backup_dir = fx.env.new_backup_dir("ext-delete");
        let r = hard_delete_ext(&fx.env, "vscode-ext", &[parse_ext_key("vscode-ext", &key).unwrap()], &backup_dir).unwrap();
        assert_eq!(r["changed"], 1);
        let idx = read_json(&idx_path).unwrap();
        assert!(!idx["conversations"].as_array().unwrap().iter().any(|c| c["id"] == conv));
        assert!(!fx.ws_dir().join(conv).exists());
        assert!(fx.list()["sessions"].as_array().unwrap().iter().all(|s| s["convId"] != conv));
    }

    fn write_cli_session(proj_dir: &Path, sid: &str, messages: &[(&str, &str)]) -> PathBuf {
        std::fs::create_dir_all(proj_dir).unwrap();
        let path = proj_dir.join(format!("{sid}.jsonl"));
        let mut lines = vec![serde_json::to_string(&json!({
            "type": "session-meta",
            "cwd": "e:/project/demo",
        })).unwrap()];
        lines.push(serde_json::to_string(&json!({
            "type": "ai-title",
            "title": "自动标题",
        })).unwrap());
        for (i, (role, text)) in messages.iter().enumerate() {
            lines.push(serde_json::to_string(&json!({
                "type": "message",
                "role": role,
                "content": text,
                "timestamp": 1796000000000i64 + i as i64,
            })).unwrap());
        }
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    #[test]
    fn cli_rename_pin_soft_delete_restore_and_hard_delete() {
        let base = std::env::temp_dir().join(format!(
            "nexum-tool-cli-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let env = test_env(&base, base.join("data"));
        let proj = "e-project-demo";
        let sid = "sess0001";
        let proj_dir = env.cli_projects.join(proj);
        let file = write_cli_session(
            &proj_dir,
            sid,
            &[("user", "帮我看看这个项目"), ("assistant", "好的")],
        );
        // 侧目录与 file-history
        std::fs::create_dir_all(proj_dir.join(sid).join("tool-results")).unwrap();
        std::fs::write(proj_dir.join(format!("{sid}.file-rollback.ndjson")), "{}\n").unwrap();
        let fh = base.join("file-history").join(sid);
        std::fs::create_dir_all(&fh).unwrap();
        std::fs::write(fh.join("v1"), "snapshot").unwrap();

        let list = list_cli(&env).unwrap();
        let s = list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["convId"] == sid)
            .cloned()
            .unwrap();
        assert_eq!(s["title"], "自动标题");
        assert_eq!(s["canEdit"], true);

        let key = composite_key(SOURCE_CODEBUDDY_CLI, "", proj, "", sid);
        // 重命名 → 追加 custom-title
        let r = update_cli_at(&env, &key, &json!({ "title": "手动标题" })).unwrap();
        assert_eq!(r["customTitle"], "手动标题");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"custom-title\""));
        assert_eq!(scan_cli_session(&file).custom_title.as_deref(), Some("手动标题"));

        // 置顶 → 本地状态
        update_cli_at(&env, &key, &json!({ "pin": true })).unwrap();
        let list = list_cli(&env).unwrap();
        assert_eq!(list["sessions"][0]["convId"], sid);
        assert_eq!(list["sessions"][0]["pinned"], true);

        // 软删 → 会话文件移入 Nexum 回收站
        let r = delete_with_env(&env, SOURCE_CODEBUDDY_CLI, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!file.exists());
        assert!(!proj_dir.join(sid).exists());
        assert!(!proj_dir.join(format!("{sid}.file-rollback.ndjson")).exists());
        assert!(!fh.exists());
        let list = list_cli(&env).unwrap();
        let trashed = list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["convId"] == sid)
            .cloned()
            .unwrap();
        assert!(trashed["deletedAt"].is_i64());

        // 恢复 → 文件移回
        let r = restore_with_env(&env, SOURCE_CODEBUDDY_CLI, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(file.is_file());
        assert!(proj_dir.join(sid).is_dir());
        assert!(fh.is_dir());

        // 彻底删除 → 备份后删除
        let backup_dir = env.new_backup_dir("cli-delete");
        let r = hard_delete_cli(&env, &[parse_cli_key(&key).unwrap()], &backup_dir).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!r["backup"].as_str().unwrap().is_empty());
        assert!(!file.exists());
        assert!(list_cli(&env).unwrap()["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["convId"] != sid));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn migrate_ext_moves_dir_index_and_db_columns() {
        let fx = ExtFixture::new("migrate-ext");
        let key = fx.key(fx.conv_a);

        // 旧目录存在，新目录不存在
        let old_conv_dir = fx.ws_dir().join(fx.conv_a);
        assert!(old_conv_dir.is_dir());
        let new_ws = "e:/project/renamed";
        let new_hash = ext_workspace_hash(new_ws);
        // 夹具 uid=uid-test / ns=ns-test（非 base64），ns 保持不变
        let new_ws_dir = fx.seg_dir().join(fx.ns).join("history").join(&new_hash);
        let new_conv_dir = new_ws_dir.join(fx.conv_a);
        assert!(!new_conv_dir.exists());

        let r = migrate_workspace_with_env(&fx.env, "vscode-ext", &key, new_ws).unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(r["changed"], true);

        // 1) 正文目录已搬移到新 hash 目录
        assert!(!old_conv_dir.exists(), "旧目录应已移除");
        assert!(new_conv_dir.is_dir(), "新目录应已建立");
        assert!(new_conv_dir.join("messages").join("m1.json").is_file());

        // 2) 数据库工作区列已改写
        let row = fx.row(fx.conv_a).unwrap();
        assert_eq!(row.workspace.as_deref(), Some(new_ws));
        // revision 递增（夹具初始 2 → 迁移后应 > 2）
        assert!(row.revision > 2, "revision 应递增，实际 {}", row.revision);
        let (head, updated) = fx.meta();
        assert_eq!(head, 11, "head_revision 应 +1");
        assert_eq!(updated, 1, "updated_by 应为 nexum");

        // 3) 新索引含该会话、旧索引已移除
        let new_index = read_json(&new_ws_dir.join("index.json")).unwrap();
        let convs = new_index["conversations"].as_array().unwrap();
        assert!(convs.iter().any(|c| c["id"] == fx.conv_a));

        // 4) 列表按新工作区显示
        let s = fx.session(fx.conv_a);
        assert_eq!(s["workspace"], new_ws);

        // 5) 备份目录已生成
        assert!(!r["backup"].as_str().unwrap().is_empty());
    }

    #[test]
    fn migrate_ext_index_only_session_succeeds_without_db_row() {
        // 复现用户遇到的 bug：会话只存在于历史索引、codebuddy.db 没有对应行时，
        // 迁移不应因为「数据库中没有找到这条会话」而失败，而应正常搬目录 + 改索引。
        let fx = ExtFixture::new("migrate-indexonly");
        // conv_legacy 只出现在 index.json 里（seed 未给它写 db 行）
        let key = fx.key(fx.conv_legacy);
        assert!(fx.row(fx.conv_legacy).is_none(), "夹具中 legacy 会话无 db 行");

        let new_ws = "e:/project/renamed-legacy";
        let new_hash = ext_workspace_hash(new_ws);
        let new_ws_dir = fx.seg_dir().join(fx.ns).join("history").join(&new_hash);
        let new_conv_dir = new_ws_dir.join(fx.conv_legacy);

        let r = migrate_workspace_with_env(&fx.env, "vscode-ext", &key, new_ws).unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(r["changed"], true);

        // 正文目录已搬到新哈希目录
        assert!(new_conv_dir.is_dir(), "新目录应已建立");
        assert!(new_conv_dir.join("messages").join("m1.json").is_file());
        // 新索引含该会话
        let idx = read_json(&new_ws_dir.join("index.json")).unwrap();
        assert!(idx["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == fx.conv_legacy));
        // 应有一条「仅索引、无数据库行」的提示，而不是报错
        assert!(r["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("只存在于历史索引")));
    }

    #[test]
    fn migrate_ext_source_already_renamed_into_hash_dir() {
        // 复现「旧目录已被重命名」：用户先把物理目录改名，于是旧哈希目录只剩一个
        // 空 index.json（{conversations:[],current:""}），真正的会话正文和索引已经在
        // 目标哈希目录里。此时迁移到目标必须成功（且不覆盖、不报错）。
        let fx = ExtFixture::new("migrate-renamed");
        let conv = fx.conv_a;
        let db_row = fx.row(conv).unwrap();
        let key = fx.key(conv);

        let new_ws = "E:\\project\\tencentMaps";
        let new_hash = ext_workspace_hash(new_ws);
        let new_ws_dir = fx.seg_dir().join(fx.ns).join("history").join(&new_hash);
        std::fs::create_dir_all(&new_ws_dir).unwrap();

        // 模拟「已重命名」：把会话正文目录从旧哈希目录搬到新哈希目录
        let old_conv_dir = fx.ws_dir().join(conv);
        std::fs::rename(&old_conv_dir, new_ws_dir.join(conv)).unwrap();
        std::fs::write(
            new_ws_dir.join("index.json"),
            serde_json::to_string(&json!({
                "conversations": [{ "id": conv, "name": "重命名后" }],
                "current": conv,
            }))
            .unwrap(),
        )
        .unwrap();
        // 旧哈希目录的索引被清空（与真实数据一致）
        std::fs::write(
            fx.ws_dir().join("index.json"),
            "{\"conversations\":[],\"current\":\"\"}",
        )
        .unwrap();

        // 迁移到「已经存在数据」的目标：不得报错、不得覆盖丢失
        let r = migrate_workspace_with_env(&fx.env, "vscode-ext", &key, new_ws)
            .expect("旧目录已重命名、目标已有数据时，迁移应成功合并而不是报错");
        assert_eq!(r["changed"], true);

        // 目标正文仍在，且索引里仍登记该会话
        assert!(new_ws_dir.join(conv).join("messages").join("m1.json").is_file());
        let idx = read_json(&new_ws_dir.join("index.json")).unwrap();
        assert!(idx["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == conv));

        // 数据库工作区已改写
        let after = fx.row(conv).unwrap();
        assert_eq!(after.workspace.as_deref(), Some(new_ws));
        assert!(after.revision > db_row.revision, "revision 应递增");

        // 旧哈希目录不再残留该会话正文（避免原平台按旧工作区又看到一份）
        assert!(!old_conv_dir.exists(), "旧哈希目录不应残留该会话正文");
    }

    #[test]
    fn migrate_ext_rewrites_message_workspace_hint() {
        // 会话正文里内嵌的「Workspace Folder:」应随迁移改写为新路径（列表从这里兜底读工作区）。
        let fx = ExtFixture::new("migrate-hint");
        let conv = fx.conv_a;
        let key = fx.key(conv);
        let new_ws = "E:/project/renamed-hint";

        let r = migrate_workspace_with_env(&fx.env, "vscode-ext", &key, new_ws).unwrap();
        assert_eq!(r["changed"], true);

        // 找到新哈希目录里这条会话的首个消息文件，确认 Workspace Folder 已是新路径
        let new_hash = ext_workspace_hash(new_ws);
        let conv_dir = fx.seg_dir().join(fx.ns).join("history").join(&new_hash).join(conv);
        let msg = std::fs::read_to_string(conv_dir.join("messages").join("m1.json")).unwrap();
        assert!(msg.contains(&format!("Workspace Folder: {}", new_ws)), "消息里的工作区提示应已改写: {msg}");
        assert!(!msg.contains("Workspace Folder: e:/project/demo"), "旧工作区提示应已被替换");

        // 列表按新工作区显示
        let s = fx.session(conv);
        assert_eq!(s["workspace"], new_ws);
    }

    #[test]
    fn migrate_ext_hint_rewrite_without_readable_old_workspace() {
        // 用户的实际情形：旧哈希目录已清空、拿不到旧工作区，仍应把正文里的 Workspace Folder 改成新路径。
        let fx = ExtFixture::new("migrate-hint-noold");
        let conv = fx.conv_a;
        let key = fx.key(conv);
        // 清空旧索引，模拟「目录已被重命名、旧哈希目录只剩空索引」
        std::fs::write(fx.ws_dir().join("index.json"), "{\"conversations\":[],\"current\":\"\"}").unwrap();

        let new_ws = "E:/project/tencentMaps";
        let new_hash = ext_workspace_hash(new_ws);
        let new_ws_dir = fx.seg_dir().join(fx.ns).join("history").join(&new_hash);
        // 把会话正文先挪到目标哈希目录（模拟扩展已按新目录重建）
        std::fs::rename(fx.ws_dir().join(conv), new_ws_dir.join(conv)).ok();
        std::fs::create_dir_all(&new_ws_dir).ok();

        let r = migrate_workspace_with_env(&fx.env, "vscode-ext", &key, new_ws).unwrap();
        assert_eq!(r["changed"], true);

        let msg = std::fs::read_to_string(new_ws_dir.join(conv).join("messages").join("m1.json")).unwrap();
        assert!(msg.contains(&format!("Workspace Folder: {}", new_ws)), "即使拿不到旧工作区，也应改写提示: {msg}");
    }

    #[test]
    fn migrate_ext_uses_md5_hash_matching_extension() {
        // 与扩展 hashIdeMainWorkspace 对齐：md5(fsPath)
        assert_eq!(
            ext_workspace_hash("e:/project/KiCad-PCBpy"),
            "bf1b269c6c26e5d770816f8aba8283f1"
        );
        assert_eq!(
            ext_workspace_hash("e:\\project\\KiCad-PCBpy"),
            "bf1b269c6c26e5d770816f8aba8283f1"
        );
        assert_eq!(
            ext_workspace_hash("e:/project/blender-3Dpy/"),
            "1065a5116074001917191cb182fca1a8"
        );
    }

    #[test]
    fn migrate_cli_rewrites_cwd_and_moves_file() {
        use std::io::Write;
        let base = std::env::temp_dir().join(format!(
            "nexum-cli-migrate-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let projects = base.join("projects");
        let old_proj = "e-project-old";
        let sid = "sess-1";
        let proj_dir = projects.join(old_proj);
        std::fs::create_dir_all(&proj_dir).unwrap();
        let file = proj_dir.join(format!("{sid}.jsonl"));
        let lines = vec![
            json!({"type":"session-meta","id":"m0","sessionId":sid,"cwd":"e:/project/old"}),
            json!({"type":"message","id":"m1","role":"user","sessionId":sid,"cwd":"e:/project/old","content":"hi"}),
        ];
        let mut f = std::fs::File::create(&file).unwrap();
        for l in &lines {
            writeln!(f, "{}", serde_json::to_string(l).unwrap()).unwrap();
        }
        drop(f);

        let env = ToolEnv {
            ext_root: None,
            cli_projects: projects.clone(),
            state_path: base.join("state.json"),
            cli_trash_root: base.join("cli-trash"),
            backup_root: base.join("backups"),
        };
        let key = composite_key(SOURCE_CODEBUDDY_CLI, "", old_proj, "", sid);
        let new_ws = "e:/project/new";
        let r = migrate_workspace_with_env(&env, SOURCE_CODEBUDDY_CLI, &key, new_ws).unwrap();
        assert_eq!(r["changed"], true);

        let new_proj = cli_project_dir_name(new_ws);
        assert_eq!(new_proj, "e-project-new");
        let new_file = projects.join(&new_proj).join(format!("{sid}.jsonl"));
        assert!(new_file.is_file(), "文件应搬到新项目目录");
        assert!(!file.exists(), "旧文件应移除");

        // 所有行的 cwd 都应改成新路径
        let content = std::fs::read_to_string(&new_file).unwrap();
        for line in content.lines().filter(|l| !l.trim().is_empty()) {
            let v: Value = serde_json::from_str(line).unwrap();
            assert_eq!(v["cwd"], new_ws);
        }
        // 旧空项目目录应被清理
        assert!(!proj_dir.exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ext_workspace_hash_lowercases_drive_letter_like_extension() {
        // 扩展 hashIdeMainWorkspace = md5(path.normalize(URI.file(p).fsPath))，
        // 而 URI.file().fsPath 会把盘符转小写。用户输入的 `E:\...` 必须算出与 `e:\...`
        // 相同的哈希，否则迁移后的会话会落进扩展永远不会读取的目录（表现为「迁移后不显示」）。
        assert_eq!(
            ext_workspace_hash("E:\\project\\KiCad-PCBpy"),
            "bf1b269c6c26e5d770816f8aba8283f1"
        );
        assert_eq!(
            ext_workspace_hash("E:\\project\\qinglong\\MyTask\\tencentMaps"),
            "d50a3abdf02c3ffeac4d1fab8bba5b15"
        );
        assert_eq!(
            ext_workspace_hash("E:/project/qinglong/MyTask/tencentMaps"),
            "d50a3abdf02c3ffeac4d1fab8bba5b15"
        );
    }

    #[test]
    fn migrate_ext_uppercase_drive_lands_in_extension_hash_dir_and_drops_old_index() {
        let fx = ExtFixture::new("migrate-upper-drive");
        let conv = fx.conv_a;
        let key = fx.key(conv);
        let new_ws = "E:\\project\\KiCad-PCBpy";

        let r = migrate_workspace_with_env(&fx.env, "vscode-ext", &key, new_ws).unwrap();
        assert_eq!(r["changed"], true);

        // 1) 正文目录必须落在扩展按 fsPath 算出来的哈希目录（小写盘符）
        let hash = "bf1b269c6c26e5d770816f8aba8283f1";
        let new_dir = fx.seg_dir().join(fx.ns).join("history").join(hash);
        assert!(new_dir.join(conv).join("messages").join("m1.json").is_file());

        // 2) 旧索引里这条会话必须被移除（之前会原样写回，导致列表出现旧、新两条）
        let old_idx = read_json(&fx.ws_dir().join("index.json")).unwrap();
        assert!(old_idx["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["id"] != conv));

        // 3) 列表里只出现一次，且工作区是新路径
        let list = fx.list();
        let hits: Vec<&Value> = list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["convId"] == conv)
            .collect();
        assert_eq!(hits.len(), 1, "同一条会话不应在列表里重复出现: {list}");
        assert_eq!(hits[0]["workspace"], new_ws);
    }

    #[test]
    fn migrate_ext_cleans_stale_duplicate_index_in_other_ws_dir() {
        let fx = ExtFixture::new("migrate-stale-dup");
        let conv = fx.conv_a;
        let key = fx.key(conv);
        // 造一份「历史残留」：另一个哈希目录的索引里也登记了同一条会话，但没有正文目录
        let stale_ws = fx.seg_dir().join(fx.ns).join("history").join("stalehash0001");
        std::fs::create_dir_all(&stale_ws).unwrap();
        std::fs::write(
            stale_ws.join("index.json"),
            serde_json::to_string(&json!({
                "conversations": [{ "id": conv, "name": "旧残留" }],
                "current": conv,
            }))
            .unwrap(),
        )
        .unwrap();

        // 去重：列表里同一条会话只应出现一次（优先保留正文目录存在的那份）
        let before = fx.list();
        let hits = before["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["convId"] == conv)
            .count();
        assert_eq!(hits, 1, "列表应按 convId 去重: {before}");

        // 迁移后残留条目被清掉
        let new_ws = "E:\\project\\fresh";
        let r = migrate_workspace_with_env(&fx.env, "vscode-ext", &key, new_ws).unwrap();
        assert_eq!(r["changed"], true);
        let stale_idx = read_json(&stale_ws.join("index.json")).unwrap();
        assert!(
            stale_idx["conversations"].as_array().unwrap().is_empty(),
            "其它哈希目录里残留的同一条索引应被清理: {stale_idx}"
        );
    }

    #[test]
    fn migrate_ext_repairs_session_stuck_in_wrong_hash_dir() {
        // 旧版本哈希没把盘符转小写：会话被搬进了「大写盘符」算出来的哈希目录（扩展永远不读）。
        // 用户再迁移到同一个路径时，不能因为「工作区没变化」被提前返回挡掉，必须把目录搬到正确哈希。
        let fx = ExtFixture::new("migrate-wrong-hash");
        let conv = fx.conv_a;
        let new_ws = "E:\\project\\KiCad-PCBpy";
        let wrong_hash = crate::md5::md5_hex(b"E:\\project\\KiCad-PCBpy");
        let right_hash = "bf1b269c6c26e5d770816f8aba8283f1";
        assert_ne!(wrong_hash, right_hash);

        let wrong_dir = fx.seg_dir().join(fx.ns).join("history").join(&wrong_hash);
        std::fs::create_dir_all(&wrong_dir).unwrap();
        std::fs::rename(fx.ws_dir().join(conv), wrong_dir.join(conv)).unwrap();
        std::fs::write(
            wrong_dir.join("index.json"),
            serde_json::to_string(&json!({
                "conversations": [{ "id": conv, "name": "已迁移" }],
                "current": conv,
            }))
            .unwrap(),
        )
        .unwrap();
        let conn = Connection::open(fx.db_path()).unwrap();
        conn.execute(
            "UPDATE conversations SET workspace = ?1 WHERE id = ?2",
            params![new_ws, conv],
        )
        .unwrap();
        drop(conn);
        // 提示也已是新路径（模拟旧版本迁移已经改过提示、只是目录落错了哈希）
        let msg_path = wrong_dir.join(conv).join("messages").join("m1.json");
        let raw = std::fs::read_to_string(&msg_path).unwrap();
        std::fs::write(&msg_path, raw.replace("e:/project/demo", new_ws)).unwrap();

        let wrong_key = format!("vscode-ext|{}|{}|{}|{}", fx.uid, fx.ns, wrong_hash, conv);
        let r = migrate_workspace_with_env(&fx.env, "vscode-ext", &wrong_key, new_ws).unwrap();
        assert_eq!(r["changed"], true, "工作区没变但目录不在正确哈希目录时仍应搬移: {r}");

        let right_dir = fx.seg_dir().join(fx.ns).join("history").join(right_hash);
        assert!(right_dir.join(conv).join("messages").join("m1.json").is_file());
        assert!(!wrong_dir.join(conv).exists());
        let idx = read_json(&wrong_dir.join("index.json")).unwrap();
        assert!(idx["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["id"] != conv));
    }

    // ---- 插件 5.1（catalog：codebuddy.db 索引 + ~/.codebuddy/projects jsonl 正文）兼容 ----

    fn write_v51_jsonl(jsonl: &Path, cid: &str, cwd: &str, user: &str, assistant: &str) {
        if let Some(p) = jsonl.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let lines = [
            json!({"type":"session-meta","id":format!("{cid}-session-meta"),"sessionId":cid,"timestamp":1796135160155i64,"meta":{"codebuddy.ai/hostKind":"codebuddy-ide-4.x"},"cwd":cwd}),
            json!({"id":"m1","timestamp":1796135161000i64,"type":"message","role":"user","content":[{"type":"input_text","text":user}],"sessionId":cid,"cwd":cwd}),
            json!({"id":"m2","timestamp":1796135162000i64,"type":"message","role":"assistant","content":[{"type":"output_text","text":assistant}],"sessionId":cid,"cwd":cwd}),
        ];
        let body = lines
            .iter()
            .map(|l| serde_json::to_string(l).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(jsonl, format!("{body}\n")).unwrap();
    }

    #[test]
    fn list_ext_includes_v51_db_only_sessions_with_jsonl_transcript() {
        let fx = ExtFixture::new("v51-list");
        let cid = "v51only0001";
        let workspace = "e:/project/demo";
        let jsonl = ext_jsonl_path(&fx.env.cli_projects, workspace, cid);
        write_v51_jsonl(&jsonl, cid, "e:/project/demo", "你好 5.1", "这是 5.1 回复");
        let conn = Connection::open(fx.db_path()).unwrap();
        conn.execute(
            "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
             workspace_display_name, type, title, created_at, last_message_at, status, revision, \
             updated_by, runtime_provider, runtime_session_id, discovery_empty) \
             VALUES (?1, ?2, ?3, 'uri-v1:file:///E%3A/project/demo', 'file:///E%3A/project/demo', \
             'demo', 'craft', '5.1 新会话', 1796135160155, 1796135162000, 'Pending', 3, 'ide', \
             'codebuddy-ide-4', ?1, 0)",
            params![cid, fx.uid, workspace],
        )
        .unwrap();
        drop(conn);

        let listed =
            list_ext_at("vscode-ext", &fx.root, &fx.env.cli_projects, &fx.env.state_path).unwrap();
        let list = listed["sessions"].as_array().unwrap();
        let s = list
            .iter()
            .find(|x| x["convId"] == cid)
            .expect("应列出只存在于 5.1 数据库的会话");
        assert_eq!(s["title"], "5.1 新会话");
        assert_eq!(s["workspace"], workspace);
        assert_eq!(s["messageCount"], 2);
        assert_eq!(s["dbBacked"], true);
        let sid = s["id"].as_str().unwrap().to_string();
        let parts: Vec<&str> = sid.split('|').collect();
        assert_eq!(parts.len(), 5);
        let page = transcript_ext_at(
            &fx.root,
            &fx.env.cli_projects,
            "vscode-ext",
            parts[1],
            parts[2],
            parts[3],
            parts[4],
            None,
            None,
        );
        assert_eq!(page["found"], true);
        assert_eq!(page["totalMessages"], 2);
        assert!(serde_json::to_string(&page).unwrap().contains("这是 5.1 回复"));
    }

    #[test]
    fn migrate_to_v51_converts_legacy_sessions_and_removes_old_copies() {
        let fx = ExtFixture::new("v51-migrate");
        let r = migrate_to_v51_with_env(&fx.env, "vscode-ext").unwrap();
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["migrated"], 2, "{r}");
        assert_eq!(r["jsonlWritten"], 2, "{r}");
        assert_eq!(r["rowsInserted"], 1, "{r}");
        assert_eq!(r["legacyCleaned"], 2, "{r}");
        assert!(r["failed"].as_array().unwrap().is_empty());

        // 1) 5.1 正文写入 ~/.codebuddy/projects/<cwd>/<cid>.jsonl
        let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_legacy);
        assert!(jsonl.is_file(), "应生成 5.1 正文文件: {}", jsonl.display());
        let body = std::fs::read_to_string(&jsonl).unwrap();
        assert!(body.contains("\"type\":\"session-meta\""), "{body}");
        assert!(body.contains("\"sessionId\":\"convlegacy01\""), "{body}");
        assert!(body.contains("你好 convlegacy01"), "{body}");
        assert!(!body.contains("<user_info>"), "用户提示块应被清洗: {body}");

        // 2) db 补了缺失行，字段符合 5.1 catalog 语义（cbc 才会读 jsonl 正文）
        let row = fx.row(fx.conv_legacy).expect("旧会话应补进 codebuddy.db");
        assert_eq!(row.workspace.as_deref(), Some("e:/project/demo"));
        assert_eq!(row.title.as_deref(), Some("旧会话"));
        assert_eq!(row.runtime_provider, EXT_V51_JSONL_RUNTIME_PROVIDER);
        assert_eq!(r["runtimeRepaired"], 0, "{r}");
        let src_count: i64 = Connection::open(fx.db_path())
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1 \
                 AND provider = ?2 AND runtime_session_id = ?1",
                params![fx.conv_legacy, EXT_V51_JSONL_RUNTIME_PROVIDER],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(src_count, 1, "应登记 5.1 runtime source");

        // 3) 旧副本已彻底删除（目录 + 索引条目 + 空工作区目录回收）
        assert!(!fx.ws_dir().join(fx.conv_legacy).exists());
        assert!(!fx.ws_dir().join(fx.conv_a).exists());
        assert!(
            !fx.ws_dir().join("index.json").exists(),
            "索引清空后应连同空工作区目录一起回收"
        );

        // 4) 备份仍在
        let backups = std::fs::read_dir(&fx.env.backup_root).unwrap().count();
        assert!(backups >= 1, "迁移前应创建备份目录");

        // 5) 幂等：再跑一次没有可迁移的旧会话
        let again = migrate_to_v51_with_env(&fx.env, "vscode-ext").unwrap();
        assert_eq!(again["migrated"], 0, "{again}");
        assert_eq!(again["jsonlWritten"], 0, "{again}");
        assert_eq!(again["rowsInserted"], 0, "{again}");
    }

    #[test]
    fn hard_delete_ext_removes_v51_jsonl_body() {
        let fx = ExtFixture::new("v51-hard-delete");
        let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
        write_v51_jsonl(&jsonl, fx.conv_a, "e:/project/demo", "你好 conv_a", "回复");
        let r = delete_with_env(&fx.env, "vscode-ext", &[fx.key(fx.conv_a)], true).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        assert!(!jsonl.exists(), "彻底删除应同时清理 5.1 jsonl 正文");
        assert!(fx.row(fx.conv_a).is_none());
    }

    #[test]
    fn migrate_ext_moves_v51_jsonl_and_rewrites_cwd() {
        let fx = ExtFixture::new("v51-migrate-ext");
        let old_jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
        write_v51_jsonl(&old_jsonl, fx.conv_a, "e:/project/demo", "你好", "回复");
        let new_ws = "e:/project/other";
        let r = migrate_ext(&fx.env, "vscode-ext", &fx.key(fx.conv_a), new_ws).unwrap();
        assert_eq!(r["changed"], true, "{r}");
        let new_jsonl = ext_jsonl_path(&fx.env.cli_projects, new_ws, fx.conv_a);
        assert!(new_jsonl.is_file(), "5.1 正文应随工作区迁移: {r}");
        assert!(!old_jsonl.exists());
        let body = std::fs::read_to_string(&new_jsonl).unwrap();
        assert!(body.contains("e:/project/other"), "{body}");
        assert!(!body.contains("e:/project/demo"), "{body}");
        assert_eq!(
            fx.row(fx.conv_a).unwrap().workspace.as_deref(),
            Some(new_ws)
        );
    }

    #[test]
    fn migrate_to_v51_cleans_orphan_index_entry_without_workspace_or_body() {
        let fx = ExtFixture::new("v51-orphan");
        let seg = fx.seg_dir();
        // 另一个命名空间下只留一条空壳索引：无正文目录、db 无行、ns 不是 base64 路径编码
        let ws_dir = seg.join("ns-orphan").join("history").join("wshash");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let idx = json!({
            "conversations": [{
                "createdAt": "2026-12-01T14:26:00.155Z",
                "id": "orphan0001",
                "lastMessageAt": "2026-12-01T14:26:00.155Z",
                "name": "空壳会话",
                "type": "craft"
            }],
            "current": "orphan0001"
        });
        std::fs::write(
            ws_dir.join("index.json"),
            serde_json::to_string(&idx).unwrap(),
        )
        .unwrap();

        let r = migrate_to_v51_with_env(&fx.env, "vscode-ext").unwrap();
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["migrated"], 2, "{r}");
        assert_eq!(r["cleanedOnly"], 1, "{r}");
        assert!(r["skipped"].as_array().unwrap().is_empty(), "{r}");
        assert!(
            !ws_dir.join("index.json").exists(),
            "无正文无工作区的空壳索引条目应被清理"
        );
        assert!(!ws_dir.exists(), "清空后的旧工作区目录应被回收");
        assert!(fx.row("orphan0001").is_none(), "不应为空壳会话补 db 行");
    }

    #[test]
    fn repair_v51_runtime_links_fixes_provider_only_when_jsonl_exists() {
        let fx = ExtFixture::new("v51-repair");
        let conn = Connection::open(fx.db_path()).unwrap();
        for (cid, rev, title) in [
            (fx.conv_a, 3, "正文已转成 5.1 jsonl"),
            (fx.conv_legacy, 4, "正文仍在旧 history"),
        ] {
            conn.execute(
                "DELETE FROM conversations WHERE id = ?1",
                params![cid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
                 workspace_display_name, type, title, created_at, last_message_at, status, \
                 revision, updated_by, runtime_provider, runtime_session_id) \
                 VALUES (?1, ?2, 'e:/project/demo', 'uri-v1:file:///E%3A/project/demo', \
                 'file:///E%3A/project/demo', 'demo', 'craft', ?3, 1796135160155, \
                 1796135162000, 'Pending', ?4, 'ide-main-history-import', 'codebuddy-ide-4', ?1)",
                params![cid, fx.uid, title, rev],
            )
            .unwrap();
        }
        drop(conn);
        let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
        write_v51_jsonl(&jsonl, fx.conv_a, "e:/project/demo", "你好", "回复");

        let fixed = repair_v51_runtime_links(&fx.env, "vscode-ext", None);
        assert_eq!(fixed, 1, "只修复正文已在 5.1 jsonl 的行");
        assert_eq!(
            fx.row(fx.conv_a).unwrap().runtime_provider,
            EXT_V51_JSONL_RUNTIME_PROVIDER
        );
        assert_eq!(
            fx.row(fx.conv_legacy).unwrap().runtime_provider,
            EXT_IDE_MAIN_RUNTIME_PROVIDER
        );
        let src_count: i64 = Connection::open(fx.db_path())
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1 \
                 AND provider = ?2 AND runtime_session_id = ?1",
                params![fx.conv_a, EXT_V51_JSONL_RUNTIME_PROVIDER],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(src_count, 1, "应登记插件 5.1 runtime source");
    }

    #[test]
    fn cli_project_dir_name_lowercases_drive_letter_like_plugin() {
        assert_eq!(cli_project_dir_name("e:/project/demo"), "e-project-demo");
        assert_eq!(
            cli_project_dir_name("E:\\project\\qinglong\\MyTask\\chinaMobile"),
            "e-project-qinglong-MyTask-chinaMobile"
        );
        assert_eq!(cli_project_dir_name("E:/project/demo/"), "e-project-demo");
    }

    #[test]
    fn convert_ext_conv_to_jsonl_matches_v51_plugin_record_shape() {
        let tmp = std::env::temp_dir().join(format!("nexum-v51-shape-{}", uuid::Uuid::new_v4()));
        let conv_dir = tmp.join("conv");
        let msg_dir = conv_dir.join("messages");
        std::fs::create_dir_all(&msg_dir).unwrap();
        let cid = "cidshape000000000000000000000001";

        let extra = json!({
            "requestId": "req-shape-1",
            "modelId": "custom-local:demo",
            "modelName": "Demo",
            "traceId": "trace-shape-1",
            "isHelperMessage": false,
            "statsSnapshot": {
                "inputTokens": 100,
                "outputTokens": 20,
                "thinkingTokens": 5
            }
        });
        let write_msg = |id: &str, created: &str, role: &str, content: Value, ex: &Value| {
            let inner = json!({ "role": role, "content": content });
            let outer = json!({
                "id": id,
                "createdAt": created,
                "role": role,
                "extra": serde_json::to_string(ex).unwrap(),
                "message": serde_json::to_string(&inner).unwrap(),
            });
            std::fs::write(
                msg_dir.join(format!("{id}.json")),
                serde_json::to_string(&outer).unwrap(),
            )
            .unwrap();
        };
        write_msg(
            "u1",
            "2026-12-17T04:05:37.811Z",
            "user",
            json!([{"type": "text", "text": "帮我看下日志"}]),
            &extra,
        );
        write_msg(
            "a1",
            "2026-12-17T04:06:00.000Z",
            "assistant",
            json!([{"type": "reasoning", "text": "先定位"}, {"type": "tool-call", "toolCallId": "call-1", "toolName": "read_file", "args": {"path": "a.log"}}]),
            &extra,
        );
        write_msg(
            "t1",
            "2026-12-17T04:06:01.000Z",
            "tool",
            json!([{"type": "tool-result", "toolCallId": "call-1", "toolName": "read_file", "result": "line1"}]),
            &extra,
        );
        write_msg(
            "a2",
            "2026-12-17T04:07:00.000Z",
            "assistant",
            json!([{"type": "text", "text": "日志里没有 UA"}]),
            &extra,
        );
        std::fs::write(
            conv_dir.join("index.json"),
            json!({
                "messages": [
                    {"id": "u1", "role": "user", "isComplete": true, "type": "text"},
                    {"id": "a1", "role": "assistant", "isComplete": false, "type": "text"},
                    {"id": "t1", "role": "tool", "isComplete": true, "type": "text"},
                    {"id": "a2", "role": "assistant", "isComplete": false, "type": "text"}
                ]
            })
            .to_string(),
        )
        .unwrap();

        let target = tmp.join("projects").join("e-project-demo").join(format!("{cid}.jsonl"));
        let n = convert_ext_conv_to_jsonl(&conv_dir, cid, "E:/project/demo", "测试会话", 0, &target)
            .unwrap();
        assert_eq!(n, 2);
        let rows: Vec<Value> = std::fs::read_to_string(&target)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect();

        // 1) ISO 时间被真实解析且按时间递增（不再全部塌缩成同一时间戳）
        let user = rows
            .iter()
            .find(|r| r["type"] == "message" && r["role"] == "user")
            .unwrap();
        assert_eq!(
            user["timestamp"],
            chrono::DateTime::parse_from_rfc3339("2026-12-17T04:05:37.811Z")
                .unwrap()
                .timestamp_millis()
        );
        assert_eq!(user["cwd"], "e:/project/demo");
        assert!(user.get("parentId").is_none(), "首条消息不应带 parentId");
        assert!(rows.windows(2).all(|w| w[0]["timestamp"].as_i64() <= w[1]["timestamp"].as_i64()));

        // 2) providerData 对齐插件 5.1，而非塞入旧 extra
        assert_eq!(user["providerData"]["agent"], "codebuddy-ide-4.x");
        assert_eq!(user["providerData"]["conversationRequestId"], "req-shape-1");
        assert_eq!(user["providerData"]["rootRequestId"], "req-shape-1");
        assert_eq!(user["providerData"]["requestModelName"], "Demo");
        assert!(user["providerData"].get("isHelperMessage").is_none());

        // 3) assistant 文本行带 status/messageId/rawUsage，可被插件渲染
        let assistant = rows
            .iter()
            .find(|r| r["type"] == "message" && r["role"] == "assistant")
            .unwrap();
        assert_eq!(assistant["status"], "completed");
        assert_eq!(assistant["providerData"]["messageId"], "a2");
        assert_eq!(assistant["providerData"]["rawUsage"]["total_tokens"], 120);
        assert_eq!(assistant["content"][0]["type"], "output_text");

        // 4) reasoning / tool-call / tool-result 结构对齐 5.1
        let reasoning = rows.iter().find(|r| r["type"] == "reasoning").unwrap();
        assert_eq!(reasoning["rawContent"][0]["text"], "先定位");
        let call = rows.iter().find(|r| r["type"] == "function_call").unwrap();
        assert_eq!(call["callId"], "call-1");
        let result = rows.iter().find(|r| r["type"] == "function_call_result").unwrap();
        assert_eq!(result["output"]["text"], "line1");
        assert_eq!(result["providerData"]["toolResult"]["content"], "line1");

        // 5) parentId 逐行链式 + 每个请求收尾的 acp-terminal-state
        // session-meta / ai-title 为 bookkeeping 行，插件本身不写 parentId
        for w in rows.windows(2) {
            if w[1].get("parentId").is_some() {
                assert_eq!(w[1]["parentId"], w[0]["id"], "parentId 应逐行链接");
            }
        }
        let first_user_idx = rows
            .iter()
            .position(|r| r["type"] == "message" && r["role"] == "user")
            .unwrap();
        assert!(
            rows.iter()
                .skip(first_user_idx + 1)
                .all(|r| r.get("parentId").is_some()),
            "首条用户消息之后应链式 parentId"
        );
        let terminal = rows
            .iter()
            .find(|r| r["type"] == "acp-terminal-state")
            .expect("请求结束应写 acp-terminal-state");
        assert_eq!(terminal["providerData"]["skipRun"], true);
        assert_eq!(terminal["stopReason"], "end_turn");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cleanup_empty_history_ws_keeps_index_when_unindexed_conv_dirs_remain() {
        let fx = ExtFixture::new("p0-cleanup");
        let ws = fx.ws_dir();
        std::fs::remove_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("index.json"), r#"{"conversations":[],"current":""}"#).unwrap();
        let orphan = ws.join("orphan-conv");
        std::fs::create_dir_all(orphan.join("messages")).unwrap();

        // P0：索引为空但目录里仍有未索引正文时，不得删 index.json（否则两侧同时隐身）
        assert!(!cleanup_empty_history_ws(&ws, Some(&fx.backup)));
        assert!(ws.join("index.json").is_file());
        assert!(orphan.is_dir());

        std::fs::remove_dir_all(&orphan).unwrap();
        assert!(cleanup_empty_history_ws(&ws, Some(&fx.backup)));
        assert!(!ws.exists());
    }

    #[test]
    fn hard_delete_ext_does_not_delete_jsonl_of_other_workspace() {
        let fx = ExtFixture::new("p0-hard-del");
        let owned = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
        let alien = ext_jsonl_path(&fx.env.cli_projects, "e:/project/other", fx.conv_a);
        write_v51_jsonl(&owned, fx.conv_a, "e:/project/demo", "本会话", "回复");
        write_v51_jsonl(&alien, fx.conv_a, "e:/project/other", "别的会话", "别的回复");
        let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(30);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&alien)
            .unwrap()
            .set_modified(newer)
            .unwrap();

        let key = parse_ext_key("vscode-ext", &fx.key(fx.conv_a)).unwrap();
        let r = hard_delete_ext(&fx.env, "vscode-ext", &[key], &fx.backup).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!owned.exists(), "本归属 5.1 正文应被清理");
        assert!(alien.is_file(), "其它工作区同 cid 的 jsonl 不得误删");
    }

    #[test]
    fn transcript_ext_at_resolves_jsonl_by_workspace_not_global_cid() {
        let fx = ExtFixture::new("p1-transcript");
        let owned = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
        let alien = ext_jsonl_path(&fx.env.cli_projects, "e:/project/other", fx.conv_a);
        write_v51_jsonl(&owned, fx.conv_a, "e:/project/demo", "本会话提问", "本会话回复");
        write_v51_jsonl(&alien, fx.conv_a, "e:/project/other", "串台提问", "串台回复");
        let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(30);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&alien)
            .unwrap()
            .set_modified(newer)
            .unwrap();

        let page = transcript_ext_at(
            &fx.root,
            &fx.env.cli_projects,
            "vscode-ext",
            fx.uid,
            fx.ns,
            fx.ws,
            fx.conv_a,
            None,
            None,
        );
        let text = page.to_string();
        assert!(text.contains("本会话提问"), "{text}");
        assert!(!text.contains("串台提问"), "不得读取其它工作区同 cid 的正文");
    }

    #[test]
    fn update_ext_at_materializes_cbc_when_jsonl_exists() {
        let fx = ExtFixture::new("p1-provider");
        assert!(fx.row(fx.conv_legacy).is_none());
        let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_legacy);
        write_v51_jsonl(&jsonl, fx.conv_legacy, "e:/project/demo", "你好", "回复");

        let r = update_ext_at(
            &fx.env,
            "vscode-ext",
            &fx.key(fx.conv_legacy),
            &json!({ "title": "新标题" }),
        )
        .unwrap();
        assert_eq!(r["storage"], "catalog");
        let row = fx.row(fx.conv_legacy).expect("应补建 db 行");
        assert_eq!(row.runtime_provider, EXT_V51_JSONL_RUNTIME_PROVIDER);
        let conn = Connection::open(fx.db_path()).unwrap();
        let sources: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1",
                [fx.conv_legacy],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sources, 1);
    }

    #[test]
    fn repair_v51_runtime_links_ignores_empty_jsonl_and_preserves_updated_by() {
        let fx = ExtFixture::new("p2-repair");
        {
            let conn = Connection::open(fx.db_path()).unwrap();
            conn.execute(
                "UPDATE conversations SET runtime_provider = 'codebuddy-ide-4' WHERE id = ?1",
                [fx.conv_a],
            )
            .unwrap();
        }
        let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
        std::fs::create_dir_all(jsonl.parent().unwrap()).unwrap();
        std::fs::write(&jsonl, "").unwrap();
        assert_eq!(repair_v51_runtime_links(&fx.env, "vscode-ext", None), 0);

        write_v51_jsonl(&jsonl, fx.conv_a, "e:/project/demo", "你好", "回复");
        assert_eq!(repair_v51_runtime_links(&fx.env, "vscode-ext", None), 1);
        assert_eq!(
            fx.row(fx.conv_a).unwrap().runtime_provider,
            EXT_V51_JSONL_RUNTIME_PROVIDER
        );
        let updated_by: String = {
            let conn = Connection::open(fx.db_path()).unwrap();
            conn.query_row(
                "SELECT updated_by FROM conversations WHERE id = ?1",
                [fx.conv_a],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(updated_by, "ide", "自愈不应覆盖插件的 updated_by");
    }

    #[test]
    fn migrate_ext_rejects_conflicting_jsonl_before_moving_legacy_dir() {
        let fx = ExtFixture::new("p1-migrate-conflict");
        let owned = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
        let target = ext_jsonl_path(&fx.env.cli_projects, "e:/project/new", fx.conv_a);
        write_v51_jsonl(&owned, fx.conv_a, "e:/project/demo", "本会话", "回复");
        write_v51_jsonl(&target, fx.conv_a, "e:/project/new", "已存在", "回复");
        let before_index = read_json(&fx.ws_dir().join("index.json")).unwrap();

        let err = migrate_ext(&fx.env, "vscode-ext", &fx.key(fx.conv_a), "e:/project/new")
            .unwrap_err();
        assert!(err.contains("已存在同名 5.1 会话文件"), "{err}");
        assert_eq!(read_json(&fx.ws_dir().join("index.json")).unwrap(), before_index);
        assert!(fx.ws_dir().join(fx.conv_a).is_dir(), "预检失败不得搬旧目录");
    }

    #[test]
    fn soft_delete_ext_reports_bad_key_without_aborting_batch() {
        let fx = ExtFixture::new("p1-soft-del");
        let good = parse_ext_key("vscode-ext", &fx.key(fx.conv_a)).unwrap();
        let bad = ExtKey {
            uid: "uid-missing".into(),
            ns: fx.ns.into(),
            ws: fx.ws.into(),
            conv_id: "missing001".into(),
        };
        let r = soft_delete_ext(&fx.env, "vscode-ext", &[good, bad]).unwrap();
        assert_eq!(r["changed"], 1);
        assert_eq!(r["failed"].as_array().unwrap().len(), 1);
        assert!(fx.row(fx.conv_a).unwrap().deleted_at.is_some());
    }

    #[test]
    fn list_ext_at_keeps_same_cid_under_two_uids() {
        let fx = ExtFixture::new("p1-two-uids");
        let uid2 = "uid-other";
        let seg2 = fx.root.join(uid2).join("VSCode");
        std::fs::create_dir_all(&seg2).unwrap();
        db::backup_sqlite(&fx.db_path(), &seg2, "codebuddy.db").unwrap();
        {
            let dst = Connection::open(seg2.join("codebuddy.db")).unwrap();
            dst.execute("UPDATE conversations SET user_id = ?1", [uid2])
                .unwrap();
        }
        let ws2 = seg2.join(fx.ns).join("history").join(fx.ws);
        std::fs::create_dir_all(&ws2).unwrap();
        std::fs::write(
            ws2.join("index.json"),
            json!({ "conversations": [{ "id": fx.conv_a, "name": "另一个账号" }], "current": fx.conv_a })
                .to_string(),
        )
        .unwrap();

        let list =
            list_ext_at("vscode-ext", &fx.root, &fx.env.cli_projects, &fx.env.state_path).unwrap();
        let count = list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["convId"] == fx.conv_a)
            .count();
        assert_eq!(count, 2, "同 cid 跨账号不得合并为一条");
    }

    #[test]
    fn migrate_to_v51_inserts_rows_for_same_cid_across_uids() {
        let fx = ExtFixture::new("p0-multi-uid");
        let uid2 = "uid-second";
        let seg2 = fx.root.join(uid2).join("VSCode");
        std::fs::create_dir_all(&seg2).unwrap();
        db::backup_sqlite(&fx.db_path(), &seg2, "codebuddy.db").unwrap();
        {
            let conn = Connection::open(seg2.join("codebuddy.db")).unwrap();
            conn.execute_batch(
                "DELETE FROM conversations; DELETE FROM conversation_runtime_sources; \
                 DELETE FROM catalog_applied_events;",
            )
            .unwrap();
        }
        // 两个 uid 下都有 conv_legacy 的旧版会话，且两侧 db 都尚无对应行
        let ws2 = seg2.join(fx.ns).join("history").join(fx.ws);
        std::fs::create_dir_all(&ws2).unwrap();
        copy_path(&fx.ws_dir().join(fx.conv_legacy), &ws2.join(fx.conv_legacy)).unwrap();
        std::fs::write(
            ws2.join("index.json"),
            json!({
                "conversations": [{ "id": fx.conv_legacy, "name": "旧会话", "createdAt": "2026-12-02T10:00:00.000Z", "lastMessageAt": "2026-12-02T11:00:00.000Z", "type": "craft" }],
                "current": fx.conv_legacy,
            })
            .to_string(),
        )
        .unwrap();

        let r = migrate_to_v51_with_env(&fx.env, "vscode-ext").unwrap();
        assert!(r["failed"].as_array().unwrap().is_empty(), "{r}");
        let db1 = Connection::open(fx.db_path()).unwrap();
        let db2 = Connection::open(seg2.join("codebuddy.db")).unwrap();
        let in1: i64 = db1
            .query_row(
                "SELECT COUNT(*) FROM conversations WHERE id = ?1",
                [fx.conv_legacy],
                |r| r.get(0),
            )
            .unwrap();
        let in2: i64 = db2
            .query_row(
                "SELECT COUNT(*) FROM conversations WHERE id = ?1",
                [fx.conv_legacy],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(in1, 1, "uid-test 的同 cid 会话必须补入 db 行");
        assert_eq!(in2, 1, "uid-second 的同 cid 会话必须补入 db 行");
        assert!(ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_legacy).is_file());
    }

    #[test]
    fn auto_backup_disabled_skips_ext_delete_and_v51_migration_backups() {
        let fx = ExtFixture::new("no-backup-ext");
        let _g = crate::settings::backup_override(false);

        let r = migrate_to_v51_with_env(&fx.env, "vscode-ext").unwrap();
        assert!(r["failed"].as_array().unwrap().is_empty(), "{r}");
        assert!(r["migrated"].as_u64().unwrap_or(0) > 0, "{r}");
        assert!(r["backup"].is_null(), "{r}");
        assert!(!fx.env.backup_root.exists(), "关闭备份后不应创建备份目录");
        assert!(
            ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_legacy).is_file()
        );

        let key = fx.key(fx.conv_a);
        let del = delete_ext_ad(&fx.env, "vscode-ext", std::slice::from_ref(&key), true).unwrap();
        assert_eq!(del["changed"], 1, "{del}");
        assert!(del["backup"].is_null(), "{del}");
        assert!(!fx.env.backup_root.exists(), "关闭备份后不应创建备份目录");
    }

    #[test]
    fn auto_backup_disabled_skips_cli_migrate_and_delete_backups() {
        let base = std::env::temp_dir().join(format!(
            "nexum-tool-nobak-cli-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let env = test_env(&base, base.join("data"));
        let proj = "e-project-demo";
        let sid = "sess-nobak";
        let old_file = write_cli_session(&env.cli_projects.join(proj), sid, &[("user", "hi")]);
        let _g = crate::settings::backup_override(false);

        let key = composite_key(SOURCE_CODEBUDDY_CLI, "", proj, "", sid);
        let r = migrate_workspace_with_env(&env, SOURCE_CODEBUDDY_CLI, &key, "e:/project/new")
            .unwrap();
        assert_eq!(r["changed"], true);
        assert!(r["backup"].is_null(), "{r}");
        assert!(!env.backup_root.exists(), "关闭备份后不应创建备份目录");
        let new_file = env
            .cli_projects
            .join("e-project-new")
            .join(format!("{sid}.jsonl"));
        assert!(new_file.is_file());
        assert!(!old_file.exists());

        let key2 = composite_key(SOURCE_CODEBUDDY_CLI, "", "e-project-new", "", sid);
        let del = delete_cli_ad(&env, SOURCE_CODEBUDDY_CLI, &[key2], true).unwrap();
        assert_eq!(del["changed"], 1, "{del}");
        assert!(del["backup"].is_null(), "{del}");
        assert!(!env.backup_root.exists(), "关闭备份后不应创建备份目录");
        assert!(!new_file.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
