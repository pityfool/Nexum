//! 通用 AI 工具会话资产（统一纳管本机各 CLI 智能体的会话）。
//!
//! 对标 cc-switch 的工具矩阵，Nexum 以「会话资产」而不是「供应商配置」为核心：
//! 把本机各 AI 工具散落的会话记录统一发现、浏览与管理。
//!
//! 当前支持的会话来源（对齐 cc-switch 的工具矩阵）：
//! - `claude-code`：`~/.claude/projects/<project>/<session>.jsonl`
//! - `codex`：`~/.codex/sessions/**/*.jsonl[.zst]` 与 `~/.codex/archived_sessions/**/*.jsonl[.zst]`
//! - `gemini-cli`：`~/.gemini/tmp/<project>/chats/session-*.json(.jsonl)`
//! - `copilot-cli`：`~/.copilot/session-state/<sid>/events.jsonl`
//! - `qoder-cli`：`~/.qoder/projects` 与 `~/.qoder-cn/projects`（Claude Code 同格式）
//! - `opencode`：`~/.local/share/opencode/storage`（JSON）与 `opencode.db`（SQLite v1 / v2）
//! - `openclaw`：`~/.openclaw/agents/<agent>/agent/openclaw-agent.sqlite` 与旧版 `sessions/*.jsonl`
//! - `hermes`：`~/.hermes/state.db`（Windows 为 `%LOCALAPPDATA%\hermes`）与 `sessions/*.jsonl`
//! - `pi` / `omp`：`~/.pi/agent/sessions` 与 `~/.omp/agent/sessions`（JSONL 会话树）
//! - `mcode`：`~/.minimax/v2/sqlite/runtime-state.sqlite`
//! - `kimi`：`~/.kimi-code/sessions/<workspace>/<sid>/`（`state.json` + `agents/main/wire.jsonl`）
//! - `dsh`：`~/.dsh/sessions/<project>/<sid>/session.vN.jsonl[.zstd]`
//! - `agy`：`~/.gemini/antigravity*/brain/<sid>/.system_generated/logs/transcript_full.jsonl`
//! - `grokbuild`：`~/.grok/sessions` 与 `~/.grok/archived_sessions`（`summary.json` + `chat_history.jsonl`）
//! - `zcode`：`~/.zcode/cli/db/db.sqlite`
//!
//! 文件型来源的会话进回收站时把文件 / 目录移到 `~/.nexum/trash/agent-sessions/`；
//! SQLite 型来源（opencode db / openclaw / hermes / mcode / zcode）不改第三方数据库，
//! 软删只在 `~/.nexum/agent-sessions-state.json` 标记，彻底删除前先备份数据库文件再尽力清理库内记录并留隐藏标记。
//!
//! 每条会话都是可管理的资产：
//! - 重命名（有原生标题字段的工具写回原始存储，其余保存在 `~/.nexum/agent-sessions-state.json` 覆盖层）
//! - 置顶
//! - 移入回收站：把会话文件 / 目录移动到 `~/.nexum/trash/agent-sessions/<tool>/<sid>/`
//! - 恢复：按记录的原路径移回
//! - 彻底删除：先备份到 `~/.nexum/backups/agent-sessions/<时间>-<tool>-<sid>/` 再删除
//! - 正文分页懒加载（复用 `sessions::paginate_transcript`）

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use rusqlite::{Connection, OpenFlags};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::db::now_ms;
use crate::fsutil::durable_write_str;
use crate::paths::home_dir;
use crate::sessions::{clean_user_text, content_text, paginate_transcript};

/// 标题最多保留的字符数（超出追加省略号）。
const TITLE_MAX_CHARS: usize = 60;
/// 扫描列表时读取的文件头行数。
const HEAD_LINES: usize = 80;
/// 扫描列表时读取的文件尾行数。
const TAIL_LINES: usize = 30;
/// 读取文件尾部的窗口大小（Claude Code 的 `custom-title` / `relocated` 写在尾部）。
const TAIL_BYTES: u64 = 65_536;
/// 小于该大小的文件直接整份读入内存后再取头尾。
const SMALL_FILE: u64 = 512 * 1024;

/// 一个受支持的工具。
#[derive(Debug, Clone, Copy)]
pub struct ToolDef {
    pub id: &'static str,
    pub name: &'static str,
}

/// 第一阶段支持的工具（按界面展示顺序）。
pub const TOOLS: &[ToolDef] = &[
    ToolDef { id: "claude-code", name: "Claude Code" },
    ToolDef { id: "codex", name: "Codex" },
    ToolDef { id: "gemini-cli", name: "Gemini CLI" },
    ToolDef { id: "copilot-cli", name: "GitHub Copilot CLI" },
    ToolDef { id: "qoder-cli", name: "Qoder CLI" },
    ToolDef { id: "opencode", name: "OpenCode" },
    ToolDef { id: "openclaw", name: "OpenClaw" },
    ToolDef { id: "hermes", name: "Hermes" },
    ToolDef { id: "pi", name: "Pi" },
    ToolDef { id: "omp", name: "Oh My Pi" },
    ToolDef { id: "mcode", name: "MiniMax Code" },
    ToolDef { id: "kimi", name: "Kimi Code" },
    ToolDef { id: "dsh", name: "DeepSeek Harness" },
    ToolDef { id: "agy", name: "Antigravity" },
    ToolDef { id: "grokbuild", name: "Grok Build" },
    ToolDef { id: "zcode", name: "ZCode" },
];

fn tool_name(id: &str) -> Option<&'static str> {
    TOOLS.iter().find(|t| t.id == id).map(|t| t.name)
}

/// 判断某个平台 id 是否属于「AI 工具会话来源」（Claude Code / Codex 等 16 个）。
/// 供空间管理等模块区分「agent 会话」与「tool 扩展会话」的数据来源。
pub fn is_agent_tool(id: &str) -> bool {
    crate::providers::is_agent_tool_platform(id)
}

/// 数据根目录集合（生产走真实用户目录，测试可指向临时目录）。
pub(crate) struct AgentEnv {
    pub(crate) home: PathBuf,
    pub(crate) claude: PathBuf,
    pub(crate) codex: PathBuf,
    pub(crate) gemini: PathBuf,
    pub(crate) copilot: PathBuf,
    pub(crate) qoder: PathBuf,
    pub(crate) qoder_cn: PathBuf,
    pub(crate) opencode: PathBuf,
    /// OpenCode 配置目录（`opencode.json(c)`），随 XDG_CONFIG_HOME 变化。
    pub(crate) opencode_config: PathBuf,
    pub(crate) openclaw: PathBuf,
    pub(crate) hermes: PathBuf,
    pub(crate) pi: PathBuf,
    pub(crate) omp: PathBuf,
    pub(crate) mcode: PathBuf,
    pub(crate) kimi: PathBuf,
    pub(crate) dsh: PathBuf,
    pub(crate) agy_roots: Vec<PathBuf>,
    pub(crate) grok: PathBuf,
    pub(crate) zcode: PathBuf,
    state_path: PathBuf,
    trash_root: PathBuf,
    backup_root: PathBuf,
}

fn env_or(var: &str, fallback: PathBuf) -> PathBuf {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or(fallback)
}

impl AgentEnv {
    pub(crate) fn real() -> Self {
        let home = home_dir();
        let nexum = home.join(".nexum");
        Self {
            home: home.clone(),
            claude: env_or("CLAUDE_CONFIG_DIR", home.join(".claude")),
            codex: env_or("CODEX_HOME", home.join(".codex")),
            gemini: home.join(".gemini"),
            copilot: env_or("COPILOT_HOME", home.join(".copilot")),
            qoder: env_or("QODER_CONFIG_DIR", home.join(".qoder")),
            qoder_cn: env_or("QODERCN_CONFIG_DIR", home.join(".qoder-cn")),
            opencode: env_or("XDG_DATA_HOME", home.join(".local").join("share")).join("opencode"),
            opencode_config: env_or("XDG_CONFIG_HOME", home.join(".config")).join("opencode"),
            openclaw: env_or("OPENCLAW_HOME", home.join(".openclaw")),
            hermes: env_or("HERMES_HOME", hermes_default_dir(&home)),
            pi: env_or("PI_CODING_AGENT_DIR", home.join(".pi").join("agent")),
            omp: home.join(".omp").join("agent"),
            mcode: env_or(
                "MINIMAX_DATA_DIR",
                env_or("MAVIS_DATA_DIR", home.join(".minimax")),
            ),
            kimi: env_or("KIMI_CODE_HOME", home.join(".kimi-code")),
            dsh: env_or("DSH_HOME", home.join(".dsh")),
            agy_roots: vec![
                home.join(".gemini").join("antigravity-cli").join("brain"),
                home.join(".gemini").join("antigravity").join("brain"),
                home.join(".gemini").join("antigravity-ide").join("brain"),
                home.join(".gemini").join("antigravity-acp").join("brain"),
            ],
            grok: home.join(".grok"),
            zcode: home.join(".zcode"),
            state_path: nexum.join("agent-sessions-state.json"),
            trash_root: nexum.join("trash").join("agent-sessions"),
            backup_root: nexum.join("backups").join("agent-sessions"),
        }
    }

    #[cfg(test)]
    pub(crate) fn from_home(home: &Path) -> Self {
        let nexum = home.join(".nexum");
        Self {
            home: home.to_path_buf(),
            claude: home.join(".claude"),
            codex: home.join(".codex"),
            gemini: home.join(".gemini"),
            copilot: home.join(".copilot"),
            qoder: home.join(".qoder"),
            qoder_cn: home.join(".qoder-cn"),
            opencode: home.join(".local/share/opencode"),
            opencode_config: home.join(".config/opencode"),
            openclaw: home.join(".openclaw"),
            hermes: home.join(".hermes"),
            pi: home.join(".pi/agent"),
            omp: home.join(".omp/agent"),
            mcode: home.join(".minimax"),
            kimi: home.join(".kimi-code"),
            dsh: home.join(".dsh"),
            agy_roots: vec![home.join(".gemini/antigravity/brain")],
            grok: home.join(".grok"),
            zcode: home.join(".zcode"),
            state_path: nexum.join("agent-sessions-state.json"),
            trash_root: nexum.join("trash").join("agent-sessions"),
            backup_root: nexum.join("backups").join("agent-sessions"),
        }
    }

    /// 测试用：所有目录都以 `home` 为根，不读环境变量。
    #[cfg(test)]
    pub(crate) fn at(home: &Path) -> Self {
        Self::from_home(home)
    }
}

fn hermes_default_dir(home: &Path) -> PathBuf {
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        local.join("hermes")
    } else {
        home.join(".hermes")
    }
}

/// 扫描得到的一条会话。
#[derive(Debug, Clone)]
struct Scanned {
    tool: &'static str,
    sid: String,
    raw_title: String,
    project_dir: Option<String>,
    created_at: i64,
    last_active_at: i64,
    resume_command: Option<String>,
    /// 正文读取文件。
    read_path: PathBuf,
    /// 软删时需要一起移动的文件或目录（至少包含 `read_path`）。
    move_paths: Vec<PathBuf>,
}

/// 持久化的本地状态（`~/.nexum/agent-sessions-state.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    sessions: BTreeMap<String, Entry>,
}

impl Default for State {
    fn default() -> Self {
        Self { version: 1, sessions: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(default)]
    custom_title: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    pinned_at: Option<i64>,
    #[serde(default)]
    deleted_at: Option<i64>,
    #[serde(default)]
    trash: Option<Trash>,
    #[serde(default)]
    meta: Option<TrashedMeta>,
    /// 已在 Nexum 彻底删除但第三方数据库里仍残留记录时，避免再次出现。
    #[serde(default)]
    hidden: bool,
}

impl Entry {
    fn is_blank(&self) -> bool {
        self.custom_title.is_none()
            && !self.pinned
            && self.deleted_at.is_none()
            && self.trash.is_none()
            && self.meta.is_none()
            && !self.hidden
    }

    fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Trash {
    #[serde(default)]
    items: Vec<TrashItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TrashItem {
    original: String,
    stored: String,
}

/// 进入回收站后展示所需的元数据快照（文件已不在原位置）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrashedMeta {
    tool: String,
    sid: String,
    raw_title: String,
    project_dir: Option<String>,
    created_at: i64,
    last_active_at: i64,
    resume_command: Option<String>,
    /// 回收站中对应 `read_path` 的正文文件位置。
    read_stored: String,
}

fn key_of(tool: &str, sid: &str) -> String {
    format!("{tool}|{sid}")
}

fn load_state(path: &Path) -> State {
    let Ok(text) = fs::read_to_string(path) else {
        return State::default();
    };
    let mut state = serde_json::from_str::<State>(&text).unwrap_or_default();
    if state.version == 0 {
        state.version = 1;
    }
    state
}

fn save_state(path: &Path, state: &State) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("创建会话状态目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(state).map_err(|e| format!("序列化会话状态失败：{e}"))?;
    durable_write_str(path, &text).map_err(|e| format!("写入会话状态失败：{e}"))
}

// ---------------------------------------------------------------------------
// 基础辅助
// ---------------------------------------------------------------------------

fn normalize_ts(n: i64) -> i64 {
    if n == 0 {
        0
    } else if n.abs() >= 1_000_000_000_000 {
        n
    } else {
        n * 1000
    }
}

/// 时间戳统一成毫秒：支持毫秒整数、秒整数与 RFC3339 字符串。
fn ts_ms(value: &Value) -> Option<i64> {
    if let Some(n) = value.as_i64() {
        return Some(normalize_ts(n));
    }
    if let Some(n) = value.as_f64() {
        return Some(normalize_ts(n as i64));
    }
    let raw = value.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(n) = raw.parse::<i64>() {
        return Some(normalize_ts(n));
    }
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn mtime_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn read_text(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取文件失败（{}）：{e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn clean_title(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn truncate_title(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = collapsed.chars().count();
    let mut out: String = collapsed.chars().take(TITLE_MAX_CHARS).collect();
    if count > TITLE_MAX_CHARS {
        out.push('…');
    }
    out
}

fn path_basename(p: &str) -> Option<String> {
    let t = p.trim_end_matches(['\\', '/']);
    if t.is_empty() {
        return None;
    }
    t.rsplit(['\\', '/'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn file_stem_string(path: &Path) -> Option<String> {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// CLI 工具注入的上下文、斜杠命令与系统提示，不作为用户消息 / 标题。
fn is_ignored_user_text(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() {
        return true;
    }
    if t.starts_with('/') || t.starts_with('?') {
        return true;
    }
    const PREFIXES: &[&str] = &[
        "<command-name>",
        "<command-message>",
        "<local-command-stdout>",
        "<system-reminder",
        "<user-prompt-submit-hook",
        "<environment_context>",
        "<user_instructions>",
        "<session_context>",
        "<hook_context>",
        "<AGENTS.md",
        "# AGENTS.md",
        "[Request interrupted",
        "Caveat: The messages below",
    ];
    PREFIXES.iter().any(|p| t.starts_with(p))
}

/// 从各种 content 形态中提取纯文本（字符串 / 内容块数组 / `{text}` 或 `{parts}` 对象）。
fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(_) => content_text(value),
        Value::Object(map) => map
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| map.get("parts").map(content_text))
            .or_else(|| map.get("content").map(text_of))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// 读取文件头尾若干行：小文件整份读入；大文件只读头部窗口与尾部窗口。
fn read_head_tail(path: &Path, head_n: usize, tail_n: usize) -> std::io::Result<(Vec<String>, Vec<String>)> {
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len <= SMALL_FILE {
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let head = lines.iter().take(head_n).cloned().collect();
        let tail = lines
            .iter()
            .rev()
            .take(tail_n)
            .rev()
            .cloned()
            .collect();
        return Ok((head, tail));
    }

    let mut head_buf = vec![0u8; 65_536];
    let n = file.read(&mut head_buf)?;
    let head_text = String::from_utf8_lossy(&head_buf[..n]);
    let head: Vec<String> = head_text.lines().take(head_n).map(str::to_string).collect();

    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut tail_buf = Vec::new();
    file.read_to_end(&mut tail_buf)?;
    let tail_text = String::from_utf8_lossy(&tail_buf);
    let mut tail: Vec<String> = tail_text.lines().map(str::to_string).collect();
    // 从行中间 seek 时首行是残缺的，丢弃。
    if start > 0 && !tail.is_empty() {
        tail.remove(0);
    }
    let tail_start = tail.len().saturating_sub(tail_n);
    let tail = tail.split_off(tail_start);
    Ok((head, tail))
}

fn collect_files_with_ext(root: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(read) = fs::read_dir(root) else {
        return;
    };
    for entry in read.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            collect_files_with_ext(&path, ext, out);
        } else if ft.is_file() && path.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(path);
        }
    }
}

fn sanitize_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' })
        .collect();
    let trimmed = cleaned.trim_matches('.').to_string();
    if trimmed.is_empty() {
        "session".to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

fn copy_path(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(src).map_err(|e| format!("读取 {} 失败：{e}", src.display()))?;
    if meta.is_dir() {
        fs::create_dir_all(dst).map_err(|e| format!("创建目录失败：{e}"))?;
        let entries = fs::read_dir(src).map_err(|e| format!("读取目录失败：{e}"))?;
        for entry in entries.flatten() {
            copy_path(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
        }
        fs::copy(src, dst).map(|_| ()).map_err(|e| format!("复制 {} 失败：{e}", src.display()))
    }
}

fn remove_path(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    if meta.is_dir() {
        fs::remove_dir_all(path).map_err(|e| format!("删除目录失败：{e}"))
    } else {
        fs::remove_file(path).map_err(|e| format!("删除文件失败：{e}"))
    }
}

fn move_path(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目标目录失败：{e}"))?;
    }
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    // 跨盘或占用时退化为复制后删除。
    copy_path(src, dst)?;
    remove_path(src)
}

fn unique_child_name(path: &Path, used: &mut Vec<String>) -> String {
    let base = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "session".to_string());
    if !used.contains(&base) {
        used.push(base.clone());
        return base;
    }
    let mut i = 1usize;
    loop {
        let candidate = format!("{base}-{i}");
        if !used.contains(&candidate) {
            used.push(candidate.clone());
            return candidate;
        }
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// 各工具扫描：Claude Code / Qoder CLI（同格式）
// ---------------------------------------------------------------------------

fn claude_content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                let ty = item.get("type").and_then(Value::as_str).unwrap_or("");
                if matches!(ty, "text" | "input_text" | "output_text") {
                    if let Some(t) = item.get("text").and_then(Value::as_str) {
                        if !t.trim().is_empty() {
                            parts.push(t.to_string());
                        }
                    }
                }
            }
            parts.join("\n\n")
        }
        _ => String::new(),
    }
}

fn is_claude_agent_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.starts_with("agent-") || n == "journal.jsonl")
        .unwrap_or(true)
}

fn parse_claude_file(path: &Path, tool: &'static str, cli: &str) -> Option<Scanned> {
    let (head, tail) = read_head_tail(path, HEAD_LINES, TAIL_LINES).ok()?;
    let mut sid: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created_at: Option<i64> = None;
    let mut first_user: Option<String> = None;
    let mut head_custom: Option<String> = None;
    let mut ai_title: Option<String> = None;

    for line in &head {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v.get("type").and_then(Value::as_str) {
            Some("custom-title") => {
                if let Some(t) = clean_title(v.get("customTitle")) {
                    head_custom = Some(t);
                }
            }
            Some("ai-title") => {
                if let Some(t) = clean_title(v.get("aiTitle")) {
                    ai_title = Some(t);
                }
            }
            _ => {}
        }
        if sid.is_none() {
            sid = v
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if cwd.is_none() {
            cwd = v
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if created_at.is_none() {
            created_at = v.get("timestamp").and_then(ts_ms);
        }
        if first_user.is_none() {
            let is_user = v.get("type").and_then(Value::as_str) == Some("user")
                || v.pointer("/message/role").and_then(Value::as_str) == Some("user");
            if is_user && v.get("isMeta").and_then(Value::as_bool) != Some(true) {
                if let Some(content) = v.pointer("/message/content") {
                    let text = claude_content_text(content);
                    if !is_ignored_user_text(&text) {
                        first_user = Some(truncate_title(&text));
                    }
                }
            }
        }
    }

    let mut custom_tail: Option<String> = None;
    let mut last_active: Option<i64> = None;
    let mut relocated: Option<String> = None;
    for line in tail.iter().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if last_active.is_none() {
            last_active = v.get("timestamp").and_then(ts_ms);
        }
        if custom_tail.is_none() && v.get("type").and_then(Value::as_str) == Some("custom-title") {
            custom_tail = clean_title(v.get("customTitle"));
        }
        if relocated.is_none() && v.get("type").and_then(Value::as_str) == Some("relocated") {
            relocated = v
                .get("relocatedCwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if last_active.is_some() && custom_tail.is_some() && relocated.is_some() {
            break;
        }
    }
    if relocated.is_some() {
        cwd = relocated;
    }

    let sid = sid.or_else(|| file_stem_string(path))?;
    let raw_title = custom_tail
        .or(head_custom)
        .or(first_user)
        .or(ai_title)
        .unwrap_or_else(|| {
            cwd.as_deref()
                .and_then(path_basename)
                .unwrap_or_else(|| "未命名会话".to_string())
        });
    let last_active_at = last_active.or(created_at).unwrap_or_else(|| mtime_ms(path));
    let created_at = created_at.unwrap_or(last_active_at);

    let mut move_paths = vec![path.to_path_buf()];
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        if let Some(parent) = path.parent() {
            let side_dir = parent.join(stem);
            if side_dir.is_dir() {
                move_paths.push(side_dir);
            }
        }
    }

    Some(Scanned {
        tool,
        sid: sid.clone(),
        raw_title: truncate_title(&raw_title),
        project_dir: cwd,
        created_at,
        last_active_at,
        resume_command: Some(format!("{cli} --resume {sid}")),
        read_path: path.to_path_buf(),
        move_paths,
    })
}

fn scan_claude_projects(root: &Path, tool: &'static str, cli: &str, out: &mut Vec<Scanned>) {
    let mut files = Vec::new();
    collect_files_with_ext(root, "jsonl", &mut files);
    for path in files {
        if is_claude_agent_file(&path) {
            continue;
        }
        if let Some(s) = parse_claude_file(&path, tool, cli) {
            out.push(s);
        }
    }
}

// ---------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------

/// Codex rollout 新版用 zstd 压缩为 `.jsonl.zst`（兼容 `.jsonl.zstd`），旧版为明文 `.jsonl`。
fn codex_zstd_path(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    name.ends_with(".jsonl.zst") || name.ends_with(".jsonl.zstd")
}

fn is_codex_rollout(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    name.ends_with(".jsonl") || codex_zstd_path(path)
}

/// 递归收集 Codex 会话文件（明文 .jsonl 与 zstd 压缩 .jsonl.zst）。
fn collect_codex_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = fs::read_dir(root) else {
        return;
    };
    for entry in read.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            collect_codex_files(&path, out);
        } else if ft.is_file() && is_codex_rollout(&path) {
            out.push(path);
        }
    }
}

/// 解压读取 Codex rollout 全文（正文加载 / 改写用）。
fn read_codex_rollout_text(path: &Path) -> Result<String, String> {
    if !codex_zstd_path(path) {
        return read_text(path);
    }
    let bytes = fs::read(path).map_err(|e| format!("读取文件失败（{}）：{e}", path.display()))?;
    Ok(String::from_utf8_lossy(&zstd_decode(&bytes)?).into_owned())
}

/// 读取 Codex rollout 头尾行。
///
/// 压缩文件只流式解压前 512KB 取头部，尾时间退回文件 mtime：本机 269 个 `.jsonl.zst` 合计约 920MB，
/// 若为了取最后一行 timestamp 而逐个全量解压，列表扫描需要 30 秒以上。
fn read_codex_head_tail(path: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    if !codex_zstd_path(path) {
        return read_head_tail(path, HEAD_LINES, TAIL_LINES).map_err(|e| e.to_string());
    }
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let decoder = zstd::stream::read::Decoder::new(file).map_err(|e| e.to_string())?;
    let mut head = Vec::with_capacity(HEAD_LINES);
    for line in BufReader::new(decoder.take(512 * 1024)).lines() {
        let Ok(line) = line else {
            break;
        };
        head.push(line);
        if head.len() >= HEAD_LINES {
            break;
        }
    }
    Ok((head, Vec::new()))
}

fn load_codex_titles(index_path: &Path) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    let Ok(text) = fs::read_to_string(index_path) else {
        return titles;
    };
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let id = v.get("id").and_then(Value::as_str).map(str::trim).unwrap_or("");
        let title = v.get("thread_name").and_then(Value::as_str).map(str::trim).unwrap_or("");
        if !id.is_empty() && !title.is_empty() {
            titles.insert(id.to_string(), title.to_string());
        }
    }
    titles
}

/// rollout 文件名形如 `rollout-2026-03-06T21-50-12-<uuid>.jsonl`，取末尾 UUID 作为会话 ID。
fn infer_uuid_from_stem(stem: &str) -> Option<String> {
    if stem.len() < 36 {
        return None;
    }
    let tail: String = stem.chars().rev().take(36).collect::<Vec<_>>().into_iter().rev().collect();
    let bytes = tail.as_bytes();
    let dash_ok = [8usize, 13, 18, 23].iter().all(|&i| bytes.get(i) == Some(&b'-'));
    let hex_ok = bytes
        .iter()
        .enumerate()
        .all(|(i, b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit());
    if dash_ok && hex_ok {
        Some(tail)
    } else {
        None
    }
}

fn is_codex_subagent(payload: &Value) -> bool {
    payload
        .get("source")
        .and_then(Value::as_object)
        .map(|o| o.contains_key("subagent"))
        .unwrap_or(false)
}

fn parse_codex_file(path: &Path, titles: &HashMap<String, String>) -> Option<Scanned> {
    let (head, tail) = read_codex_head_tail(path).ok()?;
    let mut sid: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created_at: Option<i64> = None;
    let mut first_user: Option<String> = None;

    for line in &head {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if created_at.is_none() {
            created_at = v.get("timestamp").and_then(ts_ms);
        }
        let ty = v.get("type").and_then(Value::as_str);
        if ty == Some("session_meta") {
            if let Some(payload) = v.get("payload") {
                if is_codex_subagent(payload) {
                    return None;
                }
                if sid.is_none() {
                    sid = payload
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                if cwd.is_none() {
                    cwd = payload
                        .get("cwd")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                if created_at.is_none() {
                    created_at = payload.get("timestamp").and_then(ts_ms);
                }
            }
        }
        if first_user.is_none() && ty == Some("response_item") {
            if let Some(payload) = v.get("payload") {
                if payload.get("type").and_then(Value::as_str) == Some("message")
                    && payload.get("role").and_then(Value::as_str) == Some("user")
                {
                    let text = payload.get("content").map(text_of).unwrap_or_default();
                    if !is_ignored_user_text(&text) {
                        first_user = Some(truncate_title(&text));
                    }
                }
            }
        }
        if sid.is_some() && cwd.is_some() && created_at.is_some() && first_user.is_some() {
            break;
        }
    }

    let mut last_active: Option<i64> = None;
    for line in tail.iter().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(t) = v.get("timestamp").and_then(ts_ms) {
            last_active = Some(t);
            break;
        }
    }

    let sid = sid
        .or_else(|| file_stem_string(path).and_then(|s| infer_uuid_from_stem(&s)))
        .or_else(|| file_stem_string(path))?;
    let raw_title = titles
        .get(&sid)
        .map(|t| truncate_title(t))
        .or(first_user)
        .unwrap_or_else(|| {
            cwd.as_deref()
                .and_then(path_basename)
                .unwrap_or_else(|| "未命名会话".to_string())
        });
    let last_active_at = last_active.unwrap_or_else(|| mtime_ms(path));
    let created_at = created_at.unwrap_or(last_active_at);

    Some(Scanned {
        tool: "codex",
        sid: sid.clone(),
        raw_title,
        project_dir: cwd,
        created_at,
        last_active_at,
        resume_command: Some(format!("codex resume {sid}")),
        read_path: path.to_path_buf(),
        move_paths: vec![path.to_path_buf()],
    })
}

fn scan_codex(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let titles = load_codex_titles(&env.codex.join("session_index.jsonl"));
    let mut files = Vec::new();
    collect_codex_files(&env.codex.join("sessions"), &mut files);
    collect_codex_files(&env.codex.join("archived_sessions"), &mut files);
    for path in files {
        if let Some(s) = parse_codex_file(&path, &titles) {
            out.push(s);
        }
    }
}

// ---------------------------------------------------------------------------
// Gemini CLI
// ---------------------------------------------------------------------------

/// 把 Gemini 会话文件还原成 `{sessionId, startTime, lastUpdated, messages: [...]}`：
/// 旧版 `.json` 本身就是该对象；新版 `.jsonl` 按 Gemini CLI 的回放语义还原
/// （带 `id` 的行原位覆盖同 id 消息；`$set` 合并元数据 / 整体替换消息；`$rewindTo` 截断）。
fn parse_gemini_doc(data: &str) -> Option<Value> {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(trimmed) {
        map.entry("messages".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        return Some(Value::Object(map));
    }

    let mut metadata = serde_json::Map::new();
    let mut messages: Vec<Value> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut seen = false;
    for line in data.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(Value::Object(mut record)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        seen = true;
        if let Some(rewind) = record.get("$rewindTo").and_then(Value::as_str) {
            let len = index.get(rewind).copied().unwrap_or(0);
            messages.truncate(len);
            index.retain(|_, i| *i < len);
        } else if record.get("id").is_some_and(Value::is_string) {
            upsert_gemini_message(&mut messages, &mut index, Value::Object(record));
        } else if let Some(Value::Object(mut set)) = record.remove("$set") {
            if let Some(Value::Array(list)) = set.remove("messages") {
                messages.clear();
                index.clear();
                for m in list {
                    upsert_gemini_message(&mut messages, &mut index, m);
                }
            }
            metadata.extend(set);
        } else if record.get("sessionId").is_some_and(Value::is_string) {
            if let Some(Value::Array(list)) = record.remove("messages") {
                for m in list {
                    upsert_gemini_message(&mut messages, &mut index, m);
                }
            }
            metadata.extend(record);
        }
    }
    if !seen {
        return None;
    }
    metadata.insert("messages".to_string(), Value::Array(messages));
    Some(Value::Object(metadata))
}

fn upsert_gemini_message(messages: &mut Vec<Value>, index: &mut HashMap<String, usize>, msg: Value) {
    let Some(id) = msg.get("id").and_then(Value::as_str).map(str::to_string) else {
        return;
    };
    match index.get(&id).copied() {
        Some(i) => messages[i] = msg,
        None => {
            index.insert(id, messages.len());
            messages.push(msg);
        }
    }
}

fn parse_gemini_file(path: &Path, project_root: Option<String>) -> Option<Scanned> {
    let text = read_text(path).ok()?;
    let doc = parse_gemini_doc(&text)?;
    let sid = doc
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)?;
    let created_at = doc.get("startTime").and_then(ts_ms);
    let last_active_at = doc.get("lastUpdated").and_then(ts_ms).or(created_at);

    let first_user = doc
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|msgs| {
            msgs.iter()
                .filter(|m| m.get("type").and_then(Value::as_str) == Some("user"))
                .map(|m| m.get("content").map(text_of).unwrap_or_default())
                .find(|t| !is_ignored_user_text(t))
                .map(|t| truncate_title(&t))
        });

    let raw_title = first_user
        .or_else(|| project_root.as_deref().and_then(path_basename))
        .unwrap_or_else(|| "未命名会话".to_string());

    let mut move_paths = vec![path.to_path_buf()];
    for ext in ["json", "jsonl"] {
        let alt = path.with_extension(ext);
        if alt != path && alt.is_file() && !move_paths.contains(&alt) {
            move_paths.push(alt);
        }
    }

    Some(Scanned {
        tool: "gemini-cli",
        sid: sid.clone(),
        raw_title,
        project_dir: project_root,
        created_at: created_at.unwrap_or_else(|| mtime_ms(path)),
        last_active_at: last_active_at.unwrap_or_else(|| mtime_ms(path)),
        resume_command: Some(format!("gemini --resume {sid}")),
        read_path: path.to_path_buf(),
        move_paths,
    })
}

fn scan_gemini(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let root = env.gemini.join("tmp");
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let proj = entry.path();
        if !proj.is_dir() {
            continue;
        }
        let chats = proj.join("chats");
        let Ok(files) = fs::read_dir(&chats) else {
            continue;
        };
        let project_root = fs::read_to_string(proj.join(".project_root"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut paths: Vec<PathBuf> = Vec::new();
        for f in files.flatten() {
            let path = f.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("session-") {
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext != "json" && ext != "jsonl" {
                continue;
            }
            // resume 迁移后留下的旧版 .json 不再单列，只认 .jsonl。
            if ext == "json" && path.with_extension("jsonl").exists() {
                continue;
            }
            paths.push(path);
        }
        for path in paths {
            if let Some(s) = parse_gemini_file(&path, project_root.clone()) {
                out.push(s);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// GitHub Copilot CLI
// ---------------------------------------------------------------------------

fn read_simple_yaml(path: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(text) = fs::read_to_string(path) else {
        return map;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let mut value = v.trim().to_string();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = value[1..value.len() - 1].to_string();
        }
        if !key.is_empty() {
            map.insert(key.to_string(), value);
        }
    }
    map
}

fn parse_copilot_session(dir: &Path, events_path: &Path) -> Option<Scanned> {
    let ws = read_simple_yaml(&dir.join("workspace.yaml"));
    let ws_nonempty = |key: &str| -> Option<String> {
        ws.get(key).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    };
    let ws_time = |key: &str| -> Option<i64> { ws.get(key).and_then(|v| ts_ms(&Value::String(v.clone()))) };

    let (head, tail) = read_head_tail(events_path, 64, 8).ok()?;
    let mut sid = ws_nonempty("id");
    let mut cwd = ws_nonempty("cwd");
    let mut created_at = ws_time("created_at");
    let mut first_prompt: Option<String> = None;

    for line in &head {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v.get("type").and_then(Value::as_str) {
            Some("session.start") => {
                if let Some(data) = v.get("data") {
                    if sid.is_none() {
                        sid = data
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    if cwd.is_none() {
                        cwd = data
                            .pointer("/context/cwd")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                    if created_at.is_none() {
                        created_at = data.get("startTime").and_then(ts_ms);
                    }
                }
            }
            Some("user.message")
                if first_prompt.is_none() && v.pointer("/data/parentToolCallId").is_none() =>
            {
                let text = v
                    .get("data")
                    .and_then(|d| d.get("content"))
                    .map(text_of)
                    .unwrap_or_default();
                if !is_ignored_user_text(&text) {
                    first_prompt = Some(truncate_title(&text));
                }
            }
            _ => {}
        }
    }

    let last_event_at = tail.iter().rev().find_map(|line| {
        let v: Value = serde_json::from_str(line).ok()?;
        v.get("timestamp").and_then(ts_ms)
    });
    let sid = sid.or_else(|| file_stem_string(dir))?;
    let raw_title = ws_nonempty("name")
        .or(first_prompt)
        .unwrap_or_else(|| "未命名会话".to_string());
    let last_active_at = last_event_at
        .max(ws_time("updated_at"))
        .or(created_at)
        .unwrap_or_else(|| mtime_ms(events_path));
    let created_at = created_at.unwrap_or(last_active_at);

    Some(Scanned {
        tool: "copilot-cli",
        sid: sid.clone(),
        raw_title: truncate_title(&raw_title),
        project_dir: cwd,
        created_at,
        last_active_at,
        resume_command: Some(format!("copilot --resume={sid}")),
        read_path: events_path.to_path_buf(),
        move_paths: vec![dir.to_path_buf()],
    })
}

fn scan_copilot(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let root = env.copilot.join("session-state");
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let events = dir.join("events.jsonl");
        if !events.is_file() {
            continue;
        }
        if let Some(s) = parse_copilot_session(&dir, &events) {
            out.push(s);
        }
    }
}

// ---------------------------------------------------------------------------
// 其余工具（对齐 cc-switch 工具矩阵）：SQLite / JSONL / JSON 会话来源
// ---------------------------------------------------------------------------

fn open_sqlite_ro(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("打开数据库失败（{}）：{e}", path.display()))
}

fn sqlite_has_table(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

fn sqlite_table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn read_json_file(path: &Path) -> Option<Value> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
}

fn is_db_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("db" | "sqlite" | "sqlite3")
    )
}

/// 把查询结果转成 JSON 对象数组（SQLite 动态列）。
fn query_json_rows<P: rusqlite::Params>(conn: &Connection, sql: &str, params: P) -> Vec<Value> {
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let cols: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let mapped = stmt.query_map(params, |row| {
        let mut map = serde_json::Map::new();
        for (i, name) in cols.iter().enumerate() {
            let value = match row.get_ref(i) {
                Ok(rusqlite::types::ValueRef::Null) => Value::Null,
                Ok(rusqlite::types::ValueRef::Integer(n)) => json!(n),
                Ok(rusqlite::types::ValueRef::Real(f)) => json!(f),
                Ok(rusqlite::types::ValueRef::Text(b)) => {
                    Value::String(String::from_utf8_lossy(b).into_owned())
                }
                Ok(rusqlite::types::ValueRef::Blob(_)) | Err(_) => Value::Null,
            };
            map.insert(name.clone(), value);
        }
        Ok(Value::Object(map))
    });
    match mapped {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => Vec::new(),
    }
}

/// 解压 zstd（支持多个串联 frame，供 DSH / OpenClaw 会话使用）。
fn zstd_decode(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        let frame = &bytes[offset..];
        let size = match zstd::zstd_safe::find_frame_compressed_size(frame) {
            Ok(size) => size,
            Err(_) if frame.len() < 4 || frame.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) => break,
            Err(_) => return Err("无效的 zstd 数据帧".to_string()),
        };
        if size == 0 || offset + size > bytes.len() {
            break;
        }
        let mut decoder =
            zstd::stream::read::Decoder::new(&frame[..size]).map_err(|e| e.to_string())?;
        decoder.read_to_end(&mut output).map_err(|e| e.to_string())?;
        offset += size;
    }
    Ok(output)
}

/// 递归收集指定文件名（限制深度）。
fn collect_files_named(dir: &Path, name: &str, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_named(&path, name, depth - 1, out);
        } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
            out.push(path);
        }
    }
}

