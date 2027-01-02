//! 通用 AI 工具账号管理（16 个会话来源）：账号档案的捕获、切换、重命名、更新与删除。
//!
//! 不同工具的「账号」落盘形态差异很大：OAuth 凭据、API Key、基础地址、供应商配置分散在
//! 各自的 JSON / TOML / YAML / `.env` 文件里，因此这里采用统一的**配置文件快照**模型：
//! - 「捕获当前账号」把该工具此刻的账号相关文件保存为一份账号档案
//!   （`~/.nexum/tool-accounts/<tool>/<id>/`），元数据记在 `~/.nexum/tool-accounts.json`
//!   （名称、备注、文件哈希与脱敏摘要）；
//! - 「切换账号」先把本机当前文件备份到 `~/.nexum/backups/tool-accounts/<tool>/<时间>/`，
//!   再整体写回目标档案（快照里没有的账号文件会移除，避免残留旧登录态）；
//! - 本机当前文件与某份档案逐文件哈希一致时，该档案标记为「当前使用」。
//!
//! 凭据只保存在本机 `~/.nexum/`，不上传、不联网；只读写下方明确列出的账号 / 配置文件，
//! 不触碰会话记录。工具自身若把登录令牌放在系统凭据存储（Copilot CLI / Antigravity），
//! 这里管理的是其本机配置文件档案，并在页面提示中说明。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::platforms::agents::core::AgentEnv;
use crate::fsutil;

/// 支持账号管理的 AI 工具（与 `agent_sessions::TOOLS` 对齐，WorkBuddy / CodeBuddy 走原有账号库）。
pub const TOOLS: &[&str] = &[
    "claude-code",
    "codex",
    "gemini-cli",
    "copilot-cli",
    "qoder-cli",
    "opencode",
    "openclaw",
    "hermes",
    "pi",
    "omp",
    "mcode",
    "kimi",
    "dsh",
    "agy",
    "grokbuild",
    "zcode",
];

pub fn is_supported(tool: &str) -> bool {
    TOOLS.contains(&tool)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ---------------------------------------------------------------------------
// 数据模型与存储
// ---------------------------------------------------------------------------

/// 档案里的一个文件条目（`files` 数组顺序即快照文件名 `0`、`1`…）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredFile {
    key: String,
    /// 捕获时的本机绝对路径（展示与回退写回用）。
    path: String,
    size: u64,
    hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountRecord {
    id: String,
    name: String,
    #[serde(default)]
    note: String,
    created_at: i64,
    updated_at: i64,
    /// 脱敏摘要（邮箱 / 登录名、基础地址域名、Key 末 4 位），不保存明文凭据。
    #[serde(default)]
    summary: String,
    files: Vec<StoredFile>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ToolRecord {
    #[serde(default)]
    accounts: Vec<AccountRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Store {
    version: u32,
    #[serde(default)]
    tools: BTreeMap<String, ToolRecord>,
}

impl Default for Store {
    fn default() -> Self {
        Self { version: 1, tools: BTreeMap::new() }
    }
}

struct Ctx {
    home: PathBuf,
    env: AgentEnv,
}

impl Ctx {
    fn real() -> Self {
        let env = AgentEnv::real();
        let home = env.home.clone();
        Self { home, env }
    }

    #[cfg(test)]
    fn at(home: &Path) -> Self {
        Self { home: home.to_path_buf(), env: AgentEnv::at(home) }
    }

    fn nexum_dir(&self) -> PathBuf {
        self.home.join(".nexum")
    }

    fn state_path(&self) -> PathBuf {
        self.nexum_dir().join("tool-accounts.json")
    }

    fn snapshots_root(&self, tool: &str) -> PathBuf {
        self.nexum_dir().join("tool-accounts").join(tool)
    }

    fn snapshot_dir(&self, tool: &str, id: &str) -> PathBuf {
        self.snapshots_root(tool).join(id)
    }

    fn backup_root(&self, tool: &str) -> PathBuf {
        self.nexum_dir()
            .join("backups")
            .join("tool-accounts")
            .join(tool)
    }
}

fn load_store(ctx: &Ctx) -> Result<Store, String> {
    let path = ctx.state_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Store::default()),
        Err(e) => return Err(format!("读取账号状态文件失败（{}）：{e}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(Store::default());
    }
    serde_json::from_str::<Store>(&text)
        .map_err(|e| format!("账号状态文件解析失败（{}）：{e}", path.display()))
}

fn save_store(ctx: &Ctx, store: &Store) -> Result<(), String> {
    let dir = ctx.nexum_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("账号目录创建失败（{}）：{e}", dir.display()))?;
    let text = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    fsutil::durable_write_str(&ctx.state_path(), &text)
        .map_err(|e| format!("账号状态文件保存失败：{e}"))
}

// ---------------------------------------------------------------------------
// 各工具的账号文件清单
// ---------------------------------------------------------------------------

/// 一个账号相关文件（`key` 在工具内唯一且与路径无关，便于跨机器 / 路径变更时定位）。
#[derive(Debug, Clone)]
struct Resolved {
    key: String,
    path: PathBuf,
    exists: bool,
}

fn push_file(out: &mut Vec<Resolved>, key: impl Into<String>, path: PathBuf) {
    let exists = path.is_file();
    out.push(Resolved { key: key.into(), path, exists });
}

fn file_name_of(entry: &std::fs::DirEntry) -> Option<String> {
    entry.file_name().into_string().ok()
}

/// 列出目录下满足条件的普通文件名（排序，保证快照与比较顺序稳定）。
fn list_files(dir: &Path, accept: impl Fn(&str) -> bool) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| file_name_of(&e))
        .filter(|n| accept(n))
        .collect();
    names.sort();
    names
}

fn list_dirs(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| file_name_of(&e))
        .collect();
    names.sort();
    names
}

/// 目录下按前缀追加条目（用于 `.qoder/.auth/*`、`credentials/*.json` 这类登录态文件）。
fn push_dir_files(
    out: &mut Vec<Resolved>,
    key_prefix: &str,
    dir: &Path,
    accept: impl Fn(&str) -> bool,
) {
    for name in list_files(dir, accept) {
        push_file(out, format!("{key_prefix}/{name}"), dir.join(&name));
    }
}

const OMP_FILES: [&str; 6] = [
    "auth.json",
    "config.yml",
    "config.yaml",
    "models.yml",
    "models.yaml",
    ".env",
];

