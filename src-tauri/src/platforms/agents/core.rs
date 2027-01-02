//! Agent 会话引擎的公共内核：环境、扫描模型、状态模型与无平台语义的基础工具。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::infrastructure::fs::durable_write_str;
use crate::platforms::workbuddy::paths::home_dir;
use crate::domain::transcript::{clean_user_text, content_text};

pub(crate) use super::storage::*;

/// 标题最多保留的字符数（超出追加省略号）。
pub(crate) const TITLE_MAX_CHARS: usize = 60;
/// 扫描列表时读取的文件头行数。
pub(crate) const HEAD_LINES: usize = 80;
/// 扫描列表时读取的文件尾行数。
pub(crate) const TAIL_LINES: usize = 30;
/// 读取文件尾部的窗口大小（Claude Code 的 `custom-title` / `relocated` 写在尾部）。
pub(crate) const TAIL_BYTES: u64 = 65_536;
/// 小于该大小的文件直接整份读入内存后再取头尾。
pub(crate) const SMALL_FILE: u64 = 512 * 1024;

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
    pub(crate) state_path: PathBuf,
    pub(crate) trash_root: PathBuf,
    pub(crate) backup_root: PathBuf,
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
pub(crate) struct Scanned {
    pub(crate) tool: &'static str,
    pub(crate) sid: String,
    pub(crate) raw_title: String,
    pub(crate) project_dir: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) last_active_at: i64,
    pub(crate) resume_command: Option<String>,
    /// 正文读取文件。
    pub(crate) read_path: PathBuf,
    /// 软删时需要一起移动的文件或目录（至少包含 `read_path`）。
    pub(crate) move_paths: Vec<PathBuf>,
}

/// 持久化的本地状态（`~/.nexum/agent-sessions-state.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct State {
    #[serde(default)]
    pub(crate) version: u32,
    #[serde(default)]
    pub(crate) sessions: BTreeMap<String, Entry>,
}

impl Default for State {
    fn default() -> Self {
        Self { version: 1, sessions: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    #[serde(default)]
    pub(crate) custom_title: Option<String>,
    #[serde(default)]
    pub(crate) pinned: bool,
    #[serde(default)]
    pub(crate) pinned_at: Option<i64>,
    #[serde(default)]
    pub(crate) deleted_at: Option<i64>,
    #[serde(default)]
    pub(crate) trash: Option<Trash>,
    #[serde(default)]
    pub(crate) meta: Option<TrashedMeta>,
    /// 已在 Nexum 彻底删除但第三方数据库里仍残留记录时，避免再次出现。
    #[serde(default)]
    pub(crate) hidden: bool,
}

impl Entry {
    pub(crate) fn is_blank(&self) -> bool {
        self.custom_title.is_none()
            && !self.pinned
            && self.deleted_at.is_none()
            && self.trash.is_none()
            && self.meta.is_none()
            && !self.hidden
    }

    pub(crate) fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Trash {
    #[serde(default)]
    pub(crate) items: Vec<TrashItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct TrashItem {
    pub(crate) original: String,
    pub(crate) stored: String,
}

/// 进入回收站后展示所需的元数据快照（文件已不在原位置）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrashedMeta {
    pub(crate) tool: String,
    pub(crate) sid: String,
    pub(crate) raw_title: String,
    pub(crate) project_dir: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) last_active_at: i64,
    pub(crate) resume_command: Option<String>,
    /// 回收站中对应 `read_path` 的正文文件位置。
    pub(crate) read_stored: String,
}

pub(crate) fn key_of(tool: &str, sid: &str) -> String {
    format!("{tool}|{sid}")
}

pub(crate) fn load_state(path: &Path) -> State {
    let Ok(text) = fs::read_to_string(path) else {
        return State::default();
    };
    let mut state = serde_json::from_str::<State>(&text).unwrap_or_default();
    if state.version == 0 {
        state.version = 1;
    }
    state
}

pub(crate) fn save_state(path: &Path, state: &State) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("创建会话状态目录失败：{e}"))?;
    }
    let text = serde_json::to_string_pretty(state).map_err(|e| format!("序列化会话状态失败：{e}"))?;
    durable_write_str(path, &text).map_err(|e| format!("写入会话状态失败：{e}"))
}

pub(crate) fn normalize_ts(n: i64) -> i64 {
    if n == 0 {
        0
    } else if n.abs() >= 1_000_000_000_000 {
        n
    } else {
        n * 1000
    }
}

/// 时间戳统一成毫秒：支持毫秒整数、秒整数与 RFC3339 字符串。
pub(crate) fn ts_ms(value: &Value) -> Option<i64> {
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

pub(crate) fn mtime_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn read_text(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取文件失败（{}）：{e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(crate) fn clean_title(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(crate) fn truncate_title(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = collapsed.chars().count();
    let mut out: String = collapsed.chars().take(TITLE_MAX_CHARS).collect();
    if count > TITLE_MAX_CHARS {
        out.push('…');
    }
    out
}

pub(crate) fn path_basename(p: &str) -> Option<String> {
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

pub(crate) fn file_stem_string(path: &Path) -> Option<String> {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// CLI 工具注入的上下文、斜杠命令与系统提示，不作为用户消息 / 标题。
pub(crate) fn is_ignored_user_text(raw: &str) -> bool {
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
pub(crate) fn text_of(value: &Value) -> String {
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
pub(crate) fn read_head_tail(
    path: &Path,
    head_n: usize,
    tail_n: usize,
) -> std::io::Result<(Vec<String>, Vec<String>)> {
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

pub(crate) fn collect_files_with_ext(root: &Path, ext: &str, out: &mut Vec<PathBuf>) {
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

pub(crate) fn sanitize_segment(raw: &str) -> String {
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

pub(crate) fn copy_path(src: &Path, dst: &Path) -> Result<(), String> {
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

pub(crate) fn remove_path(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    if meta.is_dir() {
        fs::remove_dir_all(path).map_err(|e| format!("删除目录失败：{e}"))
    } else {
        fs::remove_file(path).map_err(|e| format!("删除文件失败：{e}"))
    }
}

pub(crate) fn move_path(src: &Path, dst: &Path) -> Result<(), String> {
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

pub(crate) fn unique_child_name(path: &Path, used: &mut Vec<String>) -> String {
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

/// 在 JSONL 文件末尾追加一条记录（保留既有内容；缺少结尾换行时补一个）。
pub(crate) fn append_jsonl_value(path: &Path, value: &Value) -> Result<(), String> {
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
pub(crate) fn remove_jsonl_lines<F>(path: &Path, mut f: F) -> Result<usize, String>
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

pub(crate) fn durable_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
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
pub(crate) fn rewrite_jsonl_content<F>(text: &str, mut f: F) -> Result<(String, usize), String>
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

pub(crate) fn rewrite_jsonl_lines<F>(path: &Path, f: F) -> Result<usize, String>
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

/// 从字符串 / 内容块数组提取可读文本：正文块保留，工具调用折成一行标记。
pub(crate) fn dialog_text_of(content: &Value) -> String {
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
pub(crate) fn push_dialog(out: &mut Vec<Value>, role: &str, text: &str, ts: i64) {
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

/// OpenCode / ZCode 共用的 part 文本提取：忽略合成/忽略文本，工具调用保留名称标记。
pub(crate) fn opencode_parts_text(parts: &[Value]) -> String {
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