/// 从字符串 / 内容块数组提取可读文本：正文块保留，工具调用折成一行标记。
fn dialog_text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts: Vec<String> = Vec::new();
            for item in items {
                if let Some(s) = item.as_str() {
                    if !s.trim().is_empty() {
                        parts.push(s.to_string());
                    }
                    continue;
                }
                match item.get("type").and_then(Value::as_str) {
                    Some("text" | "input_text" | "output_text") => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                parts.push(t.to_string());
                            }
                        }
                    }
                    Some("toolCall" | "tool_use" | "tool_call" | "tool-call") => {
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        parts.push(format!("[工具调用] {name}"));
                    }
                    _ => {}
                }
            }
            parts.join("\n\n")
        }
        Value::Object(map) => map
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| map.get("content").map(dialog_text_of))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// 推入一条对话消息：用户消息做清理与注入过滤，助手消息保留原文。
fn push_dialog(out: &mut Vec<Value>, role: &str, text: &str, ts: i64) {
    match role {
        "user" => {
            let cleaned = clean_user_text(text);
            if cleaned.trim().is_empty() || is_ignored_user_text(&cleaned) {
                return;
            }
            out.push(json!({ "role": "user", "text": cleaned, "timestamp": ts }));
        }
        "assistant" => {
            if text.trim().is_empty() {
                return;
            }
            out.push(json!({ "role": "assistant", "text": text, "timestamp": ts }));
        }
        _ => {}
    }
}

fn clean_user_title(raw: &str) -> Option<String> {
    let cleaned = clean_user_text(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || is_ignored_user_text(trimmed) {
        None
    } else {
        Some(truncate_title(trimmed))
    }
}

// ---------------------------------------------------------------------------
// Pi / Oh My Pi（同构 JSONL 会话树）
// ---------------------------------------------------------------------------

struct PiHeaderInfo {
    id: String,
    cwd: String,
    ts: i64,
    version: u64,
    title: Option<String>,
}

/// 解析 Pi 会话文件，返回头部与「活动分支」上的记录（按文件顺序）。
fn parse_pi_entries(path: &Path, omp: bool) -> Option<(PiHeaderInfo, Option<String>, Vec<Value>)> {
    let text = read_text(path).ok()?;
    let mut header: Option<PiHeaderInfo> = None;
    let mut explicit_name: Option<String> = None;
    // (id, parent_id, raw entry)
    let mut entries: Vec<(Option<String>, Option<String>, Value)> = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if header.is_none() {
            match v.get("type").and_then(Value::as_str) {
                Some("title") if omp => {
                    if let Some(t) = v.get("title").and_then(Value::as_str).filter(|t| !t.trim().is_empty()) {
                        explicit_name = Some(t.trim().to_string());
                    }
                    continue;
                }
                Some("session") => {
                    let id = v.get("id").and_then(Value::as_str).filter(|id| !id.is_empty())?;
                    header = Some(PiHeaderInfo {
                        id: id.to_string(),
                        cwd: v.get("cwd").and_then(Value::as_str).unwrap_or("").to_string(),
                        ts: v.get("timestamp").and_then(ts_ms).unwrap_or(0),
                        version: v.get("version").and_then(Value::as_u64).unwrap_or(1),
                        title: v
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|t| !t.trim().is_empty())
                            .map(|t| t.trim().to_string()),
                    });
                    continue;
                }
                _ => {}
            }
        }
        if header.is_none() {
            continue;
        }
        if v.get("type").and_then(Value::as_str) == Some("session_info") {
            if let Some(name) = v.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty()) {
                explicit_name = Some(name.trim().to_string());
            }
        }
        let id = v.get("id").and_then(Value::as_str).map(str::to_string);
        let parent = v.get("parentId").and_then(Value::as_str).map(str::to_string);
        entries.push((id, parent, v));
    }
    let header = header?;
    if explicit_name.is_none() {
        explicit_name = header.title.clone();
    }
    let active_indexes: Vec<usize> = if header.version >= 2 {
        let mut by_id: HashMap<&str, (&Option<String>, usize)> = HashMap::new();
        for (i, (id, parent, _)) in entries.iter().enumerate() {
            if let Some(id) = id.as_deref() {
                by_id.insert(id, (parent, i));
            }
        }
        let mut active = Vec::new();
        let mut visited: HashSet<&str> = HashSet::new();
        let mut cur = entries
            .iter()
            .rev()
            .find_map(|(id, _, _)| id.as_deref());
        while let Some(id) = cur {
            if !visited.insert(id) {
                break;
            }
            let Some((parent, idx)) = by_id.get(id) else {
                break;
            };
            active.push(*idx);
            cur = parent.as_deref();
        }
        active.sort_unstable();
        active
    } else {
        (0..entries.len()).collect()
    };
    let active = active_indexes
        .into_iter()
        .map(|i| entries[i].2.clone())
        .collect();
    Some((header, explicit_name, active))
}

fn scan_pi_dir(root: &Path, tool: &'static str, omp: bool, out: &mut Vec<Scanned>) {
    let mut files = Vec::new();
    collect_files_with_ext(root, "jsonl", &mut files);
    for path in files {
        let Some((header, explicit_name, active)) = parse_pi_entries(&path, omp) else {
            continue;
        };
        let mut first_user: Option<String> = None;
        let mut last_ts = header.ts;
        for entry in &active {
            if let Some(ts) = entry.get("timestamp").and_then(ts_ms) {
                last_ts = last_ts.max(ts);
            }
            if entry.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            let Some(msg) = entry.get("message") else {
                continue;
            };
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
            if role != "user" && role != "assistant" {
                continue;
            }
            if let Some(ts) = msg.get("timestamp").and_then(ts_ms) {
                last_ts = last_ts.max(ts);
            }
            let text = dialog_text_of(msg.get("content").unwrap_or(&Value::Null));
            if role == "user"
                && first_user.is_none()
                && !text.trim().is_empty()
                && !is_ignored_user_text(&clean_user_text(&text))
            {
                first_user = Some(text);
            }
        }
        let raw_title = explicit_name
            .filter(|t| !t.trim().is_empty())
            .or_else(|| first_user.as_deref().and_then(clean_user_title))
            .or_else(|| path_basename(&header.cwd))
            .or_else(|| file_stem_string(&path))
            .unwrap_or_else(|| header.id.clone());
        let mut move_paths = vec![path.clone()];
        if omp {
            let artifacts = path.with_extension("");
            if artifacts.exists() {
                move_paths.push(artifacts);
            }
        }
        let resume = if omp {
            format!("omp --resume {}", path.display())
        } else {
            format!("pi --session {}", path.display())
        };
        out.push(Scanned {
            tool,
            sid: header.id.clone(),
            raw_title,
            project_dir: (!header.cwd.trim().is_empty()).then_some(header.cwd.clone()),
            created_at: header.ts,
            last_active_at: last_ts.max(header.ts),
            resume_command: Some(resume),
            read_path: path,
            move_paths,
        });
    }
}

fn load_pi_messages(path: &Path, omp: bool) -> Result<Vec<Value>, String> {
    let Some((_header, _name, active)) = parse_pi_entries(path, omp) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in active {
        if entry.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let Some(msg) = entry.get("message") else {
            continue;
        };
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        if role != "user" && role != "assistant" {
            continue;
        }
        let ts = msg
            .get("timestamp")
            .and_then(ts_ms)
            .or_else(|| entry.get("timestamp").and_then(ts_ms))
            .unwrap_or(0);
        let text = dialog_text_of(msg.get("content").unwrap_or(&Value::Null));
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// OpenCode（旧版 JSON storage + SQLite v1 / v2）
// ---------------------------------------------------------------------------

fn opencode_parts_text(parts: &[Value]) -> String {
    let mut chunks: Vec<String> = Vec::new();
    for part in parts {
        match part.get("type").and_then(Value::as_str) {
            Some("text") => {
                if part.get("synthetic").and_then(Value::as_bool) == Some(true)
                    || part.get("ignored").and_then(Value::as_bool) == Some(true)
                {
                    continue;
                }
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        chunks.push(text.to_string());
                    }
                }
            }
            Some("tool") => {
                let name = part
                    .get("tool")
                    .or_else(|| part.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool");
                chunks.push(format!("[工具调用] {name}"));
            }
            _ => {}
        }
    }
    chunks.join("\n\n")
}

fn opencode_db_scanned(row: &Value, db: &Path) -> Option<Scanned> {
    let sid = row.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())?.to_string();
    let dir = row
        .get("directory")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let title = row
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let raw_title = if title.is_empty() {
        path_basename(&dir).unwrap_or_else(|| sid.clone())
    } else {
        title
    };
    let created = row
        .get("time_created")
        .and_then(Value::as_i64)
        .map(normalize_ts)
        .unwrap_or(0);
    let updated = row
        .get("time_updated")
        .and_then(Value::as_i64)
        .map(normalize_ts)
        .unwrap_or(created);
    Some(Scanned {
        tool: "opencode",
        sid: sid.clone(),
        raw_title,
        project_dir: (!dir.is_empty()).then_some(dir),
        created_at: created,
        last_active_at: updated,
        resume_command: Some(format!("opencode -s {sid}")),
        read_path: db.to_path_buf(),
        move_paths: Vec::new(),
    })
}

fn scan_opencode(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let storage = env.opencode.join("storage");
    let mut seen: HashSet<String> = HashSet::new();
    let db = env.opencode.join("opencode.db");
    if db.is_file() {
        if let Ok(conn) = open_sqlite_ro(&db) {
            let has_v2 = sqlite_has_table(&conn, "session_v2")
                && sqlite_has_table(&conn, "session_message");
            if has_v2 {
                let rows = query_json_rows(
                    &conn,
                    "SELECT s.id AS id, COALESCE(s.title, '') AS title, s.directory AS directory, \
                     s.time_created AS time_created, \
                     MAX(s.time_updated, COALESCE(MAX(m.time_updated), s.time_updated)) AS time_updated \
                     FROM session_v2 s LEFT JOIN session_message m ON m.session_id = s.id \
                     GROUP BY s.id ORDER BY time_updated DESC",
                    (),
                );
                for row in rows {
                    if let Some(s) = opencode_db_scanned(&row, &db) {
                        seen.insert(s.sid.clone());
                        out.push(s);
                    }
                }
            }
            if sqlite_has_table(&conn, "session") {
                let rows = query_json_rows(
                    &conn,
                    "SELECT id, COALESCE(title, '') AS title, directory, time_created, time_updated \
                     FROM session ORDER BY time_updated DESC",
                    (),
                );
                for row in rows {
                    if let Some(s) = opencode_db_scanned(&row, &db) {
                        if seen.insert(s.sid.clone()) {
                            out.push(s);
                        }
                    }
                }
            }
        }
    }
    let mut files = Vec::new();
    collect_files_with_ext(&storage.join("session"), "json", &mut files);
    for path in files {
        let Some(v) = read_json_file(&path) else {
            continue;
        };
        let Some(sid) = v.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        if seen.contains(sid) {
            continue;
        }
        let directory = v.get("directory").and_then(Value::as_str).unwrap_or("").to_string();
        let title = v.get("title").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let raw_title = if title.is_empty() {
            path_basename(&directory).unwrap_or_else(|| sid.to_string())
        } else {
            title
        };
        let created = v.pointer("/time/created").and_then(ts_ms).unwrap_or(0);
        let updated = v
            .pointer("/time/updated")
            .and_then(ts_ms)
            .filter(|t| *t > 0)
            .unwrap_or(created);
        let message_dir = storage.join("message").join(sid);
        let mut move_paths = vec![path.clone()];
        let read_path = if message_dir.is_dir() {
            move_paths.push(message_dir.clone());
            if let Ok(rd) = fs::read_dir(&message_dir) {
                for entry in rd.flatten() {
                    if let Some(stem) = entry.path().file_stem().and_then(|s| s.to_str()) {
                        let part_dir = storage.join("part").join(stem);
                        if part_dir.is_dir() {
                            move_paths.push(part_dir);
                        }
                    }
                }
            }
            message_dir
        } else {
            path
        };
        seen.insert(sid.to_string());
        out.push(Scanned {
            tool: "opencode",
            sid: sid.to_string(),
            raw_title,
            project_dir: (!directory.trim().is_empty()).then_some(directory),
            created_at: created,
            last_active_at: updated,
            resume_command: Some(format!("opencode -s {sid}")),
            read_path,
            move_paths,
        });
    }
}

fn load_opencode_json_dir(msg_dir: &Path) -> Result<Vec<Value>, String> {
    let storage = msg_dir.parent().and_then(|p| p.parent()).map(Path::to_path_buf);
    let mut files = Vec::new();
    collect_files_with_ext(msg_dir, "json", &mut files);
    // (ts, msg_id, role, parts)
    let mut entries: Vec<(i64, String, String, Vec<Value>)> = Vec::new();
    for file in files {
        let Some(v) = read_json_file(&file) else {
            continue;
        };
        let Some(id) = v.get("id").and_then(Value::as_str) else {
            continue;
        };
        let role = v.get("role").and_then(Value::as_str).unwrap_or("").to_string();
        let ts = v.pointer("/time/created").and_then(ts_ms).unwrap_or(0);
        let mut part_files = Vec::new();
        if let Some(storage) = &storage {
            collect_files_with_ext(&storage.join("part").join(id), "json", &mut part_files);
        }
        if part_files.is_empty() {
            // 回收站内消息目录与 part 目录被平铺到同一层（目录名为消息 id）。
            if let Some(sibling) = msg_dir.parent().map(|p| p.join(id)) {
                collect_files_with_ext(&sibling, "json", &mut part_files);
            }
        }
        part_files.sort();
        let parts: Vec<Value> = part_files.iter().filter_map(|p| read_json_file(p)).collect();
        entries.push((ts, id.to_string(), role, parts));
    }
    entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut out = Vec::new();
    for (ts, _id, role, parts) in entries {
        let text = opencode_parts_text(&parts);
        push_dialog(&mut out, &role, &text, ts);
    }
    Ok(out)
}

fn opencode_db_messages_v1(conn: &Connection, sid: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT id, time_created, data FROM message WHERE session_id = ?1 ORDER BY time_created ASC, id ASC")
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, i64, String)> = stmt
        .query_map([sid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    let mut out = Vec::new();
    for (id, ts, data) in rows {
        let Ok(v) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let role = v.get("role").and_then(Value::as_str).unwrap_or("");
        let mut parts = Vec::new();
        if let Ok(mut ps) = conn.prepare(
            "SELECT data FROM part WHERE session_id = ?1 AND message_id = ?2 ORDER BY time_created ASC, id ASC",
        ) {
            if let Ok(prs) = ps.query_map(rusqlite::params![sid, &id], |row| row.get::<_, String>(0)) {
                for d in prs.flatten() {
                    if let Ok(pv) = serde_json::from_str::<Value>(&d) {
                        parts.push(pv);
                    }
                }
            }
        }
        let text = opencode_parts_text(&parts);
        push_dialog(&mut out, role, &text, normalize_ts(ts));
    }
    Ok(out)
}

fn opencode_db_messages_v2(conn: &Connection, sid: &str) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare("SELECT id, type, time_created, data FROM session_message WHERE session_id = ?1 ORDER BY seq ASC, rowid ASC")
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, String, i64, String)> = stmt
        .query_map([sid], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    let mut split: HashMap<String, Vec<Value>> = HashMap::new();
    if sqlite_has_table(conn, "session_part") {
        if let Ok(mut ps) = conn.prepare(
            "SELECT message_id, type, data FROM session_part WHERE session_id = ?1 ORDER BY message_id ASC, ordinal ASC",
        ) {
            if let Ok(prs) = ps.query_map([sid], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            }) {
                for (mid, ty, data) in prs.flatten() {
                    if let Ok(mut v) = serde_json::from_str::<Value>(&data) {
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert("type".to_string(), Value::String(ty));
                        }
                        split.entry(mid).or_default().push(v);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for (id, ty, ts, data) in rows {
        let Ok(v) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let role = match ty.as_str() {
            "user" => "user",
            "assistant" => "assistant",
            _ => continue,
        };
        let parts: Vec<Value> = if role == "assistant" {
            let mut parts = split.remove(&id).unwrap_or_default();
            if parts.is_empty() {
                if let Some(arr) = v.get("content").and_then(Value::as_array) {
                    parts = arr.clone();
                }
            }
            parts
        } else if let Some(t) = v.get("text").and_then(Value::as_str) {
            vec![json!({ "type": "text", "text": t })]
        } else if let Some(arr) = v.get("content").and_then(Value::as_array) {
            arr.clone()
        } else {
            Vec::new()
        };
        let text = opencode_parts_text(&parts);
        push_dialog(&mut out, role, &text, normalize_ts(ts));
    }
    Ok(out)
}

fn load_opencode_db_messages(db: &Path, sid: &str) -> Result<Vec<Value>, String> {
    let conn = open_sqlite_ro(db)?;
    let has_v2 = sqlite_has_table(&conn, "session_v2")
        && sqlite_has_table(&conn, "session_message");
    if has_v2 {
        let in_v2 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_v2 WHERE id = ?1)",
                [sid],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false);
        if in_v2 {
            let msgs = opencode_db_messages_v2(&conn, sid)?;
            if !msgs.is_empty() {
                return Ok(msgs);
            }
            if sqlite_has_table(&conn, "message") {
                let msgs = opencode_db_messages_v1(&conn, sid)?;
                if !msgs.is_empty() {
                    return Ok(msgs);
                }
            }
            return Ok(msgs);
        }
    }
    if sqlite_has_table(&conn, "message") {
        opencode_db_messages_v1(&conn, sid)
    } else if has_v2 {
        opencode_db_messages_v2(&conn, sid)
    } else {
        Ok(Vec::new())
    }
}

fn load_opencode_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    if path.is_dir() {
        load_opencode_json_dir(path)
    } else if is_db_file(path) {
        load_opencode_db_messages(path, sid)
    } else {
        Ok(Vec::new())
    }
}

// ---------------------------------------------------------------------------
// OpenClaw（每个 agent 一个 SQLite 存储 + 旧版 JSONL）
// ---------------------------------------------------------------------------

fn decode_stored_event(json: Option<String>, zstd: Option<Vec<u8>>) -> Option<Value> {
    if let Some(j) = json.filter(|j| !j.trim().is_empty()) {
        return serde_json::from_str::<Value>(&j).ok();
    }
    let bytes = zstd?;
    let decoded = zstd_decode(&bytes).ok()?;
    serde_json::from_slice::<Value>(&decoded).ok()
}

fn pi_like_dialog(value: &Value) -> Option<(String, String)> {
    if value.get("type").and_then(Value::as_str) != Some("message") {
        return None;
    }
    let msg = value.get("message")?;
    let role = msg.get("role").and_then(Value::as_str)?;
    if role != "user" && role != "assistant" {
        return None;
    }
    let text = dialog_text_of(msg.get("content").unwrap_or(&Value::Null));
    if text.trim().is_empty() {
        return None;
    }
    Some((role.to_string(), text))
}

fn scan_openclaw_db(conn: &Connection, db: &Path) -> Vec<Scanned> {
    if !sqlite_has_table(conn, "transcript_events")
        || !sqlite_has_table(conn, "session_windows")
    {
        return Vec::new();
    }
    let rows = query_json_rows(
        conn,
        "SELECT w.session_id AS session_id, \
         CASE WHEN n.current_session_id = w.session_id \
              THEN COALESCE(NULLIF(TRIM(n.label), ''), NULLIF(TRIM(n.display_name), '')) END AS title, \
         NULLIF(TRIM(w.display_name), '') AS window_name, \
         CASE WHEN n.current_session_id = w.session_id THEN n.last_activity_at END AS last_activity_at, \
         w.created_at AS created_at, w.updated_at AS updated_at \
         FROM session_windows w LEFT JOIN session_nodes n ON n.session_key = w.session_key \
         WHERE EXISTS (SELECT 1 FROM transcript_events e WHERE e.session_id = w.session_id)",
        (),
    );
    let mut out = Vec::new();
    for row in rows {
        let Some(sid) = row.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let mut name = row
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| row.get("window_name").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut cwd: Option<String> = None;
        let mut first_user: Option<String> = None;
        if let Ok(mut stmt) = conn.prepare(
            "SELECT event_json, event_zstd FROM transcript_events WHERE session_id = ?1 ORDER BY seq LIMIT 12",
        ) {
            if let Ok(events) = stmt.query_map([sid], |row| {
                Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<Vec<u8>>>(1)?))
            }) {
                for (j, z) in events.flatten() {
                    let Some(v) = decode_stored_event(j, z) else {
                        continue;
                    };
                    if cwd.is_none() && v.get("type").and_then(Value::as_str) == Some("session") {
                        cwd = v
                            .get("cwd")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string);
                    }
                    if first_user.is_none() {
                        if let Some((role, text)) = pi_like_dialog(&v) {
                            if role == "user" {
                                first_user = Some(text);
                            }
                        }
                    }
                }
            }
        }
        if name.is_none() {
            name = first_user.as_deref().and_then(clean_user_title);
        }
        let raw_title = name
            .or_else(|| cwd.as_deref().and_then(path_basename))
            .unwrap_or_else(|| sid.to_string());
        let created = row
            .get("created_at")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(0);
        let updated = row
            .get("last_activity_at")
            .and_then(Value::as_i64)
            .or_else(|| row.get("updated_at").and_then(Value::as_i64))
            .or_else(|| row.get("created_at").and_then(Value::as_i64))
            .map(normalize_ts)
            .unwrap_or(created);
        out.push(Scanned {
            tool: "openclaw",
            sid: sid.to_string(),
            raw_title,
            project_dir: cwd,
            created_at: created,
            last_active_at: updated,
            resume_command: None,
            read_path: db.to_path_buf(),
            move_paths: Vec::new(),
        });
    }
    out
}

fn parse_openclaw_jsonl(path: &Path) -> Option<Scanned> {
    let text = read_text(path).ok()?;
    let mut sid: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut created = 0i64;
    let mut last = 0i64;
    let mut first_user: Option<String> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(ts) = v.get("timestamp").and_then(ts_ms) {
            if created == 0 {
                created = ts;
            }
            last = last.max(ts);
        }
        if v.get("type").and_then(Value::as_str) == Some("session") {
            if sid.is_none() {
                sid = v.get("id").and_then(Value::as_str).map(str::to_string);
            }
            if cwd.is_none() {
                cwd = v
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
            }
            continue;
        }
        if first_user.is_none() {
            if let Some((role, text)) = pi_like_dialog(&v) {
                if role == "user" {
                    first_user = Some(text);
                }
            }
        }
    }
    let sid = sid.or_else(|| file_stem_string(path))?;
    let raw_title = first_user
        .as_deref()
        .and_then(clean_user_title)
        .or_else(|| cwd.as_deref().and_then(path_basename))
        .unwrap_or_else(|| sid.clone());
    Some(Scanned {
        tool: "openclaw",
        sid,
        raw_title,
        project_dir: cwd,
        created_at: created,
        last_active_at: last.max(created),
        resume_command: None,
        read_path: path.to_path_buf(),
        move_paths: vec![path.to_path_buf()],
    })
}

fn scan_openclaw(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let agents = env.openclaw.join("agents");
    let Ok(entries) = fs::read_dir(&agents) else {
        return;
    };
    let mut seen: HashSet<String> = HashSet::new();
    for agent in entries.flatten() {
        let dir = agent.path();
        if !dir.is_dir() {
            continue;
        }
        let db = dir.join("agent").join("openclaw-agent.sqlite");
        if db.is_file() {
            if let Ok(conn) = open_sqlite_ro(&db) {
                for s in scan_openclaw_db(&conn, &db) {
                    seen.insert(s.sid.clone());
                    out.push(s);
                }
            }
        }
        let sessions_dir = dir.join("sessions");
        let Ok(files) = fs::read_dir(&sessions_dir) else {
            continue;
        };
        for entry in files.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(".jsonl.deleted."))
            {
                continue;
            }
            if let Some(s) = parse_openclaw_jsonl(&path) {
                if seen.insert(s.sid.clone()) {
                    out.push(s);
                }
            }
        }
    }
}