/// 某工具全部的账号相关文件（含尚未生成的文件，`exists=false`）。
fn resolved(ctx: &Ctx, tool: &str) -> Result<Vec<Resolved>, String> {
    if !is_supported(tool) {
        return Err(format!("不支持的平台：{tool}"));
    }
    let env = &ctx.env;
    let mut out: Vec<Resolved> = Vec::new();
    match tool {
        "claude-code" => {
            push_file(&mut out, "credentials.json", env.claude.join(".credentials.json"));
            push_file(&mut out, "config.json", env.claude.join("config.json"));
            push_file(&mut out, "settings.json", env.claude.join("settings.json"));
        }
        "codex" => {
            push_file(&mut out, "auth.json", env.codex.join("auth.json"));
            push_file(&mut out, "config.toml", env.codex.join("config.toml"));
        }
        "gemini-cli" => {
            push_file(&mut out, ".env", env.gemini.join(".env"));
            push_file(&mut out, "settings.json", env.gemini.join("settings.json"));
            push_file(&mut out, "oauth_creds.json", env.gemini.join("oauth_creds.json"));
            push_file(&mut out, "google_accounts.json", env.gemini.join("google_accounts.json"));
        }
        "copilot-cli" => {
            push_file(&mut out, "config.json", env.copilot.join("config.json"));
            push_file(&mut out, "providers.json", env.copilot.join("providers.json"));
        }
        "qoder-cli" => {
            let is_cred = |n: &str| !n.contains(".lock") && !n.ends_with(".tmp");
            push_dir_files(&mut out, "qoder/.auth", &env.qoder.join(".auth"), is_cred);
            push_file(&mut out, "qoder/settings.json", env.qoder.join("settings.json"));
            push_dir_files(&mut out, "qoder-cn/.auth", &env.qoder_cn.join(".auth"), is_cred);
            push_file(&mut out, "qoder-cn/settings.json", env.qoder_cn.join("settings.json"));
        }
        "opencode" => {
            push_file(&mut out, "auth.json", env.opencode.join("auth.json"));
            push_file(&mut out, "opencode.jsonc", env.opencode_config.join("opencode.jsonc"));
            push_file(&mut out, "opencode.json", env.opencode_config.join("opencode.json"));
        }
        "openclaw" => {
            push_file(&mut out, "openclaw.json", env.openclaw.join("openclaw.json"));
        }
        "hermes" => {
            push_file(&mut out, ".env", env.hermes.join(".env"));
            push_file(&mut out, "config.yaml", env.hermes.join("config.yaml"));
        }
        "pi" => {
            push_file(&mut out, "auth.json", env.pi.join("auth.json"));
            push_file(&mut out, "settings.json", env.pi.join("settings.json"));
            push_file(&mut out, "models.json", env.pi.join("models.json"));
        }
        "omp" => {
            for name in OMP_FILES {
                push_file(&mut out, name, env.omp.join(name));
            }
            let profiles = ctx.home.join(".omp").join("profiles");
            for profile in list_dirs(&profiles) {
                let agent = profiles.join(&profile).join("agent");
                for name in OMP_FILES {
                    push_file(
                        &mut out,
                        format!("profiles/{profile}/agent/{name}"),
                        agent.join(name),
                    );
                }
            }
        }
        "mcode" => {
            push_file(&mut out, "config.yaml", env.mcode.join("config.yaml"));
        }
        "kimi" => {
            push_file(&mut out, "config.toml", env.kimi.join("config.toml"));
            push_dir_files(
                &mut out,
                "credentials",
                &env.kimi.join("credentials"),
                |n| n.ends_with(".json") && !n.contains(".lock"),
            );
        }
        "dsh" => {
            push_file(&mut out, ".credentials.yaml", env.dsh.join(".credentials.yaml"));
            push_file(&mut out, "cordis.patch.yml", env.dsh.join("cordis.patch.yml"));
            let profiles = env.dsh.join("profiles");
            for profile in list_dirs(&profiles) {
                let patch = profiles.join(&profile).join("cordis.patch.yml");
                if patch.is_file() {
                    push_file(&mut out, format!("profiles/{profile}/cordis.patch.yml"), patch);
                }
            }
        }
        "agy" => {
            push_file(
                &mut out,
                "gemini/config/config.json",
                ctx.home.join(".gemini").join("config").join("config.json"),
            );
            push_file(
                &mut out,
                "antigravity-cli/settings.json",
                ctx.home
                    .join(".gemini")
                    .join("antigravity-cli")
                    .join("settings.json"),
            );
        }
        "grokbuild" => {
            push_file(&mut out, "auth.json", env.grok.join("auth.json"));
            push_file(&mut out, "config.toml", env.grok.join("config.toml"));
        }
        "zcode" => {
            push_file(
                &mut out,
                "provider_config.json",
                env.zcode.join("v2").join("provider_config.json"),
            );
            push_file(
                &mut out,
                "credentials.json",
                env.zcode.join("v2").join("credentials.json"),
            );
        }
        _ => unreachable!("is_supported 已校验"),
    }
    Ok(out)
}

fn tool_notes(tool: &str) -> Vec<&'static str> {
    match tool {
        "claude-code" => vec![
            "OAuth 登录凭据在 ~/.claude/.credentials.json；使用 API Key / 中转站时，认证信息在 ~/.claude/settings.json 的 env 与 ~/.claude/config.json。",
        ],
        "codex" => vec![
            "ChatGPT 登录或 API Key 凭据在 ~/.codex/auth.json；供应商 / 模型配置在 ~/.codex/config.toml，二者会作为一份档案一起保存与切换。",
        ],
        "gemini-cli" => vec![
            "API Key 方式在 ~/.gemini/.env；Google 账号登录凭据在 ~/.gemini/oauth_creds.json 与 google_accounts.json。",
        ],
        "copilot-cli" => vec![
            "GitHub 登录令牌由 Copilot CLI 自行保存在系统凭据存储；这里保存本机配置档案（config.json / providers.json），切换后请重启 Copilot CLI。",
        ],
        "qoder-cli" => vec![
            "凭据文件位于 ~/.qoder/.auth（国际版）与 ~/.qoder-cn/.auth（国内版），连同各自 settings.json 一起保存。",
        ],
        "opencode" => vec![
            "供应商密钥在数据目录的 auth.json；供应商 / 模型定义在 ~/.config/opencode/opencode.json(c)。",
        ],
        "openclaw" => vec![
            "供应商、网关与通道配置都在 ~/.openclaw/openclaw.json；切换后请重启 OpenClaw 网关。",
        ],
        "hermes" => vec![
            "API Key 等环境变量在 Hermes 数据目录的 .env，模型与供应商配置在 config.yaml；切换后请重启 Hermes。",
        ],
        "pi" => vec![
            "登录凭据在 ~/.pi/agent/auth.json，当前供应商 / 模型在 settings.json，自定义供应商在 models.json。",
        ],
        "omp" => vec![
            "默认 agent 目录与 ~/.omp/profiles/<profile>/agent 下的账号文件都会纳入档案；切换后请重启 Oh My Pi。",
        ],
        "mcode" => vec![
            "供应商、API Key 与默认模型在 ~/.minimax/config.yaml；切换后请重启 MiniMax Code。",
        ],
        "kimi" => vec![
            "供应商与 OAuth 引用在 ~/.kimi-code/config.toml，令牌文件在 ~/.kimi-code/credentials/。",
        ],
        "dsh" => vec![
            "DeepSeek 账号登录在 ~/.dsh/.credentials.yaml；各 profile 的供应商配置在 profiles/<name>/cordis.patch.yml。",
        ],
        "agy" => vec![
            "Antigravity 的官方 Google 登录凭据由工具保存在系统凭据存储；这里管理本机网关 / 模型配置文件档案（~/.gemini/config/config.json 等）。",
        ],
        "grokbuild" => vec![
            "xAI 登录凭据在 ~/.grok/auth.json；供应商 / 模型配置在 ~/.grok/config.toml。",
        ],
        "zcode" => vec![
            "个人供应商配置在 ~/.zcode/v2/provider_config.json，当前激活供应商在 ~/.zcode/v2/credentials.json。",
        ],
        _ => Vec::new(),
    }
}

/// 所有工具共用的切换提示（放在 `notes` 末尾）。
const COMMON_NOTE: &str =
    "切换只会写回该账号保存的配置文件（不触碰会话记录），写回前自动备份本机当前文件；若工具正在运行，切换后请重启。";

// ---------------------------------------------------------------------------
// 读取、哈希与脱敏摘要
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct LiveBlob {
    key: String,
    path: PathBuf,
    bytes: Vec<u8>,
    size: u64,
    hash: String,
}

/// FNV-1a 128 位内容指纹（文件一致性比较用，不用于安全加密）。
fn content_hash(bytes: &[u8]) -> String {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET;
    for &b in bytes {
        hash ^= b as u128;
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:032x}")
}

fn read_live(resolved: &[Resolved]) -> Result<Vec<LiveBlob>, String> {
    let mut out = Vec::new();
    for entry in resolved {
        if !entry.path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&entry.path)
            .map_err(|e| format!("读取配置文件失败（{}）：{e}", entry.path.display()))?;
        let size = bytes.len() as u64;
        let hash = content_hash(&bytes);
        out.push(LiveBlob { key: entry.key.clone(), path: entry.path.clone(), bytes, size, hash });
    }
    Ok(out)
}