fn load_openclaw_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    if !is_db_file(path) {
        let text = read_text(path)?;
        let mut out = Vec::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some((role, text)) = pi_like_dialog(&v) {
                let ts = v.get("timestamp").and_then(ts_ms).unwrap_or(0);
                push_dialog(&mut out, &role, &text, ts);
            }
        }
        return Ok(out);
    }
    let conn = open_sqlite_ro(path)?;
    if !sqlite_has_table(&conn, "transcript_events") {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare("SELECT event_json, event_zstd FROM transcript_events WHERE session_id = ?1 ORDER BY seq")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([sid], |row| {
            Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<Vec<u8>>>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (j, z) in rows.flatten() {
        let Some(v) = decode_stored_event(j, z) else {
            continue;
        };
        if let Some((role, text)) = pi_like_dialog(&v) {
            let ts = v.get("timestamp").and_then(ts_ms).unwrap_or(0);
            push_dialog(&mut out, &role, &text, ts);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Hermes（SQLite state.db + sessions/*.jsonl）
// ---------------------------------------------------------------------------

fn decode_hermes_content(raw: &str) -> String {
    match raw.strip_prefix("\u{0}json:") {
        Some(json) => serde_json::from_str::<Value>(json)
            .map(|v| dialog_text_of(&v))
            .unwrap_or_else(|_| raw.to_string()),
        None => raw.to_string(),
    }
}

fn hermes_first_user(conn: &Connection, sid: &str) -> Option<String> {
    let raw = conn
        .query_row(
            "SELECT content FROM messages WHERE session_id = ?1 AND role = 'user' ORDER BY id ASC LIMIT 1",
            [sid],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()?;
    Some(decode_hermes_content(&raw))
}

fn scan_hermes(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let db = env.hermes.join("state.db");
    let mut seen: HashSet<String> = HashSet::new();
    if db.is_file() {
        if let Ok(conn) = open_sqlite_ro(&db) {
            if sqlite_has_table(&conn, "sessions") {
                let rows = query_json_rows(
                    &conn,
                    "SELECT * FROM sessions ORDER BY rowid DESC LIMIT 500",
                    (),
                );
                let has_messages = sqlite_has_table(&conn, "messages");
                for row in rows {
                    let Some(sid) = row.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let title = row
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let cwd = row
                        .get("cwd")
                        .and_then(Value::as_str)
                        .or_else(|| row.get("directory").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let created = row
                        .get("started_at")
                        .and_then(ts_ms)
                        .or_else(|| row.get("created_at").and_then(ts_ms))
                        .unwrap_or(0);
                    let updated = row
                        .get("last_activity_at")
                        .filter(|v| !v.is_null())
                        .and_then(ts_ms)
                        .or_else(|| row.get("ended_at").and_then(ts_ms))
                        .or_else(|| row.get("updated_at").and_then(ts_ms))
                        .unwrap_or(created);
                    let first_user = if title.is_none() && has_messages {
                        hermes_first_user(&conn, sid)
                    } else {
                        None
                    };
                    let raw_title = title
                        .or_else(|| first_user.as_deref().and_then(clean_user_title))
                        .or_else(|| cwd.as_deref().and_then(path_basename))
                        .unwrap_or_else(|| sid.to_string());
                    seen.insert(sid.to_string());
                    out.push(Scanned {
                        tool: "hermes",
                        sid: sid.to_string(),
                        raw_title,
                        project_dir: cwd,
                        created_at: created,
                        last_active_at: updated.max(created),
                        resume_command: None,
                        read_path: db.clone(),
                        move_paths: Vec::new(),
                    });
                }
            }
        }
    }
    let sessions_dir = env.hermes.join("sessions");
    let mut files = Vec::new();
    collect_files_with_ext(&sessions_dir, "jsonl", &mut files);
    for file in files {
        if let Some(s) = parse_hermes_jsonl(&file) {
            if seen.insert(s.sid.clone()) {
                out.push(s);
            }
        }
    }
}

fn parse_hermes_jsonl(path: &Path) -> Option<Scanned> {
    let text = read_text(path).ok()?;
    let mut sid: Option<String> = None;
    let mut title: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut first_ts = 0i64;
    let mut last_ts = 0i64;
    let mut first_user: Option<String> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let ts = v
            .get("timestamp")
            .or_else(|| v.get("ts"))
            .and_then(ts_ms)
            .unwrap_or(0);
        if ts > 0 {
            if first_ts == 0 {
                first_ts = ts;
            }
            last_ts = last_ts.max(ts);
        }
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "session" || kind == "init" {
            if sid.is_none() {
                sid = v
                    .get("id")
                    .or_else(|| v.get("sessionId"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            if title.is_none() {
                title = v
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
            }
            if cwd.is_none() {
                cwd = v
                    .get("cwd")
                    .or_else(|| v.get("directory"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
            }
            continue;
        }
        if first_user.is_none() {
            let msg = if kind == "message" {
                v.get("message")
            } else {
                Some(&v)
            };
            if let Some(msg) = msg {
                if msg.get("role").and_then(Value::as_str) == Some("user") {
                    let text = msg.get("content").map(dialog_text_of).unwrap_or_default();
                    if !text.trim().is_empty() {
                        first_user = Some(text);
                    }
                }
            }
        }
    }
    let sid = sid.or_else(|| file_stem_string(path))?;
    let raw_title = title
        .or_else(|| first_user.as_deref().and_then(clean_user_title))
        .or_else(|| cwd.as_deref().and_then(path_basename))
        .unwrap_or_else(|| sid.clone());
    Some(Scanned {
        tool: "hermes",
        sid,
        raw_title,
        project_dir: cwd,
        created_at: first_ts,
        last_active_at: last_ts.max(first_ts),
        resume_command: None,
        read_path: path.to_path_buf(),
        move_paths: vec![path.to_path_buf()],
    })
}

fn load_hermes_jsonl(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let (msg, ts) = if v.get("type").and_then(Value::as_str) == Some("message") {
            let Some(msg) = v.get("message") else {
                continue;
            };
            let ts = v
                .get("timestamp")
                .or_else(|| msg.get("ts"))
                .or_else(|| msg.get("timestamp"))
                .and_then(ts_ms)
                .unwrap_or(0);
            (msg, ts)
        } else {
            let ts = v
                .get("timestamp")
                .or_else(|| v.get("ts"))
                .and_then(ts_ms)
                .unwrap_or(0);
            (&v, ts)
        };
        let Some(role) = msg.get("role").and_then(Value::as_str) else {
            continue;
        };
        let text = msg.get("content").map(dialog_text_of).unwrap_or_default();
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

fn load_hermes_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    if !is_db_file(path) {
        return load_hermes_jsonl(path);
    }
    let conn = open_sqlite_ro(path)?;
    if !sqlite_has_table(&conn, "messages") {
        return Ok(Vec::new());
    }
    let cols = sqlite_table_columns(&conn, "messages");
    let has_active = cols.iter().any(|c| c == "active");
    let has_compacted = cols.iter().any(|c| c == "compacted");
    let rows = query_json_rows(
        &conn,
        "SELECT * FROM messages WHERE session_id = ?1 ORDER BY id ASC",
        rusqlite::params![sid],
    );
    let mut out = Vec::new();
    for row in rows {
        let Some(role) = row.get("role").and_then(Value::as_str) else {
            continue;
        };
        if role != "user" && role != "assistant" {
            continue;
        }
        if has_active {
            let active = row.get("active").and_then(Value::as_i64);
            let compacted = row.get("compacted").and_then(Value::as_i64);
            if active == Some(0) && !(has_compacted && compacted == Some(1)) {
                continue;
            }
        }
        let raw = row.get("content").and_then(Value::as_str).unwrap_or("");
        let text = decode_hermes_content(raw);
        let ts = row
            .get("timestamp")
            .and_then(ts_ms)
            .or_else(|| row.get("created_at").and_then(ts_ms))
            .or_else(|| row.get("ts").and_then(ts_ms))
            .unwrap_or(0);
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// MiniMax Code（MCode，SQLite runtime-state.sqlite）
// ---------------------------------------------------------------------------

fn scan_mcode(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let db = env
        .mcode
        .join("v2")
        .join("sqlite")
        .join("runtime-state.sqlite");
    if !db.is_file() {
        return;
    }
    let Ok(conn) = open_sqlite_ro(&db) else {
        return;
    };
    if !sqlite_has_table(&conn, "local_runtime_sessions") {
        return;
    }
    let rows = query_json_rows(
        &conn,
        "SELECT session_id, title, workspace_dir, created_at_ms, updated_at_ms \
         FROM local_runtime_sessions WHERE visibility <> 'hidden' AND archived = 0 \
         AND parent_session_id IS NULL AND session_kind NOT IN ('peek', 'channel', 'cron') \
         ORDER BY updated_at_ms DESC",
        (),
    );
    for row in rows {
        let Some(sid) = row
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = row
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let dir = row
            .get("workspace_dir")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let raw_title = title
            .or_else(|| dir.as_deref().and_then(path_basename))
            .unwrap_or_else(|| sid.to_string());
        let created = row
            .get("created_at_ms")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(0);
        let updated = row
            .get("updated_at_ms")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(created);
        out.push(Scanned {
            tool: "mcode",
            sid: sid.to_string(),
            raw_title,
            project_dir: dir,
            created_at: created,
            last_active_at: updated.max(created),
            resume_command: Some(format!("mcode --session {sid}")),
            read_path: db.clone(),
            move_paths: Vec::new(),
        });
    }
}

fn load_mcode_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    let conn = open_sqlite_ro(path)?;
    let rows = if sqlite_has_table(&conn, "local_runtime_message_rows") {
        query_json_rows(
            &conn,
            "SELECT role, data_json, created_at_ms FROM local_runtime_message_rows \
             WHERE session_id = ?1 ORDER BY rowid ASC",
            rusqlite::params![sid],
        )
    } else if sqlite_has_table(&conn, "local_runtime_messages") {
        query_json_rows(
            &conn,
            "SELECT json_extract(message.value, '$.role') AS role, message.value AS data_json, \
             NULL AS created_at_ms FROM local_runtime_messages, json_each(display_messages_json) AS message \
             WHERE session_id = ?1 ORDER BY message.key",
            rusqlite::params![sid],
        )
    } else {
        Vec::new()
    };
    let mut out = Vec::new();
    for row in rows {
        let Some(role) = row.get("role").and_then(Value::as_str) else {
            continue;
        };
        let data = row.get("data_json").and_then(Value::as_str).unwrap_or("");
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        let text = text_of(v.get("msg_content").unwrap_or(&Value::Null));
        let ts = row
            .get("created_at_ms")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .or_else(|| {
                v.get("timestamp")
                    .filter(|t| !t.is_null())
                    .or_else(|| v.get("created_at"))
                    .and_then(ts_ms)
            })
            .unwrap_or(0);
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Kimi Code（sessions/<workspace>/<sid>/state.json + agents/main/wire.jsonl）
// ---------------------------------------------------------------------------

fn scan_kimi(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let root = env.kimi.join("sessions");
    let Ok(workspaces) = fs::read_dir(&root) else {
        return;
    };
    for workspace in workspaces.flatten() {
        let Ok(entries) = fs::read_dir(workspace.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let state = ["state.json", "session-meta/state.json"]
                .iter()
                .find_map(|rel| read_json_file(&dir.join(rel)));
            let Some(state) = state else {
                continue;
            };
            if state.get("archived").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            if state.pointer("/custom/session_kind").and_then(Value::as_str) == Some("child") {
                continue;
            }
            let wire = dir.join("agents").join("main").join("wire.jsonl");
            if !wire.is_file() {
                continue;
            }
            let Some(sid) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            let cwd = state
                .get("cwd")
                .and_then(Value::as_str)
                .or_else(|| state.get("workDir").and_then(Value::as_str))
                .or_else(|| state.pointer("/custom/cwd").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let title = state
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let raw_title = title
                .or_else(|| {
                    state
                        .get("lastPrompt")
                        .and_then(Value::as_str)
                        .and_then(clean_user_title)
                })
                .or_else(|| cwd.as_deref().and_then(path_basename))
                .unwrap_or_else(|| sid.clone());
            let created = state
                .get("createdAt")
                .and_then(ts_ms)
                .unwrap_or(0);
            let updated = state
                .get("updatedAt")
                .and_then(ts_ms)
                .unwrap_or(created);
            out.push(Scanned {
                tool: "kimi",
                sid: sid.clone(),
                raw_title,
                project_dir: cwd,
                created_at: created,
                last_active_at: updated.max(created),
                resume_command: Some(format!("kimi --session {sid}")),
                read_path: wire,
                move_paths: vec![dir],
            });
        }
    }
}

fn load_kimi_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut records: Vec<Value> = Vec::new();
    for line in text.lines() {
        records.push(serde_json::from_str::<Value>(line).unwrap_or(Value::Null));
    }
    let has_human = records.iter().any(|r| {
        matches!(
            r.get("type").and_then(Value::as_str),
            Some("agent.message.appended" | "human.agent.message.appended")
        )
    });
    let mut out = Vec::new();
    for record in &records {
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        let raw = if has_human
            && matches!(
                kind,
                "agent.message.appended" | "human.agent.message.appended"
            )
        {
            record.pointer("/message/message")
        } else if !has_human && kind == "context.append_message" {
            record.get("message")
        } else {
            None
        };
        let Some(raw) = raw else {
            continue;
        };
        let Some(role) = raw.get("role").and_then(Value::as_str) else {
            continue;
        };
        if role != "user" && role != "assistant" {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        if let Some(arr) = raw.get("content").and_then(Value::as_array) {
            for part in arr {
                match part.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                parts.push(t.to_string());
                            }
                        }
                    }
                    Some("toolCall") | Some("tool_call") => {
                        let name = part.get("name").and_then(Value::as_str).unwrap_or("tool");
                        parts.push(format!("[工具调用] {name}"));
                    }
                    _ => {}
                }
            }
        } else if let Some(t) = raw.get("content").and_then(Value::as_str) {
            parts.push(t.to_string());
        }
        let ts = record.get("time").and_then(ts_ms).unwrap_or(0);
        push_dialog(&mut out, role, &parts.join("\n\n"), ts);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// DeepSeek Harness（sessions/<project>/<sid>/session.vN.jsonl[.zstd]）
// ---------------------------------------------------------------------------

fn dsh_generation(name: &str) -> Option<u64> {
    // 早期/发行版布局直接叫 session.jsonl[.zstd]，沿用版本号 0。
    if name == "session.jsonl" || name == "session.jsonl.zstd" {
        return Some(0);
    }
    let rest = name.strip_prefix("session.v")?;
    let num = rest
        .strip_suffix(".jsonl.zstd")
        .or_else(|| rest.strip_suffix(".jsonl"))?;
    num.parse::<u64>().ok()
}

fn read_dsh_session(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取 DSH 会话失败：{e}"))?;
    if path.extension().and_then(|e| e.to_str()) == Some("zstd") {
        zstd_decode(&bytes)
    } else {
        Ok(bytes)
    }
}

fn dsh_parse_messages(data: &[u8]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for line in data.split_inclusive(|byte| *byte == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if record.pointer("/surfaceOp/op").and_then(Value::as_str) == Some("replace") {
            continue;
        }
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        let (raw, role) = match kind {
            "user/message" => (record.get("data").cloned().unwrap_or(Value::Null), "user"),
            "assistant/message" => (
                record
                    .pointer("/data/message")
                    .cloned()
                    .unwrap_or(Value::Null),
                "assistant",
            ),
            _ => continue,
        };
        if let Some(id) = raw.get("id").and_then(Value::as_str) {
            if !seen.insert(id.to_string()) {
                continue;
            }
        }
        if role == "user"
            && raw
                .pointer("/source/kind")
                .and_then(Value::as_str)
                .is_some_and(|k| k != "user")
        {
            continue;
        }
        let text = dialog_text_of(raw.get("content").unwrap_or(&Value::Null));
        let ts = record
            .get("time")
            .and_then(ts_ms)
            .unwrap_or(0);
        push_dialog(&mut out, role, &text, ts);
    }
    out
}

fn scan_dsh(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let root = env.dsh.join("sessions");
    let Ok(projects) = fs::read_dir(&root) else {
        return;
    };
    for project in projects.flatten() {
        let project_dir = project.path();
        if !project_dir.is_dir() {
            continue;
        }
        let Ok(sessions) = fs::read_dir(&project_dir) else {
            continue;
        };
        for session in sessions.flatten() {
            let sdir = session.path();
            if !sdir.is_dir() {
                continue;
            }
            let Ok(files) = fs::read_dir(&sdir) else {
                continue;
            };
            let mut best: Option<(u64, PathBuf)> = None;
            for file in files.flatten() {
                let path = file.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let Some(version) = dsh_generation(name) else {
                    continue;
                };
                if best.as_ref().is_none_or(|(v, _)| version > *v) {
                    best = Some((version, path));
                }
            }
            let Some((_, path)) = best else {
                continue;
            };
            let Ok(data) = read_dsh_session(&path) else {
                continue;
            };
            let Some(first_line) = data.split(|b| *b == b'\n').next() else {
                continue;
            };
            let Ok(header) = serde_json::from_slice::<Value>(first_line) else {
                continue;
            };
            if !matches!(header.get("type").and_then(Value::as_str), Some("session" | "header")) {
                continue;
            }
            if header.get("origin").and_then(Value::as_str) == Some("subagent")
                || header
                    .get("delegationDepth")
                    .and_then(Value::as_u64)
                    .is_some_and(|d| d > 0)
            {
                continue;
            }
            let Some(sid) = header.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            let messages = dsh_parse_messages(&data);
            let first_user = messages
                .iter()
                .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
                .and_then(|m| m.get("text").and_then(Value::as_str))
                .map(str::to_string);
            let cwd = header
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let raw_title = first_user
                .as_deref()
                .and_then(clean_user_title)
                .or_else(|| cwd.as_deref().and_then(path_basename))
                .unwrap_or_else(|| sid.to_string());
            let created = header
                .get("createdAt")
                .and_then(Value::as_i64)
                .map(normalize_ts)
                .unwrap_or(0);
            let last = messages
                .iter()
                .filter_map(|m| m.get("timestamp").and_then(Value::as_i64))
                .max()
                .unwrap_or(created);
            out.push(Scanned {
                tool: "dsh",
                sid: sid.to_string(),
                raw_title,
                project_dir: cwd,
                created_at: created,
                last_active_at: last.max(created),
                resume_command: None,
                read_path: path,
                move_paths: vec![sdir],
            });
        }
    }
}

fn load_dsh_messages(path: &Path) -> Result<Vec<Value>, String> {
    let data = read_dsh_session(path)?;
    Ok(dsh_parse_messages(&data))
}

// ---------------------------------------------------------------------------
// Antigravity（~/.gemini/antigravity*/brain/<sid>/.system_generated/logs/transcript_full.jsonl）
// ---------------------------------------------------------------------------

fn agy_user_request(content: &str) -> &str {
    if let Some((_, rest)) = content.split_once("<USER_REQUEST>") {
        if let Some((inner, _)) = rest.split_once("</USER_REQUEST>") {
            return inner.trim();
        }
    }
    content.trim()
}

fn agy_timestamp(value: &Value) -> i64 {
    value.get("created_at").and_then(ts_ms).unwrap_or(0)
}

fn scan_agy(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let mut seen: HashSet<String> = HashSet::new();
    for (idx, root) in env.agy_roots.iter().enumerate() {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(sid) = dir
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|id| {
                    !id.is_empty()
                        && id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-')
                })
                .map(str::to_string)
            else {
                continue;
            };
            let transcript = dir
                .join(".system_generated")
                .join("logs")
                .join("transcript_full.jsonl");
            if !transcript.is_file() || !seen.insert(sid.clone()) {
                continue;
            }
            let mut first_user: Option<String> = None;
            let mut created = 0i64;
            let mut last = 0i64;
            if let Ok(text) = read_text(&transcript) {
                for line in text.lines() {
                    let Ok(v) = serde_json::from_str::<Value>(line) else {
                        continue;
                    };
                    let ts = agy_timestamp(&v);
                    if ts > 0 {
                        if created == 0 {
                            created = ts;
                        }
                        last = last.max(ts);
                    }
                    if first_user.is_none()
                        && v.get("type").and_then(Value::as_str) == Some("USER_INPUT")
                    {
                        let content = v.get("content").and_then(Value::as_str).unwrap_or("");
                        let req = agy_user_request(content);
                        if !req.is_empty() && !is_ignored_user_text(&clean_user_text(req)) {
                            first_user = Some(req.to_string());
                        }
                    }
                }
            }
            let raw_title = first_user
                .as_deref()
                .and_then(clean_user_title)
                .unwrap_or_else(|| sid.clone());
            let resume = if idx == 0 {
                Some(format!("agy --conversation={sid}"))
            } else {
                None
            };
            out.push(Scanned {
                tool: "agy",
                sid,
                raw_title,
                project_dir: None,
                created_at: created,
                last_active_at: last.max(created),
                resume_command: resume,
                read_path: transcript.clone(),
                move_paths: vec![transcript],
            });
        }
    }
}

fn load_agy_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let ts = agy_timestamp(&v);
        match v.get("type").and_then(Value::as_str) {
            Some("USER_INPUT") => {
                let content = v.get("content").and_then(Value::as_str).unwrap_or("");
                push_dialog(&mut out, "user", agy_user_request(content), ts);
            }
            // 只有 PLANNER_RESPONSE 是模型回复；其他 MODEL 步骤（读文件、搜索、跑命令等）
            // 属于工具执行过程，不混进对话正文。真实数据里部分回复只有 thinking 没有
            // content，因此 content 为空时回退到 thinking，并把工具调用折成一行标记。
            Some("PLANNER_RESPONSE") => {
                let mut parts: Vec<String> = Vec::new();
                let text = v
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        v.get("thinking")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    });
                if let Some(t) = text {
                    parts.push(t.to_string());
                }
                if let Some(calls) = v.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                        parts.push(format!("[工具调用] {name}"));
                    }
                }
                push_dialog(&mut out, "assistant", &parts.join("\n\n"), ts);
            }
            _ => {}
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Grok Build（<session>/summary.json + chat_history.jsonl）
// ---------------------------------------------------------------------------

fn scan_grok(env: &AgentEnv, out: &mut Vec<Scanned>) {
    for root in [env.grok.join("sessions"), env.grok.join("archived_sessions")] {
        let mut summaries = Vec::new();
        collect_files_named(&root, "summary.json", 4, &mut summaries);
        for path in summaries {
            let Some(v) = read_json_file(&path) else {
                continue;
            };
            let Some(sid) = v
                .pointer("/info/id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let cwd = v
                .pointer("/info/cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let title = v
                .get("generated_title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    v.get("session_summary")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .map(str::to_string);
            let raw_title = title
                .or_else(|| cwd.as_deref().and_then(path_basename))
                .unwrap_or_else(|| sid.to_string());
            let created = v.get("created_at").and_then(ts_ms).unwrap_or(0);
            let updated = v
                .get("last_active_at")
                .and_then(ts_ms)
                .or_else(|| v.get("updated_at").and_then(ts_ms))
                .unwrap_or(created);
            let dir = path.parent().unwrap_or(&root).to_path_buf();
            let chat = dir.join("chat_history.jsonl");
            out.push(Scanned {
                tool: "grokbuild",
                sid: sid.to_string(),
                raw_title,
                project_dir: cwd,
                created_at: created,
                last_active_at: updated.max(created),
                resume_command: Some(format!("grok --resume {sid}")),
                read_path: chat,
                move_paths: vec![dir],
            });
        }
    }
}

fn load_grok_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let role = match v.get("type").and_then(Value::as_str) {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let ts = v
            .get("timestamp")
            .or_else(|| v.get("ts"))
            .and_then(ts_ms)
            .unwrap_or(0);
        let text = dialog_text_of(v.get("content").unwrap_or(&Value::Null));
        push_dialog(&mut out, role, &text, ts);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// ZCode（~/.zcode/cli/db/db.sqlite）
// ---------------------------------------------------------------------------

fn scan_zcode(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let db = env.zcode.join("cli").join("db").join("db.sqlite");
    if !db.is_file() {
        return;
    }
    let Ok(conn) = open_sqlite_ro(&db) else {
        return;
    };
    if !sqlite_has_table(&conn, "session") {
        return;
    }
    let rows = query_json_rows(
        &conn,
        "SELECT id, title, directory, time_created, time_updated, parent_id FROM session \
         WHERE time_deleted IS NULL \
         AND ((parent_id IS NULL AND task_type = 'interactive') \
              OR task_type IN ('fork', 'workflow_parent')) \
         ORDER BY time_updated DESC",
        (),
    );
    for row in rows {
        let Some(sid) = row.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let dir = row
            .get("directory")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let title = row
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let raw_title = title
            .or_else(|| dir.as_deref().and_then(path_basename))
            .unwrap_or_else(|| sid.to_string());
        let created = row
            .get("time_created")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(0);
        let updated = row
            .get("time_updated")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(created);
        out.push(Scanned {
            tool: "zcode",
            sid: sid.to_string(),
            raw_title,
            project_dir: dir,
            created_at: created,
            last_active_at: updated.max(created),
            resume_command: None,
            read_path: db.clone(),
            move_paths: Vec::new(),
        });
    }
}

fn load_zcode_messages(sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    let conn = open_sqlite_ro(path)?;
    if !sqlite_has_table(&conn, "message") {
        return Ok(Vec::new());
    }
    let rows = query_json_rows(
        &conn,
        "SELECT id, sequence, data FROM message WHERE session_id = ?1 \
         AND json_valid(data) AND json_extract(data, '$.role') IN ('user', 'assistant') \
         ORDER BY sequence",
        rusqlite::params![sid],
    );
    let has_parts = sqlite_has_table(&conn, "part");
    let mut out = Vec::new();
    for row in rows {
        let Some(message_id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        let data = row.get("data").and_then(Value::as_str).unwrap_or("");
        let Ok(info) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        let role = info.get("role").and_then(Value::as_str).unwrap_or("user").to_string();
        let ts = info
            .pointer("/time/created")
            .and_then(Value::as_i64)
            .map(normalize_ts)
            .unwrap_or(0);
        let parts = if has_parts {
            query_json_rows(
                &conn,
                "SELECT data FROM part WHERE message_id = ?1 AND session_id = ?2 ORDER BY sequence",
                rusqlite::params![message_id, sid],
            )
            .into_iter()
            .filter_map(|p| {
                p.get("data")
                    .and_then(Value::as_str)
                    .and_then(|d| serde_json::from_str::<Value>(d).ok())
            })
            .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let text = opencode_parts_text(&parts);
        push_dialog(&mut out, &role, &text, ts);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// SQLite 型来源的彻底删除（尽力删除库内记录；调用方已先备份并会保留隐藏标记）
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 平台适配器表：每个会话工具的「差异」集中声明在这一处
// ---------------------------------------------------------------------------
//
// 引擎层（scan_all / transcript_with_env / delete_with_env / restore / list）只按
// id 查表取适配器，不再散落 `match tool { ... }`。新增一个工具 = 加一行 + 一个 scan fn，
// 引擎代码零改动。

/// 一个会话工具的适配能力。
struct AgentAdapter {
    /// 工具 id（与会话来源一致）。
    id: &'static str,
    /// 扫描该工具的全部会话。
    scan: fn(&AgentEnv, &mut Vec<Scanned>),
    /// 读取单条会话正文（全量有效消息）。
    load: fn(&str, &Path) -> Result<Vec<Value>, String>,
    /// 清理 SQLite 型来源在第三方库内的记录（文件型工具为空实现）。
    delete_native: fn(&str, &Path) -> Result<(), String>,
}

// ---- 扫描包装（统一成 fn(&AgentEnv, &mut Vec<Scanned>)）----
fn scan_claude_code(env: &AgentEnv, out: &mut Vec<Scanned>) {
    scan_claude_projects(&env.claude.join("projects"), "claude-code", "claude", out);
}
fn scan_qoder(env: &AgentEnv, out: &mut Vec<Scanned>) {
    scan_claude_projects(&env.qoder.join("projects"), "qoder-cli", "qodercli", out);
    scan_claude_projects(&env.qoder_cn.join("projects"), "qoder-cli", "qoderclicn", out);
}
fn scan_pi_default(env: &AgentEnv, out: &mut Vec<Scanned>) {
    scan_pi_dir(&env.pi.join("sessions"), "pi", false, out);
}
fn scan_omp_default(env: &AgentEnv, out: &mut Vec<Scanned>) {
    scan_pi_dir(&env.omp.join("sessions"), "omp", true, out);
}

// ---- 正文读取包装（统一成 fn(&str, &Path)）----
fn load_claude(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_claude_messages(p) }
fn load_codex_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_codex_messages(p) }
fn load_gemini_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_gemini_messages(p) }
fn load_copilot_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_copilot_messages(p) }
fn load_pi_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_pi_messages(p, false) }
fn load_omp_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_pi_messages(p, true) }
fn load_kimi_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_kimi_messages(p) }
fn load_dsh_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_dsh_messages(p) }
fn load_agy_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_agy_messages(p) }
fn load_grok_ad(_: &str, p: &Path) -> Result<Vec<Value>, String> { load_grok_messages(p) }
fn load_opencode_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { load_opencode_messages(sid, p) }
fn load_openclaw_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { load_openclaw_messages(sid, p) }
fn load_hermes_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { load_hermes_messages(sid, p) }
fn load_mcode_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { load_mcode_messages(sid, p) }
fn load_zcode_ad(sid: &str, p: &Path) -> Result<Vec<Value>, String> { load_zcode_messages(sid, p) }

// ---- 库内记录删除（SQLite 型来源）----
/// 对 `specs` 里每条 (SQL, table) 执行 `DELETE ... WHERE <col> = ?1`（sid），表不存在则跳过。
fn delete_rows_where_session(path: &Path, sid: &str, specs: &[(&str, &str)]) -> Result<(), String> {
    if !path.is_file() {
        return Ok(());
    }
    let conn = Connection::open(path).map_err(|e| format!("打开数据库失败：{e}"))?;
    for (sql, table) in specs {
        if sqlite_has_table(&conn, table) {
            let _ = conn.execute(sql, [sid]);
        }
    }
    Ok(())
}

fn del_none(_sid: &str, _path: &Path) -> Result<(), String> { Ok(()) }
fn del_zcode(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(path, sid, &[
        ("DELETE FROM part WHERE session_id = ?1", "part"),
        ("DELETE FROM message WHERE session_id = ?1", "message"),
        ("DELETE FROM session WHERE id = ?1", "session"),
    ])
}
fn del_mcode(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(path, sid, &[
        ("DELETE FROM local_runtime_message_rows WHERE session_id = ?1", "local_runtime_message_rows"),
        ("DELETE FROM local_runtime_messages WHERE session_id = ?1", "local_runtime_messages"),
        ("DELETE FROM local_runtime_message_row_migrations WHERE session_id = ?1", "local_runtime_message_row_migrations"),
        ("DELETE FROM local_runtime_sessions WHERE session_id = ?1", "local_runtime_sessions"),
    ])
}
fn del_opencode(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(path, sid, &[
        ("DELETE FROM part WHERE session_id = ?1", "part"),
        ("DELETE FROM message WHERE session_id = ?1", "message"),
        ("DELETE FROM session WHERE id = ?1", "session"),
        ("DELETE FROM session_part WHERE session_id = ?1", "session_part"),
        ("DELETE FROM session_message WHERE session_id = ?1", "session_message"),
        ("DELETE FROM session_v2 WHERE id = ?1", "session_v2"),
    ])
}
fn del_openclaw(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(path, sid, &[
        ("DELETE FROM transcript_events WHERE session_id = ?1", "transcript_events"),
        ("DELETE FROM session_windows WHERE session_id = ?1", "session_windows"),
    ])
}
fn del_hermes(sid: &str, path: &Path) -> Result<(), String> {
    delete_rows_where_session(path, sid, &[
        ("DELETE FROM messages WHERE session_id = ?1", "messages"),
        ("DELETE FROM sessions WHERE id = ?1", "sessions"),
    ])
}

/// 16 个工具的适配器表——新增工具只需在此加一行。
static ADAPTERS: &[AgentAdapter] = &[
    AgentAdapter { id: "claude-code", scan: scan_claude_code, load: load_claude, delete_native: del_none },
    AgentAdapter { id: "codex", scan: scan_codex, load: load_codex_ad, delete_native: del_none },
    AgentAdapter { id: "gemini-cli", scan: scan_gemini, load: load_gemini_ad, delete_native: del_none },
    AgentAdapter { id: "copilot-cli", scan: scan_copilot, load: load_copilot_ad, delete_native: del_none },
    AgentAdapter { id: "qoder-cli", scan: scan_qoder, load: load_claude, delete_native: del_none },
    AgentAdapter { id: "opencode", scan: scan_opencode, load: load_opencode_ad, delete_native: del_opencode },
    AgentAdapter { id: "openclaw", scan: scan_openclaw, load: load_openclaw_ad, delete_native: del_openclaw },
    AgentAdapter { id: "hermes", scan: scan_hermes, load: load_hermes_ad, delete_native: del_hermes },
    AgentAdapter { id: "pi", scan: scan_pi_default, load: load_pi_ad, delete_native: del_none },
    AgentAdapter { id: "omp", scan: scan_omp_default, load: load_omp_ad, delete_native: del_none },
    AgentAdapter { id: "mcode", scan: scan_mcode, load: load_mcode_ad, delete_native: del_mcode },
    AgentAdapter { id: "kimi", scan: scan_kimi, load: load_kimi_ad, delete_native: del_none },
    AgentAdapter { id: "dsh", scan: scan_dsh, load: load_dsh_ad, delete_native: del_none },
    AgentAdapter { id: "agy", scan: scan_agy, load: load_agy_ad, delete_native: del_none },
    AgentAdapter { id: "grokbuild", scan: scan_grok, load: load_grok_ad, delete_native: del_none },
    AgentAdapter { id: "zcode", scan: scan_zcode, load: load_zcode_ad, delete_native: del_zcode },
];

fn adapter_for(tool: &str) -> Option<&'static AgentAdapter> {
    ADAPTERS.iter().find(|a| a.id == tool)
}

fn delete_native_rows(tool: &str, sid: &str, path: &Path) -> Result<(), String> {
    match adapter_for(tool) {
        Some(a) => (a.delete_native)(sid, path),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// 全量扫描与列表
// ---------------------------------------------------------------------------

fn scan_tool(env: &AgentEnv, tool: &str) -> Vec<Scanned> {
    let mut out = Vec::new();
    if let Some(a) = adapter_for(tool) {
        (a.scan)(env, &mut out);
    }
    out
}

fn scan_all(env: &AgentEnv) -> Vec<Scanned> {
    let mut out = Vec::new();
    for tool in TOOLS {
        out.extend(scan_tool(env, tool.id));
    }
    out
}

fn build_item(s: &Scanned, entry: Option<&Entry>) -> Value {
    let custom = entry
        .and_then(|e| e.custom_title.clone())
        .filter(|t| !t.trim().is_empty());
    let pinned = entry.map(|e| e.pinned).unwrap_or(false);
    let title = custom.clone().unwrap_or_else(|| s.raw_title.clone());
    json!({
        "id": key_of(s.tool, &s.sid),
        "tool": s.tool,
        "toolName": tool_name(s.tool).unwrap_or(s.tool),
        "sid": s.sid,
        "title": title,
        "rawTitle": s.raw_title,
        "customTitle": custom,
        "projectDir": s.project_dir,
        "projectName": s.project_dir.as_deref().and_then(path_basename),
        "createdAt": s.created_at,
        "lastActiveAt": s.last_active_at,
        "pinned": pinned,
        "pinnedAt": entry.and_then(|e| e.pinned_at),
        "deletedAt": entry.and_then(|e| e.deleted_at),
        "resumeCommand": s.resume_command,
        "sourcePath": s.read_path.to_string_lossy(),
    })
}

fn build_trash_item(key: &str, entry: &Entry, meta: &TrashedMeta) -> Value {
    let custom = entry.custom_title.clone().filter(|t| !t.trim().is_empty());
    let title = custom.clone().unwrap_or_else(|| meta.raw_title.clone());
    json!({
        "id": key,
        "tool": meta.tool,
        "toolName": tool_name(&meta.tool).unwrap_or(meta.tool.as_str()),
        "sid": meta.sid,
        "title": title,
        "rawTitle": meta.raw_title,
        "customTitle": custom,
        "projectDir": meta.project_dir,
        "projectName": meta.project_dir.as_deref().and_then(path_basename),
        "createdAt": meta.created_at,
        "lastActiveAt": meta.last_active_at,
        "pinned": entry.pinned,
        "pinnedAt": entry.pinned_at,
        "deletedAt": entry.deleted_at,
        "resumeCommand": meta.resume_command,
        "sourcePath": entry
            .trash
            .as_ref()
            .and_then(|t| t.items.first())
            .map(|i| i.original.clone())
            .unwrap_or_default(),
    })
}

fn sort_items(items: &mut [Value]) {
    items.sort_by(|a, b| {
        let a_deleted = a["deletedAt"].as_i64();
        let b_deleted = b["deletedAt"].as_i64();
        match (a_deleted, b_deleted) {
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            _ => {}
        }
        let a_pinned = a["pinned"].as_bool().unwrap_or(false);
        let b_pinned = b["pinned"].as_bool().unwrap_or(false);
        match (a_pinned, b_pinned) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        if a_deleted.is_some() {
            return b_deleted.cmp(&a_deleted);
        }
        let a_ts = a["pinnedAt"]
            .as_i64()
            .filter(|_| a_pinned)
            .unwrap_or_else(|| a["lastActiveAt"].as_i64().unwrap_or(0));
        let b_ts = b["pinnedAt"]
            .as_i64()
            .filter(|_| b_pinned)
            .unwrap_or_else(|| b["lastActiveAt"].as_i64().unwrap_or(0));
        b_ts.cmp(&a_ts)
    });
}

/// 列出所有已纳管工具的会话资产（正常 + 回收站，按置顶与最近活跃排序）。
pub fn list() -> Value {
    list_with_env(&AgentEnv::real())
}

/// 列出某个工具的会话（对应前端某个应用页下的「会话管理」）。
///
/// 只扫描该工具自己的数据目录，回收站条目也仅保留该工具的记录。
pub fn list_for(tool: Option<&str>) -> Result<Value, String> {
    list_for_dirs(tool, None)
}

/// 单工具会话列表，可选按工作目录（归一化后精确匹配）过滤；`dirs` 为空时与 [`list_for`] 等价。
/// `total` 保持未过滤总数，用于前端区分「没有数据」与「有数据但没有匹配」。
pub fn list_for_dirs(tool: Option<&str>, dirs: Option<&[String]>) -> Result<Value, String> {
    match tool {
        None => {
            let mut payload = list();
            if let Some(ds) = dirs.filter(|d| !d.is_empty()) {
                filter_sessions_by_dirs(&mut payload, ds);
            }
            Ok(payload)
        }
        Some(t) if tool_name(t).is_some() => {
            let mut payload = list_scoped_with_env(&AgentEnv::real(), Some(t));
            if let Some(ds) = dirs.filter(|d| !d.is_empty()) {
                filter_sessions_by_dirs(&mut payload, ds);
            }
            Ok(payload)
        }
        Some(t) => Err(format!("不支持的会话来源：{t}")),
    }
}

fn filter_sessions_by_dirs(payload: &mut Value, dirs: &[String]) {
    let keys: HashSet<String> = dirs
        .iter()
        .map(|d| crate::tool_spaces::norm_dir(d))
        .filter(|d| !d.is_empty())
        .collect();
    if keys.is_empty() {
        return;
    }
    if let Some(arr) = payload.get_mut("sessions").and_then(Value::as_array_mut) {
        arr.retain(|s| {
            s.get("projectDir")
                .and_then(Value::as_str)
                .is_some_and(|d| keys.contains(&crate::tool_spaces::norm_dir(d)))
        });
    }
}

fn list_with_env(env: &AgentEnv) -> Value {
    list_scoped_with_env(env, None)
}

pub(crate) fn list_scoped_with_env(env: &AgentEnv, tool_filter: Option<&str>) -> Value {
    let state = load_state(&env.state_path);
    let scanned = match tool_filter {
        Some(tool) => scan_tool(env, tool),
        None => scan_all(env),
    };
    let mut items: Vec<Value> = Vec::new();

    for s in &scanned {
        let key = key_of(s.tool, &s.sid);
        let entry = state.sessions.get(&key);
        if entry.map(|e| e.hidden || e.is_deleted()).unwrap_or(false) {
            // 已进回收站（文件理论上已移走）或已彻底删除，以 state 记录为准。
            continue;
        }
        items.push(build_item(s, entry));
    }
    for (key, entry) in &state.sessions {
        if !entry.is_deleted() || entry.hidden {
            continue;
        }
        let Some(meta) = entry.meta.as_ref() else {
            continue;
        };
        if tool_filter.is_some_and(|tool| meta.tool != tool) {
            continue;
        }
        items.push(build_trash_item(key, entry, meta));
    }
    sort_items(&mut items);

    let tools: Vec<Value> = TOOLS
        .iter()
        .filter(|t| tool_filter.is_none_or(|tool| t.id == tool))
        .map(|t| {
            let active = items
                .iter()
                .filter(|s| s["tool"] == t.id && s["deletedAt"].is_null())
                .count();
            let trashed = items
                .iter()
                .filter(|s| s["tool"] == t.id && !s["deletedAt"].is_null())
                .count();
            json!({ "id": t.id, "name": t.name, "count": active, "trashCount": trashed })
        })
        .collect();

    let total = items.len();
    json!({ "tools": tools, "sessions": items, "total": total })
}

// ---------------------------------------------------------------------------
// 修改：重命名 / 置顶
// ---------------------------------------------------------------------------

/// 修改会话资产（`title` 留空或 null 恢复默认标题，`pin` 置顶 / 取消置顶）。
pub fn update(tool: &str, sid: &str, patch: &Value) -> Result<Value, String> {
    update_with_env(&AgentEnv::real(), tool, sid, patch)
}

pub(crate) fn update_with_env(env: &AgentEnv, tool: &str, sid: &str, patch: &Value) -> Result<Value, String> {
    if tool_name(tool).is_none() {
        return Err("不支持的会话来源".to_string());
    }
    if sid.trim().is_empty() {
        return Err("会话 ID 不能为空".to_string());
    }
    let key = key_of(tool, sid);
    let mut state = load_state(&env.state_path);
    let mut entry = state.sessions.get(&key).cloned().unwrap_or_default();
    let now = now_ms();

    if let Some(obj) = patch.as_object() {
        if let Some(title) = obj.get("title") {
            match title.as_str() {
                Some(t) if !t.trim().is_empty() => {
                    let trimmed: String = t.trim().chars().take(120).collect();
                    entry.custom_title = Some(trimmed);
                }
                Some(_) | None => entry.custom_title = None,
            }
        }
        if let Some(pin) = obj.get("pin").and_then(Value::as_bool) {
            if pin {
                if !entry.pinned {
                    entry.pinned = true;
                    entry.pinned_at = Some(now);
                }
            } else {
                entry.pinned = false;
                entry.pinned_at = None;
            }
        }
        // 跨平台迁移等场景可附带原置顶时间，保留来源会话的置顶先后顺序（仅已置顶时生效）。
        if entry.pinned {
            if let Some(ts) = obj.get("pinnedAt").and_then(Value::as_i64) {
                if ts > 0 {
                    entry.pinned_at = Some(ts);
                }
            }
        }
    }

    let result = json!({
        "ok": true,
        "id": key,
        "customTitle": entry.custom_title,
        "pinned": entry.pinned,
        "pinnedAt": entry.pinned_at,
    });
    if entry.is_blank() {
        state.sessions.remove(&key);
    } else {
        state.sessions.insert(key, entry);
    }
    save_state(&env.state_path, &state)?;
    Ok(result)
}

// ---------------------------------------------------------------------------
// 重命名写回：把自定义标题写回工具原始会话存储（无标题字段的工具退回本地覆盖层）
// ---------------------------------------------------------------------------

/// 该工具的原始会话存储是否有可写的标题字段：
/// - `native`：有标题字段（SQLite `title` 列 / JSON `title` / JSONL `custom-title` / `session_info` 等），
///   重命名会写回工具自己的存储；
/// - `overlay`：没有标题字段（标题由首条提问或目录名派生），只能保存在 Nexum 本地覆盖层。
pub fn title_write_mode(tool: &str) -> &'static str {
    match tool {
        "claude-code" | "qoder-cli" | "codex" | "copilot-cli" | "opencode" | "openclaw"
        | "hermes" | "pi" | "omp" | "mcode" | "kimi" | "grokbuild" | "zcode" => "native",
        _ => "overlay",
    }
}

/// 在 JSONL 文件末尾追加一条记录（保留既有内容；缺少结尾换行时补一个）。
fn append_jsonl_value(path: &Path, value: &Value) -> Result<(), String> {
    let mut text = fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let line = serde_json::to_string(value).map_err(|e| format!("序列化会话记录失败：{e}"))?;
    text.push_str(&line);
    text.push('\n');
    durable_write_str(path, &text).map_err(|e| format!("写入 {} 失败：{e}", path.display()))
}

/// 逐行过滤 JSONL：闭包返回 true 的行被移除，其余行原样保留。
fn remove_jsonl_lines<F>(path: &Path, mut f: F) -> Result<usize, String>
where
    F: FnMut(&serde_json::Map<String, Value>) -> bool,
{
    let text = read_text(path)?;
    let mut out = String::with_capacity(text.len());
    let mut removed = 0usize;
    for seg in text.split_inclusive('\n') {
        let line = seg.strip_suffix('\n').unwrap_or(seg);
        let clean = line.strip_suffix('\r').unwrap_or(line);
        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(clean) {
            if f(&obj) {
                removed += 1;
                continue;
            }
        }
        out.push_str(seg);
    }
    if removed > 0 {
        durable_write_str(path, &out).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    }
    Ok(removed)
}

/// Claude Code / Qoder CLI：JSONL 的 `custom-title` 记录（追加新记录；清除时移除既有记录）。
fn apply_claude_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    match title {
        Some(t) => {
            append_jsonl_value(
                &s.read_path,
                &json!({ "type": "custom-title", "customTitle": t, "sessionId": s.sid }),
            )?;
            Ok(vec!["已追加 custom-title 记录到会话文件".to_string()])
        }
        None => {
            let n = remove_jsonl_lines(&s.read_path, |obj| {
                obj.get("type").and_then(Value::as_str) == Some("custom-title")
            })?;
            if n == 0 {
                Ok(vec!["会话文件里没有自定义标题记录，保持默认标题".to_string()])
            } else {
                Ok(vec![format!("已移除 {n} 条 custom-title 记录")])
            }
        }
    }
}

/// Pi / Oh My Pi：JSONL 的 `session_info` 记录（Oh My Pi 旧格式的 `title` 记录一并清理）。
fn apply_pi_title(s: &Scanned, omp: bool, title: Option<&str>) -> Result<Vec<String>, String> {
    match title {
        Some(t) => {
            append_jsonl_value(&s.read_path, &json!({ "type": "session_info", "name": t }))?;
            Ok(vec!["已追加 session_info 记录到会话文件".to_string()])
        }
        None => {
            let n = remove_jsonl_lines(&s.read_path, |obj| {
                let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
                kind == "session_info" || (omp && kind == "title")
            })?;
            if n == 0 {
                Ok(vec!["会话文件里没有自定义标题记录，保持默认标题".to_string()])
            } else {
                Ok(vec![format!("已移除 {n} 条标题记录")])
            }
        }
    }
}

/// Codex：`~/.codex/session_index.jsonl` 里的 `thread_name`（没有记录时追加一行）。
fn apply_codex_title(env: &AgentEnv, s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let index = env.codex.join("session_index.jsonl");
    let text = fs::read_to_string(&index).unwrap_or_default();
    let mut out = String::with_capacity(text.len() + 128);
    let mut updated = 0usize;
    for seg in text.split_inclusive('\n') {
        let line = seg.strip_suffix('\n').unwrap_or(seg);
        let clean = line.strip_suffix('\r').unwrap_or(line);
        let parsed = serde_json::from_str::<Value>(clean).ok();
        if let Some(Value::Object(mut obj)) = parsed {
            if obj.get("id").and_then(Value::as_str) == Some(s.sid.as_str()) {
                let dirty = match title {
                    Some(t) => {
                        obj.insert("thread_name".to_string(), Value::String(t.to_string()));
                        true
                    }
                    None => obj.remove("thread_name").is_some(),
                };
                if dirty {
                    let dumped = serde_json::to_string(&Value::Object(obj))
                        .map_err(|e| format!("序列化 Codex 会话索引失败：{e}"))?;
                    out.push_str(&dumped);
                    if seg.ends_with('\n') {
                        out.push('\n');
                    }
                    updated += 1;
                    continue;
                }
            }
        }
        out.push_str(seg);
    }
    if updated == 0 {
        let Some(t) = title else {
            return Ok(vec!["session_index.jsonl 里没有该会话的标题记录，保持默认标题".to_string()]);
        };
        if let Some(dir) = index.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("创建 Codex 配置目录失败：{e}"))?;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        let record = json!({ "id": s.sid, "thread_name": t });
        out.push_str(&serde_json::to_string(&record).map_err(|e| e.to_string())?);
        out.push('\n');
        durable_write_str(&index, &out).map_err(|e| format!("写入 session_index.jsonl 失败：{e}"))?;
        return Ok(vec!["已追加 session_index.jsonl 的标题记录".to_string()]);
    }
    durable_write_str(&index, &out).map_err(|e| format!("写入 session_index.jsonl 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => format!("已更新 session_index.jsonl 的 {updated} 条标题记录"),
        None => format!("已清除 session_index.jsonl 的 {updated} 条标题记录"),
    }])
}

/// Codex：`~/.codex/session_index.jsonl` 中移除某个会话的索引行（软删 / 彻底删除 / 迁移回滚时同步清理）。
pub(crate) fn remove_codex_title_index(index: &Path, sid: &str) -> Result<usize, String> {
    remove_jsonl_lines(index, |obj| obj.get("id").and_then(Value::as_str) == Some(sid))
}

/// Codex：回收站恢复时把标题记录补回 `session_index.jsonl`（已有则不重复追加）。
fn append_codex_title_index(index: &Path, sid: &str, title: &str) -> Result<(), String> {
    let text = fs::read_to_string(index).unwrap_or_default();
    let exists = text.lines().any(|line| {
        serde_json::from_str::<Value>(line.trim())
            .ok()
            .and_then(|v| v.get("id").and_then(Value::as_str).map(str::to_string))
            == Some(sid.to_string())
    });
    if exists {
        return Ok(());
    }
    if let Some(parent) = index.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 Codex 配置目录失败：{e}"))?;
    }
    let mut out = text;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(
        &serde_json::to_string(&json!({ "id": sid, "thread_name": title }))
            .map_err(|e| format!("序列化 Codex 会话索引失败：{e}"))?,
    );
    out.push('\n');
    durable_write_str(index, &out).map_err(|e| format!("写入 session_index.jsonl 失败：{e}"))
}

/// 备份并清理 Codex 的 session_index.jsonl 标题记录（备份受全局备份开关控制）。
fn cleanup_codex_title_index(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    dir: &Path,
    backups: &mut Vec<String>,
) -> Result<(), String> {
    if tool != "codex" {
        return Ok(());
    }
    let index = env.codex.join("session_index.jsonl");
    if !index.exists() {
        return Ok(());
    }
    match backup_paths(dir, tool, sid, std::slice::from_ref(&index)) {
        Ok(b) => {
            if let Some(b) = b {
                backups.push(b);
            }
        }
        Err(e) => return Err(format!("备份 Codex 会话索引失败：{e}")),
    }
    remove_codex_title_index(&index, sid)
        .map(|_| ())
        .map_err(|e| format!("清理 Codex 会话索引失败：{e}"))
}

/// GitHub Copilot CLI：会话目录内 `workspace.yaml` 的 `name:` 行。
fn apply_copilot_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let dir = s
        .move_paths
        .first()
        .cloned()
        .or_else(|| s.read_path.parent().map(Path::to_path_buf))
        .ok_or_else(|| "无法定位 Copilot CLI 会话目录".to_string())?;
    let ws = dir.join("workspace.yaml");
    if !ws.is_file() {
        return match title {
            Some(_) => Err("未找到 Copilot CLI 的 workspace.yaml，无法写回标题".to_string()),
            None => Ok(vec!["未找到 workspace.yaml，保持默认标题".to_string()]),
        };
    }
    let text = read_text(&ws)?;
    let mut lines: Vec<String> = Vec::new();
    let mut found = false;
    for line in text.lines() {
        if line.trim_start().starts_with("name:") {
            found = true;
            if let Some(t) = title {
                lines.push(format!("name: {t}"));
            }
        } else {
            lines.push(line.to_string());
        }
    }
    if title.is_none() && !found {
        return Ok(vec!["workspace.yaml 里没有自定义标题，保持默认标题".to_string()]);
    }
    if let Some(t) = title {
        if !found {
            lines.push(format!("name: {t}"));
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    durable_write_str(&ws, &out).map_err(|e| format!("写入 workspace.yaml 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => "已更新 workspace.yaml 的 name".to_string(),
        None => "已移除 workspace.yaml 的 name".to_string(),
    }])
}

/// OpenCode：SQLite 的 `session.title` / `session_v2.title`，或旧版 JSON 的 `title`。
fn apply_opencode_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let value = title.unwrap_or("");
    if s.move_paths.is_empty() {
        let mut notes = Vec::new();
        for table in ["session", "session_v2"] {
            if sqlite_set_column(&s.read_path, table, "title", "id", &s.sid, value)? {
                notes.push(format!("已更新数据库 {table}.title"));
            }
        }
        if notes.is_empty() {
            return match title {
                Some(_) => Err(
                    "未能更新 OpenCode 的 session.title / session_v2.title（表或列不存在，或未找到该会话记录）"
                        .to_string(),
                ),
                None => Ok(vec!["没有找到 OpenCode 原生标题记录，保持默认标题".to_string()]),
            };
        }
        return Ok(notes);
    }
    let file = s
        .move_paths
        .iter()
        .find(|p| p.is_file())
        .ok_or_else(|| "未找到 OpenCode 会话 JSON 文件".to_string())?;
    let mut v = read_json_file(file).ok_or_else(|| "读取会话 JSON 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("OpenCode 会话 JSON 不是对象".to_string());
    };
    let changed = match title {
        Some(t) => {
            let old = obj
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            obj.insert("title".to_string(), Value::String(t.to_string()));
            old != t
        }
        None => obj
            .remove("title")
            .is_some_and(|old| old.as_str().is_some_and(|s| !s.trim().is_empty())),
    };
    if !changed {
        return Ok(vec!["OpenCode 会话 JSON 的标题已是目标值".to_string()]);
    }
    durable_write_str(file, &serde_json::to_string(&v).map_err(|e| e.to_string())?)
        .map_err(|e| format!("写入会话 JSON 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => "已更新会话 JSON 的 title".to_string(),
        None => "已清除会话 JSON 的 title".to_string(),
    }])
}

/// OpenClaw：SQLite 的 `session_nodes.label` / `session_windows.display_name`；
/// 旧版 JSONL 没有标题字段，返回 `None` 由调用方退回本地覆盖层。
fn apply_openclaw_title(s: &Scanned, title: Option<&str>) -> Result<Option<Vec<String>>, String> {
    if !s.move_paths.is_empty() {
        return Ok(None);
    }
    let value = title.unwrap_or("");
    let mut notes = Vec::new();
    for (table, col, id_col) in [
        ("session_nodes", "label", "current_session_id"),
        ("session_windows", "display_name", "session_id"),
    ] {
        if sqlite_set_column(&s.read_path, table, col, id_col, &s.sid, value)? {
            notes.push(format!("已更新数据库 {table}.{col}"));
        }
    }
    if notes.is_empty() {
        if title.is_some() {
            return Err(
                "未能更新 OpenClaw 的 session_nodes.label / session_windows.display_name（表或列不存在，或未找到该会话记录）"
                    .to_string(),
            );
        }
        return Ok(Some(vec!["没有找到 OpenClaw 原生标题记录，保持默认标题".to_string()]));
    }
    Ok(Some(notes))
}

/// Hermes：SQLite `sessions.title`，或旧版 JSONL 的 `session` / `init` 头记录 `title`。
fn apply_hermes_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    if s.move_paths.is_empty() {
        let ok = sqlite_set_column(
            &s.read_path,
            "sessions",
            "title",
            "id",
            &s.sid,
            title.unwrap_or(""),
        )?;
        if !ok {
            return match title {
                Some(_) => Err(
                    "未能更新 Hermes 的 sessions.title（列不存在或未找到该会话记录）".to_string(),
                ),
                None => Ok(vec!["没有找到 Hermes 原生标题记录，保持默认标题".to_string()]),
            };
        }
        return Ok(vec![match title {
            Some(_) => "已更新数据库 sessions.title".to_string(),
            None => "已清除数据库 sessions.title".to_string(),
        }]);
    }
    let n = rewrite_jsonl_lines(&s.read_path, |obj| {
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "session" && kind != "init" {
            return false;
        }
        let id_ok = match obj
            .get("id")
            .or_else(|| obj.get("sessionId"))
            .and_then(Value::as_str)
        {
            Some(id) => id == s.sid,
            None => true,
        };
        if !id_ok {
            return false;
        }
        match title {
            Some(t) => {
                obj.insert("title".to_string(), Value::String(t.to_string()));
                true
            }
            None => obj.remove("title").is_some(),
        }
    })?;
    if n == 0 {
        return match title {
            Some(_) => Err("未找到可写回标题的 Hermes session / init 记录".to_string()),
            None => Ok(vec!["会话文件里没有自定义标题记录，保持默认标题".to_string()]),
        };
    }
    Ok(vec![format!("已改写 {n} 条 Hermes session 记录的 title")])
}

/// MiniMax Code：SQLite `local_runtime_sessions.title`。
fn apply_mcode_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let ok = sqlite_set_column(
        &s.read_path,
        "local_runtime_sessions",
        "title",
        "session_id",
        &s.sid,
        title.unwrap_or(""),
    )?;
    if !ok {
        return match title {
            Some(_) => Err(
                "未能更新 MiniMax Code 的 local_runtime_sessions.title（列不存在或未找到该会话记录）"
                    .to_string(),
            ),
            None => Ok(vec!["没有找到 MiniMax Code 原生标题记录，保持默认标题".to_string()]),
        };
    }
    Ok(vec![match title {
        Some(_) => "已更新 local_runtime_sessions.title".to_string(),
        None => "已清除 local_runtime_sessions.title".to_string(),
    }])
}

/// Kimi Code：会话目录内 `state.json` 的 `title`。
fn apply_kimi_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let dir = s
        .move_paths
        .first()
        .filter(|p| p.is_dir())
        .cloned()
        .or_else(|| {
            s.read_path
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
        })
        .ok_or_else(|| "无法定位 Kimi 会话目录".to_string())?;
    let state_path = ["state.json", "session-meta/state.json"]
        .iter()
        .map(|rel| dir.join(rel))
        .find(|p| p.is_file());
    let Some(state_path) = state_path else {
        return match title {
            Some(_) => Err("未找到 Kimi state.json，无法写回标题".to_string()),
            None => Ok(vec!["未找到 Kimi state.json，保持默认标题".to_string()]),
        };
    };
    let mut v = read_json_file(&state_path).ok_or_else(|| "解析 Kimi state.json 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("Kimi state.json 不是对象".to_string());
    };
    match title {
        Some(t) => {
            obj.insert("title".to_string(), Value::String(t.to_string()));
        }
        None => {
            let had = obj
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if !had {
                return Ok(vec!["state.json 里没有自定义标题，保持默认标题".to_string()]);
            }
            obj.remove("title");
        }
    }
    durable_write_str(
        &state_path,
        &serde_json::to_string_pretty(&v).map_err(|e| format!("序列化 state.json 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 state.json 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => "已更新 state.json 的 title".to_string(),
        None => "已清除 state.json 的 title".to_string(),
    }])
}

/// Grok Build：会话目录内 `summary.json` 的 `generated_title`。
fn apply_grok_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let dir = s
        .move_paths
        .first()
        .cloned()
        .or_else(|| s.read_path.parent().map(Path::to_path_buf))
        .ok_or_else(|| "无法定位 Grok Build 会话目录".to_string())?;
    let summary = dir.join("summary.json");
    if !summary.is_file() {
        return match title {
            Some(_) => Err("未找到 Grok Build 的 summary.json，无法写回标题".to_string()),
            None => Ok(vec!["未找到 summary.json，保持默认标题".to_string()]),
        };
    }
    let mut v = read_json_file(&summary).ok_or_else(|| "解析 summary.json 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("summary.json 不是对象".to_string());
    };
    match title {
        Some(t) => {
            obj.insert("generated_title".to_string(), Value::String(t.to_string()));
        }
        None => {
            let a = obj.remove("generated_title").is_some();
            let b = obj.remove("session_summary").is_some();
            if !a && !b {
                return Ok(vec!["summary.json 里没有自定义标题，保持默认标题".to_string()]);
            }
        }
    }
    durable_write_str(
        &summary,
        &serde_json::to_string(&v).map_err(|e| format!("序列化 summary.json 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 summary.json 失败：{e}"))?;
    Ok(vec![match title {
        Some(_) => "已更新 summary.json 的 generated_title".to_string(),
        None => "已清除 summary.json 的标题".to_string(),
    }])
}

/// ZCode：SQLite `session.title`。
fn apply_zcode_title(s: &Scanned, title: Option<&str>) -> Result<Vec<String>, String> {
    let ok = sqlite_set_column(
        &s.read_path,
        "session",
        "title",
        "id",
        &s.sid,
        title.unwrap_or(""),
    )?;
    if !ok {
        return match title {
            Some(_) => Err("未能更新 ZCode 的 session.title（列不存在或未找到该会话记录）".to_string()),
            None => Ok(vec!["没有找到 ZCode 原生标题记录，保持默认标题".to_string()]),
        };
    }
    Ok(vec![match title {
        Some(_) => "已更新 session.title".to_string(),
        None => "已清除 session.title".to_string(),
    }])
}

fn apply_title_change(
    env: &AgentEnv,
    s: &Scanned,
    title: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    match s.tool {
        "claude-code" | "qoder-cli" => apply_claude_title(s, title).map(Some),
        "codex" => apply_codex_title(env, s, title).map(Some),
        "copilot-cli" => apply_copilot_title(s, title).map(Some),
        "pi" => apply_pi_title(s, false, title).map(Some),
        "omp" => apply_pi_title(s, true, title).map(Some),
        "opencode" => apply_opencode_title(s, title).map(Some),
        "openclaw" => apply_openclaw_title(s, title),
        "hermes" => apply_hermes_title(s, title).map(Some),
        "mcode" => apply_mcode_title(s, title).map(Some),
        "kimi" => apply_kimi_title(s, title).map(Some),
        "grokbuild" => apply_grok_title(s, title).map(Some),
        "zcode" => apply_zcode_title(s, title).map(Some),
        _ => Ok(None),
    }
}

/// 把标题写进本地覆盖层（`~/.nexum/agent-sessions-state.json`）。
fn write_overlay_title(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    title: Option<&str>,
    reason: String,
    backup: Option<String>,
) -> Result<Value, String> {
    let res = update_with_env(env, tool, sid, &json!({ "title": title }))?;
    Ok(json!({
        "ok": true,
        "tool": tool,
        "sid": sid,
        "title": title.unwrap_or_default(),
        "native": false,
        "reason": reason,
        "customTitle": res["customTitle"],
        "steps": [reason],
        "backup": backup,
    }))
}

/// 修改会话标题：有原生标题字段的工具真正写回其原始存储（改写前先备份），
/// 没有标题字段的工具（Gemini CLI / DeepSeek Harness / Antigravity / 旧版 OpenClaw JSONL）
/// 退回 `~/.nexum/agent-sessions-state.json` 的本地覆盖层。
/// `title` 为空表示清除自定义标题、恢复默认标题。
pub fn set_title(tool: &str, sid: &str, title: &str) -> Result<Value, String> {
    set_title_with_env(&AgentEnv::real(), tool, sid, title)
}

fn set_title_with_env(env: &AgentEnv, tool: &str, sid: &str, title: &str) -> Result<Value, String> {
    if tool_name(tool).is_none() {
        return Err("不支持的会话来源".to_string());
    }
    if sid.trim().is_empty() {
        return Err("会话 ID 不能为空".to_string());
    }
    let trimmed = title.trim();
    if trimmed.contains('\0') || trimmed.contains('\n') || trimmed.contains('\r') {
        return Err("会话标题包含非法字符".to_string());
    }
    let normalized: Option<String> = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(120).collect())
    };
    let new_title = normalized.as_deref();

    if title_write_mode(tool) == "overlay" {
        return write_overlay_title(
            env,
            tool,
            sid,
            new_title,
            "该工具的会话记录没有可写的标题字段，标题保存在 Nexum 本地覆盖层".to_string(),
            None,
        );
    }

    let scanned = scan_tool(env, tool);
    let s = scanned
        .iter()
        .find(|s| s.sid == sid)
        .ok_or_else(|| "未找到会话文件（可能已被移入回收站，请先恢复）".to_string())?;

    // 旧版 OpenClaw JSONL 没有标题字段：不备份，直接落本地覆盖层。
    if tool == "openclaw" && !s.move_paths.is_empty() {
        return write_overlay_title(
            env,
            tool,
            sid,
            new_title,
            "旧版 OpenClaw JSONL 会话没有可写的标题字段，标题保存在 Nexum 本地覆盖层".to_string(),
            None,
        );
    }

    let mut backup_targets: Vec<PathBuf> = if s.move_paths.is_empty() {
        vec![s.read_path.clone()]
    } else {
        s.move_paths.clone()
    };
    if tool == "codex" {
        // Codex 的标题写在 ~/.codex/session_index.jsonl，不在 rollout 文件里。
        backup_targets.push(env.codex.join("session_index.jsonl"));
    }
    let dir = backup_dir_for(env, tool, sid);
    let backup = backup_paths(&dir, tool, sid, &backup_targets)?;

    let Some(steps) = apply_title_change(env, s, new_title)? else {
        return write_overlay_title(
            env,
            tool,
            sid,
            new_title,
            "该会话格式没有可写的标题字段，标题保存在 Nexum 本地覆盖层".to_string(),
            backup,
        );
    };

    // 原生写回成功后清掉本地覆盖层标题，避免旧覆盖层遮住原始存储里的新标题。
    let mut state = load_state(&env.state_path);
    let key = key_of(tool, sid);
    if state.sessions.get(&key).is_some_and(|e| e.custom_title.is_some()) {
        if let Some(entry) = state.sessions.get_mut(&key) {
            entry.custom_title = None;
            if entry.is_blank() {
                state.sessions.remove(&key);
            }
        }
        save_state(&env.state_path, &state)?;
    }

    Ok(json!({
        "ok": true,
        "tool": tool,
        "sid": sid,
        "title": new_title.unwrap_or_default(),
        "native": true,
        "customTitle": null,
        "steps": steps,
        "backup": backup,
    }))
}

// ---------------------------------------------------------------------------
// 修改工作目录（= 所属空间）：真正改写工具原始会话存储里的工作目录字段
// ---------------------------------------------------------------------------

/// 目录归一比较（与 tool_spaces::norm_dir / 前端 folderKey 同口径）。
fn same_workspace(a: &str, b: &str) -> bool {
    fn norm(raw: &str) -> String {
        let mut s = raw.trim().replace('/', "\\");
        while s.len() > 1 && s.ends_with('\\') {
            s.pop();
        }
        s.to_lowercase()
    }
    norm(a) == norm(b)
}

fn durable_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = path.with_file_name(format!("{file_name}.tmp-{}", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, bytes).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        fs::write(path, bytes).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    }
    Ok(())
}

/// 按行改写 JSONL 文本，返回 `(新文本, 改写行数)`；调用方决定按明文还是压缩写回。
/// 闭包返回 true 表示该行已改动（重新序列化写回）；解析失败的行原样保留。
fn rewrite_jsonl_content<F>(text: &str, mut f: F) -> Result<(String, usize), String>
where
    F: FnMut(&mut serde_json::Map<String, Value>) -> bool,
{
    let mut out = String::with_capacity(text.len() + 64);
    let mut changed = 0usize;
    for seg in text.split_inclusive('\n') {
        let (line, has_nl) = match seg.strip_suffix('\n') {
            Some(l) => (l, true),
            None => (seg, false),
        };
        let clean = line.strip_suffix('\r').unwrap_or(line);
        let mut wrote = false;
        if let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(clean) {
            if f(&mut obj) {
                let text = serde_json::to_string(&Value::Object(obj))
                    .map_err(|e| format!("序列化会话记录失败：{e}"))?;
                out.push_str(&text);
                if has_nl {
                    out.push('\n');
                }
                changed += 1;
                wrote = true;
            }
        }
        if !wrote {
            out.push_str(seg);
        }
    }
    Ok((out, changed))
}

fn rewrite_jsonl_lines<F>(path: &Path, f: F) -> Result<usize, String>
where
    F: FnMut(&mut serde_json::Map<String, Value>) -> bool,
{
    let text = read_text(path)?;
    let (out, changed) = rewrite_jsonl_content(&text, f)?;
    if changed > 0 {
        durable_write_str(path, &out).map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
    }
    Ok(changed)
}

/// Codex rollout 改写：原文件是 `.jsonl.zst` 时保持 zstd 压缩格式写回，避免 Codex 自身无法读取。
fn rewrite_codex_jsonl_lines<F>(path: &Path, f: F) -> Result<usize, String>
where
    F: FnMut(&mut serde_json::Map<String, Value>) -> bool,
{
    let text = read_codex_rollout_text(path)?;
    let (out, changed) = rewrite_jsonl_content(&text, f)?;
    if changed > 0 {
        if codex_zstd_path(path) {
            let compressed = zstd::stream::encode_all(out.as_bytes(), 1)
                .map_err(|e| format!("压缩会话记录失败：{e}"))?;
            durable_write_bytes(path, &compressed)?;
        } else {
            durable_write_str(path, &out)
                .map_err(|e| format!("写入 {} 失败：{e}", path.display()))?;
        }
    }
    Ok(changed)
}

fn sqlite_has_column(conn: &Connection, table: &str, col: &str) -> bool {
    sqlite_table_columns(conn, table)
        .iter()
        .any(|c| c.eq_ignore_ascii_case(col))
}

/// 在第三方 SQLite 里更新某表某一列（表 / 列不存在时跳过，返回是否更新到行）。
/// 返回 `false` 表示没有真正改写任何记录（表或列缺失 / 未找到会话行），调用方必须按失败处理而不是当作成功。
fn sqlite_set_column(
    path: &Path,
    table: &str,
    col: &str,
    id_col: &str,
    id: &str,
    value: &str,
) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let conn = Connection::open(path).map_err(|e| format!("打开数据库失败：{e}"))?;
    if !sqlite_has_table(&conn, table) || !sqlite_has_column(&conn, table, col) {
        return Ok(false);
    }
    let n = conn
        .execute(
            &format!("UPDATE {table} SET {col} = ?1 WHERE {id_col} = ?2"),
            rusqlite::params![value, id],
        )
        .map_err(|e| format!("更新 {table}.{col} 失败：{e}"))?;
    Ok(n > 0)
}

/// 各工具按工作目录分桶存放会话目录时的完整编码（非字母数字 → `-`，Claude Code / Qoder CLI 口径）。
fn project_slug(dir: &str) -> String {
    dir.trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let out = Sha256::digest(text.as_bytes());
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// Claude Code / Qoder CLI：改写所有记录里的 `cwd`，并把会话文件与同名侧目录搬到新工作目录对应的
/// `projects/<encoded>/` 桶里（该桶承载真实工具按目录查找会话的逻辑）。
///
/// 先把目标桶的主文件 / 侧目录冲突全部预检完，再改写 JSONL、最后搬移；任何冲突都在写入前报错，
/// 侧目录搬移失败时把已搬走的主文件搬回原处，避免留下半完成状态。
/// 目标桶 / 目标文件 / 侧目录搬移计划。
type MovePlan = (PathBuf, PathBuf, Option<(PathBuf, PathBuf)>);

fn apply_claude_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    let src = &s.read_path;
    let mut move_plan: Option<MovePlan> = None;
    if let Some(root) = src
        .ancestors()
        .find(|a| a.file_name().and_then(|n| n.to_str()) == Some("projects"))
        .map(Path::to_path_buf)
    {
        let dest_dir = root.join(project_slug(new_dir));
        let dest = dest_dir.join(src.file_name().unwrap_or_default());
        if dest != *src {
            if dest.exists() {
                return Err(format!("目标目录下已存在同名会话文件：{}", dest.display()));
            }
            let mut side_plan: Option<(PathBuf, PathBuf)> = None;
            if let Some(stem) = src.file_stem().and_then(|x| x.to_str()) {
                if let Some(side_src) = src.parent().map(|p| p.join(stem)).filter(|p| p.is_dir()) {
                    let side_dest = dest_dir.join(stem);
                    if side_dest.exists() {
                        return Err(format!(
                            "目标目录下已存在同名会话侧目录：{}",
                            side_dest.display()
                        ));
                    }
                    side_plan = Some((side_src, side_dest));
                }
            }
            move_plan = Some((dest_dir, dest, side_plan));
        }
    }

    let n = rewrite_jsonl_lines(src, |obj| {
        let mut dirty = false;
        if obj.get("cwd").is_some_and(Value::is_string) {
            obj.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
        if obj.get("relocatedCwd").is_some_and(Value::is_string) {
            obj.insert("relocatedCwd".to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
        dirty
    })?;
    if n == 0 {
        return Err("会话记录里没有可更新的 cwd / relocatedCwd 字段".to_string());
    }
    notes.push(format!("已改写 {n} 条记录的 cwd"));

    if let Some((dest_dir, dest, side_plan)) = move_plan {
        fs::create_dir_all(&dest_dir).map_err(|e| format!("创建目标目录失败：{e}"))?;
        move_path(src, &dest)?;
        notes.push(format!("会话文件已移至 {}", dest.display()));
        if let Some((side_src, side_dest)) = side_plan {
            if let Err(e) = move_path(&side_src, &side_dest) {
                // 侧目录搬移失败：把主文件搬回原处，避免留下半完成状态。
                let _ = move_path(&dest, src);
                return Err(e);
            }
            notes.push(format!("会话侧目录已移至 {}", side_dest.display()));
        }
    }
    Ok(notes)
}

/// Codex：改写 rollout 记录里 `session_meta.payload.cwd` 等 cwd 字段。
fn apply_codex_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let n = rewrite_codex_jsonl_lines(&s.read_path, |obj| {
        let mut dirty = false;
        if obj.get("cwd").is_some_and(Value::is_string) {
            obj.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
        if let Some(payload) = obj.get_mut("payload").and_then(Value::as_object_mut) {
            if payload.get("cwd").is_some_and(Value::is_string) {
                payload.insert("cwd".to_string(), Value::String(new_dir.to_string()));
                dirty = true;
            }
        }
        dirty
    })?;
    if n == 0 {
        return Err("Codex 会话记录里没有可更新的 cwd / payload.cwd 字段".to_string());
    }
    Ok(vec![format!("已改写 {n} 条记录的 cwd")])
}

/// Gemini CLI：workspace 由 `.project_root` 决定，并把会话聊天文件搬到 sha256(新目录) 对应的桶。
///
/// 先检查全部目标文件是否重名，全部通过后才创建新桶、写 `.project_root` 并搬移；搬移失败时回滚已搬文件。
fn apply_gemini_workspace(env: &AgentEnv, s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let proj = env.gemini.join("tmp").join(sha256_hex(new_dir));
    let chats = proj.join("chats");
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    for p in &s.move_paths {
        if !p.is_file() {
            continue;
        }
        let dest = chats.join(p.file_name().unwrap_or_default());
        if dest == *p {
            continue;
        }
        if dest.exists() {
            return Err(format!("目标项目目录下已存在同名会话文件：{}", dest.display()));
        }
        moves.push((p.clone(), dest));
    }
    fs::create_dir_all(&chats).map_err(|e| format!("创建目标目录失败：{e}"))?;
    durable_write_str(&proj.join(".project_root"), &format!("{new_dir}\n"))
        .map_err(|e| format!("写入 .project_root 失败：{e}"))?;
    let mut notes = vec![format!("已更新 .project_root → {}", proj.display())];
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (p, dest) in &moves {
        if let Err(e) = move_path(p, dest) {
            for (from, to) in moved.iter().rev() {
                let _ = move_path(to, from);
            }
            return Err(e);
        }
        moved.push((p.clone(), dest.clone()));
        notes.push(format!("会话文件已移至 {}", dest.display()));
    }
    Ok(notes)
}

/// Copilot CLI：改写 workspace.yaml 的 cwd 与 events.jsonl 的 session.start.context.cwd。
fn apply_copilot_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    let Some(dir) = s.read_path.parent() else {
        return Err("无法定位会话目录".to_string());
    };
    let mut touched = false;
    let ws = dir.join("workspace.yaml");
    if ws.is_file() {
        let text = read_text(&ws)?;
        let mut found = false;
        let mut lines: Vec<String> = Vec::new();
        for line in text.lines() {
            if line.trim_start().starts_with("cwd:") {
                lines.push(format!("cwd: {new_dir}"));
                found = true;
            } else {
                lines.push(line.to_string());
            }
        }
        if !found {
            lines.push(format!("cwd: {new_dir}"));
        }
        let mut out = lines.join("\n");
        out.push('\n');
        durable_write_str(&ws, &out).map_err(|e| format!("写入 workspace.yaml 失败：{e}"))?;
        notes.push("已更新 workspace.yaml 的 cwd".to_string());
        touched = true;
    }
    let n = rewrite_jsonl_lines(&s.read_path, |obj| {
        if obj.get("type").and_then(Value::as_str) != Some("session.start") {
            return false;
        }
        let Some(ctx) = obj
            .get_mut("data")
            .and_then(|d| d.get_mut("context"))
            .and_then(Value::as_object_mut)
        else {
            return false;
        };
        if ctx.get("cwd").is_some_and(Value::is_string) {
            ctx.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            return true;
        }
        false
    })?;
    if n > 0 {
        notes.push(format!("已改写 {n} 条 session.start 的 context.cwd"));
        touched = true;
    }
    if !touched {
        return Err(
            "未找到可改写的 Copilot CLI 工作目录字段（workspace.yaml 与 events.jsonl 均无 cwd）"
                .to_string(),
        );
    }
    Ok(notes)
}

/// Pi / Oh My Pi：改写 JSONL 头部 `{"type":"session","cwd":…}`（文件位置不变）。
fn apply_pi_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let n = rewrite_jsonl_lines(&s.read_path, |obj| {
        if obj.get("type").and_then(Value::as_str) == Some("session")
            && obj.get("cwd").is_some_and(Value::is_string)
        {
            obj.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            return true;
        }
        false
    })?;
    if n == 0 {
        return Err("Pi 会话头里没有可更新的 cwd 字段".to_string());
    }
    Ok(vec![format!("已改写 {n} 条会话头部的 cwd")])
}

/// OpenCode：SQLite 的 `session.directory` / `session_v2.directory`，或旧版 JSON 存储里的 `directory`。
fn apply_opencode_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    if s.move_paths.is_empty() {
        for table in ["session", "session_v2"] {
            if sqlite_set_column(&s.read_path, table, "directory", "id", &s.sid, new_dir)? {
                notes.push(format!("已更新数据库 {table}.directory"));
            }
        }
        if notes.is_empty() {
            return Err(
                "未能更新 OpenCode 的 session.directory / session_v2.directory（表或列不存在，或未找到该会话记录）"
                    .to_string(),
            );
        }
        return Ok(notes);
    }
    let file = s
        .move_paths
        .iter()
        .find(|p| p.is_file())
        .ok_or_else(|| "未找到 OpenCode 会话 JSON 文件".to_string())?;
    let mut v = read_json_file(file).ok_or_else(|| "读取会话 JSON 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("OpenCode 会话 JSON 不是对象".to_string());
    };
    if !obj.get("directory").is_some_and(Value::is_string) {
        return Err("OpenCode 会话 JSON 缺少 directory 字段，未改写".to_string());
    }
    obj.insert("directory".to_string(), Value::String(new_dir.to_string()));
    durable_write_str(file, &serde_json::to_string(&v).map_err(|e| e.to_string())?)
        .map_err(|e| format!("写入会话 JSON 失败：{e}"))?;
    notes.push("已更新会话 JSON 的 directory".to_string());
    Ok(notes)
}

/// 旧版 JSONL 里 `{"type":"session","cwd":…}` 的标准改写（OpenClaw / Hermes 旧格式）。
fn rewrite_session_line_cwd(path: &Path, kinds: &[&str], new_dir: &str) -> Result<usize, String> {
    rewrite_jsonl_lines(path, |obj| {
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if !kinds.contains(&kind) {
            return false;
        }
        let mut dirty = false;
        for key in ["cwd", "directory"] {
            if obj.get(key).is_some_and(Value::is_string) {
                obj.insert(key.to_string(), Value::String(new_dir.to_string()));
                dirty = true;
            }
        }
        dirty
    })
}