fn live_map(live: &[LiveBlob]) -> BTreeMap<String, String> {
    live.iter().map(|b| (b.key.clone(), b.hash.clone())).collect()
}

fn account_map(acc: &AccountRecord) -> BTreeMap<String, String> {
    acc.files.iter().map(|f| (f.key.clone(), f.hash.clone())).collect()
}

#[derive(Debug, Default)]
struct SummaryParts {
    email: Option<String>,
    login: Option<String>,
    endpoint: Option<String>,
    key_tail: Option<String>,
}

impl SummaryParts {
    fn identity(&self) -> Option<&str> {
        self.email.as_deref().or(self.login.as_deref())
    }

    fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(v) = self.identity() {
            parts.push(v.to_string());
        }
        if let Some(endpoint) = &self.endpoint {
            if self.identity() != Some(endpoint.as_str()) {
                parts.push(endpoint.clone());
            }
        }
        if let Some(tail) = &self.key_tail {
            parts.push(format!("Key …{tail}"));
        }
        parts.join(" · ")
    }
}

fn is_email_like(value: &str) -> bool {
    if value.len() < 5 || value.len() > 120 || value.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.starts_with('@') {
        return false;
    }
    !domain.contains('@') && domain.contains('.') && !domain.ends_with('.')
}

fn url_host(value: &str) -> Option<String> {
    let rest = value.strip_prefix("https://").or_else(|| value.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    Some(host)
}

fn strip_value(raw: &str) -> &str {
    raw.trim()
        .trim_end_matches(',')
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
}

fn is_secret_placeholder(value: &str) -> bool {
    let v = value.trim();
    v.is_empty()
        || v.starts_with('$')
        || v.starts_with('<')
        || v.starts_with("env:")
        || v.starts_with("oauth/")
        || v.starts_with("http://")
        || v.starts_with("https://")
        || v.chars().any(char::is_whitespace)
}

fn classify_kv(parts: &mut SummaryParts, key: &str, raw_value: &str) {
    let key = key
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '\\')
        .trim();
    if key.is_empty() {
        return;
    }
    let value = strip_value(raw_value);
    if value.is_empty() || value.starts_with('{') || value.starts_with('[') {
        return;
    }
    let kl = key.to_ascii_lowercase();
    let looks_email = is_email_like(value);

    if looks_email
        && (kl.contains("email")
            || kl.contains("account")
            || kl.contains("user")
            || kl == "upn"
            || kl == "mail")
    {
        if parts.email.is_none() {
            parts.email = Some(value.to_string());
        }
        return;
    }

    if parts.login.is_none()
        && matches!(
            kl.as_str(),
            "login"
                | "username"
                | "nickname"
                | "displayname"
                | "lastloggedinuser"
                | "accountname"
                | "account"
                | "email"
                | "emailaddress"
                | "mail"
                | "user"
        )
        && value.len() <= 80
        && !value.starts_with('/')
        && !value.starts_with("http")
        && !value.contains('\\')
    {
        parts.login = Some(value.to_string());
        return;
    }

    let url_like = value.starts_with("https://") || value.starts_with("http://");
    if url_like
        && parts.endpoint.is_none()
        && (kl.contains("baseurl")
            || kl.contains("base_url")
            || kl.contains("base-url")
            || kl.contains("endpoint")
            || kl.contains("issuer")
            || kl.contains("oauth_host")
            || kl.contains("gateway_url")
            || kl.contains("apiurl")
            || kl.contains("api_url")
            || kl == "host")
    {
        if let Some(host) = url_host(value) {
            parts.endpoint = Some(host);
        }
        return;
    }

    if parts.key_tail.is_none()
        && value.len() >= 8
        && !value.starts_with('/')
        && (kl.contains("apikey")
            || kl.contains("api_key")
            || kl.contains("api-key")
            || kl.contains("authtoken")
            || kl.contains("auth_token")
            || kl.contains("access_token")
            || kl.contains("accesstoken")
            || kl.contains("refresh_token")
            || kl.contains("refreshtoken")
            || kl == "token"
            || kl.contains("secret")
            || kl.contains("primaryapikey")
            || kl.ends_with("_key"))
        && !is_secret_placeholder(value)
    {
        let tail: String = value.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        if tail.len() == 4 {
            parts.key_tail = Some(tail);
        }
    }
}

fn scan_json(parts: &mut SummaryParts, value: &Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                match v {
                    Value::String(s) => classify_kv(parts, k, s),
                    other => scan_json(parts, other),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                scan_json(parts, item);
            }
        }
        _ => {}
    }
}

fn scan_text(parts: &mut SummaryParts, text: &str) {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            scan_json(parts, &v);
            return;
        }
    }
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches("- ").trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let (k, v) = if let Some(i) = line.find('=') {
            (&line[..i], &line[i + 1..])
        } else if let Some(i) = line.find(':') {
            (&line[..i], &line[i + 1..])
        } else {
            continue;
        };
        let key = k.trim().trim_start_matches("export ").trim();
        classify_kv(parts, key, v);
    }
}

fn summarize_live(live: &[LiveBlob]) -> SummaryParts {
    let mut parts = SummaryParts::default();
    for blob in live {
        // 跳过二进制文件与过大的文件，只看配置文本。
        if blob.bytes.len() > 512 * 1024 || blob.bytes.contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&blob.bytes);
        scan_text(&mut parts, &text);
        if parts.email.is_some() && parts.endpoint.is_some() && parts.key_tail.is_some() {
            break;
        }
    }
    parts
}

// ---------------------------------------------------------------------------
// 快照读写与公共操作
// ---------------------------------------------------------------------------

fn normalize_explicit_name(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.chars().take(60).collect())
    }
}

fn auto_name(parts: &SummaryParts, existing: &[AccountRecord]) -> String {
    let taken: BTreeSet<String> = existing.iter().map(|a| a.name.clone()).collect();
    let base = parts
        .identity()
        .map(|s| s.chars().take(40).collect::<String>())
        .unwrap_or_default();
    if !base.is_empty() && !taken.contains(&base) {
        return base;
    }
    if !base.is_empty() {
        for n in 2..1000 {
            let candidate = format!("{base} {n}");
            if !taken.contains(&candidate) {
                return candidate;
            }
        }
    }
    for n in 1..1000 {
        let candidate = format!("账号 {n}");
        if !taken.contains(&candidate) {
            return candidate;
        }
    }
    "账号".to_string()
}

fn ensure_unique_name(
    name: &str,
    existing: &[AccountRecord],
    skip_id: Option<&str>,
) -> Result<(), String> {
    if existing
        .iter()
        .any(|a| Some(a.id.as_str()) != skip_id && a.name == name)
    {
        return Err(format!("已存在同名账号「{name}」，请换一个名称"));
    }
    Ok(())
}

fn new_id() -> String {
    let raw = uuid::Uuid::new_v4().simple().to_string();
    raw.chars().take(12).collect()
}

fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("无效的文件路径：{}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("创建目录失败（{}）：{e}", parent.display()))?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let tmp = path.with_file_name(format!("{file_name}.nexum-tmp-{}", uuid::Uuid::new_v4().simple()));
    let write_result = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入临时文件失败（{}）：{e}", path.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入文件失败（{}）：{e}", path.display()));
    }
    Ok(())
}

/// 把现状写入账号快照目录（先清掉旧目录，避免上次残留的条目混入）。
fn write_snapshot(dir: &Path, live: &[LiveBlob]) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir)
            .map_err(|e| format!("清理旧账号快照失败（{}）：{e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("创建账号快照目录失败：{e}"))?;
    for (index, blob) in live.iter().enumerate() {
        std::fs::write(dir.join(index.to_string()), &blob.bytes)
            .map_err(|e| format!("保存账号快照失败（{}）：{e}", blob.key))?;
    }
    Ok(())
}

/// 校验快照文件完整并读出内容；缺失 / 哈希不符时给出明确错误。
fn load_snapshot(snap_dir: &Path, acc: &AccountRecord) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::with_capacity(acc.files.len());
    for (index, file) in acc.files.iter().enumerate() {
        let path = snap_dir.join(index.to_string());
        let bytes = std::fs::read(&path).map_err(|_| {
            format!(
                "账号「{}」的快照文件缺失（{}），无法切换；请删除后重新捕获",
                acc.name,
                file.key
            )
        })?;
        if content_hash(&bytes) != file.hash {
            return Err(format!(
                "账号「{}」的快照文件已损坏（{}），无法切换；请删除后重新捕获",
                acc.name, file.key
            ));
        }
        out.push(bytes);
    }
    Ok(out)
}

/// 备份本机当前账号文件到 `~/.nexum/backups/tool-accounts/<tool>/<时间戳>/`。
fn backup_live(ctx: &Ctx, tool: &str, live: &[LiveBlob]) -> Result<Option<PathBuf>, String> {
    if live.is_empty() || !crate::application::settings::backup_enabled() {
        return Ok(None);
    }
    let root = ctx.backup_root(tool);
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut dir = root.join(&ts);
    let mut n = 1;
    while dir.exists() {
        dir = root.join(format!("{ts}-{n}"));
        n += 1;
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    let mut files = Vec::new();
    for (index, blob) in live.iter().enumerate() {
        let name = index.to_string();
        std::fs::write(dir.join(&name), &blob.bytes)
            .map_err(|e| format!("备份当前配置失败（{}）：{e}", blob.key))?;
        files.push(json!({
            "key": blob.key,
            "path": blob.path.display().to_string(),
            "backupFile": name,
            "size": blob.size,
            "hash": blob.hash,
        }));
    }
    let manifest = json!({
        "tool": tool,
        "createdAt": now_ms(),
        "files": files,
    });
    let text = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fsutil::durable_write_str(&dir.join("manifest.json"), &text)
        .map_err(|e| format!("写入备份清单失败：{e}"))?;
    Ok(Some(dir))
}

fn mutate_result(
    ctx: &Ctx,
    tool: &str,
    message: impl Into<String>,
    backup: Option<&Path>,
) -> Result<Value, String> {
    Ok(json!({
        "ok": true,
        "message": message.into(),
        "backup": backup.map(|p| p.display().to_string()),
        "payload": payload_ctx(ctx, tool)?,
    }))
}

fn find_account_index(store: &Store, tool: &str, id: &str) -> Result<usize, String> {
    store
        .tools
        .get(tool)
        .and_then(|t| t.accounts.iter().position(|a| a.id == id))
        .ok_or_else(|| format!("未找到账号档案：{id}"))
}

// ---------------------------------------------------------------------------
// 公共 API（命令层调用）
// ---------------------------------------------------------------------------

/// 读取某份账号档案保存的快照内容（`(文件 key, 文件字节)`，按 `files` 顺序）。
fn read_snapshot(ctx: &Ctx, tool: &str, acc: &AccountRecord) -> Vec<(String, Vec<u8>)> {
    let dir = ctx.snapshot_dir(tool, &acc.id);
    let mut blobs: Vec<(String, Vec<u8>)> = Vec::with_capacity(acc.files.len());
    for (index, file) in acc.files.iter().enumerate() {
        if let Ok(bytes) = std::fs::read(dir.join(index.to_string())) {
            blobs.push((file.key.clone(), bytes));
        }
    }
    blobs
}

/// 读取某档案保存的全部快照文件（供联网校验提取凭据；只读，不改写任何文件）。
pub(crate) fn snapshot_blobs(tool: &str, id: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let ctx = Ctx::real();
    let store = load_store(&ctx)?;
    let acc = store
        .tools
        .get(tool)
        .and_then(|t| t.accounts.iter().find(|a| a.id == id))
        .ok_or_else(|| "未找到该账号档案，可能已被删除".to_string())?;
    Ok(read_snapshot(&ctx, tool, acc))
}

/// 读取某份账号档案保存的快照内容，按本机时间判定凭据是否过期（不联网、不读本机现状）。
fn credential_info(ctx: &Ctx, tool: &str, acc: &AccountRecord) -> crate::infrastructure::credentials::expiry::CredentialInfo {
    let blobs = read_snapshot(ctx, tool, acc);
    crate::infrastructure::credentials::expiry::scan_snapshot(&blobs, now_ms())
}

/// 列出某工具的账号档案、当前生效档案与账号相关文件清单。
pub fn list(tool: &str) -> Result<Value, String> {
    payload_ctx(&Ctx::real(), tool)
}

fn payload_ctx(ctx: &Ctx, tool: &str) -> Result<Value, String> {
    let resolved = resolved(ctx, tool)?;
    let store = load_store(ctx)?;
    let live = read_live(&resolved)?;
    let live_hashes = live_map(&live);

    let mut accounts_out: Vec<Value> = Vec::new();
    let mut current_id: Option<String> = None;
    let mut current_matches = 0usize;

    if let Some(record) = store.tools.get(tool) {
        for acc in &record.accounts {
            let is_current = !acc.files.is_empty() && account_map(acc) == live_hashes;
            if is_current {
                current_matches += 1;
                if current_id.is_none() {
                    current_id = Some(acc.id.clone());
                }
            }
            let mut item = serde_json::to_value(acc).map_err(|e| e.to_string())?;
            if let Some(obj) = item.as_object_mut() {
                obj.insert("isCurrent".to_string(), json!(is_current));
                obj.insert("credential".to_string(), credential_info(ctx, tool, acc).to_json());
            }
            accounts_out.push(item);
        }
    }

    let entries: Vec<Value> = resolved
        .iter()
        .map(|r| {
            json!({
                "key": r.key,
                "path": r.path.display().to_string(),
                "exists": r.exists,
            })
        })
        .collect();

    // 多个档案与当前状态完全一致时（例如手动改过状态文件）提示用户。
    let duplicate_note = if current_matches > 1 {
        Some(format!("有 {current_matches} 个档案与本机当前文件完全一致，已把最先保存的一份标为当前使用。"))
    } else {
        None
    };

    let mut notes: Vec<String> = tool_notes(tool).into_iter().map(str::to_string).collect();
    if let Some(n) = duplicate_note {
        notes.push(n);
    }
    notes.push(COMMON_NOTE.to_string());

    Ok(json!({
        "tool": tool,
        "accounts": accounts_out,
        "currentId": current_id,
        "hasLiveConfig": !live.is_empty(),
        "probeSupported": crate::infrastructure::credentials::probe::supports_tool(tool),
        "entries": entries,
        "notes": notes,
        "stateFile": ctx.state_path().display().to_string(),
        "snapshotRoot": ctx.snapshots_root(tool).display().to_string(),
        "backupRoot": ctx.backup_root(tool).display().to_string(),
    }))
}

/// 捕获本机当前登录 / 配置为一份账号档案。
pub fn capture(tool: &str, name: &str, note: &str) -> Result<Value, String> {
    capture_ctx(&Ctx::real(), tool, name, note)
}

fn capture_ctx(ctx: &Ctx, tool: &str, name: &str, note: &str) -> Result<Value, String> {
    let resolved = resolved(ctx, tool)?;
    let live = read_live(&resolved)?;
    if live.is_empty() {
        return Err(
            "未检测到可保存的账号文件：请先在本机登录或配置该工具，再点「捕获当前账号」。".to_string(),
        );
    }
    let map = live_map(&live);
    let mut store = load_store(ctx)?;
    let record = store.tools.entry(tool.to_string()).or_default();
    if let Some(existing) = record.accounts.iter().find(|a| account_map(a) == map) {
        return Err(format!(
            "本机当前状态已保存为账号「{}」，无需重复捕获；如需更新快照可在账号详情里使用「用当前状态更新」",
            existing.name
        ));
    }
    let parts = summarize_live(&live);
    let explicit = normalize_explicit_name(name);
    if let Some(n) = &explicit {
        ensure_unique_name(n, &record.accounts, None)?;
    }
    let final_name = explicit.unwrap_or_else(|| auto_name(&parts, &record.accounts));
    let id = new_id();
    let dir = ctx.snapshot_dir(tool, &id);
    write_snapshot(&dir, &live)?;
    let now = now_ms();
    let files: Vec<StoredFile> = live
        .iter()
        .map(|b| StoredFile {
            key: b.key.clone(),
            path: b.path.display().to_string(),
            size: b.size,
            hash: b.hash.clone(),
        })
        .collect();
    record.accounts.push(AccountRecord {
        id,
        name: final_name.clone(),
        note: note.trim().to_string(),
        created_at: now,
        updated_at: now,
        summary: parts.summary(),
        files,
    });
    if let Err(e) = save_store(ctx, &store) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    mutate_result(ctx, tool, format!("已保存账号「{final_name}」"), None)
}

/// 用本机当前登录 / 配置更新指定账号档案的快照（保留名称与备注）。
pub fn recapture(tool: &str, id: &str) -> Result<Value, String> {
    recapture_ctx(&Ctx::real(), tool, id)
}

fn recapture_ctx(ctx: &Ctx, tool: &str, id: &str) -> Result<Value, String> {
    let resolved = resolved(ctx, tool)?;
    let live = read_live(&resolved)?;
    if live.is_empty() {
        return Err("未检测到可保存的账号文件：请先在本机登录或配置该工具。".to_string());
    }
    let map = live_map(&live);
    let mut store = load_store(ctx)?;
    {
        let Some(record) = store.tools.get(tool) else {
            return Err(format!("未找到账号档案：{id}"));
        };
        if let Some(other) = record
            .accounts
            .iter()
            .find(|a| a.id != id && account_map(a) == map)
        {
            return Err(format!(
                "本机当前状态与已有账号「{}」完全相同，无需更新到这个账号",
                other.name
            ));
        }
    }
    let index = find_account_index(&store, tool, id)?;
    let parts = summarize_live(&live);
    let now = now_ms();
    let files: Vec<StoredFile> = live
        .iter()
        .map(|b| StoredFile {
            key: b.key.clone(),
            path: b.path.display().to_string(),
            size: b.size,
            hash: b.hash.clone(),
        })
        .collect();
    let dir = ctx.snapshot_dir(tool, id);
    write_snapshot(&dir, &live)?;
    let record = store.tools.get_mut(tool).expect("已校验");
    let acc = &mut record.accounts[index];
    let name = acc.name.clone();
    acc.files = files;
    acc.summary = parts.summary();
    acc.updated_at = now;
    save_store(ctx, &store)?;
    mutate_result(ctx, tool, format!("已用当前状态更新账号「{name}」的快照"), None)
}

/// 切换账号：备份本机当前账号文件后，整体写回目标档案。
pub fn switch(tool: &str, id: &str) -> Result<Value, String> {
    switch_ctx(&Ctx::real(), tool, id)
}

fn switch_ctx(ctx: &Ctx, tool: &str, id: &str) -> Result<Value, String> {
    let resolved = resolved(ctx, tool)?;
    let store = load_store(ctx)?;
    let record = store
        .tools
        .get(tool)
        .ok_or_else(|| format!("未找到账号档案：{id}"))?;
    let acc = record
        .accounts
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| format!("未找到账号档案：{id}"))?
        .clone();
    if acc.files.is_empty() {
        return Err(format!("账号「{}」没有保存任何配置文件，无法切换；请重新捕获", acc.name));
    }

    let snap_dir = ctx.snapshot_dir(tool, id);
    let blobs = load_snapshot(&snap_dir, &acc)?;

    let live = read_live(&resolved)?;
    let backup = backup_live(ctx, tool, &live)?;
    let backup_display = backup
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    // 先删除「当前存在但目标档案里没有」的账号文件（例如旧 OAuth 凭据），避免残留旧登录态。
    let snap_keys: BTreeSet<&str> = acc.files.iter().map(|f| f.key.as_str()).collect();
    for blob in &live {
        if !snap_keys.contains(blob.key.as_str()) {
            if let Err(e) = std::fs::remove_file(&blob.path) {
                return Err(format!(
                    "无法移除旧的账号文件（{}）：{e}{}",
                    blob.path.display(),
                    suffix_backup(&backup_display)
                ));
            }
        }
    }

    // 写入目标档案（按当前解析到的路径写入；解析不到时回退到捕获时的绝对路径）。
    let resolved_paths: BTreeMap<&str, &Path> = resolved
        .iter()
        .map(|r| (r.key.as_str(), r.path.as_path()))
        .collect();
    for (file, bytes) in acc.files.iter().zip(blobs.iter()) {
        let target = resolved_paths
            .get(file.key.as_str())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from(&file.path));
        if let Err(e) = write_atomic_bytes(&target, bytes) {
            return Err(format!("{e}{}", suffix_backup(&backup_display)));
        }
    }

    // 写后复核：确认本机文件已与目标档案一致。
    let after = read_live(&resolved).map_err(|e| format!("{e}{}", suffix_backup(&backup_display)))?;
    if live_map(&after) != account_map(&acc) {
        return Err(format!(
            "切换后校验不一致，可能有文件未能写入{}；若有备份，可从备份目录恢复原配置后再试",
            suffix_backup(&backup_display)
        ));
    }

    let message = format!("已切换到账号「{}」", acc.name);
    mutate_result(ctx, tool, message, backup.as_deref())
}