/// OpenClaw：SQLite `transcript_events` 里 session 事件（明文 JSON 或 zstd 压缩）的 cwd，或旧版 JSONL。
fn apply_openclaw_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    if s.move_paths.is_empty() {
        let conn = Connection::open(&s.read_path).map_err(|e| format!("打开数据库失败：{e}"))?;
        if !sqlite_has_table(&conn, "transcript_events") {
            return Err("OpenClaw 数据库缺少 transcript_events 表，无法改写工作目录".to_string());
        }
        let rows: Vec<(i64, Option<String>, Option<Vec<u8>>)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT rowid, event_json, event_zstd FROM transcript_events WHERE session_id = ?1",
                )
                .map_err(|e| format!("读取 OpenClaw 事件失败：{e}"))?;
            let mapped = stmt
                .query_map([s.sid.as_str()], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<Vec<u8>>>(2)?,
                    ))
                })
                .map_err(|e| format!("读取 OpenClaw 事件失败：{e}"))?;
            mapped.flatten().collect()
        };
        let mut updated_json = 0usize;
        let mut updated_zstd = 0usize;
        for (rowid, j, z) in rows {
            if let Some(text) = j.filter(|t| !t.trim().is_empty()) {
                let Ok(mut v) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if v.get("type").and_then(Value::as_str) == Some("session")
                    && v.get("cwd").is_some_and(Value::is_string)
                {
                    v["cwd"] = Value::String(new_dir.to_string());
                    conn.execute(
                        "UPDATE transcript_events SET event_json = ?1 WHERE rowid = ?2",
                        rusqlite::params![serde_json::to_string(&v).unwrap_or(text), rowid],
                    )
                    .map_err(|e| format!("更新 OpenClaw 事件失败：{e}"))?;
                    updated_json += 1;
                }
            } else if let Some(bytes) = z {
                let Ok(decoded) = zstd_decode(&bytes) else {
                    continue;
                };
                let Ok(mut v) = serde_json::from_slice::<Value>(&decoded) else {
                    continue;
                };
                if v.get("type").and_then(Value::as_str) == Some("session")
                    && v.get("cwd").is_some_and(Value::is_string)
                {
                    v["cwd"] = Value::String(new_dir.to_string());
                    let re = serde_json::to_vec(&v).map_err(|e| e.to_string())?;
                    let packed = zstd::stream::encode_all(re.as_slice(), 1)
                        .map_err(|e| format!("压缩 OpenClaw 事件失败：{e}"))?;
                    conn.execute(
                        "UPDATE transcript_events SET event_zstd = ?1 WHERE rowid = ?2",
                        rusqlite::params![packed, rowid],
                    )
                    .map_err(|e| format!("更新 OpenClaw 事件失败：{e}"))?;
                    updated_zstd += 1;
                }
            }
        }
        if updated_json + updated_zstd == 0 {
            return Err(
                "未找到可改写的 OpenClaw session 事件（可能已被清理，或事件格式已变）".to_string(),
            );
        }
        notes.push(format!(
            "已更新 {updated_json} 条明文 / {updated_zstd} 条压缩 session 事件的 cwd"
        ));
        return Ok(notes);
    }
    let n = rewrite_session_line_cwd(&s.read_path, &["session"], new_dir)?;
    if n == 0 {
        return Err("未找到可改写的 OpenClaw session 记录 cwd".to_string());
    }
    notes.push(format!("已改写 {n} 条 session 记录的 cwd"));
    Ok(notes)
}

/// Hermes：SQLite `sessions` 表的 cwd / directory 列，或旧版 JSONL 的 session 行。
fn apply_hermes_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    if s.move_paths.is_empty() {
        let mut touched = false;
        for col in ["cwd", "directory"] {
            if sqlite_set_column(&s.read_path, "sessions", col, "id", &s.sid, new_dir)? {
                notes.push(format!("已更新数据库 sessions.{col}"));
                touched = true;
            }
        }
        if !touched {
            return Err(
                "未能更新 Hermes 的 sessions.cwd / directory（列不存在或未找到该会话记录）"
                    .to_string(),
            );
        }
        return Ok(notes);
    }
    let n = rewrite_session_line_cwd(&s.read_path, &["session", "init"], new_dir)?;
    if n == 0 {
        return Err("未找到可改写的 Hermes session 记录 cwd".to_string());
    }
    notes.push(format!("已改写 {n} 条 session 记录的 cwd"));
    Ok(notes)
}

/// MiniMax Code：SQLite `local_runtime_sessions.workspace_dir`。
fn apply_mcode_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let ok = sqlite_set_column(
        &s.read_path,
        "local_runtime_sessions",
        "workspace_dir",
        "session_id",
        &s.sid,
        new_dir,
    )?;
    if !ok {
        return Err(
            "未能更新 MiniMax Code 的 local_runtime_sessions.workspace_dir（表或列不存在，或未找到该会话记录）"
                .to_string(),
        );
    }
    Ok(vec!["已更新 local_runtime_sessions.workspace_dir".to_string()])
}

/// ZCode：SQLite `session.directory`。
fn apply_zcode_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let ok = sqlite_set_column(&s.read_path, "session", "directory", "id", &s.sid, new_dir)?;
    if !ok {
        return Err(
            "未能更新 ZCode 的 session.directory（表或列不存在，或未找到该会话记录）".to_string(),
        );
    }
    Ok(vec!["已更新 session.directory".to_string()])
}

/// Kimi Code：改写会话目录内 `state.json` 的 cwd / workDir / custom.cwd（目录位置不变）。
fn apply_kimi_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    // Kimi 的 read_path 是 `<会话目录>/agents/main/wire.jsonl`，会话目录本身在 move_paths 里。
    let dir = s
        .move_paths
        .first()
        .filter(|p| p.is_dir())
        .cloned()
        .or_else(|| s.read_path.parent().map(Path::to_path_buf))
        .ok_or_else(|| "无法定位会话目录".to_string())?;
    let state_path = ["state.json", "session-meta/state.json"]
        .iter()
        .map(|rel| dir.join(rel))
        .find(|p| p.is_file())
        .ok_or_else(|| "未找到 Kimi state.json".to_string())?;
    let mut v = read_json_file(&state_path).ok_or_else(|| "解析 Kimi state.json 失败".to_string())?;
    let Some(obj) = v.as_object_mut() else {
        return Err("Kimi state.json 不是对象".to_string());
    };
    let mut dirty = false;
    for key in ["cwd", "workDir"] {
        if obj.get(key).is_some_and(Value::is_string) {
            obj.insert(key.to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
    }
    if let Some(custom) = obj.get_mut("custom").and_then(Value::as_object_mut) {
        if custom.get("cwd").is_some_and(Value::is_string) {
            custom.insert("cwd".to_string(), Value::String(new_dir.to_string()));
            dirty = true;
        }
    }
    if !dirty {
        obj.insert("cwd".to_string(), Value::String(new_dir.to_string()));
    }
    durable_write_str(
        &state_path,
        &serde_json::to_string_pretty(&v).map_err(|e| format!("序列化 state.json 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 state.json 失败：{e}"))?;
    Ok(vec!["已更新 state.json 的 cwd".to_string()])
}

/// DeepSeek Harness：改写会话目录内各版本 `session*.jsonl[.zstd]` 头部记录的 cwd（保留压缩格式）。
fn apply_dsh_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let Some(dir) = s.read_path.parent() else {
        return Err("无法定位会话目录".to_string());
    };
    let entries = fs::read_dir(dir).map_err(|e| format!("读取会话目录失败：{e}"))?;
    let mut notes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if dsh_generation(name).is_none() || !path.is_file() {
            continue;
        }
        let data = read_dsh_session(&path)?;
        let (first, rest) = match data.iter().position(|b| *b == b'\n') {
            Some(i) => (&data[..i], &data[i + 1..]),
            None => (&data[..], &[][..]),
        };
        let Ok(mut header) = serde_json::from_slice::<Value>(first) else {
            continue;
        };
        if !header.get("cwd").is_some_and(Value::is_string) {
            continue;
        }
        header["cwd"] = Value::String(new_dir.to_string());
        let mut next = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
        next.push(b'\n');
        next.extend_from_slice(rest);
        let zstd_mode = path.extension().and_then(|e| e.to_str()) == Some("zstd");
        let bytes = if zstd_mode {
            zstd::stream::encode_all(next.as_slice(), 1)
                .map_err(|e| format!("压缩 DSH 会话失败：{e}"))?
        } else {
            next
        };
        durable_write_bytes(&path, &bytes)?;
        notes.push(format!("已更新 {}", name));
    }
    if notes.is_empty() {
        return Err(
            "未找到可改写的 DSH 会话头（session*.jsonl[.zstd] 缺少 cwd 字段）".to_string(),
        );
    }
    Ok(notes)
}

/// Grok Build：改写会话目录内 `summary.json` 的 `info.cwd`。
fn apply_grok_workspace(s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    let Some(dir) = s.read_path.parent() else {
        return Err("无法定位会话目录".to_string());
    };
    let summary = dir.join("summary.json");
    if !summary.is_file() {
        return Err("未找到 Grok Build 的 summary.json，无法改写工作目录".to_string());
    }
    let mut v = read_json_file(&summary).ok_or_else(|| "解析 summary.json 失败".to_string())?;
    let Some(info) = v.get_mut("info").and_then(Value::as_object_mut) else {
        return Err("summary.json 缺少 info 对象".to_string());
    };
    info.insert("cwd".to_string(), Value::String(new_dir.to_string()));
    durable_write_str(
        &summary,
        &serde_json::to_string(&v).map_err(|e| format!("序列化 summary.json 失败：{e}"))?,
    )
    .map_err(|e| format!("写入 summary.json 失败：{e}"))?;
    Ok(vec!["已更新 summary.json 的 info.cwd".to_string()])
}

fn apply_workspace_change(env: &AgentEnv, s: &Scanned, new_dir: &str) -> Result<Vec<String>, String> {
    match s.tool {
        "claude-code" | "qoder-cli" => apply_claude_workspace(s, new_dir),
        "codex" => apply_codex_workspace(s, new_dir),
        "gemini-cli" => apply_gemini_workspace(env, s, new_dir),
        "copilot-cli" => apply_copilot_workspace(s, new_dir),
        "pi" | "omp" => apply_pi_workspace(s, new_dir),
        "opencode" => apply_opencode_workspace(s, new_dir),
        "openclaw" => apply_openclaw_workspace(s, new_dir),
        "hermes" => apply_hermes_workspace(s, new_dir),
        "mcode" => apply_mcode_workspace(s, new_dir),
        "kimi" => apply_kimi_workspace(s, new_dir),
        "dsh" => apply_dsh_workspace(s, new_dir),
        "grokbuild" => apply_grok_workspace(s, new_dir),
        "zcode" => apply_zcode_workspace(s, new_dir),
        "agy" => Err("Antigravity 的会话记录不保存工作目录，无法修改所属空间".to_string()),
        other => Err(format!("该会话来源暂不支持修改工作目录：{other}")),
    }
}

/// 修改会话的工作目录（即所属空间）：改写该工具原始会话存储里的工作目录字段
/// （按目录分桶存放的 Claude Code / Qoder CLI / Gemini CLI 还会把会话文件搬到新目录对应的位置）。
/// 改写前先把涉及的原始文件备份到 `~/.nexum/backups/agent-sessions/`。
pub fn set_workspace(tool: &str, sid: &str, workspace: &str) -> Result<Value, String> {
    set_workspace_with_env(&AgentEnv::real(), tool, sid, workspace)
}

fn set_workspace_with_env(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    workspace: &str,
) -> Result<Value, String> {
    if tool_name(tool).is_none() {
        return Err("不支持的会话来源".to_string());
    }
    // 兼容调用方传入 `tool|sid` 复合键（空间级联层的会话 id 口径），统一收敛到纯 sid。
    let sid = match sid.split_once('|') {
        Some((prefix, rest)) if prefix == tool => rest,
        Some(_) => {
            return Err("会话标识的平台不匹配".to_string());
        }
        None => sid,
    };
    if sid.trim().is_empty() {
        return Err("会话 ID 不能为空".to_string());
    }
    let new_dir = workspace.trim();
    if new_dir.is_empty() {
        return Err("工作目录不能为空".to_string());
    }
    if new_dir.contains('\0') {
        return Err("工作目录包含非法字符".to_string());
    }
    if tool == "agy" {
        return Err("Antigravity 的会话记录不保存工作目录，无法修改所属空间".to_string());
    }
    let scanned = scan_tool(env, tool);
    let s = scanned
        .iter()
        .find(|s| s.sid == sid)
        .ok_or_else(|| "未找到会话文件（可能已被移入回收站，请先恢复）".to_string())?;
    // 回收站里的会话在 state 中标记，扫描不到（文件已移走），上面已报错。
    let previous = s.project_dir.clone().unwrap_or_default();
    if !previous.is_empty() && same_workspace(&previous, new_dir) {
        return Ok(json!({
            "ok": true,
            "tool": tool,
            "sid": sid,
            "previousWorkspace": previous,
            "workspace": new_dir,
            "unchanged": true,
            "steps": [],
            "backup": null,
        }));
    }

    let backup_targets: Vec<PathBuf> = if s.move_paths.is_empty() {
        vec![s.read_path.clone()]
    } else {
        s.move_paths.clone()
    };
    let dir = backup_dir_for(env, tool, sid);
    let backup = backup_paths(&dir, tool, sid, &backup_targets)?;
    let steps = apply_workspace_change(env, s, new_dir)?;
    Ok(json!({
        "ok": true,
        "tool": tool,
        "sid": sid,
        "previousWorkspace": previous,
        "workspace": new_dir,
        "unchanged": false,
        "steps": steps,
        "backup": backup,
    }))
}

// ---------------------------------------------------------------------------
// 删除（软删进回收站 / 彻底删除前备份）与恢复
// ---------------------------------------------------------------------------

fn move_to_trash(env: &AgentEnv, s: &Scanned, ts: i64) -> Result<(Trash, TrashedMeta), String> {
    // SQLite 型来源不移动第三方数据库文件：只在本地状态里标记删除。
    if s.move_paths.is_empty() {
        return Ok((
            Trash { items: Vec::new() },
            TrashedMeta {
                tool: s.tool.to_string(),
                sid: s.sid.clone(),
                raw_title: s.raw_title.clone(),
                project_dir: s.project_dir.clone(),
                created_at: s.created_at,
                last_active_at: s.last_active_at,
                resume_command: s.resume_command.clone(),
                read_stored: s.read_path.to_string_lossy().to_string(),
            },
        ));
    }
    let base = env
        .trash_root
        .join(sanitize_segment(s.tool))
        .join(sanitize_segment(&s.sid));
    let dir = if base.exists() {
        base.with_file_name(format!("{}-{ts}", sanitize_segment(&s.sid)))
    } else {
        base
    };
    fs::create_dir_all(&dir).map_err(|e| format!("创建回收站目录失败：{e}"))?;

    let mut used: Vec<String> = Vec::new();
    let mut items: Vec<TrashItem> = Vec::new();
    let mut read_stored: Option<String> = None;
    for path in &s.move_paths {
        if !path.exists() {
            continue;
        }
        // 单目录会话（如 Copilot CLI 的整个会话目录）：直接把目录作为回收站条目，
        // 不再套一层同名子目录。
        let dest = if s.move_paths.len() == 1 && path.is_dir() {
            let _ = fs::remove_dir_all(&dir);
            dir.clone()
        } else {
            dir.join(unique_child_name(path, &mut used))
        };
        if let Err(e) = move_path(path, &dest) {
            // 移动失败时把已经移走的文件恢复回去，避免半截状态。
            for done in &items {
                let _ = move_path(Path::new(&done.stored), Path::new(&done.original));
            }
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        if path == &s.read_path {
            read_stored = Some(dest.to_string_lossy().to_string());
        } else if let Ok(rel) = s.read_path.strip_prefix(path) {
            // 正文文件位于被整体移走的会话目录内：回收站中的正文路径随目录一起映射。
            read_stored = Some(dest.join(rel).to_string_lossy().to_string());
        }
        items.push(TrashItem {
            original: path.to_string_lossy().to_string(),
            stored: dest.to_string_lossy().to_string(),
        });
    }
    if items.is_empty() {
        let _ = fs::remove_dir_all(&dir);
        return Err("会话文件不存在".to_string());
    }
    let read_stored = read_stored.unwrap_or_else(|| items[0].stored.clone());
    Ok((
        Trash { items },
        TrashedMeta {
            tool: s.tool.to_string(),
            sid: s.sid.clone(),
            raw_title: s.raw_title.clone(),
            project_dir: s.project_dir.clone(),
            created_at: s.created_at,
            last_active_at: s.last_active_at,
            resume_command: s.resume_command.clone(),
            read_stored,
        },
    ))
}

fn backup_dir_for(env: &AgentEnv, tool: &str, sid: &str) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let base = env
        .backup_root
        .join(format!("{}-{}-{}", stamp, sanitize_segment(tool), sanitize_segment(sid)));
    if base.exists() {
        base.with_file_name(format!(
            "{}-{}",
            base.file_name().and_then(|n| n.to_str()).unwrap_or("session"),
            now_ms()
        ))
    } else {
        base
    }
}

fn backup_paths(dir: &Path, tool: &str, sid: &str, paths: &[PathBuf]) -> Result<Option<String>, String> {
    if !crate::settings::backup_enabled() {
        return Ok(None);
    }
    let mut used: Vec<String> = Vec::new();
    let mut files: Vec<Value> = Vec::new();
    for path in paths {
        if !path.exists() {
            continue;
        }
        let name = unique_child_name(path, &mut used);
        let dest = dir.join(&name);
        copy_path(path, &dest)?;
        files.push(json!({
            "original": path.to_string_lossy(),
            "backup": dest.to_string_lossy(),
            "isDir": path.is_dir(),
        }));
    }
    if files.is_empty() {
        return Ok(None);
    }
    fs::create_dir_all(dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    let manifest = json!({
        "tool": tool,
        "sid": sid,
        "deletedAt": now_ms(),
        "files": files,
    });
    durable_write_str(&dir.join("manifest.json"), &manifest.to_string())
        .map_err(|e| format!("写入备份清单失败：{e}"))?;
    Ok(Some(dir.to_string_lossy().to_string()))
}

/// 删除会话资产：`hard = false` 移入回收站；`hard = true` 先备份再彻底删除。
///
/// `ids` 为 `tool|sid` 形式的复合标识。
pub fn delete(ids: &[String], hard: bool) -> Result<Value, String> {
    delete_with_env(&AgentEnv::real(), ids, hard)
}

pub(crate) fn delete_with_env(env: &AgentEnv, ids: &[String], hard: bool) -> Result<Value, String> {
    if ids.is_empty() {
        return Err("未选择会话".to_string());
    }
    let mut state = load_state(&env.state_path);
    let mut changed = 0usize;
    let mut failed: Vec<String> = Vec::new();
    let mut backups: Vec<String> = Vec::new();
    let now = now_ms();
    let mut scans: Option<Vec<Scanned>> = None;

    for raw in ids {
        let Some((tool, sid)) = raw.split_once('|') else {
            failed.push("无效的会话标识".to_string());
            continue;
        };
        if tool_name(tool).is_none() {
            failed.push("不支持的会话来源".to_string());
            continue;
        }
        let key = key_of(tool, sid);
        let existing = state.sessions.get(&key).cloned();

        if !hard {
            if existing.as_ref().is_some_and(|e| e.is_deleted() || e.hidden) {
                continue;
            }
            let list = scans.get_or_insert_with(|| scan_all(env));
            let Some(s) = list.iter().find(|s| s.tool == tool && s.sid == sid) else {
                failed.push("未找到会话文件".to_string());
                continue;
            };
            // Codex 标题保存在 session_index.jsonl：软删时同步清理该索引行，
            // 否则 Codex 侧仍会显示已进回收站的会话（跨平台迁移迁出后同样生效）。
            let codex_index = if tool == "codex" {
                let index = env.codex.join("session_index.jsonl");
                if index.exists() {
                    let dir = backup_dir_for(env, tool, sid);
                    match cleanup_codex_title_index(env, tool, sid, &dir, &mut backups) {
                        Ok(()) => Some(index),
                        Err(e) => {
                            failed.push(format!("{}：{e}", s.raw_title));
                            continue;
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
            match move_to_trash(env, s, now) {
                Ok((trash, meta)) => {
                    let mut entry = existing.unwrap_or_default();
                    entry.deleted_at = Some(now);
                    entry.trash = Some(trash);
                    entry.meta = Some(meta);
                    state.sessions.insert(key, entry);
                    changed += 1;
                }
                Err(e) => {
                    if let Some(index) = codex_index {
                        let title = existing
                            .as_ref()
                            .and_then(|e| e.custom_title.as_deref())
                            .unwrap_or(&s.raw_title);
                        let _ = append_codex_title_index(&index, sid, title);
                    }
                    failed.push(format!("{}：{e}", s.raw_title));
                }
            }
            continue;
        }

        if existing.as_ref().is_some_and(|e| e.hidden) {
            failed.push("会话已彻底删除".to_string());
            continue;
        }

        let was_deleted = existing.as_ref().is_some_and(|e| e.is_deleted());
        if was_deleted {
            let Some(entry) = existing else {
                continue;
            };
            let Some(trash) = entry.trash.as_ref() else {
                failed.push("回收站记录缺少文件位置".to_string());
                continue;
            };
            if trash.items.is_empty() {
                // 虚拟回收站（SQLite 型来源）：先备份数据库文件，再尽力删除库内记录并留隐藏标记。
                let db_path = entry
                    .meta
                    .as_ref()
                    .map(|m| PathBuf::from(&m.read_stored))
                    .unwrap_or_default();
                if db_path.exists() {
                    let dir = backup_dir_for(env, tool, sid);
                    match backup_paths(&dir, tool, sid, std::slice::from_ref(&db_path)) {
                        Ok(Some(dir)) => backups.push(dir),
                        Ok(None) => {}
                        Err(e) => {
                            failed.push(format!("备份失败：{e}"));
                            continue;
                        }
                    }
                }
                if let Err(e) = delete_native_rows(tool, sid, &db_path) {
                    failed.push(format!("清理数据库记录失败：{e}"));
                }
                let mut hidden = entry;
                hidden.deleted_at = None;
                hidden.trash = None;
                hidden.meta = None;
                hidden.hidden = true;
                state.sessions.insert(key, hidden);
                changed += 1;
                continue;
            }
            let paths: Vec<PathBuf> = trash.items.iter().map(|i| PathBuf::from(&i.stored)).collect();
            let dir = backup_dir_for(env, tool, sid);
            match backup_paths(&dir, tool, sid, &paths) {
                Ok(Some(dir)) => backups.push(dir),
                Ok(None) => {}
                Err(e) => {
                    failed.push(format!("备份失败：{e}"));
                    continue;
                }
            }
            if let Err(e) = cleanup_codex_title_index(env, tool, sid, &dir, &mut backups) {
                failed.push(e);
                continue;
            }
            for p in &paths {
                if p.exists() {
                    if let Err(e) = remove_path(p) {
                        failed.push(format!("删除回收站内容失败：{e}"));
                    }
                }
            }
            let trash_dir = env
                .trash_root
                .join(sanitize_segment(tool))
                .join(sanitize_segment(sid));
            if trash_dir.starts_with(&env.trash_root) && trash_dir.exists() {
                let _ = fs::remove_dir_all(&trash_dir);
            }
            state.sessions.remove(&key);
            changed += 1;
        } else {
            let list = scans.get_or_insert_with(|| scan_all(env));
            let Some(s) = list.iter().find(|s| s.tool == tool && s.sid == sid) else {
                failed.push("未找到会话文件".to_string());
                continue;
            };
            let dir = backup_dir_for(env, tool, sid);
            if s.move_paths.is_empty() {
                if s.read_path.exists() {
                    match backup_paths(&dir, tool, sid, std::slice::from_ref(&s.read_path)) {
                        Ok(Some(dir)) => backups.push(dir),
                        Ok(None) => {}
                        Err(e) => {
                            failed.push(format!("备份失败：{e}"));
                            continue;
                        }
                    }
                }
                if let Err(e) = delete_native_rows(tool, sid, &s.read_path) {
                    failed.push(format!("清理数据库记录失败：{e}"));
                }
                let mut tomb = existing.unwrap_or_default();
                tomb.hidden = true;
                state.sessions.insert(key, tomb);
                changed += 1;
                continue;
            }
            match backup_paths(&dir, tool, sid, &s.move_paths) {
                Ok(Some(dir)) => backups.push(dir),
                Ok(None) => {}
                Err(e) => {
                    failed.push(format!("备份失败：{e}"));
                    continue;
                }
            }
            if let Err(e) = cleanup_codex_title_index(env, tool, sid, &dir, &mut backups) {
                failed.push(e);
                continue;
            }
            for p in &s.move_paths {
                if p.exists() {
                    if let Err(e) = remove_path(p) {
                        failed.push(format!("删除会话文件失败：{e}"));
                    }
                }
            }
            state.sessions.remove(&key);
            changed += 1;
        }
    }
    save_state(&env.state_path, &state)?;
    let backup = backups.into_iter().next_back();
    Ok(json!({
        "ok": failed.is_empty(),
        "changed": changed,
        "failed": failed,
        "backup": backup,
    }))
}

/// 从回收站恢复会话资产（按原路径移回；SQLite 型来源只需清除标记）。
pub fn restore(ids: &[String]) -> Result<Value, String> {
    restore_with_env(&AgentEnv::real(), ids)
}

pub(crate) fn restore_with_env(env: &AgentEnv, ids: &[String]) -> Result<Value, String> {
    if ids.is_empty() {
        return Err("未选择会话".to_string());
    }
    let mut state = load_state(&env.state_path);
    let mut changed = 0usize;
    let mut failed: Vec<String> = Vec::new();

    for raw in ids {
        let Some((tool, sid)) = raw.split_once('|') else {
            failed.push("无效的会话标识".to_string());
            continue;
        };
        let key = key_of(tool, sid);
        let Some(entry) = state.sessions.get(&key).cloned() else {
            failed.push("未找到回收站记录".to_string());
            continue;
        };
        if !entry.is_deleted() {
            failed.push("会话不在回收站".to_string());
            continue;
        }
        let Some(trash) = entry.trash.as_ref() else {
            failed.push("回收站记录缺少文件位置".to_string());
            continue;
        };
        if trash.items.is_empty() {
            let mut restored = entry;
            restored.deleted_at = None;
            restored.trash = None;
            restored.meta = None;
            if restored.is_blank() {
                state.sessions.remove(&key);
            } else {
                state.sessions.insert(key, restored);
            }
            changed += 1;
            continue;
        }
        // 先预检原位置冲突，避免移到一半才发现冲突、留下半截状态
        let conflict = trash.items.iter().any(|item| {
            PathBuf::from(&item.stored).exists() && PathBuf::from(&item.original).exists()
        });
        if conflict {
            failed.push("恢复失败：原位置已存在同名文件".to_string());
            continue;
        }
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut moved_any = false;
        let mut err: Option<String> = None;
        let codex_title = if tool == "codex" {
            Some(
                entry
                    .custom_title
                    .clone()
                    .or_else(|| entry.meta.as_ref().map(|m| m.raw_title.clone()))
                    .unwrap_or_else(|| sid.to_string()),
            )
        } else {
            None
        };
        for item in &trash.items {
            let stored = PathBuf::from(&item.stored);
            let original = PathBuf::from(&item.original);
            if !stored.exists() {
                continue;
            }
            if let Some(parent) = original.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Err(e) = move_path(&stored, &original) {
                err = Some(e);
                break;
            }
            done.push((stored, original));
            moved_any = true;
        }
        if let Some(e) = err {
            // 移动中途失败时把已移回的文件放回回收站，避免「文件在原位、状态仍在回收站」
            for (stored, original) in done.iter().rev() {
                let _ = move_path(original, stored);
            }
            failed.push(format!("恢复失败：{e}"));
            continue;
        }
        if !moved_any {
            failed.push("回收站文件已丢失".to_string());
            continue;
        }
        // 先备份并补回 Codex 索引；失败时一并回滚已移回的文件，保证文件与状态一致
        if let Some(title) = codex_title {
            let index = env.codex.join("session_index.jsonl");
            let dir = backup_dir_for(env, tool, sid);
            let idx_res = backup_paths(&dir, tool, sid, std::slice::from_ref(&index))
                .and_then(|_| append_codex_title_index(&index, sid, &title));
            if let Err(e) = idx_res {
                for (stored, original) in done.iter().rev() {
                    let _ = move_path(original, stored);
                }
                failed.push(format!("恢复 Codex 会话索引失败：{e}"));
                continue;
            }
        }
        if let Some(first) = trash.items.first() {
            if let Some(parent) = PathBuf::from(&first.stored).parent() {
                if parent.starts_with(&env.trash_root) {
                    let _ = fs::remove_dir(parent);
                }
            }
        }
        let mut restored = entry;
        restored.deleted_at = None;
        restored.trash = None;
        restored.meta = None;
        restored.hidden = false;
        if restored.is_blank() {
            state.sessions.remove(&key);
        } else {
            state.sessions.insert(key, restored);
        }
        changed += 1;
    }
    save_state(&env.state_path, &state)?;
    Ok(json!({ "ok": failed.is_empty(), "changed": changed, "failed": failed }))
}

// ---------------------------------------------------------------------------
// 正文（全量解析后交给分页游标，不截断条数与单条长度）
// ---------------------------------------------------------------------------

fn load_claude_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out: Vec<Value> = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let ty = v.get("type").and_then(Value::as_str);
        let role = match ty {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => match v.pointer("/message/role").and_then(Value::as_str) {
                Some("user") => "user",
                Some("assistant") => "assistant",
                _ => continue,
            },
        };
        let Some(content) = v.pointer("/message/content") else {
            continue;
        };
        let mut text = if role == "user" {
            claude_content_text(content)
        } else {
            claude_assistant_text(content)
        };
        if role == "user" {
            text = clean_user_text(&text);
            if text.trim().is_empty() || is_ignored_user_text(&text) {
                continue;
            }
        }
        if text.trim().is_empty() {
            continue;
        }
        let ts = v.get("timestamp").and_then(ts_ms).unwrap_or(0);
        out.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    Ok(out)
}

fn claude_assistant_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") | Some("input_text") | Some("output_text") => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                parts.push(t.to_string());
                            }
                        }
                    }
                    Some("tool_use") => {
                        let name = item.get("name").and_then(Value::as_str).unwrap_or("tool");
                        parts.push(format!("[工具调用] {name}"));
                    }
                    _ => {}
                }
            }
            parts.join("\n\n")
        }
        _ => String::new(),
    }
}

fn load_codex_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_codex_rollout_text(path)?;
    let mut out: Vec<Value> = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) != Some("response_item") {
            continue;
        }
        let Some(payload) = v.get("payload") else {
            continue;
        };
        if payload.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let role = match payload.get("role").and_then(Value::as_str) {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let mut text = payload.get("content").map(text_of).unwrap_or_default();
        if role == "user" {
            text = clean_user_text(&text);
            if text.trim().is_empty() || is_ignored_user_text(&text) {
                continue;
            }
        }
        if text.trim().is_empty() {
            continue;
        }
        let ts = v.get("timestamp").and_then(ts_ms).unwrap_or(0);
        out.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    Ok(out)
}

fn load_gemini_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let Some(doc) = parse_gemini_doc(&text) else {
        return Ok(Vec::new());
    };
    let mut out: Vec<Value> = Vec::new();
    let Some(msgs) = doc.get("messages").and_then(Value::as_array) else {
        return Ok(out);
    };
    for m in msgs {
        let role = match m.get("type").and_then(Value::as_str) {
            Some("user") => "user",
            Some("gemini") => "assistant",
            _ => continue,
        };
        let mut text = m.get("content").map(text_of).unwrap_or_default();
        if role == "user" {
            text = clean_user_text(&text);
            if text.trim().is_empty() || is_ignored_user_text(&text) {
                continue;
            }
        }
        if text.trim().is_empty() {
            continue;
        }
        let ts = m.get("timestamp").and_then(ts_ms).unwrap_or(0);
        out.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    Ok(out)
}

fn load_copilot_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out: Vec<Value> = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let data = v.get("data");
        let (role, mut text) = match v.get("type").and_then(Value::as_str) {
            Some("user.message") => {
                if data.and_then(|d| d.get("parentToolCallId")).is_some_and(|p| !p.is_null()) {
                    continue;
                }
                ("user", data.and_then(|d| d.get("content")).map(text_of).unwrap_or_default())
            }
            Some("assistant.message") => {
                ("assistant", data.and_then(|d| d.get("content")).map(text_of).unwrap_or_default())
            }
            _ => continue,
        };
        if role == "user" {
            text = clean_user_text(&text);
            if text.trim().is_empty() || is_ignored_user_text(&text) {
                continue;
            }
        }
        if text.trim().is_empty() {
            continue;
        }
        let ts = v
            .get("timestamp")
            .and_then(ts_ms)
            .or_else(|| data.and_then(|d| d.get("timestamp")).and_then(ts_ms))
            .unwrap_or(0);
        out.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    Ok(out)
}

fn load_messages(tool: &str, sid: &str, path: &Path) -> Result<Vec<Value>, String> {
    match adapter_for(tool) {
        Some(a) => (a.load)(sid, path),
        None => Err("不支持的会话来源".to_string()),
    }
}

/// 读取会话正文（游标分页：默认最新一页，`before` 为不含的截止位置）。
pub fn transcript(
    tool: &str,
    sid: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    transcript_with_env(&AgentEnv::real(), tool, sid, before, limit)
}