fn suffix_backup(backup_display: &str) -> String {
    if backup_display.is_empty() {
        String::new()
    } else {
        format!("（原配置已备份到 {backup_display}）")
    }
}

/// 修改账号名称 / 备注。
pub fn update(tool: &str, id: &str, name: Option<&str>, note: Option<&str>) -> Result<Value, String> {
    update_ctx(&Ctx::real(), tool, id, name, note)
}

fn update_ctx(
    ctx: &Ctx,
    tool: &str,
    id: &str,
    name: Option<&str>,
    note: Option<&str>,
) -> Result<Value, String> {
    let mut store = load_store(ctx)?;
    let index = find_account_index(&store, tool, id)?;
    let accounts_snapshot = store.tools.get(tool).expect("已校验").accounts.clone();
    let new_name = match name {
        Some(raw) => {
            let trimmed = normalize_explicit_name(raw)
                .ok_or_else(|| "账号名称不能为空".to_string())?;
            ensure_unique_name(&trimmed, &accounts_snapshot, Some(id))?;
            Some(trimmed)
        }
        None => None,
    };
    let record = store.tools.get_mut(tool).expect("已校验");
    let acc = &mut record.accounts[index];
    if let Some(n) = new_name.clone() {
        acc.name = n;
    }
    if let Some(n) = note {
        acc.note = n.trim().to_string();
    }
    acc.updated_at = now_ms();
    let final_name = acc.name.clone();
    save_store(ctx, &store)?;
    mutate_result(ctx, tool, format!("已更新账号「{final_name}」"), None)
}

/// 删除账号档案（只删 Nexum 保存的快照，不改动本机当前登录 / 配置）。
pub fn remove(tool: &str, id: &str) -> Result<Value, String> {
    remove_ctx(&Ctx::real(), tool, id)
}