pub(crate) fn transcript_with_env(
    env: &AgentEnv,
    tool: &str,
    sid: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    if tool_name(tool).is_none() {
        return Err("不支持的会话来源".to_string());
    }
    if sid.trim().is_empty() {
        return Err("会话 ID 不能为空".to_string());
    }
    let state = load_state(&env.state_path);
    let key = key_of(tool, sid);
    if state.sessions.get(&key).is_some_and(|e| e.hidden) {
        return Ok(json!({
            "tool": tool, "sessionId": sid, "found": false,
            "messages": [], "count": 0, "totalMessages": 0,
            "hasMore": false, "nextCursor": null,
        }));
    }
    let read_path: Option<PathBuf> = match state.sessions.get(&key) {
        Some(entry) if entry.is_deleted() => entry.meta.as_ref().map(|m| PathBuf::from(&m.read_stored)),
        _ => scan_tool(env, tool)
            .into_iter()
            .find(|s| s.sid == sid)
            .map(|s| s.read_path),
    };
    let Some(path) = read_path else {
        return Ok(json!({
            "tool": tool, "sessionId": sid, "found": false,
            "messages": [], "count": 0, "totalMessages": 0,
            "hasMore": false, "nextCursor": null,
        }));
    };
    if !path.exists() {
        return Ok(json!({
            "tool": tool, "sessionId": sid, "found": false,
            "messages": [], "count": 0, "totalMessages": 0,
            "hasMore": false, "nextCursor": null,
        }));
    }
    let all = load_messages(tool, sid, &path)?;
    let questions = if before.is_none() {
        crate::sessions::question_index(&all)
    } else {
        Vec::new()
    };
    let (page, total, has_more, next_cursor) = paginate_transcript(all, before, limit);
    let count = page.len();
    Ok(json!({
        "tool": tool, "sessionId": sid, "found": true,
        "messages": page, "questions": questions, "count": count, "totalMessages": total,
        "hasMore": has_more, "nextCursor": next_cursor,
    }))
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempHome {
        path: PathBuf,
    }

    impl TempHome {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let base = std::env::temp_dir().join(format!(
                "nexum-agent-sessions-{tag}-{}-{}-{n}",
                std::process::id(),
                now_ms()
            ));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(&base).unwrap();
            Self { path: base }
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn list_items(env: &AgentEnv) -> Vec<Value> {
        list_with_env(env)["sessions"].as_array().cloned().unwrap_or_default()
    }

    fn find_item<'a>(items: &'a [Value], tool: &str, sid: &str) -> &'a Value {
        items
            .iter()
            .find(|s| s["tool"] == tool && s["sid"] == sid)
            .unwrap_or_else(|| panic!("未找到会话 {tool} / {sid}"))
    }

    fn claude_fixture(home: &Path, session: &str, lines: &[&str]) -> PathBuf {
        let path = home
            .join(".claude")
            .join("projects")
            .join("E--proj")
            .join(format!("{session}.jsonl"));
        write_file(&path, &format!("{}\n", lines.join("\n")));
        path
    }

    #[test]
    fn set_workspace_claude_rewrites_cwd_and_moves_bucket() {
        let tmp = TempHome::new("ws-claude");
        let env = AgentEnv::at(&tmp.path);
        let file = claude_fixture(
            &tmp.path,
            "sess-w",
            &[
                r#"{"type":"user","sessionId":"sess-w","cwd":"E:/work/old","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"改工作目录"}}"#,
                r#"{"type":"assistant","sessionId":"sess-w","cwd":"E:/work/old","timestamp":"2026-01-02T03:04:06Z","message":{"role":"assistant","content":[{"type":"text","text":"好"}]}}"#,
            ],
        );
        let side = tmp.path.join(".claude/projects/E--proj/sess-w");
        write_file(&side.join("sub.txt"), "x");

        let r = set_workspace_with_env(&env, "claude-code", "sess-w", "E:/work/new").unwrap();
        assert_eq!(r["unchanged"], false);
        assert_eq!(r["previousWorkspace"], "E:/work/old");
        assert!(r["backup"].as_str().is_some());
        assert!(r["steps"].as_array().unwrap().len() >= 2);
        assert!(!file.exists());
        assert!(!side.exists());

        let new_bucket = tmp.path.join(".claude/projects").join(project_slug("E:/work/new"));
        let new_file = new_bucket.join("sess-w.jsonl");
        assert!(new_file.is_file());
        let raw = fs::read_to_string(&new_file).unwrap();
        assert_eq!(raw.matches("\"cwd\":\"E:/work/new\"").count(), 2);
        assert!(new_bucket.join("sess-w").join("sub.txt").is_file());

        let items = list_items(&env);
        assert_eq!(find_item(&items, "claude-code", "sess-w")["projectDir"], "E:/work/new");

        // 与当前目录只是写法不同（大小写 / 斜杠 / 尾斜杠）：不改动任何文件
        let again = set_workspace_with_env(&env, "claude-code", "sess-w", "e:\\work\\new\\").unwrap();
        assert_eq!(again["unchanged"], true);
        assert!(again["backup"].is_null());
    }

    #[test]
    fn set_workspace_accepts_compound_key_from_space_cascade() {
        let tmp = TempHome::new("ws-compound-key");
        let env = AgentEnv::at(&tmp.path);
        let file = claude_fixture(
            &tmp.path,
            "sess-w",
            &[
                r#"{"type":"user","sessionId":"sess-w","cwd":"E:/work/old","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"空间迁移"}}"#,
            ],
        );
        // 空间级联层传入 `tool|sid` 复合键，应与纯 sid 行为一致。
        let r = set_workspace_with_env(&env, "claude-code", "claude-code|sess-w", "E:/work/new").unwrap();
        assert_eq!(r["unchanged"], false);
        assert_eq!(r["sid"], "sess-w");
        assert_eq!(r["previousWorkspace"], "E:/work/old");
        assert!(!file.exists());
        let new_file = tmp
            .path
            .join(".claude/projects")
            .join(project_slug("E:/work/new"))
            .join("sess-w.jsonl");
        assert!(new_file.is_file());
        assert!(fs::read_to_string(&new_file).unwrap().contains("E:/work/new"));

        // 平台前缀不匹配时明确拒绝，不误改任何文件。
        let err = set_workspace_with_env(&env, "claude-code", "codex|sess-w", "E:/work/other").unwrap_err();
        assert!(err.contains("平台不匹配"), "{err}");
    }

    #[test]
    fn set_workspace_rewrites_jsonl_and_sqlite_tools() {
        let tmp = TempHome::new("ws-misc");
        let env = AgentEnv::at(&tmp.path);

        // Codex：session_meta.payload.cwd
        let rollout_dir = tmp.path.join(".codex/sessions/2026/01/02");
        let rollout = rollout_dir.join("rollout-2026-01-02T03-04-05-11111111-2222-3333-4444-555555555555.jsonl");
        write_file(
            &rollout,
            &[
                r#"{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{"id":"cd-w","cwd":"E:/work/codex-old","source":"cli"}}"#,
                r#"{"timestamp":"2026-01-02T03:04:06Z","type":"turn_context","payload":{"cwd":"E:/work/codex-old"}}"#,
            ]
            .join("\n"),
        );
        set_workspace_with_env(&env, "codex", "cd-w", "E:/work/codex-new").unwrap();
        let raw = fs::read_to_string(&rollout).unwrap();
        assert_eq!(raw.matches("E:/work/codex-new").count(), 2);
        assert!(!raw.contains("codex-old"));

        // Copilot CLI：workspace.yaml + events.jsonl（目录不变）
        let sid = "0cb916db-0000-4000-8000-000000000009";
        let cdir = tmp.path.join(".copilot/session-state").join(sid);
        write_file(&cdir.join("workspace.yaml"), &format!("id: {sid}\ncwd: E:/work/copilot-old\nname: cp\n"));
        write_file(
            &cdir.join("events.jsonl"),
            r#"{"type":"session.start","data":{"sessionId":"0cb916db-0000-4000-8000-000000000009","context":{"cwd":"E:/work/copilot-old"}}}"#,
        );
        set_workspace_with_env(&env, "copilot-cli", sid, "E:/work/copilot-new").unwrap();
        assert!(fs::read_to_string(cdir.join("workspace.yaml")).unwrap().contains("cwd: E:/work/copilot-new"));
        assert!(fs::read_to_string(cdir.join("events.jsonl")).unwrap().contains("E:/work/copilot-new"));

        // OpenCode / Hermes / MiniMax / ZCode：各自的 SQLite 列
        let oc_db = tmp.path.join(".local/share/opencode/opencode.db");
        let conn = sqlite_fixture(
            &oc_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER);\
             INSERT INTO session VALUES ('oc-w','OpenCode','E:/work/oc-old',1,2);",
        );
        drop(conn);
        set_workspace_with_env(&env, "opencode", "oc-w", "E:/work/oc-new").unwrap();
        let conn = Connection::open(&oc_db).unwrap();
        let v: String = conn.query_row("SELECT directory FROM session WHERE id='oc-w'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "E:/work/oc-new");

        let h_db = tmp.path.join(".hermes/state.db");
        let conn = sqlite_fixture(
            &h_db,
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT, cwd TEXT, directory TEXT, started_at REAL);\
             INSERT INTO sessions (id,title,cwd,started_at) VALUES ('h-w','Hermes','E:/work/h-old',1);\
             CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, timestamp REAL);",
        );
        drop(conn);
        set_workspace_with_env(&env, "hermes", "h-w", "E:/work/h-new").unwrap();
        let conn = Connection::open(&h_db).unwrap();
        let v: String = conn.query_row("SELECT cwd FROM sessions WHERE id='h-w'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "E:/work/h-new");

        let mc_db = tmp.path.join(".minimax/v2/sqlite/runtime-state.sqlite");
        let conn = sqlite_fixture(
            &mc_db,
            "CREATE TABLE local_runtime_sessions (session_id TEXT, title TEXT, workspace_dir TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, visibility TEXT, archived INTEGER, parent_session_id TEXT, session_kind TEXT);\
             INSERT INTO local_runtime_sessions VALUES ('mc-w','MiniMax','E:/work/mc-old',1,2,'visible',0,NULL,'interactive');\
             CREATE TABLE local_runtime_message_rows (session_id TEXT, role TEXT, data_json TEXT, created_at_ms INTEGER);",
        );
        drop(conn);
        set_workspace_with_env(&env, "mcode", "mc-w", "E:/work/mc-new").unwrap();
        let conn = Connection::open(&mc_db).unwrap();
        let v: String = conn
            .query_row("SELECT workspace_dir FROM local_runtime_sessions WHERE session_id='mc-w'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "E:/work/mc-new");

        let z_db = tmp.path.join(".zcode/cli/db/db.sqlite");
        let conn = sqlite_fixture(
            &z_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER, time_deleted INTEGER, parent_id TEXT, task_type TEXT);\
             INSERT INTO session VALUES ('z-w','ZCode','E:/work/z-old',1,2,NULL,NULL,'interactive');",
        );
        drop(conn);
        set_workspace_with_env(&env, "zcode", "z-w", "E:/work/z-new").unwrap();
        let conn = Connection::open(&z_db).unwrap();
        let v: String = conn.query_row("SELECT directory FROM session WHERE id='z-w'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "E:/work/z-new");

        // Pi：仅改写 JSONL 头部 cwd，文件位置不变
        let pi_file = tmp.path.join(".pi/agent/sessions/p/pi-w.jsonl");
        write_file(
            &pi_file,
            &[
                r#"{"type":"session","id":"pi-w","cwd":"E:/work/pi-old","timestamp":"2026-02-01T10:00:00Z","version":2}"#,
                r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"Pi 会话"}}"#,
            ]
            .join("\n"),
        );
        set_workspace_with_env(&env, "pi", "pi-w", "E:/work/pi-new").unwrap();
        assert!(pi_file.is_file());
        let raw = fs::read_to_string(&pi_file).unwrap();
        assert!(raw.contains("\"cwd\":\"E:/work/pi-new\""));
        assert!(raw.contains("Pi 会话"));
    }

    #[test]
    fn set_workspace_gemini_kimi_dsh_and_grok() {
        let tmp = TempHome::new("ws-move");
        let env = AgentEnv::at(&tmp.path);

        // Gemini CLI：按 sha256(新目录) 搬到新的 tmp 桶并更新 .project_root
        let chats = tmp.path.join(".gemini/tmp/projhash/chats");
        write_file(
            &chats.join("session-g-1.json"),
            r#"{"sessionId":"g-1","startTime":"2026-01-02T03:04:05Z","lastUpdated":"2026-01-02T03:05:00Z","messages":[{"type":"user","content":"Gemini 会话"}]}"#,
        );
        write_file(&tmp.path.join(".gemini/tmp/projhash/.project_root"), "E:/work/g-old\n");
        let r = set_workspace_with_env(&env, "gemini-cli", "g-1", "E:/work/g-new").unwrap();
        assert_eq!(r["unchanged"], false);
        let new_proj = tmp.path.join(".gemini/tmp").join(sha256_hex("E:/work/g-new"));
        assert!(new_proj.join("chats/session-g-1.json").is_file());
        assert_eq!(fs::read_to_string(new_proj.join(".project_root")).unwrap().trim(), "E:/work/g-new");
        assert!(!chats.join("session-g-1.json").exists());
        let items = list_items(&env);
        assert_eq!(find_item(&items, "gemini-cli", "g-1")["projectDir"], "E:/work/g-new");

        // Kimi Code：改写 state.json 的 cwd（目录不变）
        let kdir = tmp.path.join(".kimi-code/sessions/ws1/kimi-w");
        write_file(
            &kdir.join("state.json"),
            r#"{"title":"Kimi 会话","cwd":"E:/work/k-old","createdAt":"2026-02-01T10:00:00Z","updatedAt":"2026-02-01T10:01:00Z"}"#,
        );
        write_file(&kdir.join("agents/main/wire.jsonl"), "");
        set_workspace_with_env(&env, "kimi", "kimi-w", "E:/work/k-new").unwrap();
        let state = read_json_file(&kdir.join("state.json")).unwrap();
        assert_eq!(state["cwd"], "E:/work/k-new");
        assert_eq!(state["title"], "Kimi 会话");
        assert!(kdir.join("agents/main/wire.jsonl").is_file());

        // DSH：改写 zstd 压缩会话头里的 cwd，仍可被扫描与读取正文
        let ddir = tmp.path.join(".dsh/sessions/proj1/dsh-w");
        fs::create_dir_all(&ddir).unwrap();
        let text = concat!(
            "{\"type\":\"session\",\"id\":\"dsh-w\",\"cwd\":\"E:/work/d-old\",\"createdAt\":1767225600000}\n",
            "{\"type\":\"user/message\",\"time\":1767225601000,\"data\":{\"id\":\"u1\",\"content\":\"DSH 问题\",\"source\":{\"kind\":\"user\"}}}\n",
        );
        fs::write(
            ddir.join("session.v1.jsonl.zstd"),
            zstd::stream::encode_all(text.as_bytes(), 1).unwrap(),
        )
        .unwrap();
        set_workspace_with_env(&env, "dsh", "dsh-w", "E:/work/d-new").unwrap();
        let bytes = fs::read(ddir.join("session.v1.jsonl.zstd")).unwrap();
        let decoded = String::from_utf8(zstd::stream::decode_all(bytes.as_slice()).unwrap()).unwrap();
        assert!(decoded.contains("\"cwd\":\"E:/work/d-new\""));
        assert!(decoded.contains("DSH 问题"));
        let items = list_items(&env);
        let dsh = find_item(&items, "dsh", "dsh-w");
        assert_eq!(dsh["projectDir"], "E:/work/d-new");
        let tr = transcript_with_env(&env, "dsh", "dsh-w", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["DSH 问题".to_string()]);

        // Grok Build：summary.json 的 info.cwd
        let gdir = tmp.path.join(".grok/sessions/g-1");
        write_file(
            &gdir.join("summary.json"),
            r#"{"info":{"id":"gk-1","cwd":"E:/work/gk-old"},"last_active_at":"2026-02-01T10:00:00Z"}"#,
        );
        write_file(&gdir.join("chat_history.jsonl"), "");
        set_workspace_with_env(&env, "grokbuild", "gk-1", "E:/work/gk-new").unwrap();
        let summary = read_json_file(&gdir.join("summary.json")).unwrap();
        assert_eq!(summary["info"]["cwd"], "E:/work/gk-new");
        assert_eq!(summary["info"]["id"], "gk-1");
    }

    #[test]
    fn set_workspace_rejects_antigravity_and_missing_session() {
        let tmp = TempHome::new("ws-err");
        let env = AgentEnv::at(&tmp.path);
        let err = set_workspace_with_env(&env, "agy", "any", "E:/work/x").unwrap_err();
        assert!(err.contains("不保存工作目录"), "err={err}");
        let err = set_workspace_with_env(&env, "codex", "missing", "E:/work/x").unwrap_err();
        assert!(err.contains("未找到会话文件"), "err={err}");
        let err = set_workspace_with_env(&env, "codex", "missing", "   ").unwrap_err();
        assert!(err.contains("工作目录不能为空"), "err={err}");
        assert!(set_workspace_with_env(&env, "nope", "x", "E:/work/x").is_err());
    }

    #[test]
    fn set_workspace_prechecks_move_conflicts_before_writing() {
        let tmp = TempHome::new("ws-conflict");
        let env = AgentEnv::at(&tmp.path);

        // Claude：目标桶已有同名主文件 → 报错且源会话文件 / 内容保持原样（不会先改写 cwd）
        let src = claude_fixture(
            &tmp.path,
            "sess-c",
            &[r#"{"type":"user","sessionId":"sess-c","cwd":"E:/work/old","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"冲突测试"}}"#],
        );
        let before = fs::read_to_string(&src).unwrap();
        let side = tmp.path.join(".claude/projects/E--proj/sess-c");
        write_file(&side.join("keep.txt"), "side");
        let dest_bucket = tmp.path.join(".claude/projects").join(project_slug("E:/work/new"));
        // 冲突文件带不同 sessionId，避免扫描时与源会话产生同 sid 歧义（遍历顺序随文件系统变化）
        write_file(
            &dest_bucket.join("sess-c.jsonl"),
            r#"{"type":"user","sessionId":"sess-occupied","cwd":"E:/work/other"}"#,
        );

        let err = set_workspace_with_env(&env, "claude-code", "sess-c", "E:/work/new").unwrap_err();
        assert!(err.contains("已存在同名会话文件"), "err={err}");
        assert_eq!(fs::read_to_string(&src).unwrap(), before);
        assert!(side.join("keep.txt").is_file());

        // 主文件不冲突但目标桶已有同名侧目录 → 同样在写入前报错，源文件与侧目录都不动
        fs::remove_file(dest_bucket.join("sess-c.jsonl")).unwrap();
        fs::create_dir_all(dest_bucket.join("sess-c")).unwrap();
        let err = set_workspace_with_env(&env, "claude-code", "sess-c", "E:/work/new").unwrap_err();
        assert!(err.contains("已存在同名会话侧目录"), "err={err}");
        assert_eq!(fs::read_to_string(&src).unwrap(), before);
        assert!(side.join("keep.txt").is_file());
        assert!(!dest_bucket.join("sess-c.jsonl").exists());

        // Gemini：目标桶已有同名会话文件 → 报错且不创建新桶 .project_root、不移动旧文件
        let old_chats = tmp.path.join(".gemini/tmp/projhash/chats");
        write_file(
            &old_chats.join("session-g-1.json"),
            r#"{"sessionId":"g-1","startTime":"2026-01-02T03:04:05Z","lastUpdated":"2026-01-02T03:05:00Z","messages":[{"type":"user","content":"Gemini 会话"}]}"#,
        );
        write_file(&tmp.path.join(".gemini/tmp/projhash/.project_root"), "E:/work/g-old\n");
        let new_proj = tmp.path.join(".gemini/tmp").join(sha256_hex("E:/work/g-new"));
        write_file(&new_proj.join("chats/session-g-1.json"), "occupied");

        let err = set_workspace_with_env(&env, "gemini-cli", "g-1", "E:/work/g-new").unwrap_err();
        assert!(err.contains("已存在同名会话文件"), "err={err}");
        assert!(old_chats.join("session-g-1.json").is_file());
        assert_eq!(
            fs::read_to_string(tmp.path.join(".gemini/tmp/projhash/.project_root")).unwrap().trim(),
            "E:/work/g-old"
        );
        assert!(!new_proj.join(".project_root").exists());

        // 清掉冲突后可以正常改写并搬移
        fs::remove_file(new_proj.join("chats/session-g-1.json")).unwrap();
        set_workspace_with_env(&env, "gemini-cli", "g-1", "E:/work/g-new").unwrap();
        assert!(new_proj.join("chats/session-g-1.json").is_file());
        assert!(new_proj.join(".project_root").is_file());
    }

    #[test]
    fn set_workspace_fails_when_no_underlying_field_or_row_updated() {
        let tmp = TempHome::new("ws-noop");
        let scanned = |tool: &'static str, sid: &str, path: PathBuf, moves: Vec<PathBuf>| Scanned {
            tool,
            sid: sid.to_string(),
            raw_title: String::new(),
            project_dir: None,
            created_at: 0,
            last_active_at: 0,
            resume_command: None,
            read_path: path,
            move_paths: moves,
        };

        // SQLite：列不存在 / 行不存在时必须报错，不能静默返回成功
        let m_db = tmp.path.join("mcode.db");
        let conn = sqlite_fixture(
            &m_db,
            "CREATE TABLE local_runtime_sessions (session_id TEXT, title TEXT);",
        );
        drop(conn);
        let err = apply_mcode_workspace(&scanned("mcode", "m-1", m_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("local_runtime_sessions.workspace_dir"), "err={err}");

        let z_db = tmp.path.join("zcode.db");
        let conn = sqlite_fixture(
            &z_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT);",
        );
        drop(conn);
        let err = apply_zcode_workspace(&scanned("zcode", "missing-row", z_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("session.directory"), "err={err}");

        let h_db = tmp.path.join("hermes.db");
        let conn = sqlite_fixture(&h_db, "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT);");
        drop(conn);
        let err = apply_hermes_workspace(&scanned("hermes", "h-1", h_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("sessions.cwd"), "err={err}");

        let o_db = tmp.path.join("opencode.db");
        let conn = sqlite_fixture(
            &o_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT);",
        );
        drop(conn);
        let err = apply_opencode_workspace(&scanned("opencode", "o-1", o_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("session.directory"), "err={err}");

        let c_db = tmp.path.join("openclaw.sqlite");
        let conn = sqlite_fixture(
            &c_db,
            "CREATE TABLE transcript_events (session_id TEXT, event_json TEXT, event_zstd BLOB);",
        );
        drop(conn);
        let err = apply_openclaw_workspace(&scanned("openclaw", "c-1", c_db, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("OpenClaw"), "err={err}");

        // 文件型：缺少可改字段 / 关键文件时同样报错
        let pi_file = tmp.path.join("pi.jsonl");
        write_file(&pi_file, r#"{"type":"session","id":"p-1"}"#);
        let err = apply_pi_workspace(&scanned("pi", "p-1", pi_file, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("Pi"), "err={err}");

        let dsh_dir = tmp.path.join("dsh-session");
        write_file(
            &dsh_dir.join("session.v1.jsonl"),
            "{\"type\":\"session\",\"id\":\"d-1\"}\n",
        );
        let err = apply_dsh_workspace(
            &scanned("dsh", "d-1", dsh_dir.join("session.v1.jsonl"), vec![dsh_dir.clone()]),
            "E:/work/x",
        )
        .unwrap_err();
        assert!(err.contains("DSH"), "err={err}");

        let grok_file = tmp.path.join("grok/sessions/gk-1/chat_history.jsonl");
        write_file(&grok_file, "");
        let err = apply_grok_workspace(&scanned("grokbuild", "gk-1", grok_file, vec![]), "E:/work/x")
            .unwrap_err();
        assert!(err.contains("summary.json"), "err={err}");
    }

    #[test]
    fn claude_list_metadata_and_custom_title_pin() {
        let tmp = TempHome::new("claude");
        let env = AgentEnv::at(&tmp.path);
        let file = claude_fixture(
            &tmp.path,
            "sess-1",
            &[
                r#"{"type":"file-history-snapshot","messageId":"m0"}"#,
                r#"{"type":"user","sessionId":"sess-1","cwd":"E:/work/demo","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"帮我梳理一下这个项目的会话管理"}}"#,
                r#"{"type":"assistant","sessionId":"sess-1","cwd":"E:/work/demo","timestamp":"2026-01-02T03:04:10Z","message":{"role":"assistant","content":[{"type":"text","text":"好的，我先看看。"}]}}"#,
            ],
        );

        let payload = list_with_env(&env);
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        let s = &items[0];
        assert_eq!(s["tool"], "claude-code");
        assert_eq!(s["toolName"], "Claude Code");
        assert_eq!(s["sid"], "sess-1");
        assert_eq!(s["title"], "帮我梳理一下这个项目的会话管理");
        assert_eq!(s["projectDir"], "E:/work/demo");
        assert_eq!(s["projectName"], "demo");
        assert_eq!(s["resumeCommand"], "claude --resume sess-1");
        assert!(s["createdAt"].as_i64().unwrap() > 0);
        assert!(s["deletedAt"].is_null());
        assert_eq!(payload["tools"][0]["id"], "claude-code");
        assert_eq!(payload["tools"][0]["count"], 1);

        // 重命名 + 置顶
        let r = update_with_env(&env, "claude-code", "sess-1", &json!({ "title": "  我改的标题  ", "pin": true })).unwrap();
        assert_eq!(r["customTitle"], "我改的标题");
        assert_eq!(r["pinned"], true);
        let items = list_items(&env);
        let s = find_item(&items, "claude-code", "sess-1");
        assert_eq!(s["title"], "我改的标题");
        assert_eq!(s["customTitle"], "我改的标题");
        assert_eq!(s["rawTitle"], "帮我梳理一下这个项目的会话管理");
        assert_eq!(s["pinned"], true);

        // 清空标题回退到默认标题
        update_with_env(&env, "claude-code", "sess-1", &json!({ "title": "   " })).unwrap();
        let items = list_items(&env);
        let s = find_item(&items, "claude-code", "sess-1");
        assert_eq!(s["title"], "帮我梳理一下这个项目的会话管理");
        assert!(s["customTitle"].is_null());
        assert_eq!(s["pinned"], true);

        // 原始文件未被改写
        let raw = fs::read_to_string(&file).unwrap();
        assert!(!raw.contains("我改的标题"));
    }

    #[test]
    fn claude_custom_title_record_and_relocated_cwd() {
        let tmp = TempHome::new("claude-tags");
        let env = AgentEnv::at(&tmp.path);
        claude_fixture(
            &tmp.path,
            "sess-tag",
            &[
                r#"{"type":"user","sessionId":"sess-tag","cwd":"E:/old","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"原始提问"}}"#,
                r#"{"type":"custom-title","sessionId":"sess-tag","customTitle":"扩展里改的名字"}"#,
                r#"{"type":"ai-title","sessionId":"sess-tag","aiTitle":"AI 标题"}"#,
                r#"{"type":"relocated","sessionId":"sess-tag","relocatedCwd":"E:/new/place"}"#,
                r#"{"type":"assistant","sessionId":"sess-tag","timestamp":"2026-01-02T03:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":"完成"}]}}"#,
            ],
        );
        let items = list_items(&env);
        let s = find_item(&items, "claude-code", "sess-tag");
        assert_eq!(s["rawTitle"], "扩展里改的名字");
        assert_eq!(s["projectDir"], "E:/new/place");
    }

    #[test]
    fn claude_soft_delete_restore_and_hard_delete_with_backup() {
        let tmp = TempHome::new("claude-del");
        let env = AgentEnv::at(&tmp.path);
        let file = claude_fixture(
            &tmp.path,
            "sess-del",
            &[
                r#"{"type":"user","sessionId":"sess-del","cwd":"E:/work/demo","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"要被删除的会话"}}"#,
            ],
        );
        // 旁边还有会话侧目录（subagents 等）
        let side = tmp.path.join(".claude/projects/E--proj/sess-del");
        write_file(&side.join("subagents/agent-1.jsonl"), "{}\n");
        let key = "claude-code|sess-del".to_string();

        // 先自定义标题，确认回收站里保留
        update_with_env(&env, "claude-code", "sess-del", &json!({ "title": "保留的标题" })).unwrap();

        // 软删
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(r["failed"].as_array().unwrap().is_empty());
        assert!(!file.exists());
        assert!(!side.exists());
        let trash_dir = tmp.path.join(".nexum/trash/agent-sessions/claude-code/sess-del");
        assert!(trash_dir.is_dir());
        let mut trash_files: Vec<String> = fs::read_dir(&trash_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        trash_files.sort();
        assert!(trash_files.contains(&"sess-del.jsonl".to_string()));

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let s = find_item(&items, "claude-code", "sess-del");
        assert_eq!(s["title"], "保留的标题");
        assert!(s["deletedAt"].as_i64().unwrap() > 0);
        assert_eq!(s["id"], key);

        // 回收站里也能读正文
        let tr = transcript_with_env(&env, "claude-code", "sess-del", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 1);
        let msgs = tr["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["text"], "要被删除的会话");

        // 恢复
        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(file.is_file());
        assert!(side.join("subagents/agent-1.jsonl").is_file());
        assert!(!trash_dir.exists());
        let items = list_items(&env);
        let s = find_item(&items, "claude-code", "sess-del");
        assert!(s["deletedAt"].is_null());
        assert_eq!(s["title"], "保留的标题");

        // 再次软删后彻底删除
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        let r = delete_with_env(&env, std::slice::from_ref(&key), true).unwrap();
        assert_eq!(r["changed"], 1);
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        assert!(backup.is_dir());
        assert!(backup.join("sess-del.jsonl").is_file());
        assert!(backup.join("sess-del/subagents/agent-1.jsonl").is_file());
        assert!(backup.join("manifest.json").is_file());
        assert!(!file.exists());
        assert!(!trash_dir.exists());
        let state = load_state(&env.state_path);
        assert!(!state.sessions.contains_key(&key));
        assert!(list_items(&env).is_empty());
    }

    #[test]
    fn claude_transcript_paginates_latest_first() {
        let tmp = TempHome::new("claude-page");
        let env = AgentEnv::at(&tmp.path);
        let mut lines: Vec<String> = Vec::new();
        for i in 0..130 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let content = if i == 129 {
                // 超长单条消息不截断
                "长".repeat(30_000)
            } else {
                format!("第 {i} 条消息")
            };
            lines.push(format!(
                r#"{{"type":"{role}","sessionId":"sess-page","cwd":"E:/p","timestamp":"2026-01-02T03:04:{:02}Z","message":{{"role":"{role}","content":"{content}"}}}}"#,
                i % 60
            ));
        }
        let joined = lines.join("\n");
        claude_fixture(&tmp.path, "sess-page", &[&joined]);

        // 默认页：最新 60 条
        let p = transcript_with_env(&env, "claude-code", "sess-page", None, None).unwrap();
        assert_eq!(p["found"], true);
        assert_eq!(p["totalMessages"], 130);
        assert_eq!(p["count"], 60);
        assert_eq!(p["hasMore"], true);
        assert_eq!(p["nextCursor"], 70);
        let msgs = p["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["seq"], 70);
        assert_eq!(msgs[59]["seq"], 129);
        assert_eq!(msgs[59]["text"].as_str().unwrap().chars().count(), 30_000);

        // 再往前一页
        let p = transcript_with_env(&env, "claude-code", "sess-page", Some(70), None).unwrap();
        assert_eq!(p["count"], 60);
        assert_eq!(p["hasMore"], true);
        assert_eq!(p["nextCursor"], 10);
        assert_eq!(p["messages"][0]["seq"], 10);

        // 最后一页
        let p = transcript_with_env(&env, "claude-code", "sess-page", Some(10), None).unwrap();
        assert_eq!(p["count"], 10);
        assert_eq!(p["hasMore"], false);
        assert!(p["nextCursor"].is_null());
        assert_eq!(p["messages"][0]["seq"], 0);

        // 未知会话返回 found=false，不报错
        let p = transcript_with_env(&env, "claude-code", "missing", None, None).unwrap();
        assert_eq!(p["found"], false);
        assert!(p["messages"].as_array().unwrap().is_empty());
    }

    #[test]
    fn claude_subagent_files_are_ignored() {
        let tmp = TempHome::new("claude-sub");
        let env = AgentEnv::at(&tmp.path);
        let sub = tmp
            .path
            .join(".claude/projects/E--proj/sess-main/subagents/agent-abc.jsonl");
        write_file(
            &sub,
            r#"{"type":"user","sessionId":"sub","cwd":"E:/x","message":{"role":"user","content":"子代理"}}"#,
        );
        write_file(
            &tmp.path.join(".claude/projects/E--proj/journal.jsonl"),
            r#"{"type":"user","sessionId":"j","message":{"role":"user","content":"journal"}}"#,
        );
        assert!(list_items(&env).is_empty());
    }

    #[test]
    fn codex_list_and_transcript() {
        let tmp = TempHome::new("codex");
        let env = AgentEnv::at(&tmp.path);
        let sid = "019cc369-bd7c-7891-b371-7b20b4fe0b18";
        write_file(
            &tmp.path.join(".codex/session_index.jsonl"),
            &format!(r#"{{"id":"{sid}","thread_name":"线程里改的标题"}}"#),
        );
        let rollout = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join(format!("rollout-2026-01-02T03-04-05-{sid}.jsonl"));
        write_file(
            &rollout,
            &format!(
                "{}\n{}\n{}\n{}\n",
                format_args!(
                    r#"{{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{{"id":"{sid}","cwd":"E:/work/codex-demo","timestamp":"2026-01-02T03:04:05Z"}}}}"#
                ),
                r##"{"timestamp":"2026-01-02T03:04:06Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for E:\\work"}]}}"##,
                r#"{"timestamp":"2026-01-02T03:04:07Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Codex 里的第一个提问"}]}}"#,
                r#"{"timestamp":"2026-01-02T03:04:09Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Codex 的回答"}]}}"#,
            ),
        );
        // 子代理线程应被忽略
        let sub = tmp.path.join(".codex/sessions/2026/01/02/rollout-sub.jsonl");
        write_file(
            &sub,
            r#"{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{"id":"sub-id","cwd":"E:/x","source":{"subagent":"x"}}}"#,
        );

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let s = find_item(&items, "codex", sid);
        assert_eq!(s["title"], "线程里改的标题");
        assert_eq!(s["projectDir"], "E:/work/codex-demo");
        assert_eq!(s["resumeCommand"], format!("codex resume {sid}"));

        let tr = transcript_with_env(&env, "codex", sid, None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 2);
        let msgs = tr["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[0]["text"], "Codex 里的第一个提问");
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[1]["text"], "Codex 的回答");
    }

    #[test]
    fn codex_trash_syncs_session_index_and_restore() {
        let tmp = TempHome::new("codex-trash-index");
        let env = AgentEnv::at(&tmp.path);
        let sid = "019cc369-bd7c-7891-b371-7b20b4fe0b18";
        let other = "019cc369-bd7c-7891-b371-7b20b4fe0b19";
        let index = tmp.path.join(".codex/session_index.jsonl");
        write_file(
            &index,
            &format!(
                "{{\"id\":\"{sid}\",\"thread_name\":\"待迁移的会话\"}}\n{{\"id\":\"{other}\",\"thread_name\":\"保留的会话\"}}\n"
            ),
        );
        let rollout = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join(format!("rollout-2026-01-02T03-04-05-{sid}.jsonl"));
        write_file(
            &rollout,
            &format!(
                "{}\n{}\n",
                format_args!(
                    r#"{{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{{"id":"{sid}","cwd":"E:/work/codex-demo","timestamp":"2026-01-02T03:04:05Z"}}}}"#
                ),
                r#"{"timestamp":"2026-01-02T03:04:07Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"提问"}]}}"#,
            ),
        );

        let key = format!("codex|{sid}");
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1, "{r}");
        assert!(!rollout.exists());
        let idx = fs::read_to_string(&index).unwrap();
        assert!(!idx.contains(sid), "软删后 session_index 不应再包含该会话：{idx}");
        assert!(idx.contains(other), "其它会话的索引必须保留：{idx}");
        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        assert!(items[0]["deletedAt"].as_i64().is_some());
        assert_eq!(items[0]["title"], "待迁移的会话");
        assert_eq!(
            items[0]["sourcePath"],
            rollout.to_string_lossy().replace('/', "\\")
        );

        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1, "{r}");
        assert!(rollout.exists());
        let idx = fs::read_to_string(&index).unwrap();
        assert!(idx.contains(&format!("\"id\":\"{sid}\"")), "恢复后应补回索引：{idx}");
        assert!(idx.contains("待迁移的会话"), "恢复后应补回标题：{idx}");
        assert!(idx.contains(other));
        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        assert!(items[0]["deletedAt"].is_null());

        // 原位置被占用时恢复失败：不得补回索引行，也不能把回收站条目误清掉
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        write_file(&rollout, "占位文件");
        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 0, "{r}");
        assert_eq!(r["failed"].as_array().unwrap().len(), 1);
        let idx = fs::read_to_string(&index).unwrap();
        assert!(!idx.contains(&format!("\"id\":\"{sid}\"")), "恢复失败不应补回索引：{idx}");
        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        assert!(items[0]["deletedAt"].as_i64().is_some());
    }

    #[test]
    fn codex_zstd_rollout_list_transcript_and_workspace() {
        let tmp = TempHome::new("codex-zstd");
        let env = AgentEnv::at(&tmp.path);
        let sid = "019eacf3-c1fd-77c2-8205-79b59c396245";
        let dir = tmp.path.join(".codex/sessions/2026/06/09");
        fs::create_dir_all(&dir).unwrap();
        let rollout = dir.join(format!("rollout-2026-06-09T23-15-16-{sid}.jsonl.zst"));
        let text = format!(
            "{}\n{}\n{}\n{}\n",
            format_args!(
                r#"{{"timestamp":"2026-06-09T23:15:16Z","type":"session_meta","payload":{{"id":"{sid}","cwd":"E:/work/codex-old","source":"cli"}}}}"#
            ),
            r#"{"timestamp":"2026-06-09T23:15:16Z","type":"turn_context","payload":{"cwd":"E:/work/codex-old"}}"#,
            r#"{"timestamp":"2026-06-09T23:15:17Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"压缩会话里的提问"}]}}"#,
            r#"{"timestamp":"2026-06-09T23:15:18Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"压缩会话里的回答"}]}}"#,
        );
        fs::write(&rollout, zstd::stream::encode_all(text.as_bytes(), 1).unwrap()).unwrap();

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let s = find_item(&items, "codex", sid);
        assert_eq!(s["projectDir"], "E:/work/codex-old");
        assert_eq!(s["title"], "压缩会话里的提问");

        let tr = transcript_with_env(&env, "codex", sid, None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(tr["messages"][0]["text"], "压缩会话里的提问");
        assert_eq!(tr["messages"][1]["text"], "压缩会话里的回答");

        // 修改工作目录后仍保持 zstd 压缩格式，且解码后 cwd 已更新
        set_workspace_with_env(&env, "codex", sid, "E:/work/codex-new").unwrap();
        let decoded = zstd_decode(&fs::read(&rollout).unwrap()).unwrap();
        let decoded = String::from_utf8(decoded).unwrap();
        assert_eq!(decoded.matches("E:/work/codex-new").count(), 2);
        assert!(!decoded.contains("codex-old"));
        assert!(codex_zstd_path(&rollout));
        assert_eq!(list_items(&env).len(), 1);
    }

    #[test]
    fn gemini_list_and_jsonl_replay() {
        let tmp = TempHome::new("gemini");
        let env = AgentEnv::at(&tmp.path);
        let chats = tmp.path.join(".gemini/tmp/projhash/chats");
        write_file(&tmp.path.join(".gemini/tmp/projhash/.project_root"), "E:/work/gemini-demo\n");
        write_file(
            &chats.join("session-2026-01-02T03-04-abc.json"),
            r#"{
              "sessionId": "gem-1",
              "startTime": "2026-01-02T03:04:05.000Z",
              "lastUpdated": "2026-01-02T03:05:00.000Z",
              "messages": [
                {"id":"m1","timestamp":"2026-01-02T03:04:05.000Z","type":"user","content":"Gemini 的第一个提问"},
                {"id":"m2","timestamp":"2026-01-02T03:04:08.000Z","type":"gemini","content":"Gemini 的回答"}
              ]
            }"#,
        );
        // 新版 JSONL：同 id 覆盖、$set 合并元数据
        write_file(
            &chats.join("session-2026-01-03T10-00-def.jsonl"),
            &[
                r#"{"sessionId":"gem-2","startTime":"2026-01-03T10:00:00Z","lastUpdated":"2026-01-03T10:01:00Z"}"#.to_string(),
                r#"{"id":"m1","type":"user","content":"旧提问","timestamp":"2026-01-03T10:00:01Z"}"#.to_string(),
                r#"{"id":"m2","type":"gemini","content":"旧回答","timestamp":"2026-01-03T10:00:02Z"}"#.to_string(),
                r#"{"id":"m1","type":"user","content":"被覆盖的提问","timestamp":"2026-01-03T10:00:03Z"}"#.to_string(),
                r#"{"$set":{"summary":"摘要"}}"#.to_string(),
            ]
            .join("\n"),
        );
        // 残留的旧 .json 不应与 .jsonl 重复列出
        write_file(
            &chats.join("session-2026-01-03T10-00-def.json"),
            r#"{"sessionId":"gem-2","messages":[]}"#,
        );

        let items = list_items(&env);
        assert_eq!(items.len(), 2);
        let s1 = find_item(&items, "gemini-cli", "gem-1");
        assert_eq!(s1["title"], "Gemini 的第一个提问");
        assert_eq!(s1["projectDir"], "E:/work/gemini-demo");
        assert_eq!(s1["resumeCommand"], "gemini --resume gem-1");

        let s2 = find_item(&items, "gemini-cli", "gem-2");
        assert_eq!(s2["title"], "被覆盖的提问");

        let tr = transcript_with_env(&env, "gemini-cli", "gem-2", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(tr["messages"][0]["text"], "被覆盖的提问");
        assert_eq!(tr["messages"][1]["text"], "旧回答");

        // 软删会连同同名旧 .json 一起移走
        let key = "gemini-cli|gem-2".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert!(!chats.join("session-2026-01-03T10-00-def.jsonl").exists());
        assert!(!chats.join("session-2026-01-03T10-00-def.json").exists());
        restore_with_env(&env, &[key]).unwrap();
        assert!(chats.join("session-2026-01-03T10-00-def.jsonl").exists());
        assert!(chats.join("session-2026-01-03T10-00-def.json").exists());
    }

    #[test]
    fn gemini_rewind_and_checkpoint() {
        let data = [
            r#"{"sessionId":"g","startTime":"2026-01-01T00:00:00Z"}"#,
            r#"{"id":"a","type":"user","content":"一"}"#,
            r#"{"id":"b","type":"gemini","content":"二"}"#,
            r#"{"id":"c","type":"user","content":"三"}"#,
            r#"{"$rewindTo":"b"}"#,
            r#"{"id":"d","type":"user","content":"新的三"}"#,
        ]
        .join("\n");
        let doc = parse_gemini_doc(&data).unwrap();
        let msgs = doc["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1]["id"], "d");

        let checkpoint = [
            r#"{"$set":{"messages":[{"id":"x","type":"user","content":"检查点"}]}}"#,
            r#"{"id":"y","type":"gemini","content":"之后"}"#,
        ]
        .join("\n");
        let doc = parse_gemini_doc(&checkpoint).unwrap();
        let msgs = doc["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["id"], "x");
    }

    #[test]
    fn copilot_list_transcript_and_delete_dir() {
        let tmp = TempHome::new("copilot");
        let env = AgentEnv::at(&tmp.path);
        let sid = "0cb916db-0000-4000-8000-000000000001";
        let dir = tmp.path.join(".copilot/session-state").join(sid);
        write_file(
            &dir.join("workspace.yaml"),
            &format!(
                "id: {sid}\ncwd: E:/work/copilot-demo\nname: Copilot 工作区\ncreated_at: 2026-01-02T03:04:05Z\nupdated_at: 2026-01-02T03:05:00Z\n"
            ),
        );
        write_file(
            &dir.join("events.jsonl"),
            &[
                format!(r#"{{"type":"session.start","timestamp":"2026-01-02T03:04:05Z","data":{{"sessionId":"{sid}","startTime":"2026-01-02T03:04:05Z","context":{{"cwd":"E:/work/copilot-demo"}}}}}}"#),
                r#"{"type":"user.message","timestamp":"2026-01-02T03:04:06Z","data":{"content":"Copilot 的提问"}}"#.to_string(),
                r#"{"type":"assistant.message","timestamp":"2026-01-02T03:04:09Z","data":{"content":"Copilot 的回答"}}"#.to_string(),
            ]
            .join("\n"),
        );

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let s = find_item(&items, "copilot-cli", sid);
        assert_eq!(s["title"], "Copilot 工作区");
        assert_eq!(s["projectName"], "copilot-demo");
        assert_eq!(s["resumeCommand"], format!("copilot --resume={sid}"));

        let tr = transcript_with_env(&env, "copilot-cli", sid, None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(tr["messages"][0]["text"], "Copilot 的提问");
        assert_eq!(tr["messages"][1]["text"], "Copilot 的回答");

        // 软删移动整个会话目录
        let key = format!("copilot-cli|{sid}");
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert!(!dir.exists());
        let trash = tmp.path.join(".nexum/trash/agent-sessions/copilot-cli").join(sid);
        assert!(trash.join("events.jsonl").is_file());
        assert!(trash.join("workspace.yaml").is_file());
        restore_with_env(&env, &[key]).unwrap();
        assert!(dir.join("events.jsonl").is_file());
        assert!(dir.join("workspace.yaml").is_file());
    }

    #[test]
    fn qoder_global_and_cn_resume_commands() {
        let tmp = TempHome::new("qoder");
        let env = AgentEnv::at(&tmp.path);
        write_file(
            &tmp.path.join(".qoder/projects/p/g-sess.jsonl"),
            r#"{"type":"user","sessionId":"g-sess","cwd":"E:/g","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"全球版提问"}}"#,
        );
        write_file(
            &tmp.path.join(".qoder-cn/projects/p/c-sess.jsonl"),
            r#"{"type":"user","sessionId":"c-sess","cwd":"E:/c","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"国内版提问"}}"#,
        );
        let items = list_items(&env);
        assert_eq!(items.len(), 2);
        let g = find_item(&items, "qoder-cli", "g-sess");
        assert_eq!(g["resumeCommand"], "qodercli --resume g-sess");
        let c = find_item(&items, "qoder-cli", "c-sess");
        assert_eq!(c["resumeCommand"], "qoderclicn --resume c-sess");
    }

    #[test]
    fn list_for_tool_only_reads_that_tool() {
        let tmp = TempHome::new("scope");
        let env = AgentEnv::at(&tmp.path);
        claude_fixture(
            &tmp.path,
            "claude-1",
            &[
                r#"{"type":"user","sessionId":"claude-1","cwd":"E:/work/claude","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"Claude 会话"}}"#,
            ],
        );
        let codex_file = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join("rollout-2026-01-02T03-04-05-codex-1.jsonl");
        write_file(
            &codex_file,
            concat!(
                r#"{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{"id":"codex-1","cwd":"E:/work/codex"}}"#,
                "\n",
                r#"{"timestamp":"2026-01-02T03:04:06Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Codex 会话"}]}}"#,
                "\n",
                r#"{"timestamp":"2026-01-02T03:04:07Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"收到"}]}}"#,
                "\n"
            ),
        );

        // 全量：两个工具都在
        let all = list_scoped_with_env(&env, None);
        assert_eq!(all["sessions"].as_array().unwrap().len(), 2);
        assert_eq!(all["tools"].as_array().unwrap().len(), TOOLS.len());

        // 只看 Claude Code
        let claude = list_scoped_with_env(&env, Some("claude-code"));
        let items = claude["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["tool"], "claude-code");
        assert_eq!(items[0]["sid"], "claude-1");
        let tools = claude["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["id"], "claude-code");
        assert_eq!(tools[0]["count"], 1);

        // 只看 Codex
        let codex = list_scoped_with_env(&env, Some("codex"));
        let items = codex["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["tool"], "codex");
        assert_eq!(items[0]["sid"], "codex-1");
        assert_eq!(codex["tools"][0]["id"], "codex");

        // 未知工具报错
        assert!(list_for(Some("not-a-tool")).is_err());
        let _ = env;
    }

    #[test]
    fn update_rejects_unknown_tool_and_empty_sid() {
        let tmp = TempHome::new("bad");
        let env = AgentEnv::at(&tmp.path);
        assert!(update_with_env(&env, "cursor", "x", &json!({ "pin": true })).is_err());
        assert!(update_with_env(&env, "claude-code", "  ", &json!({ "pin": true })).is_err());
        assert!(transcript_with_env(&env, "cursor", "x", None, None).is_err());
    }

    #[test]
    fn state_roundtrip_keeps_entries() {
        let tmp = TempHome::new("state");
        let env = AgentEnv::at(&tmp.path);
        update_with_env(&env, "codex", "s-1", &json!({ "title": "标题", "pin": true })).unwrap();
        let state = load_state(&env.state_path);
        let entry = state.sessions.get("codex|s-1").unwrap();
        assert_eq!(entry.custom_title.as_deref(), Some("标题"));
        assert!(entry.pinned);
        assert!(entry.pinned_at.is_some());
        // 取消置顶并清空标题后，状态条目应被清理
        update_with_env(&env, "codex", "s-1", &json!({ "title": "", "pin": false })).unwrap();
        assert!(load_state(&env.state_path).sessions.is_empty());
    }
    // -----------------------------------------------------------------------
    // cc-switch 对齐的 11 个新来源
    // -----------------------------------------------------------------------

    fn sqlite_fixture(path: &Path, sql: &str) -> Connection {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(sql).unwrap();
        conn
    }

    fn transcript_texts(tr: &Value) -> Vec<String> {
        tr["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap_or("").to_string())
            .collect()
    }

    #[test]
    fn tools_registry_covers_sixteen_sources() {
        assert_eq!(TOOLS.len(), 16);
        let ids: Vec<&str> = TOOLS.iter().map(|t| t.id).collect();
        for expected in [
            "claude-code", "codex", "gemini-cli", "copilot-cli", "qoder-cli", "opencode",
            "openclaw", "hermes", "pi", "omp", "mcode", "kimi", "dsh", "agy", "grokbuild", "zcode",
        ] {
            assert!(ids.contains(&expected), "缺少来源 {expected}");
        }
        let tmp = TempHome::new("registry");
        let env = AgentEnv::at(&tmp.path);
        let payload = list_scoped_with_env(&env, None);
        assert_eq!(payload["tools"].as_array().unwrap().len(), 16);
        for t in TOOLS {
            let one = list_scoped_with_env(&env, Some(t.id));
            assert_eq!(one["tools"].as_array().unwrap().len(), 1);
            assert_eq!(one["tools"][0]["id"], t.id);
            assert!(one["sessions"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn pi_and_omp_session_tree_activity_branch() {
        let tmp = TempHome::new("pi");
        let env = AgentEnv::at(&tmp.path);
        let pi_file = tmp.path.join(".pi/agent/sessions/E--proj/pi-1.jsonl");
        let pi_lines = [
            r#"{"type":"session","id":"pi-1","cwd":"E:/work/pi-demo","timestamp":"2026-02-01T10:00:00Z","version":2}"#,
            r#"{"type":"session_info","name":"Pi 显式会话名"}"#,
            r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":[{"type":"text","text":"帮我看看 pi 的会话树"}]}}"#,
            r#"{"type":"message","id":"m2","parentId":"m1","timestamp":"2026-02-01T10:00:02Z","message":{"role":"assistant","content":[{"type":"text","text":"好的"}]}}"#,
            r#"{"type":"message","id":"m3","parentId":"m1","timestamp":"2026-02-01T10:00:03Z","message":{"role":"user","content":[{"type":"text","text":"被放弃的分支"}]}}"#,
            r#"{"type":"message","id":"m4","parentId":"m2","timestamp":"2026-02-01T10:00:04Z","message":{"role":"assistant","content":[{"type":"toolCall","name":"bash"},{"type":"text","text":"活动分支的回复"}]}}"#,
        ];
        write_file(&pi_file, &format!("{}\n", pi_lines.join("\n")));

        let omp_file = tmp.path.join(".omp/agent/sessions/p/omp-1.jsonl");
        let omp_lines = [
            r#"{"type":"title","title":"OMP 显式标题"}"#,
            r#"{"type":"session","id":"omp-1","cwd":"E:/work/omp-demo","timestamp":"2026-02-01T11:00:00Z","version":2}"#,
            r#"{"type":"message","id":"a1","parentId":null,"timestamp":"2026-02-01T11:00:01Z","message":{"role":"user","content":"OMP 的问题"}}"#,
        ];
        write_file(&omp_file, &format!("{}\n", omp_lines.join("\n")));
        let artifacts = omp_file.with_extension("");
        write_file(&artifacts.join("artifact.txt"), "x");

        let items = list_items(&env);
        assert_eq!(items.len(), 2);
        let pi = find_item(&items, "pi", "pi-1");
        assert_eq!(pi["toolName"], "Pi");
        assert_eq!(pi["title"], "Pi 显式会话名");
        assert_eq!(pi["projectDir"], "E:/work/pi-demo");
        let resume = pi["resumeCommand"].as_str().unwrap();
        assert!(resume.starts_with("pi --session "));
        assert!(resume.ends_with("pi-1.jsonl"));
        let tr = transcript_with_env(&env, "pi", "pi-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 3);
        let texts = transcript_texts(&tr);
        assert_eq!(texts[0], "帮我看看 pi 的会话树");
        assert_eq!(texts[1], "好的");
        assert_eq!(texts[2], "[工具调用] bash\n\n活动分支的回复");
        assert!(!texts.iter().any(|t| t.contains("被放弃的分支")));

        let omp = find_item(&items, "omp", "omp-1");
        assert_eq!(omp["toolName"], "Oh My Pi");
        assert_eq!(omp["title"], "OMP 显式标题");
        assert!(omp["resumeCommand"].as_str().unwrap().starts_with("omp --resume "));
        let tr = transcript_with_env(&env, "omp", "omp-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 1);
        assert_eq!(transcript_texts(&tr)[0], "OMP 的问题");

        // 软删移动会话文件与产物目录，回收站里仍能读正文，恢复后原样回来
        let key = "omp|omp-1".to_string();
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!omp_file.exists());
        assert!(!artifacts.exists());
        let tr = transcript_with_env(&env, "omp", "omp-1", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 1);
        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(omp_file.is_file());
        assert!(artifacts.join("artifact.txt").is_file());
        let items = list_items(&env);
        assert!(find_item(&items, "omp", "omp-1")["deletedAt"].is_null());
    }

    #[test]
    fn pi_title_falls_back_to_first_user() {
        let tmp = TempHome::new("pi-title");
        let env = AgentEnv::at(&tmp.path);
        let file = tmp.path.join(".pi/agent/sessions/p/pi-2.jsonl");
        let lines = [
            r#"{"type":"session","id":"pi-2","cwd":"E:/work/pi-demo","timestamp":"2026-02-01T10:00:00Z","version":1}"#,
            r#"{"type":"message","timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"回退到首个提问"}}"#,
            r#"{"type":"message","timestamp":"2026-02-01T10:00:02Z","message":{"role":"assistant","content":"嗯"}}"#,
        ];
        write_file(&file, &format!("{}\n", lines.join("\n")));
        let items = list_items(&env);
        let pi = find_item(&items, "pi", "pi-2");
        assert_eq!(pi["title"], "回退到首个提问");
        let tr = transcript_with_env(&env, "pi", "pi-2", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
    }

    #[test]
    fn opencode_sqlite_and_json_sources_with_virtual_trash() {
        let tmp = TempHome::new("opencode");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".local/share/opencode/opencode.db");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER);
CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
CREATE TABLE part (id TEXT PRIMARY KEY, session_id TEXT, message_id TEXT, time_created INTEGER, data TEXT);
"#,
        );
        conn.execute(
            "INSERT INTO session VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params!["oc-db", "OpenCode 数据库会话", "E:/work/oc", 1767225600000i64, 1767225660000i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m1", "oc-db", 1767225601000i64, r#"{"role":"user"}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m2", "oc-db", 1767225602000i64, r#"{"role":"assistant"}"#],
        )
        .unwrap();
        for (id, mid, ts, data) in [
            ("p1", "m1", 1767225601100i64, r#"{"type":"text","text":"数据库里的问题"}"#),
            ("p2", "m2", 1767225602100i64, r#"{"type":"tool","tool":"read"}"#),
            ("p3", "m2", 1767225602200i64, r#"{"type":"text","text":"数据库里的回答"}"#),
        ] {
            conn.execute(
                "INSERT INTO part VALUES (?1,?2,?3,?4,?5)",
                rusqlite::params![id, "oc-db", mid, ts, data],
            )
            .unwrap();
        }
        drop(conn);

        let storage = tmp.path.join(".local/share/opencode/storage");
        let json_session = storage.join("session/proj-1/sess-json.json");
        write_file(
            &json_session,
            r#"{"id":"oc-json","title":"","directory":"E:/work/jsonproj","time":{"created":1767225600000,"updated":1767225660000}}"#,
        );
        let msg_dir = storage.join("message/oc-json");
        write_file(
            &msg_dir.join("msg-j1.json"),
            r#"{"id":"msg-j1","sessionId":"oc-json","role":"user","time":{"created":1767225601000}}"#,
        );
        let part_dir = storage.join("part/msg-j1");
        write_file(
            &part_dir.join("prt-j1.json"),
            r#"{"id":"prt-j1","messageId":"msg-j1","sessionId":"oc-json","type":"text","text":"JSON 来源的问题"}"#,
        );

        let payload = list_scoped_with_env(&env, Some("opencode"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let db_item = find_item(items, "opencode", "oc-db");
        assert_eq!(db_item["title"], "OpenCode 数据库会话");
        assert_eq!(db_item["projectDir"], "E:/work/oc");
        assert_eq!(db_item["resumeCommand"], "opencode -s oc-db");
        let json_item = find_item(items, "opencode", "oc-json");
        assert_eq!(json_item["title"], "jsonproj");

        let tr = transcript_with_env(&env, "opencode", "oc-db", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        let texts = transcript_texts(&tr);
        assert_eq!(texts[0], "数据库里的问题");
        assert_eq!(texts[1], "[工具调用] read\n\n数据库里的回答");
        let tr = transcript_with_env(&env, "opencode", "oc-json", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["JSON 来源的问题".to_string()]);

        // JSON 来源：软删移动会话文件、消息目录与 part 目录，恢复后原样回来
        let json_key = "opencode|oc-json".to_string();
        let r = delete_with_env(&env, std::slice::from_ref(&json_key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!json_session.exists());
        assert!(!msg_dir.exists());
        assert!(!part_dir.exists());
        let tr = transcript_with_env(&env, "opencode", "oc-json", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(transcript_texts(&tr), vec!["JSON 来源的问题".to_string()]);
        let r = restore_with_env(&env, std::slice::from_ref(&json_key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(json_session.is_file());
        assert!(msg_dir.join("msg-j1.json").is_file());
        assert!(part_dir.join("prt-j1.json").is_file());

        // SQLite 来源：虚拟回收站不改第三方数据库，彻底删除前备份再删库内记录
        let db_key = "opencode|oc-db".to_string();
        let r = delete_with_env(&env, std::slice::from_ref(&db_key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(db.is_file());
        let payload = list_scoped_with_env(&env, Some("opencode"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let trashed = find_item(items, "opencode", "oc-db");
        assert!(trashed["deletedAt"].as_i64().unwrap() > 0);
        assert_eq!(payload["tools"][0]["count"], 1);
        assert_eq!(payload["tools"][0]["trashCount"], 1);
        let tr = transcript_with_env(&env, "opencode", "oc-db", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 2);

        let r = restore_with_env(&env, std::slice::from_ref(&db_key)).unwrap();
        assert_eq!(r["changed"], 1);
        let items = list_items(&env);
        assert!(find_item(&items, "opencode", "oc-db")["deletedAt"].is_null());

        delete_with_env(&env, std::slice::from_ref(&db_key), false).unwrap();
        let r = delete_with_env(&env, std::slice::from_ref(&db_key), true).unwrap();
        assert_eq!(r["changed"], 1);
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        assert!(backup.join("opencode.db").is_file());
        assert!(backup.join("manifest.json").is_file());
        let state = load_state(&env.state_path);
        let entry = state.sessions.get(&db_key).unwrap();
        assert!(entry.hidden);
        assert!(entry.deleted_at.is_none());
        let conn = Connection::open(&db).unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM session WHERE id = 'oc-db'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM part WHERE session_id = 'oc-db'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        drop(conn);
        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let tr = transcript_with_env(&env, "opencode", "oc-db", None, None).unwrap();
        assert_eq!(tr["found"], false);
        // 已彻底删除的会话再次删除会明确报错
        let r = delete_with_env(&env, std::slice::from_ref(&db_key), true).unwrap();
        assert_eq!(r["changed"], 0);
        assert_eq!(r["failed"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn openclaw_sqlite_zstd_and_legacy_jsonl() {
        let tmp = TempHome::new("openclaw");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".openclaw/agents/main/agent/openclaw-agent.sqlite");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE session_windows (session_key TEXT, session_id TEXT, display_name TEXT, created_at INTEGER, updated_at INTEGER);
CREATE TABLE session_nodes (session_key TEXT, current_session_id TEXT, label TEXT, display_name TEXT, last_activity_at INTEGER);
CREATE TABLE transcript_events (session_id TEXT, seq INTEGER, event_json TEXT, event_zstd BLOB);
"#,
        );
        conn.execute(
            "INSERT INTO session_windows VALUES ('sk-1','claw-1','窗口旧名',1767225600000,1767225600000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_nodes VALUES ('sk-1','claw-1','节点标题',NULL,1767225660000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1,?2,?3,?4)",
            rusqlite::params![
                "claw-1",
                1,
                Some(r#"{"type":"session","id":"claw-1","cwd":"E:/work/claw"}"#),
                Option::<Vec<u8>>::None
            ],
        )
        .unwrap();
        let user_event = r#"{"type":"message","timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"OpenClaw 的问题"}}"#;
        let z = zstd::stream::encode_all(user_event.as_bytes(), 1).unwrap();
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1,?2,?3,?4)",
            rusqlite::params!["claw-1", 2, Option::<String>::None, Some(z)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transcript_events VALUES (?1,?2,?3,?4)",
            rusqlite::params![
                "claw-1",
                3,
                Some(r#"{"type":"message","timestamp":"2026-02-01T10:00:02Z","message":{"role":"assistant","content":"OpenClaw 的回答"}}"#),
                Option::<Vec<u8>>::None
            ],
        )
        .unwrap();
        drop(conn);

        let legacy = tmp.path.join(".openclaw/agents/main/sessions/legacy.jsonl");
        write_file(
            &legacy,
            &[
                r#"{"type":"session","id":"claw-json","cwd":"E:/work/claw2","timestamp":"2026-02-01T10:00:00Z"}"#,
                r#"{"type":"message","timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"OpenClaw 文件会话"}}"#,
            ]
            .join("\n"),
        );
        let dead = tmp.path.join(".openclaw/agents/main/sessions/x.jsonl.deleted.1.jsonl");
        write_file(
            &dead,
            r#"{"type":"session","id":"claw-dead","cwd":"E:/work/dead","timestamp":"2026-02-01T10:00:00Z"}"#,
        );

        let payload = list_scoped_with_env(&env, Some("openclaw"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let claw = find_item(items, "openclaw", "claw-1");
        assert_eq!(claw["title"], "节点标题");
        assert_eq!(claw["projectDir"], "E:/work/claw");
        assert!(claw["resumeCommand"].is_null());
        assert_eq!(claw["lastActiveAt"].as_i64().unwrap(), 1767225660000);
        let tr = transcript_with_env(&env, "openclaw", "claw-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(transcript_texts(&tr), vec!["OpenClaw 的问题".to_string(), "OpenClaw 的回答".to_string()]);

        let legacy_item = find_item(items, "openclaw", "claw-json");
        assert_eq!(legacy_item["title"], "OpenClaw 文件会话");
        assert_eq!(legacy_item["projectDir"], "E:/work/claw2");
        let tr = transcript_with_env(&env, "openclaw", "claw-json", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["OpenClaw 文件会话".to_string()]);
        assert!(items.iter().all(|i| i["sid"] != "claw-dead"));
    }

    #[test]
    fn hermes_sqlite_and_jsonl_with_virtual_trash() {
        let tmp = TempHome::new("hermes");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".hermes/state.db");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT, cwd TEXT, directory TEXT, started_at REAL, created_at REAL, last_activity_at REAL, ended_at REAL, updated_at REAL);
CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, role TEXT, content TEXT, timestamp REAL, active INTEGER DEFAULT 1, compacted INTEGER DEFAULT 0);
"#,
        );
        conn.execute(
            "INSERT INTO sessions (id,title,cwd,started_at,last_activity_at) VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params!["h-db", "Hermes 数据库会话", "E:/work/hermes", 1767225600.0f64, 1767225660.0f64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id,started_at) VALUES (?1,?2)",
            rusqlite::params!["h-db2", 1767225500.0f64],
        )
        .unwrap();
        let structured = format!("\u{0}json:{}", r#"[{"type":"text","text":"Hermes 的问题"}]"#);
        for (sid, role, content, ts, active, compacted) in [
            ("h-db", "user", structured.as_str(), 1767225601.0f64, 1i64, 0i64),
            ("h-db", "assistant", "Hermes 的回答", 1767225602.0f64, 1, 0),
            ("h-db", "user", "被停用的旧消息", 1767225603.0f64, 0, 0),
            ("h-db", "assistant", "压缩摘要", 1767225604.0f64, 0, 1),
            ("h-db2", "user", "请帮我整理 Hermes 会话", 1767225501.0f64, 1, 0),
        ] {
            conn.execute(
                "INSERT INTO messages (session_id,role,content,timestamp,active,compacted) VALUES (?1,?2,?3,?4,?5,?6)",
                rusqlite::params![sid, role, content, ts, active, compacted],
            )
            .unwrap();
        }
        drop(conn);

        let file = tmp.path.join(".hermes/sessions/h-file.jsonl");
        write_file(
            &file,
            &[
                r#"{"type":"session","id":"h-file","cwd":"E:/work/hermes-file","timestamp":"2026-02-01T10:00:00Z"}"#,
                r#"{"type":"message","timestamp":"2026-02-01T10:00:05Z","message":{"role":"user","content":"Hermes 文件会话"}}"#,
            ]
            .join("\n"),
        );

        let payload = list_scoped_with_env(&env, Some("hermes"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        let db_item = find_item(items, "hermes", "h-db");
        assert_eq!(db_item["title"], "Hermes 数据库会话");
        assert_eq!(db_item["projectDir"], "E:/work/hermes");
        assert!(db_item["resumeCommand"].is_null());
        let notitle = find_item(items, "hermes", "h-db2");
        assert_eq!(notitle["title"], "请帮我整理 Hermes 会话");
        let file_item = find_item(items, "hermes", "h-file");
        assert_eq!(file_item["title"], "Hermes 文件会话");
        assert_eq!(file_item["projectDir"], "E:/work/hermes-file");

        let tr = transcript_with_env(&env, "hermes", "h-db", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 3);
        assert_eq!(
            transcript_texts(&tr),
            vec!["Hermes 的问题".to_string(), "Hermes 的回答".to_string(), "压缩摘要".to_string()]
        );
        let tr = transcript_with_env(&env, "hermes", "h-file", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["Hermes 文件会话".to_string()]);

        let key = "hermes|h-db".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        let tr = transcript_with_env(&env, "hermes", "h-db", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 3);
        let r = delete_with_env(&env, std::slice::from_ref(&key), true).unwrap();
        assert_eq!(r["changed"], 1);
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        assert!(backup.join("state.db").is_file());
        let conn = Connection::open(&db).unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM sessions WHERE id = 'h-db'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages WHERE session_id = 'h-db'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        drop(conn);
        assert_eq!(list_items(&env).len(), 2);
        let tr = transcript_with_env(&env, "hermes", "h-db", None, None).unwrap();
        assert_eq!(tr["found"], false);
    }

    #[test]
    fn mcode_sqlite_sessions_and_transcript() {
        let tmp = TempHome::new("mcode");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".minimax/v2/sqlite/runtime-state.sqlite");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE local_runtime_sessions (session_id TEXT, title TEXT, workspace_dir TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, visibility TEXT, archived INTEGER, parent_session_id TEXT, session_kind TEXT);
CREATE TABLE local_runtime_message_rows (session_id TEXT, role TEXT, data_json TEXT, created_at_ms INTEGER);
"#,
        );
        for (sid, title, dir, vis, arch, parent, kind) in [
            ("mc-1", Some("MiniMax 会话"), Some("E:/work/mc"), "visible", 0, None, "interactive"),
            ("mc-hidden", Some("隐藏"), Some("E:/work/h"), "hidden", 0, None, "interactive"),
            ("mc-arch", Some("归档"), Some("E:/work/a"), "visible", 1, None, "interactive"),
            ("mc-child", Some("子会话"), Some("E:/work/c"), "visible", 0, Some("mc-1"), "interactive"),
            ("mc-peek", Some("窥探"), Some("E:/work/p"), "visible", 0, None, "peek"),
        ] {
            conn.execute(
                "INSERT INTO local_runtime_sessions VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                rusqlite::params![sid, title, dir, 1767225600000i64, 1767225660000i64, vis, arch, parent, kind],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO local_runtime_message_rows VALUES (?1,?2,?3,?4)",
            rusqlite::params![
                "mc-1",
                "user",
                r#"{"msg_content":[{"type":"text","text":"MCode 的问题"}]}"#,
                1767225601000i64
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows VALUES (?1,?2,?3,?4)",
            rusqlite::params!["mc-1", "assistant", r#"{"msg_content":"MCode 的回答"}"#, 1767225602000i64],
        )
        .unwrap();
        drop(conn);

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let mc = find_item(&items, "mcode", "mc-1");
        assert_eq!(mc["toolName"], "MiniMax Code");
        assert_eq!(mc["title"], "MiniMax 会话");
        assert_eq!(mc["projectDir"], "E:/work/mc");
        assert_eq!(mc["resumeCommand"], "mcode --session mc-1");
        let tr = transcript_with_env(&env, "mcode", "mc-1", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["MCode 的问题".to_string(), "MCode 的回答".to_string()]);

        let key = "mcode|mc-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        let payload = list_scoped_with_env(&env, Some("mcode"));
        assert_eq!(payload["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(payload["tools"][0]["trashCount"], 1);
        let r = delete_with_env(&env, std::slice::from_ref(&key), true).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(PathBuf::from(r["backup"].as_str().unwrap()).join("runtime-state.sqlite").is_file());
        let conn = Connection::open(&db).unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM local_runtime_sessions WHERE session_id = 'mc-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM local_runtime_message_rows WHERE session_id = 'mc-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
        assert!(list_items(&env).is_empty());
    }

    #[test]
    fn kimi_kode_session_dir_delete_restore() {
        let tmp = TempHome::new("kimi");
        let env = AgentEnv::at(&tmp.path);
        let dir = tmp.path.join(".kimi-code/sessions/ws1/kimi-1");
        write_file(
            &dir.join("state.json"),
            r#"{"title":"Kimi 会话","cwd":"E:/work/kimi","createdAt":"2026-02-01T10:00:00Z","updatedAt":"2026-02-01T10:01:00Z"}"#,
        );
        let wire = dir.join("agents/main/wire.jsonl");
        write_file(
            &wire,
            &[
                r#"{"type":"agent.message.appended","time":1767225601000,"message":{"message":{"role":"user","content":[{"type":"text","text":"Kimi 的问题"}]}}}"#,
                r#"{"type":"human.agent.message.appended","time":1767225602000,"message":{"message":{"role":"assistant","content":[{"type":"toolCall","name":"Bash"},{"type":"text","text":"Kimi 的回答"}]}}}"#,
            ]
            .join("\n"),
        );
        for (sid, state) in [
            ("kimi-child", r#"{"title":"子会话","archived":false,"custom":{"session_kind":"child"}}"#),
            ("kimi-arch", r#"{"title":"归档会话","archived":true}"#),
        ] {
            let other = tmp.path.join(".kimi-code/sessions/ws1").join(sid);
            write_file(&other.join("state.json"), state);
            write_file(&other.join("agents/main/wire.jsonl"), "");
        }

        let items = list_items(&env);
        assert_eq!(items.len(), 1);
        let kimi = find_item(&items, "kimi", "kimi-1");
        assert_eq!(kimi["toolName"], "Kimi Code");
        assert_eq!(kimi["title"], "Kimi 会话");
        assert_eq!(kimi["projectDir"], "E:/work/kimi");
        assert_eq!(kimi["resumeCommand"], "kimi --session kimi-1");
        let tr = transcript_with_env(&env, "kimi", "kimi-1", None, None).unwrap();
        assert_eq!(
            transcript_texts(&tr),
            vec!["Kimi 的问题".to_string(), "[工具调用] Bash\n\nKimi 的回答".to_string()]
        );

        let key = "kimi|kimi-1".to_string();
        let r = delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(!dir.exists());
        let trashed = tmp.path.join(".nexum/trash/agent-sessions/kimi/kimi-1");
        assert!(trashed.join("state.json").is_file());
        let tr = transcript_with_env(&env, "kimi", "kimi-1", None, None).unwrap();
        assert_eq!(tr["found"], true);
        let r = restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert_eq!(r["changed"], 1);
        assert!(wire.is_file());
        assert!(dir.join("state.json").is_file());
        let items = list_items(&env);
        assert!(find_item(&items, "kimi", "kimi-1")["deletedAt"].is_null());
    }

    #[test]
    fn dsh_multiframe_zstd_dedup_and_subagent_filter() {
        let tmp = TempHome::new("dsh");
        let env = AgentEnv::at(&tmp.path);
        let dir = tmp.path.join(".dsh/sessions/proj1/dsh-1");
        let part1 = concat!(
            "{\"type\":\"session\",\"id\":\"dsh-1\",\"cwd\":\"E:/work/dsh\",\"createdAt\":1767225600000}\n",
            "{\"type\":\"user/message\",\"time\":1767225601000,\"data\":{\"id\":\"u1\",\"content\":\"DSH 的问题\",\"source\":{\"kind\":\"user\"}}}\n",
            "{\"type\":\"assistant/message\",\"time\":1767225602000,\"data\":{\"message\":{\"id\":\"a1\",\"content\":[{\"type\":\"text\",\"text\":\"DSH 的回答\"}]}}}\n",
        );
        let part2 = concat!(
            "{\"type\":\"user/message\",\"time\":1767225603000,\"data\":{\"id\":\"u1\",\"content\":\"重复的问题\",\"source\":{\"kind\":\"user\"}}}\n",
            "{\"type\":\"user/message\",\"time\":1767225604000,\"surfaceOp\":{\"op\":\"replace\"},\"data\":{\"id\":\"u2\",\"content\":\"被替换的内容\"}}\n",
            "{\"type\":\"user/message\",\"time\":1767225605000,\"data\":{\"id\":\"u3\",\"content\":\"非用户注入\",\"source\":{\"kind\":\"system\"}}}\n",
            "{\"type\":\"user/message\",\"time\":1767225606000,\"data\":{\"id\":\"u4\",\"content\":\"半截",
        );
        let mut bytes = zstd::stream::encode_all(part1.as_bytes(), 1).unwrap();
        bytes.extend_from_slice(&zstd::stream::encode_all(part2.as_bytes(), 1).unwrap());
        let zstd_file = dir.join("session.v2.jsonl.zstd");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&zstd_file, &bytes).unwrap();
        write_file(
            &dir.join("session.v1.jsonl"),
            "{\"type\":\"session\",\"id\":\"dsh-1\",\"cwd\":\"E:/work/dsh\",\"createdAt\":1}\n{\"type\":\"user/message\",\"time\":2,\"data\":{\"id\":\"old\",\"content\":\"旧版本内容\",\"source\":{\"kind\":\"user\"}}}\n",
        );
        let legacy_dir = tmp.path.join(".dsh/sessions/proj2/session-legacy-1");
        let legacy_text = concat!(
            "{\"type\":\"session\",\"version\":0,\"id\":\"session-legacy-1\",\"createdAt\":1767225600000,\"cwd\":\"E:/work/dsh-legacy\",\"delegationDepth\":0}\n",
            "{\"type\":\"user/message\",\"seq\":1,\"time\":1767225601000,\"data\":{\"role\":\"user\",\"id\":\"lu1\",\"content\":[{\"type\":\"text\",\"text\":\"旧布局会话的问题\"}],\"source\":{\"kind\":\"user\"}}}\n",
            "{\"type\":\"assistant/message\",\"seq\":2,\"time\":1767225602000,\"data\":{\"message\":{\"id\":\"la1\",\"content\":[{\"type\":\"text\",\"text\":\"旧布局会话的回答\"}]}}}\n",
        );
        fs::create_dir_all(&legacy_dir).unwrap();
        fs::write(
            legacy_dir.join("session.jsonl.zstd"),
            zstd::stream::encode_all(legacy_text.as_bytes(), 1).unwrap(),
        )
        .unwrap();
        for (sub, header) in [
            ("sub-1", r#"{"type":"session","id":"dsh-sub","origin":"subagent","createdAt":1}"#),
            ("sub-2", r#"{"type":"session","id":"dsh-deep","delegationDepth":2,"createdAt":1}"#),
        ] {
            let p = tmp.path.join(".dsh/sessions/proj1").join(sub).join("session.v1.jsonl");
            write_file(
                &p,
                &format!(
                    "{}\n{}\n",
                    header,
                    r#"{"type":"user/message","time":2,"data":{"id":"x","content":"子代理内容","source":{"kind":"user"}}}"#
                ),
            );
        }

        let items = list_items(&env);
        assert_eq!(items.len(), 2);
        let legacy = find_item(&items, "dsh", "session-legacy-1");
        assert_eq!(legacy["title"], "旧布局会话的问题");
        assert_eq!(legacy["projectDir"], "E:/work/dsh-legacy");
        let legacy_tr = transcript_with_env(&env, "dsh", "session-legacy-1", None, None).unwrap();
        assert_eq!(
            transcript_texts(&legacy_tr),
            vec!["旧布局会话的问题".to_string(), "旧布局会话的回答".to_string()]
        );
        let dsh = find_item(&items, "dsh", "dsh-1");
        assert_eq!(dsh["toolName"], "DeepSeek Harness");
        assert_eq!(dsh["title"], "DSH 的问题");
        assert_eq!(dsh["projectDir"], "E:/work/dsh");
        assert!(dsh["resumeCommand"].is_null());
        let tr = transcript_with_env(&env, "dsh", "dsh-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(transcript_texts(&tr), vec!["DSH 的问题".to_string(), "DSH 的回答".to_string()]);

        let key = "dsh|dsh-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert!(!dir.exists());
        restore_with_env(&env, std::slice::from_ref(&key)).unwrap();
        assert!(zstd_file.is_file());
        assert_eq!(list_items(&env).len(), 2);
    }

    #[test]
    fn antigravity_transcript_and_grok_build_sessions() {
        let tmp = TempHome::new("agy-grok");
        let env = AgentEnv::at(&tmp.path);
        let transcript = tmp
            .path
            .join(".gemini/antigravity/brain/agy-1/.system_generated/logs/transcript_full.jsonl");
        write_file(
            &transcript,
            &[
                r#"{"type":"USER_INPUT","content":"<USER_REQUEST>打开项目并检查</USER_REQUEST>","created_at":"2026-02-01T10:00:00Z"}"#,
                r#"{"type":"PLANNER_RESPONSE","content":"好的，开始检查。","created_at":"2026-02-01T10:00:05Z"}"#,
                r#"{"type":"SYSTEM_MESSAGE","content":"系统消息"}"#,
                r#"{"type":"GREP_SEARCH","content":"工具输出噪声","source":"MODEL","created_at":"2026-02-01T10:00:06Z"}"#,
                r#"{"type":"PLANNER_RESPONSE","thinking":"内部思考","content":"","source":"MODEL","tool_calls":[{"name":"list_dir"}],"created_at":"2026-02-01T10:00:07Z"}"#,
            ]
            .join("\n"),
        );
        let bad = tmp
            .path
            .join(".gemini/antigravity/brain/bad_name/.system_generated/logs/transcript_full.jsonl");
        write_file(&bad, r#"{"type":"USER_INPUT","content":"坏目录"}"#);

        let grok_dir = tmp.path.join(".grok/sessions/proj/grok-1");
        write_file(
            &grok_dir.join("summary.json"),
            r#"{"info":{"id":"grok-1","cwd":"E:/work/grok"},"generated_title":"Grok 会话","created_at":"2026-02-01T10:00:00Z","last_active_at":"2026-02-01T10:05:00Z"}"#,
        );
        write_file(
            &grok_dir.join("chat_history.jsonl"),
            &[
                r#"{"type":"system","content":"系统提示"}"#,
                r#"{"type":"user","timestamp":"2026-02-01T10:00:01Z","content":"Grok 的问题"}"#,
                r#"{"type":"assistant","content":"Grok 的回答"}"#,
            ]
            .join("\n"),
        );
        let archived_dir = tmp.path.join(".grok/archived_sessions/old/grok-2");
        write_file(
            &archived_dir.join("summary.json"),
            r#"{"info":{"id":"grok-2","cwd":"E:/work/grok-old"},"session_summary":"归档的 Grok 会话","created_at":"2026-01-01T00:00:00Z"}"#,
        );
        write_file(
            &archived_dir.join("chat_history.jsonl"),
            r#"{"type":"user","content":"归档里的问题"}"#,
        );

        let items = list_items(&env);
        assert_eq!(items.len(), 3);
        let agy = find_item(&items, "agy", "agy-1");
        assert_eq!(agy["toolName"], "Antigravity");
        assert_eq!(agy["title"], "打开项目并检查");
        assert!(agy["projectDir"].is_null());
        assert_eq!(agy["resumeCommand"], "agy --conversation=agy-1");
        let tr = transcript_with_env(&env, "agy", "agy-1", None, None).unwrap();
        assert_eq!(
            transcript_texts(&tr),
            vec![
                "打开项目并检查".to_string(),
                "好的，开始检查。".to_string(),
                "内部思考\n\n[工具调用] list_dir".to_string(),
            ]
        );
        assert!(items.iter().all(|i| !i["sid"].as_str().unwrap().contains("bad_name")));

        let grok = find_item(&items, "grokbuild", "grok-1");
        assert_eq!(grok["toolName"], "Grok Build");
        assert_eq!(grok["title"], "Grok 会话");
        assert_eq!(grok["projectDir"], "E:/work/grok");
        assert_eq!(grok["resumeCommand"], "grok --resume grok-1");
        let tr = transcript_with_env(&env, "grokbuild", "grok-1", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["Grok 的问题".to_string(), "Grok 的回答".to_string()]);
        let archived = find_item(&items, "grokbuild", "grok-2");
        assert_eq!(archived["title"], "归档的 Grok 会话");
        assert_eq!(archived["projectDir"], "E:/work/grok-old");
        let tr = transcript_with_env(&env, "grokbuild", "grok-2", None, None).unwrap();
        assert_eq!(transcript_texts(&tr), vec!["归档里的问题".to_string()]);

        // AGY 软删移动对话记录文件并恢复
        let agy_key = "agy|agy-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&agy_key), false).unwrap();
        assert!(!transcript.exists());
        restore_with_env(&env, std::slice::from_ref(&agy_key)).unwrap();
        assert!(transcript.is_file());

        // Grok 会话整目录移动与恢复
        let grok_key = "grokbuild|grok-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&grok_key), false).unwrap();
        assert!(!grok_dir.exists());
        restore_with_env(&env, std::slice::from_ref(&grok_key)).unwrap();
        assert!(grok_dir.join("summary.json").is_file());
        assert!(grok_dir.join("chat_history.jsonl").is_file());
    }

    #[test]
    fn zcode_filtered_sessions_and_virtual_trash() {
        let tmp = TempHome::new("zcode");
        let env = AgentEnv::at(&tmp.path);
        let db = tmp.path.join(".zcode/cli/db/db.sqlite");
        let conn = sqlite_fixture(
            &db,
            r#"
CREATE TABLE session (id TEXT, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER, time_deleted INTEGER, parent_id TEXT, task_type TEXT);
CREATE TABLE message (id TEXT, session_id TEXT, sequence INTEGER, data TEXT);
CREATE TABLE part (message_id TEXT, session_id TEXT, sequence INTEGER, data TEXT);
"#,
        );
        for (id, title, dir, td, parent, kind) in [
            ("zc-1", Some("ZCode 会话"), Some("E:/work/zc"), None, None, "interactive"),
            ("zc-plain", None, Some("E:/work/zc-plain"), None, None, "interactive"),
            ("zc-deleted", Some("已删"), Some("E:/x"), Some(1767225700000i64), None, "interactive"),
            ("zc-sub", Some("子任务"), Some("E:/x"), None, Some("zc-1"), "subagent"),
            ("zc-archive", Some("归档"), Some("E:/x"), None, None, "archive"),
            ("zc-fork", Some("分支会话"), Some("E:/work/zc"), None, Some("zc-1"), "fork"),
        ] {
            conn.execute(
                "INSERT INTO session VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                rusqlite::params![id, title, dir, 1767225600000i64, 1767225660000i64, td, parent, kind],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m1", "zc-1", 1i64, r#"{"role":"user","time":{"created":1767225601000}}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m2", "zc-1", 2i64, r#"{"role":"assistant","time":{"created":1767225602000}}"#],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES (?1,?2,?3,?4)",
            rusqlite::params!["m3", "zc-1", 3i64, r#"{"role":"system"}"#],
        )
        .unwrap();
        for (mid, seq, data) in [
            ("m1", 1i64, r#"{"type":"text","text":"ZCode 的问题"}"#),
            ("m2", 1i64, r#"{"type":"tool","tool":"edit"}"#),
            ("m2", 2i64, r#"{"type":"text","text":"ZCode 的回答"}"#),
        ] {
            conn.execute(
                "INSERT INTO part VALUES (?1,?2,?3,?4)",
                rusqlite::params![mid, "zc-1", seq, data],
            )
            .unwrap();
        }
        drop(conn);

        let payload = list_scoped_with_env(&env, Some("zcode"));
        let items = payload["sessions"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        let zc = find_item(items, "zcode", "zc-1");
        assert_eq!(zc["toolName"], "ZCode");
        assert_eq!(zc["title"], "ZCode 会话");
        assert_eq!(zc["projectDir"], "E:/work/zc");
        assert!(zc["resumeCommand"].is_null());
        let plain = find_item(items, "zcode", "zc-plain");
        assert_eq!(plain["title"], "zc-plain");
        assert!(items.iter().any(|i| i["sid"] == "zc-fork"));
        assert!(items.iter().all(|i| !["zc-deleted", "zc-sub", "zc-archive"].contains(&i["sid"].as_str().unwrap())));

        let tr = transcript_with_env(&env, "zcode", "zc-1", None, None).unwrap();
        assert_eq!(tr["totalMessages"], 2);
        assert_eq!(
            transcript_texts(&tr),
            vec!["ZCode 的问题".to_string(), "[工具调用] edit\n\nZCode 的回答".to_string()]
        );

        let key = "zcode|zc-1".to_string();
        delete_with_env(&env, std::slice::from_ref(&key), false).unwrap();
        assert!(db.is_file());
        let payload = list_scoped_with_env(&env, Some("zcode"));
        assert_eq!(payload["sessions"].as_array().unwrap().len(), 3);
        assert_eq!(payload["tools"][0]["trashCount"], 1);
        let tr = transcript_with_env(&env, "zcode", "zc-1", None, None).unwrap();
        assert_eq!(tr["found"], true);
        assert_eq!(tr["totalMessages"], 2);

        let r = delete_with_env(&env, std::slice::from_ref(&key), true).unwrap();
        assert_eq!(r["changed"], 1);
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        assert!(backup.join("db.sqlite").is_file());
        let conn = Connection::open(&db).unwrap();
        for (table, col, val) in [
            ("session", "id", "zc-1"),
            ("message", "session_id", "zc-1"),
            ("part", "session_id", "zc-1"),
        ] {
            let sql = format!("SELECT COUNT(*) FROM {table} WHERE {col} = ?1");
            let left: i64 = conn.query_row(&sql, [val], |r| r.get(0)).unwrap();
            assert_eq!(left, 0, "{table} 未清理");
        }
        drop(conn);
        let state = load_state(&env.state_path);
        assert!(state.sessions.get(&key).unwrap().hidden);
        let payload = list_scoped_with_env(&env, Some("zcode"));
        assert_eq!(payload["sessions"].as_array().unwrap().len(), 2);
        let tr = transcript_with_env(&env, "zcode", "zc-1", None, None).unwrap();
        assert_eq!(tr["found"], false);
    }

    // -----------------------------------------------------------------------
    // 重命名写回（原生字段 vs 本地覆盖层）
    // -----------------------------------------------------------------------

    #[test]
    fn set_title_native_writeback_jsonl_tools_and_overlay_fallback() {
        let tmp = TempHome::new("title-jsonl");
        let env = AgentEnv::at(&tmp.path);

        // 能力契约：3 个无标题字段的工具走覆盖层，其余 13 个原生写回
        for tool in ["claude-code", "qoder-cli", "codex", "copilot-cli", "opencode", "openclaw", "hermes", "pi", "omp", "mcode", "kimi", "grokbuild", "zcode"] {
            assert_eq!(title_write_mode(tool), "native", "{tool}");
        }
        for tool in ["gemini-cli", "dsh", "agy"] {
            assert_eq!(title_write_mode(tool), "overlay", "{tool}");
        }

        // Claude Code：追加 custom-title 记录写回，清除时移除记录；旧的本地覆盖层被清掉
        let claude = claude_fixture(
            &tmp.path,
            "claude-t",
            &[r#"{"type":"user","sessionId":"claude-t","cwd":"E:/work/claude","timestamp":"2026-01-02T03:04:05Z","message":{"role":"user","content":"Claude 首条提问"}}"#],
        );
        update_with_env(&env, "claude-code", "claude-t", &json!({ "title": "旧本地覆盖" })).unwrap();
        assert_eq!(find_item(&list_items(&env), "claude-code", "claude-t")["title"], "旧本地覆盖");
        let r = set_title_with_env(&env, "claude-code", "claude-t", "Claude 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(r["backup"].as_str().is_some_and(|p| Path::new(p).is_dir()));
        assert!(fs::read_to_string(&claude).unwrap().contains("custom-title"));
        assert_eq!(find_item(&list_items(&env), "claude-code", "claude-t")["title"], "Claude 原生标题");
        // 原生写回成功后本地覆盖层被清空
        assert!(!load_state(&env.state_path).sessions.contains_key("claude-code|claude-t"));
        let r = set_title_with_env(&env, "claude-code", "claude-t", "").unwrap();
        assert_eq!(r["native"], true);
        assert!(!fs::read_to_string(&claude).unwrap().contains("custom-title"));
        assert_eq!(find_item(&list_items(&env), "claude-code", "claude-t")["title"], "Claude 首条提问");
        // 再清一次：没有可删记录也不报错
        let r = set_title_with_env(&env, "claude-code", "claude-t", "  ").unwrap();
        assert_eq!(r["native"], true);

        // Pi：追加 session_info 记录写回，清除后回退首条提问
        let pi_file = tmp.path.join(".pi/agent/sessions/p/pi-t.jsonl");
        write_file(
            &pi_file,
            &[
                r#"{"type":"session","id":"pi-t","cwd":"E:/work/pi","timestamp":"2026-02-01T10:00:00Z","version":2}"#,
                r#"{"type":"message","id":"m1","parentId":null,"timestamp":"2026-02-01T10:00:01Z","message":{"role":"user","content":"Pi 首条提问"}}"#,
            ]
            .join("\n"),
        );
        let r = set_title_with_env(&env, "pi", "pi-t", "Pi 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(fs::read_to_string(&pi_file).unwrap().contains("\"session_info\""));
        assert_eq!(find_item(&list_items(&env), "pi", "pi-t")["title"], "Pi 原生标题");
        set_title_with_env(&env, "pi", "pi-t", "").unwrap();
        assert!(!fs::read_to_string(&pi_file).unwrap().contains("session_info"));
        assert_eq!(find_item(&list_items(&env), "pi", "pi-t")["title"], "Pi 首条提问");

        // Codex：更新 session_index.jsonl 的 thread_name（没有记录时追加）
        let sid = "019cc369-bd7c-7891-b371-7b20b4fe0b19";
        let rollout = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join(format!("rollout-2026-01-02T03-04-05-{sid}.jsonl"));
        write_file(
            &rollout,
            &[
                format!(r#"{{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{{"id":"{sid}","cwd":"E:/work/codex","source":"cli"}}}}"#).as_str(),
                r#"{"timestamp":"2026-01-02T03:04:07Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Codex 首条提问"}]}}"#,
            ]
            .join("\n"),
        );
        let index = tmp.path.join(".codex/session_index.jsonl");
        write_file(&index, &format!("{{\"id\":\"{sid}\",\"thread_name\":\"旧线程名\"}}\n"));
        let r = set_title_with_env(&env, "codex", sid, "Codex 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(fs::read_to_string(&index).unwrap().contains("\"thread_name\":\"Codex 原生标题\""));
        assert_eq!(find_item(&list_items(&env), "codex", sid)["title"], "Codex 原生标题");
        // 备份包含 session_index.jsonl 与 rollout 两个文件（外加 manifest.json）
        let backup = PathBuf::from(r["backup"].as_str().unwrap());
        let backup_names: Vec<String> = fs::read_dir(&backup)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(backup_names.iter().any(|n| n == "session_index.jsonl"), "{backup_names:?}");
        assert!(backup_names.iter().any(|n| n == "manifest.json"), "{backup_names:?}");
        assert_eq!(backup_names.len(), 3);
        set_title_with_env(&env, "codex", sid, "").unwrap();
        assert!(!fs::read_to_string(&index).unwrap().contains("thread_name"));
        assert_eq!(find_item(&list_items(&env), "codex", sid)["title"], "Codex 首条提问");
        let sid2 = "019cc369-bd7c-7891-b371-7b20b4fe0b20";
        let rollout2 = tmp
            .path
            .join(".codex/sessions/2026/01/02")
            .join(format!("rollout-2026-01-02T03-04-05-{sid2}.jsonl"));
        write_file(
            &rollout2,
            &format!(r#"{{"timestamp":"2026-01-02T03:04:05Z","type":"session_meta","payload":{{"id":"{sid2}","cwd":"E:/work/codex2","source":"cli"}}}}"#),
        );
        set_title_with_env(&env, "codex", sid2, "Codex 追加标题").unwrap();
        assert!(fs::read_to_string(&index).unwrap().contains("\"id\":\"019cc369-bd7c-7891-b371-7b20b4fe0b20\",\"thread_name\":\"Codex 追加标题\""));
        assert_eq!(find_item(&list_items(&env), "codex", sid2)["title"], "Codex 追加标题");

        // Copilot CLI：workspace.yaml 的 name 字段
        let cp_sid = "0cb916db-0000-4000-8000-000000000010";
        let cdir = tmp.path.join(".copilot/session-state").join(cp_sid);
        let ws = cdir.join("workspace.yaml");
        write_file(&ws, &format!("id: {cp_sid}\ncwd: E:/work/cp\nname: 旧名称\n"));
        write_file(
            &cdir.join("events.jsonl"),
            &[
                format!(r#"{{"type":"session.start","data":{{"sessionId":"{cp_sid}","context":{{"cwd":"E:/work/cp"}}}}}}"#).as_str(),
                r#"{"type":"user.message","timestamp":"2026-01-02T03:04:06Z","data":{"content":"Copilot 首条提问"}}"#,
            ]
            .join("\n"),
        );
        let r = set_title_with_env(&env, "copilot-cli", cp_sid, "Copilot 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(fs::read_to_string(&ws).unwrap().contains("name: Copilot 原生标题"));
        assert!(!fs::read_to_string(&ws).unwrap().contains("旧名称"));
        assert_eq!(find_item(&list_items(&env), "copilot-cli", cp_sid)["title"], "Copilot 原生标题");
        set_title_with_env(&env, "copilot-cli", cp_sid, "").unwrap();
        assert!(!fs::read_to_string(&ws).unwrap().contains("name:"));
        assert_eq!(find_item(&list_items(&env), "copilot-cli", cp_sid)["title"], "Copilot 首条提问");

        // Kimi：state.json 的 title
        let kdir = tmp.path.join(".kimi-code/sessions/ws1/kimi-t");
        write_file(
            &kdir.join("state.json"),
            r#"{"title":"Kimi 旧标题","cwd":"E:/work/kimi","createdAt":"2026-01-02T03:04:05Z","updatedAt":"2026-01-02T03:05:00Z"}"#,
        );
        write_file(&kdir.join("agents/main/wire.jsonl"), "{}\n");
        let r = set_title_with_env(&env, "kimi", "kimi-t", "Kimi 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let state: Value = serde_json::from_str(&fs::read_to_string(kdir.join("state.json")).unwrap()).unwrap();
        assert_eq!(state["title"], "Kimi 原生标题");
        assert_eq!(find_item(&list_items(&env), "kimi", "kimi-t")["title"], "Kimi 原生标题");
        set_title_with_env(&env, "kimi", "kimi-t", "").unwrap();
        let state: Value = serde_json::from_str(&fs::read_to_string(kdir.join("state.json")).unwrap()).unwrap();
        assert!(state.get("title").is_none());
        assert_eq!(find_item(&list_items(&env), "kimi", "kimi-t")["title"], "kimi");

        // Grok Build：summary.json 的 generated_title
        let gdir = tmp.path.join(".grok/sessions/g1");
        write_file(
            &gdir.join("summary.json"),
            r#"{"info":{"id":"grok-t","cwd":"E:/work/grok"},"generated_title":"Grok 旧标题","created_at":"2026-01-02T03:04:05Z","updated_at":"2026-01-02T03:05:00Z"}"#,
        );
        write_file(&gdir.join("chat_history.jsonl"), "{\"type\":\"user\",\"content\":\"Grok 提问\"}\n");
        let r = set_title_with_env(&env, "grokbuild", "grok-t", "Grok 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let summary: Value = serde_json::from_str(&fs::read_to_string(gdir.join("summary.json")).unwrap()).unwrap();
        assert_eq!(summary["generated_title"], "Grok 原生标题");
        assert_eq!(find_item(&list_items(&env), "grokbuild", "grok-t")["title"], "Grok 原生标题");
        set_title_with_env(&env, "grokbuild", "grok-t", "").unwrap();
        let summary: Value = serde_json::from_str(&fs::read_to_string(gdir.join("summary.json")).unwrap()).unwrap();
        assert!(summary.get("generated_title").is_none());
        assert_eq!(find_item(&list_items(&env), "grokbuild", "grok-t")["title"], "grok");

        // Hermes 旧版 JSONL：改写 session 头记录的 title
        let hj = tmp.path.join(".hermes/sessions/h-json.jsonl");
        write_file(
            &hj,
            &[
                r#"{"type":"session","id":"h-json","title":"Hermes 旧标题","cwd":"E:/work/hj","timestamp":"2026-01-02T03:04:05Z"}"#,
                r#"{"type":"message","message":{"role":"user","content":"Hermes 提问"},"timestamp":"2026-01-02T03:04:06Z"}"#,
            ]
            .join("\n"),
        );
        let r = set_title_with_env(&env, "hermes", "h-json", "Hermes 原生标题").unwrap();
        assert_eq!(r["native"], true);
        assert!(fs::read_to_string(&hj).unwrap().contains("\"title\":\"Hermes 原生标题\""));
        assert_eq!(find_item(&list_items(&env), "hermes", "h-json")["title"], "Hermes 原生标题");
        set_title_with_env(&env, "hermes", "h-json", "").unwrap();
        assert!(!fs::read_to_string(&hj).unwrap().contains("Hermes 旧标题"));
        assert_eq!(find_item(&list_items(&env), "hermes", "h-json")["title"], "Hermes 提问");

        // Gemini CLI：没有标题字段 → 本地覆盖层（native = false）
        write_file(
            &tmp.path.join(".gemini/tmp/projhash/chats/session-g-t.json"),
            r#"{"sessionId":"g-t","startTime":"2026-01-02T03:04:05Z","lastUpdated":"2026-01-02T03:05:00Z","messages":[{"type":"user","content":"Gemini 首条提问"}]}"#,
        );
        write_file(&tmp.path.join(".gemini/tmp/projhash/.project_root"), "E:/work/gem\n");
        let r = set_title_with_env(&env, "gemini-cli", "g-t", "Gemini 本地标题").unwrap();
        assert_eq!(r["native"], false);
        assert_eq!(r["customTitle"], "Gemini 本地标题");
        assert_eq!(find_item(&list_items(&env), "gemini-cli", "g-t")["title"], "Gemini 本地标题");
        let r = set_title_with_env(&env, "gemini-cli", "g-t", "").unwrap();
        assert_eq!(r["native"], false);
        assert!(r["customTitle"].is_null());
        assert_eq!(find_item(&list_items(&env), "gemini-cli", "g-t")["title"], "Gemini 首条提问");

        // OpenClaw 旧版 JSONL：没有标题字段 → 本地覆盖层
        write_file(
            &tmp.path.join(".openclaw/agents/a1/sessions/ow-legacy.jsonl"),
            &[
                r#"{"type":"session","id":"ow-legacy","cwd":"E:/work/ow","timestamp":"2026-01-02T03:04:05Z"}"#,
                r#"{"type":"message","timestamp":"2026-01-02T03:04:06Z","message":{"role":"user","content":"OpenClaw 旧会话提问"}}"#,
            ]
            .join("\n"),
        );
        let r = set_title_with_env(&env, "openclaw", "ow-legacy", "OpenClaw 本地标题").unwrap();
        assert_eq!(r["native"], false);
        assert_eq!(find_item(&list_items(&env), "openclaw", "ow-legacy")["title"], "OpenClaw 本地标题");
        set_title_with_env(&env, "openclaw", "ow-legacy", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "openclaw", "ow-legacy")["title"], "OpenClaw 旧会话提问");

        // 未找到会话（被回收 / sid 不存在）时原生写回报错，不静默成功
        let err = set_title_with_env(&env, "claude-code", "missing-sid", "x").unwrap_err();
        assert!(err.contains("未找到会话文件"), "err={err}");
    }

    #[test]
    fn set_title_native_writeback_sqlite_tools_and_missing_row_errors() {
        let tmp = TempHome::new("title-sqlite");
        let env = AgentEnv::at(&tmp.path);

        // OpenCode SQLite：session.title
        let oc_db = tmp.path.join(".local/share/opencode/opencode.db");
        let conn = sqlite_fixture(
            &oc_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER);\
             INSERT INTO session VALUES ('oc-t','OpenCode 旧标题','E:/work/ocdir',1,2);",
        );
        drop(conn);
        let r = set_title_with_env(&env, "opencode", "oc-t", "OpenCode 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&oc_db).unwrap();
        let title: String = conn.query_row("SELECT title FROM session WHERE id='oc-t'", [], |row| row.get(0)).unwrap();
        drop(conn);
        assert_eq!(title, "OpenCode 原生标题");
        assert_eq!(find_item(&list_items(&env), "opencode", "oc-t")["title"], "OpenCode 原生标题");
        set_title_with_env(&env, "opencode", "oc-t", "").unwrap();
        let conn = Connection::open(&oc_db).unwrap();
        let title: String = conn.query_row("SELECT title FROM session WHERE id='oc-t'", [], |row| row.get(0)).unwrap();
        drop(conn);
        assert_eq!(title, "");
        assert_eq!(find_item(&list_items(&env), "opencode", "oc-t")["title"], "ocdir");

        // OpenCode 旧版 JSON：title 字段
        let oc_json = tmp.path.join(".local/share/opencode/storage/session/p1/oc-json.json");
        write_file(
            &oc_json,
            r#"{"id":"oc-json","title":"旧 JSON 标题","directory":"E:/work/ocjson","time":{"created":1767323045000,"updated":1767323100000}}"#,
        );
        let r = set_title_with_env(&env, "opencode", "oc-json", "OpenCode JSON 标题").unwrap();
        assert_eq!(r["native"], true);
        let v: Value = serde_json::from_str(&fs::read_to_string(&oc_json).unwrap()).unwrap();
        assert_eq!(v["title"], "OpenCode JSON 标题");
        assert_eq!(find_item(&list_items(&env), "opencode", "oc-json")["title"], "OpenCode JSON 标题");
        set_title_with_env(&env, "opencode", "oc-json", "").unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&oc_json).unwrap()).unwrap();
        assert!(v.get("title").is_none());
        assert_eq!(find_item(&list_items(&env), "opencode", "oc-json")["title"], "ocjson");

        // OpenClaw SQLite：session_nodes.label / session_windows.display_name
        let ow_db = tmp.path.join(".openclaw/agents/a2/agent/openclaw-agent.sqlite");
        let conn = sqlite_fixture(
            &ow_db,
            "CREATE TABLE session_windows (session_id TEXT, session_key TEXT, display_name TEXT, created_at INTEGER, updated_at INTEGER);\
             CREATE TABLE session_nodes (session_key TEXT, current_session_id TEXT, label TEXT, display_name TEXT, last_activity_at INTEGER);\
             CREATE TABLE transcript_events (session_id TEXT, seq INTEGER, event_json TEXT, event_zstd BLOB);\
             INSERT INTO session_windows VALUES ('ow-db','k1',NULL,1767323045000,1767323100000);\
             INSERT INTO session_nodes VALUES ('k1','ow-db','OpenClaw 旧标题',NULL,1767323100000);\
             INSERT INTO transcript_events VALUES ('ow-db',1,'{\"type\":\"session\",\"cwd\":\"E:/work/owdb\"}',NULL);",
        );
        drop(conn);
        let r = set_title_with_env(&env, "openclaw", "ow-db", "OpenClaw 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&ow_db).unwrap();
        let label: String = conn
            .query_row("SELECT label FROM session_nodes WHERE current_session_id='ow-db'", [], |row| row.get(0))
            .unwrap();
        drop(conn);
        assert_eq!(label, "OpenClaw 原生标题");
        assert_eq!(find_item(&list_items(&env), "openclaw", "ow-db")["title"], "OpenClaw 原生标题");
        set_title_with_env(&env, "openclaw", "ow-db", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "openclaw", "ow-db")["title"], "owdb");

        // Hermes SQLite：sessions.title
        let h_db = tmp.path.join(".hermes/state.db");
        let conn = sqlite_fixture(
            &h_db,
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT, cwd TEXT, started_at REAL);\
             INSERT INTO sessions (id,title,cwd,started_at) VALUES ('h-db','Hermes 旧标题','E:/work/hdb',1);",
        );
        drop(conn);
        let r = set_title_with_env(&env, "hermes", "h-db", "Hermes 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&h_db).unwrap();
        let title: String = conn.query_row("SELECT title FROM sessions WHERE id='h-db'", [], |row| row.get(0)).unwrap();
        drop(conn);
        assert_eq!(title, "Hermes 原生标题");
        assert_eq!(find_item(&list_items(&env), "hermes", "h-db")["title"], "Hermes 原生标题");
        set_title_with_env(&env, "hermes", "h-db", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "hermes", "h-db")["title"], "hdb");

        // MiniMax Code：local_runtime_sessions.title
        let mc_db = tmp.path.join(".minimax/v2/sqlite/runtime-state.sqlite");
        let conn = sqlite_fixture(
            &mc_db,
            "CREATE TABLE local_runtime_sessions (session_id TEXT, title TEXT, workspace_dir TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, visibility TEXT, archived INTEGER, parent_session_id TEXT, session_kind TEXT);\
             INSERT INTO local_runtime_sessions VALUES ('mc-t','MiniMax 旧标题','E:/work/mcdir',1,2,'visible',0,NULL,'interactive');",
        );
        drop(conn);
        let r = set_title_with_env(&env, "mcode", "mc-t", "MiniMax 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&mc_db).unwrap();
        let title: String = conn
            .query_row("SELECT title FROM local_runtime_sessions WHERE session_id='mc-t'", [], |row| row.get(0))
            .unwrap();
        drop(conn);
        assert_eq!(title, "MiniMax 原生标题");
        assert_eq!(find_item(&list_items(&env), "mcode", "mc-t")["title"], "MiniMax 原生标题");
        set_title_with_env(&env, "mcode", "mc-t", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "mcode", "mc-t")["title"], "mcdir");

        // ZCode：session.title
        let z_db = tmp.path.join(".zcode/cli/db/db.sqlite");
        let conn = sqlite_fixture(
            &z_db,
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER, time_deleted INTEGER, parent_id TEXT, task_type TEXT);\
             INSERT INTO session VALUES ('zc-t','ZCode 旧标题','E:/work/zcdir',1,2,NULL,NULL,'interactive');",
        );
        drop(conn);
        let r = set_title_with_env(&env, "zcode", "zc-t", "ZCode 原生标题").unwrap();
        assert_eq!(r["native"], true);
        let conn = Connection::open(&z_db).unwrap();
        let title: String = conn.query_row("SELECT title FROM session WHERE id='zc-t'", [], |row| row.get(0)).unwrap();
        drop(conn);
        assert_eq!(title, "ZCode 原生标题");
        assert_eq!(find_item(&list_items(&env), "zcode", "zc-t")["title"], "ZCode 原生标题");
        set_title_with_env(&env, "zcode", "zc-t", "").unwrap();
        assert_eq!(find_item(&list_items(&env), "zcode", "zc-t")["title"], "zcdir");

        // 行不存在 / 表缺列：底层改写必须报错而不是静默成功
        let scanned = |tool: &'static str, sid: &str, path: PathBuf| Scanned {
            tool,
            sid: sid.to_string(),
            raw_title: String::new(),
            project_dir: None,
            created_at: 0,
            last_active_at: 0,
            resume_command: None,
            read_path: path,
            move_paths: Vec::new(),
        };
        let err = apply_mcode_title(&scanned("mcode", "missing", mc_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("local_runtime_sessions.title"), "err={err}");
        let err = apply_zcode_title(&scanned("zcode", "missing", z_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("session.title"), "err={err}");
        let err = apply_hermes_title(&scanned("hermes", "missing", h_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("sessions.title"), "err={err}");
        let err = apply_opencode_title(&scanned("opencode", "missing", oc_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("session.title"), "err={err}");
        let err = apply_openclaw_title(&scanned("openclaw", "missing", ow_db.clone()), Some("x")).unwrap_err();
        assert!(err.contains("session_nodes.label"), "err={err}");
        // 清除不存在的原生标题记录：不报错，保持默认标题
        assert!(apply_zcode_title(&scanned("zcode", "missing", z_db), None).is_ok());
    }

    #[test]
    fn backup_paths_respects_auto_backup_setting() {
        let base = std::env::temp_dir().join(format!(
            "nexum-agent-backup-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("session.jsonl");
        std::fs::write(&src, "hello").unwrap();
        let dir = base.join("bak");
        {
            let _g = crate::settings::backup_override(false);
            assert_eq!(backup_paths(&dir, "codex", "s1", std::slice::from_ref(&src)).unwrap(), None);
            assert!(!dir.exists(), "关闭备份后不应创建备份目录");
        }
        {
            let _g = crate::settings::backup_override(true);
            assert_eq!(
                backup_paths(&dir, "codex", "s1", std::slice::from_ref(&src)).unwrap(),
                Some(dir.to_string_lossy().to_string())
            );
            assert!(dir.join("manifest.json").is_file());
            assert!(dir.join("session.jsonl").is_file());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

}