fn remove_ctx(ctx: &Ctx, tool: &str, id: &str) -> Result<Value, String> {
    let mut store = load_store(ctx)?;
    let index = find_account_index(&store, tool, id)?;
    let removed = {
        let record = store.tools.get_mut(tool).expect("已校验");
        record.accounts.remove(index)
    };
    if store
        .tools
        .get(tool)
        .is_some_and(|r| r.accounts.is_empty())
    {
        store.tools.remove(tool);
    }
    save_store(ctx, &store)?;
    let dir = ctx.snapshot_dir(tool, id);
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    mutate_result(
        ctx,
        tool,
        format!("已删除账号「{}」（本机当前配置未改动）", removed.name),
        None,
    )
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct TempHome {
        path: PathBuf,
    }

    impl TempHome {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "nexum-tool-accounts-{tag}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn account<'a>(payload: &'a Value, id: &str) -> &'a Value {
        payload["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap_or_else(|| panic!("缺少账号 {id}: {payload}"))
    }

    #[test]
    fn supports_sixteen_tools_with_unique_entries() {
        assert_eq!(TOOLS.len(), 16);
        let tmp = TempHome::new("registry");
        let ctx = Ctx::at(&tmp.path);
        for tool in TOOLS {
            let payload = payload_ctx(&ctx, tool).unwrap();
            assert_eq!(payload["tool"], *tool);
            assert!(payload["accounts"].as_array().unwrap().is_empty());
            assert_eq!(payload["currentId"], Value::Null);
            let entries = payload["entries"].as_array().unwrap();
            assert!(!entries.is_empty(), "{tool} 应有账号文件清单");
            let keys: BTreeSet<&str> = entries.iter().map(|e| e["key"].as_str().unwrap()).collect();
            assert_eq!(keys.len(), entries.len(), "{tool} 的账号文件 key 必须唯一");
            assert!(!payload["notes"].as_array().unwrap().is_empty());
        }
        // 未支持的平台明确报错
        let err = payload_ctx(&ctx, "workbuddy").unwrap_err();
        assert!(err.contains("不支持"), "{err}");
        // 抽查各工具的关键条目
        let keys_of = |tool: &str| -> BTreeSet<String> {
            resolved(&ctx, tool)
                .unwrap()
                .into_iter()
                .map(|r| r.key)
                .collect()
        };
        assert!(keys_of("claude-code").contains("credentials.json"));
        assert!(keys_of("claude-code").contains("settings.json"));
        assert!(keys_of("codex").contains("config.toml"));
        assert!(keys_of("gemini-cli").contains("oauth_creds.json"));
        assert!(keys_of("copilot-cli").contains("providers.json"));
        assert!(keys_of("qoder-cli").contains("qoder/settings.json"));
        assert!(keys_of("qoder-cli").contains("qoder-cn/settings.json"));
        assert!(keys_of("opencode").contains("auth.json"));
        assert!(keys_of("opencode").contains("opencode.jsonc"));
        assert!(keys_of("openclaw").contains("openclaw.json"));
        assert!(keys_of("hermes").contains(".env"));
        assert!(keys_of("hermes").contains("config.yaml"));
        assert!(keys_of("pi").contains("models.json"));
        assert!(keys_of("omp").contains("auth.json"));
        assert!(keys_of("mcode").contains("config.yaml"));
        assert!(keys_of("kimi").contains("config.toml"));
        assert!(keys_of("dsh").contains(".credentials.yaml"));
        assert!(keys_of("agy").contains("gemini/config/config.json"));
        assert!(keys_of("grokbuild").contains("auth.json"));
        assert!(keys_of("zcode").contains("provider_config.json"));
    }

    #[test]
    fn capture_detect_switch_update_remove_roundtrip() {
        let tmp = TempHome::new("claude");
        let ctx = Ctx::at(&tmp.path);
        let root = tmp.path.join(".claude");
        let cred_a = r#"{"claudeAiOauth":{"accessToken":"tok-aaaaaaaa-1111"}}"#;
        let settings_a = r#"{
  "env": {
    "ANTHROPIC_BASE_URL": "https://relay-a.example.com/api",
    "ANTHROPIC_AUTH_TOKEN": "sk-ant-accounta-9999"
  },
  "permissions": {"allow": ["Bash(ls)"]}
}"#;
        write(&root.join(".credentials.json"), cred_a);
        write(&root.join("settings.json"), settings_a);

        let payload = payload_ctx(&ctx, "claude-code").unwrap();
        assert_eq!(payload["currentId"], Value::Null);
        assert_eq!(payload["hasLiveConfig"], true);
        let entries = payload["entries"].as_array().unwrap();
        let settings_entry = entries.iter().find(|e| e["key"] == "settings.json").unwrap();
        assert_eq!(settings_entry["exists"], true);
        let config_entry = entries.iter().find(|e| e["key"] == "config.json").unwrap();
        assert_eq!(config_entry["exists"], false);

        // 留空名称 → 自动命名（账号 1），摘要带域名与 Key 末四位
        let res = capture_ctx(&ctx, "claude-code", "", "").unwrap();
        let created = &res["payload"];
        assert_eq!(created["accounts"].as_array().unwrap().len(), 1);
        let acc_a = account(created, created["accounts"][0]["id"].as_str().unwrap());
        let id_a = acc_a["id"].as_str().unwrap().to_string();
        assert_eq!(acc_a["name"], "账号 1");
        assert_eq!(acc_a["isCurrent"], true);
        assert_eq!(created["currentId"], id_a);
        let summary = acc_a["summary"].as_str().unwrap();
        assert!(summary.contains("relay-a.example.com"), "{summary}");
        assert!(summary.contains("Key …"), "{summary}");
        assert_eq!(acc_a["files"].as_array().unwrap().len(), 2);
        assert!(!summary.contains("accounta"), "摘要不能泄露完整密钥：{summary}");
        assert!(!summary.contains("tok-aaaa"), "摘要不能泄露完整令牌：{summary}");

        // 相同状态重复捕获被拒绝
        let err = capture_ctx(&ctx, "claude-code", "重复", "").unwrap_err();
        assert!(err.contains("无需重复捕获"), "{err}");

        // 模拟切换到另一账号（本机文件变化）后捕获 B
        let cred_b = r#"{"claudeAiOauth":{"accessToken":"tok-bbbbbbbb-2222"}}"#;
        let settings_b = r#"{
  "env": {
    "ANTHROPIC_BASE_URL": "https://relay-b.example.com/api",
    "ANTHROPIC_AUTH_TOKEN": "sk-ant-accountb-8888"
  }
}"#;
        write(&root.join(".credentials.json"), cred_b);
        write(&root.join("settings.json"), settings_b);
        let payload = payload_ctx(&ctx, "claude-code").unwrap();
        assert_eq!(payload["currentId"], Value::Null, "本机状态变化后不应再匹配账号 A");
        assert_eq!(account(&payload, &id_a)["isCurrent"], false);

        let res = capture_ctx(&ctx, "claude-code", "relay-b", "备用账号").unwrap();
        let payload_b = &res["payload"];
        let id_b = payload_b["accounts"][1]["id"].as_str().unwrap().to_string();
        assert_eq!(account(payload_b, &id_b)["name"], "relay-b");
        assert_eq!(payload_b["currentId"], id_b);

        // 切换到账号 A：本机文件写回 A，原 B 配置备份
        let res = switch_ctx(&ctx, "claude-code", &id_a).unwrap();
        assert_eq!(res["ok"], true);
        let backup = PathBuf::from(res["backup"].as_str().unwrap());
        assert!(backup.join("manifest.json").is_file());
        assert!(backup.join("0").is_file());
        assert_eq!(fs::read_to_string(root.join(".credentials.json")).unwrap(), cred_a);
        assert_eq!(fs::read_to_string(root.join("settings.json")).unwrap(), settings_a);
        assert_eq!(res["payload"]["currentId"], id_a);
        assert_eq!(account(&res["payload"], &id_b)["isCurrent"], false);
        let manifest: Value =
            serde_json::from_str(&fs::read_to_string(backup.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["tool"], "claude-code");
        assert_eq!(manifest["files"].as_array().unwrap().len(), 2);

        // 重命名 + 备注；同名冲突报错
        let res = update_ctx(&ctx, "claude-code", &id_a, Some("主账号"), Some("公司中转")).unwrap();
        let updated = account(&res["payload"], &id_a);
        assert_eq!(updated["name"], "主账号");
        assert_eq!(updated["note"], "公司中转");
        let err = update_ctx(&ctx, "claude-code", &id_b, Some("主账号"), None).unwrap_err();
        assert!(err.contains("同名"), "{err}");
        let err = update_ctx(&ctx, "claude-code", &id_b, Some("  "), None).unwrap_err();
        assert!(err.contains("不能为空"), "{err}");

        // 删除 B：只删快照，不动本机当前配置（仍是 A）
        let before = fs::read_to_string(root.join("settings.json")).unwrap();
        let res = remove_ctx(&ctx, "claude-code", &id_b).unwrap();
        assert_eq!(res["payload"]["accounts"].as_array().unwrap().len(), 1);
        assert_eq!(res["payload"]["currentId"], id_a);
        assert!(!ctx.snapshot_dir("claude-code", &id_b).exists());
        assert_eq!(fs::read_to_string(root.join("settings.json")).unwrap(), before);
        let err = switch_ctx(&ctx, "claude-code", &id_b).unwrap_err();
        assert!(err.contains("未找到"), "{err}");
    }

    #[test]
    fn switch_rejects_corrupted_snapshot_without_touching_live_files() {
        let tmp = TempHome::new("corrupt");
        let ctx = Ctx::at(&tmp.path);
        let file = tmp.path.join(".codex/auth.json");
        write(&file, r#"{"OPENAI_API_KEY":"sk-codex-1111aaaa"}"#);
        let res = capture_ctx(&ctx, "codex", "A", "").unwrap();
        let id = res["payload"]["accounts"][0]["id"].as_str().unwrap().to_string();
        // 改本机文件为 B，再破坏快照，再尝试切回 A
        let live_b = r#"{"OPENAI_API_KEY":"sk-codex-2222bbbb"}"#;
        write(&file, live_b);
        fs::write(ctx.snapshot_dir("codex", &id).join("0"), b"broken").unwrap();
        let err = switch_ctx(&ctx, "codex", &id).unwrap_err();
        assert!(err.contains("损坏"), "{err}");
        assert_eq!(fs::read_to_string(&file).unwrap(), live_b, "校验失败不应改动本机文件");
        // 删除快照文件后报缺失
        fs::remove_file(ctx.snapshot_dir("codex", &id).join("0")).unwrap();
        let err = switch_ctx(&ctx, "codex", &id).unwrap_err();
        assert!(err.contains("缺失"), "{err}");
    }

    #[test]
    fn gemini_switch_removes_stale_credential_files() {
        let tmp = TempHome::new("gemini");
        let ctx = Ctx::at(&tmp.path);
        let root = tmp.path.join(".gemini");
        write(&root.join(".env"), "GEMINI_API_KEY=AIza-api-mode-7777\n");
        let res = capture_ctx(&ctx, "gemini-cli", "API Key", "").unwrap();
        let id_api = res["payload"]["accounts"][0]["id"].as_str().unwrap().to_string();

        // 切到 OAuth 登录：多出 oauth_creds.json，且 .env 不同
        write(&root.join(".env"), "GOOGLE_GEMINI_BASE_URL=https://cloud.example.com\n");
        write(
            &root.join("oauth_creds.json"),
            r#"{"access_token":"ya29-oauth-5555"}"#,
        );
        let res = capture_ctx(&ctx, "gemini-cli", "OAuth", "").unwrap();
        let id_oauth = res["payload"]["accounts"][1]["id"].as_str().unwrap().to_string();

        // 切回 API Key 账号：oauth_creds.json 必须被移除并备份
        let res = switch_ctx(&ctx, "gemini-cli", &id_api).unwrap();
        assert!(!root.join("oauth_creds.json").exists(), "残留的 OAuth 凭据应被清理");
        assert_eq!(fs::read_to_string(root.join(".env")).unwrap(), "GEMINI_API_KEY=AIza-api-mode-7777\n");
        assert_eq!(res["payload"]["currentId"], id_api);
        let backup = PathBuf::from(res["backup"].as_str().unwrap());
        let manifest: Value =
            serde_json::from_str(&fs::read_to_string(backup.join("manifest.json")).unwrap()).unwrap();
        let keys: Vec<&str> = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["key"].as_str().unwrap())
            .collect();
        assert!(keys.contains(&"oauth_creds.json"), "被移除的凭据应出现在备份里: {keys:?}");

        // 再切回 OAuth：oauth_creds.json 恢复
        let res = switch_ctx(&ctx, "gemini-cli", &id_oauth).unwrap();
        assert!(root.join("oauth_creds.json").is_file());
        assert_eq!(res["payload"]["currentId"], id_oauth);
    }

    #[test]
    fn glob_entries_qoder_kimi_dsh_and_omp_profiles() {
        let tmp = TempHome::new("globs");
        let ctx = Ctx::at(&tmp.path);

        // Qoder：.auth 目录下的凭据（忽略锁文件）+ settings.json
        let qoder = tmp.path.join(".qoder");
        write(&qoder.join(".auth/user"), r#"{"token":"qoder-token-aaaa"}"#);
        write(&qoder.join(".auth/machine_id"), "machine-123456");
        write(&qoder.join(".auth/.credential-transaction.lock"), "tmp");
        write(&qoder.join("settings.json"), r#"{"env":{"QODER_BASE_URL":"https://qoder.example.com"}}"#);
        let res = capture_ctx(&ctx, "qoder-cli", "Qoder 主账号", "").unwrap();
        let id_q = res["payload"]["accounts"][0]["id"].as_str().unwrap().to_string();
        let keys: Vec<&str> = res["payload"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["exists"] == true)
            .map(|e| e["key"].as_str().unwrap())
            .collect();
        assert!(keys.contains(&"qoder/.auth/user"), "{keys:?}");
        assert!(keys.contains(&"qoder/.auth/machine_id"), "{keys:?}");
        assert!(keys.contains(&"qoder/settings.json"), "{keys:?}");
        assert!(!keys.iter().any(|k| k.contains("lock")), "锁文件不应被纳入账号档案: {keys:?}");
        assert_eq!(res["payload"]["currentId"], id_q);
        assert!(account(&res["payload"], &id_q)["summary"]
            .as_str()
            .unwrap()
            .contains("qoder.example.com"));

        // Kimi：config.toml + credentials/*.json
        let kimi = tmp.path.join(".kimi-code");
        write(&kimi.join("config.toml"), "default_model = 'kimi-code/k3'\n");
        write(&kimi.join("credentials/kimi-code.json"), r#"{"access_token":"kimi-token-cccc"}"#);
        let res = capture_ctx(&ctx, "kimi", "", "").unwrap();
        let id_k = res["payload"]["accounts"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(res["payload"]["currentId"], id_k);
        let kimi_keys: Vec<&str> = res["payload"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["exists"] == true)
            .map(|e| e["key"].as_str().unwrap())
            .collect();
        assert!(kimi_keys.contains(&"credentials/kimi-code.json"), "{kimi_keys:?}");
        // 切换到别的状态再切回，凭据文件应回来
        write(&kimi.join("credentials/kimi-code.json"), r#"{"access_token":"kimi-token-dddd"}"#);
        let res2 = capture_ctx(&ctx, "kimi", "第二个", "").unwrap();
        let id_k2 = res2["payload"]["accounts"][1]["id"].as_str().unwrap().to_string();
        assert_eq!(res2["payload"]["currentId"], id_k2);
        let res = switch_ctx(&ctx, "kimi", &id_k).unwrap();
        assert_eq!(res["payload"]["currentId"], id_k);
        assert_eq!(
            fs::read_to_string(kimi.join("credentials/kimi-code.json")).unwrap(),
            r#"{"access_token":"kimi-token-cccc"}"#
        );

        // DSH：.credentials.yaml + 各 profile 的 cordis.patch.yml
        let dsh = tmp.path.join(".dsh");
        write(&dsh.join(".credentials.yaml"), "version: 1\nrecords: {}\n");
        write(&dsh.join("profiles/web/cordis.patch.yml"), "- id: llm\n  apiKey: ds-key-1111\n");
        write(&dsh.join("profiles/desktop/cordis.patch.yml"), "- id: llm\n  apiKey: ds-key-1111\n");
        let res = capture_ctx(&ctx, "dsh", "", "").unwrap();
        let keys: Vec<&str> = res["payload"]["accounts"][0]["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["key"].as_str().unwrap())
            .collect();
        assert!(keys.contains(&".credentials.yaml"));
        assert!(keys.contains(&"profiles/web/cordis.patch.yml"));
        assert!(keys.contains(&"profiles/desktop/cordis.patch.yml"));

        // OMP：默认 agent 目录 + profiles/<name>/agent 下的文件
        write(&tmp.path.join(".omp/agent/auth.json"), r#"{"anthropic":{"key":"omp-key-1111"}}"#);
        write(&tmp.path.join(".omp/profiles/work/agent/models.yml"), "providers: {}\n");
        let res = capture_ctx(&ctx, "omp", "", "").unwrap();
        let keys: Vec<&str> = res["payload"]["accounts"][0]["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["key"].as_str().unwrap())
            .collect();
        assert!(keys.contains(&"auth.json"), "{keys:?}");
        assert!(keys.contains(&"profiles/work/agent/models.yml"), "{keys:?}");
    }

    #[test]
    fn auto_name_prefers_email_then_deduplicates() {
        let tmp = TempHome::new("names");
        let ctx = Ctx::at(&tmp.path);
        let auth = tmp.path.join(".grok/auth.json");
        write(
            &auth,
            r#"{"email":"dev@example.com","api_key":"xai-secret-aaaa1111","issuer":"https://auth.x.ai"}"#,
        );
        write(&tmp.path.join(".grok/config.toml"), "model = \"grok-4\"\n");
        let res = capture_ctx(&ctx, "grokbuild", "", "").unwrap();
        let payload = &res["payload"];
        let acc = &payload["accounts"][0];
        assert_eq!(acc["name"], "dev@example.com");
        let summary = acc["summary"].as_str().unwrap();
        assert!(summary.contains("dev@example.com"), "{summary}");
        assert!(summary.contains("auth.x.ai"), "{summary}");
        assert!(summary.contains("Key …1111"), "{summary}");
        assert_eq!(acc["files"].as_array().unwrap().len(), 2);

        // 改动后再自动捕获 → 同一邮箱加序号
        write(
            &auth,
            r#"{"email":"dev@example.com","api_key":"xai-secret-bbbb2222","issuer":"https://auth.x.ai"}"#,
        );
        let res = capture_ctx(&ctx, "grokbuild", "", "").unwrap();
        assert_eq!(res["payload"]["accounts"][1]["name"], "dev@example.com 2");
    }

    #[test]
    fn recapture_updates_snapshot_but_keeps_identity() {
        let tmp = TempHome::new("recapture");
        let ctx = Ctx::at(&tmp.path);
        let config = tmp.path.join(".pi/agent/settings.json");
        write(&config, r#"{"defaultProvider":"anthropic"}"#);
        let res = capture_ctx(&ctx, "pi", "Pi 主账号", "备注").unwrap();
        let id = res["payload"]["accounts"][0]["id"].as_str().unwrap().to_string();

        // 本机令牌刷新，当前文件不再匹配 → 用当前状态更新快照
        write(&config, r#"{"defaultProvider":"openai"}"#);
        let payload = payload_ctx(&ctx, "pi").unwrap();
        assert_eq!(payload["currentId"], Value::Null);
        let res = recapture_ctx(&ctx, "pi", &id).unwrap();
        assert_eq!(res["payload"]["currentId"], id);
        let acc = account(&res["payload"], &id);
        assert_eq!(acc["name"], "Pi 主账号");
        assert_eq!(acc["note"], "备注");
        assert_eq!(acc["files"][0]["size"], r#"{"defaultProvider":"openai"}"#.len() as u64);
        // 快照文件内容也已更新
        assert_eq!(
            fs::read_to_string(ctx.snapshot_dir("pi", &id).join("0")).unwrap(),
            r#"{"defaultProvider":"openai"}"#
        );
        // 与已有其它账号状态相同时拒绝更新
        write(&config, r#"{"defaultProvider":"openai-2"}"#);
        capture_ctx(&ctx, "pi", "另一个", "").unwrap();
        write(&config, r#"{"defaultProvider":"openai-2"}"#);
        let _ = payload_ctx(&ctx, "pi").unwrap();
        let other_id = payload_ctx(&ctx, "pi").unwrap()["accounts"][1]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let err = recapture_ctx(&ctx, "pi", &id).unwrap_err();
        assert!(err.contains("完全相同"), "{err}");
        // 删除一个后状态仍一致
        let res = remove_ctx(&ctx, "pi", &other_id).unwrap();
        assert_eq!(res["payload"]["accounts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn missing_live_files_and_bad_inputs_report_clear_errors() {
        let tmp = TempHome::new("errors");
        let ctx = Ctx::at(&tmp.path);
        let err = capture_ctx(&ctx, "openclaw", "x", "").unwrap_err();
        assert!(err.contains("未检测到可保存的账号文件"), "{err}");
        let err = switch_ctx(&ctx, "openclaw", "nope").unwrap_err();
        assert!(err.contains("未找到"), "{err}");
        let err = capture_ctx(&ctx, "unknown", "x", "").unwrap_err();
        assert!(err.contains("不支持"), "{err}");

        // 状态文件损坏时明确报错，不静默丢失账号
        write(&tmp.path.join(".nexum/tool-accounts.json"), "{not json");
        let err = payload_ctx(&ctx, "openclaw").unwrap_err();
        assert!(err.contains("解析失败"), "{err}");
    }

    #[test]
    fn payload_reports_credential_expiry_from_snapshot() {
        let tmp = TempHome::new("credential");
        let ctx = Ctx::at(&tmp.path);
        let claude = tmp.path.join(".claude");
        let now = now_ms();

        // 访问令牌已过期但带刷新令牌 → 可续期
        let expired_at = now - 60_000;
        write(
            &claude.join(".credentials.json"),
            &format!(
                r#"{{"claudeAiOauth":{{"accessToken":"tok-a","refreshToken":"ref-a","expiresAt":{expired_at}}}}}"#
            ),
        );
        let res = capture_ctx(&ctx, "claude-code", "可续期账号", "").unwrap();
        let acc = &res["payload"]["accounts"][0];
        assert_eq!(acc["credential"]["state"], "refreshable");
        assert_eq!(acc["credential"]["hasRefresh"], true);
        assert_eq!(acc["credential"]["expiresAt"], expired_at);

        // 无刷新令牌的过期凭据 → 已过期
        write(
            &claude.join(".credentials.json"),
            &format!(
                r#"{{"claudeAiOauth":{{"accessToken":"tok-b","expiresAt":{expired_at}}}}}"#
            ),
        );
        let res = capture_ctx(&ctx, "claude-code", "已过期账号", "").unwrap();
        let acc_b = &res["payload"]["accounts"][1];
        assert_eq!(acc_b["credential"]["state"], "expired");
        assert_eq!(acc_b["credential"]["hasRefresh"], false);

        // 只存 API Key、没有到期时间 → 无法判断
        write(&claude.join("settings.json"), r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"sk-ant-12345678"}}"#);
        write(&claude.join(".credentials.json"), "{}");
        let res = capture_ctx(&ctx, "claude-code", "Key 账号", "").unwrap();
        let acc_c = &res["payload"]["accounts"][2];
        assert_eq!(acc_c["credential"]["state"], "unknown");
        assert_eq!(acc_c["credential"]["expiresAt"], Value::Null);
    }
}
