//! 全平台通用 OAuth 2.0 授权码 + PKCE（RFC 6749 / RFC 7636）登录。
//!
//! 与 `oauth.rs` 的 WorkBuddy 私有扫码协议并存：本模块负责已适配平台的**标准 OAuth 2.0** 能力。
//!
//! 流程：
//! 1. `oauth2_start(platform)` 在 `127.0.0.1` 绑定一次性回环端口，生成 `state` 与 PKCE `code_verifier`，
//!    返回授权 URL 交给浏览器；
//! 2. 前端轮询 `oauth2_poll(loginId)`；每次轮询非阻塞 accept 本地回调，校验 `state`，
//!    用 `code + code_verifier` 到 token 端点换取令牌，可选拉取 userinfo；
//! 3. 按平台原始凭据格式写回本机文件（受 `settings::backup_enabled()` 控制，写前自动备份），
//!    再调用对应平台的账号捕获入口，纳入账号库与一键切换。
//!
//! 平台配置：内置**已核实**的公开端点 / 作用域，客户端凭据（Client ID / Secret）**不写进源码**
//! （公开客户端凭据也会被 GitHub secret scanning 推送保护拦截），由用户在设置页填写自己注册的
//! OAuth 2.0 应用（`~/.nexum/oauth2-config.json`），或通过环境变量提供（Gemini CLI：
//! `NEXUM_GEMINI_CLIENT_ID` / `NEXUM_GEMINI_CLIENT_SECRET`）。绝不猜测或伪造 Client ID。

use std::collections::HashMap;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::{engine::general_purpose, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::application::settings;
use crate::platforms::workbuddy::accounts;
use crate::platforms::workbuddy::paths;
use crate::platforms::agents::accounts as tool_accounts;
use crate::{fsutil, net}; use crate::platforms::registry as platform_registry;

const TIMEOUT_SECONDS: i64 = 600;
const CALLBACK_OK_HTML: &str = "<!doctype html><meta charset=\"utf-8\"><title>Nexum</title>\
<body style=\"font:16px system-ui;padding:48px;text-align:center\">\
<h2>授权已完成</h2><p>可以关闭此页面，返回 Nexum 继续。</p></body>";
const CALLBACK_ERR_HTML: &str = "<!doctype html><meta charset=\"utf-8\"><title>Nexum</title>\
<body style=\"font:16px system-ui;padding:48px;text-align:center\">\
<h2>授权未完成</h2><p>请返回 Nexum 查看原因后重试。</p></body>";

/// 单个平台的 OAuth 2.0 配置。空字符串表示未配置 / 回退内置值。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OAuth2Config {
    pub authorize_url: String,
    pub token_url: String,
    pub userinfo_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scope: String,
    /// 回环回调的路径部分（必须以 `/` 开头）。
    pub redirect_path: String,
    /// 令牌端点客户端认证方式：none / client_secret_post / client_secret_basic。
    pub token_auth_method: String,
    /// 附加授权参数（JSON 对象字符串，如 `{"access_type":"offline"}`）。
    pub extra_auth_params: String,
    /// 写回平台原始凭据的文件路径（支持 `~/`；留空则使用内置映射）。
    pub credential_file: String,
    /// 写回内容的 JSON 模板（支持 `{{access_token}}` 等占位符；留空则使用内置格式）。
    pub credential_json: String,
    /// 面向用户的平台说明。
    pub note: String,
}

impl Default for OAuth2Config {
    fn default() -> Self {
        Self {
            authorize_url: String::new(),
            token_url: String::new(),
            userinfo_url: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            scope: String::new(),
            redirect_path: "/callback".to_string(),
            token_auth_method: "none".to_string(),
            extra_auth_params: String::new(),
            credential_file: String::new(),
            credential_json: String::new(),
            note: String::new(),
        }
    }
}

impl OAuth2Config {
    /// 是否具备发起标准授权码流程的最小条件。
    fn is_ready(&self) -> bool {
        is_https_or_http(&self.authorize_url)
            && is_https_or_http(&self.token_url)
            && !self.client_id.trim().is_empty()
    }
}

fn is_https_or_http(url: &str) -> bool {
    let u = url.trim();
    u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost")
}

/// 内置**已核实**的公开配置。未核实或需用户自己注册应用的字段保持空白。
pub fn builtin_config(platform: &str) -> OAuth2Config {
    match platform {
        "gemini-cli" => OAuth2Config {
            // Gemini CLI 端点 / 作用域 / 写回格式开箱内置；客户端凭据不写进源码，
            // 由设置页 ~/.nexum/oauth2-config.json 或环境变量 NEXUM_GEMINI_CLIENT_ID / _SECRET 提供。
            authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            userinfo_url: "https://www.googleapis.com/oauth2/v3/userinfo".into(),
            scope: "https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/userinfo.profile".into(),
            redirect_path: "/oauth2callback".into(),
            token_auth_method: "client_secret_post".into(),
            extra_auth_params: r#"{"access_type":"offline","prompt":"consent"}"#.into(),
            note: "Gemini CLI 端点 / 作用域 / ~/.gemini/oauth_creds.json 写回格式已内置；请先填写 Google OAuth 桌面应用（Gemini CLI 开源客户端）的 Client ID / Client Secret，或设置环境变量 NEXUM_GEMINI_CLIENT_ID / NEXUM_GEMINI_CLIENT_SECRET。".into(),
            ..Default::default()
        },
        "copilot-cli" => OAuth2Config {
            authorize_url: "https://github.com/login/oauth/authorize".into(),
            token_url: "https://github.com/login/oauth/access_token".into(),
            userinfo_url: "https://api.github.com/user".into(),
            scope: "read:user".into(),
            token_auth_method: "client_secret_post".into(),
            note: "GitHub OAuth App 需自行注册并填写 Client ID / Secret；Copilot CLI 的令牌优先存系统凭据存储，若需本机档案请配置 credentialFile。".into(),
            ..Default::default()
        },
        "claude-code" => OAuth2Config {
            authorize_url: "https://auth.claude.com/oauth/authorize".into(),
            token_url: "https://auth.claude.com/v1/oauth/token".into(),
            userinfo_url: "https://api.anthropic.com/v1/me".into(),
            scope: "openid profile email".into(),
            token_auth_method: "client_secret_post".into(),
            note: "Anthropic 官方 OAuth 应用端点；请在 Claude Console 注册应用后填写 Client ID / Secret 与凭据写回位置。".into(),
            ..Default::default()
        },
        "codex" => OAuth2Config {
            authorize_url: "https://auth.openai.com/oauth/authorize".into(),
            token_url: "https://auth.openai.com/oauth/token".into(),
            scope: "openid profile email offline_access".into(),
            token_auth_method: "none".into(),
            note: "OpenAI / 企业网关 OAuth：填写公共 Client ID（或自定义网关的授权与令牌端点）后即可使用。".into(),
            ..Default::default()
        },
        "workbuddy" => OAuth2Config {
            note: "WorkBuddy 的「扫码登录 · 国内版 / 网页登录 · 国际版」本身就是官方 OAuth 授权登录（经官方 /v2/plugin/auth 流程换取 access_token / refresh_token，已内置、开箱即用，到「添加账号」里直接用即可）。此处仅当你希望用自有 OAuth 2.0 应用按标准授权码 + PKCE（带回调与刷新）登录时才需填写；凭据写回格式建议配置为 WorkBuddy 账号库可识别的字段。".into(),
            ..Default::default()
        },
        _ => OAuth2Config {
            note: "填写你的 OAuth 2.0 应用端点与 Client ID 后即可用授权码 + PKCE 登录；授权结果可按凭据模板写回平台原始文件。".into(),
            ..Default::default()
        },
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Overrides {
    #[serde(default)]
    platforms: HashMap<String, OAuth2Config>,
}

fn config_file() -> PathBuf {
    accounts::store_dir().join("oauth2-config.json")
}

fn load_overrides() -> Overrides {
    let Ok(text) = std::fs::read_to_string(config_file()) else {
        return Overrides::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_overrides(o: &Overrides) -> Result<(), String> {
    let dir = accounts::store_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("配置目录创建失败：{e}"))?;
    let text = serde_json::to_string_pretty(o).map_err(|e| e.to_string())?;
    fsutil::durable_write_str(&config_file(), &text).map_err(|e| format!("OAuth2 配置保存失败：{e}"))
}

/// 不写进源码的客户端凭据环境变量（仅 Gemini CLI 使用；设置页配置优先，环境变量兜底）。
const GEMINI_CLIENT_ID_ENV: &str = "NEXUM_GEMINI_CLIENT_ID";
const GEMINI_CLIENT_SECRET_ENV: &str = "NEXUM_GEMINI_CLIENT_SECRET";

/// 合并内置配置与用户覆盖（不含环境变量），用于保存配置与 compare。
fn merged_config(platform: &str, overrides: &Overrides) -> OAuth2Config {
    let mut cfg = builtin_config(platform);
    if let Some(o) = overrides.platforms.get(platform) {
        merge_config(&mut cfg, o);
    }
    if !cfg.redirect_path.starts_with('/') || cfg.redirect_path.contains('?') {
        cfg.redirect_path = "/callback".to_string();
    }
    if cfg.token_auth_method.is_empty() {
        cfg.token_auth_method = "none".to_string();
    }
    cfg
}

fn env_client_credentials(
    platform: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> (String, String) {
    if platform != "gemini-cli" {
        return (String::new(), String::new());
    }
    let id = lookup(GEMINI_CLIENT_ID_ENV).unwrap_or_default();
    let secret = lookup(GEMINI_CLIENT_SECRET_ENV).unwrap_or_default();
    (id.trim().to_string(), secret.trim().to_string())
}

/// 合并内置配置 + 用户覆盖 + 环境变量凭据（配置了就用配置，空着时环境变量兜底）。
fn effective_config_with(
    platform: &str,
    overrides: &Overrides,
    env: &dyn Fn(&str) -> Option<String>,
) -> OAuth2Config {
    let mut cfg = merged_config(platform, overrides);
    let (id, secret) = env_client_credentials(platform, env);
    if cfg.client_id.trim().is_empty() {
        cfg.client_id = id;
    }
    if cfg.client_secret.trim().is_empty() {
        cfg.client_secret = secret;
    }
    cfg
}

/// 合并内置配置、用户覆盖与本地环境变量：用户非空字段优先，`redirectPath` 始终校验。
fn effective_config(platform: &str, overrides: &Overrides) -> OAuth2Config {
    effective_config_with(platform, overrides, &|k| std::env::var(k).ok())
}

fn merge_config(base: &mut OAuth2Config, patch: &OAuth2Config) {
    fn take(dst: &mut String, src: &str) {
        let s = src.trim();
        if !s.is_empty() {
            *dst = s.to_string();
        }
    }
    take(&mut base.authorize_url, &patch.authorize_url);
    take(&mut base.token_url, &patch.token_url);
    take(&mut base.userinfo_url, &patch.userinfo_url);
    take(&mut base.client_id, &patch.client_id);
    take(&mut base.client_secret, &patch.client_secret);
    take(&mut base.scope, &patch.scope);
    take(&mut base.redirect_path, &patch.redirect_path);
    take(&mut base.token_auth_method, &patch.token_auth_method);
    take(&mut base.extra_auth_params, &patch.extra_auth_params);
    take(&mut base.credential_file, &patch.credential_file);
    take(&mut base.credential_json, &patch.credential_json);
    take(&mut base.note, &patch.note);
}

/// 设置页用的全平台配置清单（含 `ready` 状态与内置来源）。
pub fn configs_payload() -> Value {
    let overrides = load_overrides();
    let items: Vec<Value> = platform_registry::all_platform_ids()
        .into_iter()
        .map(|id| {
            let cfg = effective_config(id, &overrides);
            json!({
                "platform": id,
                "ready": cfg.is_ready(),
                "customized": overrides.platforms.contains_key(id),
                "config": cfg,
                "builtin": builtin_config(id),
            })
        })
        .collect();
    json!({ "platforms": items, "configFile": config_file().to_string_lossy() })
}

/// 局部更新某平台配置；传空对象并 `reset: true` 可恢复内置值。
pub fn update_config(platform: &str, patch: &Value, reset: bool) -> Result<Value, String> {
    if !platform_registry::all_platform_ids().contains(&platform) {
        return Err(format!("未知平台：{platform}"));
    }
    let mut overrides = load_overrides();
    if reset {
        overrides.platforms.remove(platform);
    } else {
        overrides.platforms.remove(platform);
        // 基于「内置 + 已保存覆盖」构造，不把环境变量提供的凭据写进配置文件。
        let mut cfg = merged_config(platform, &overrides);
        apply_config_patch(&mut cfg, patch)?;
        // 只保存与内置值不同的配置，避免配置文件膨胀。
        if cfg != builtin_config(platform) {
            overrides.platforms.insert(platform.to_string(), cfg);
        }
    }
    save_overrides(&overrides)?;
    let cfg = effective_config(platform, &overrides);
    Ok(json!({
        "platform": platform,
        "ready": cfg.is_ready(),
        "customized": overrides.platforms.contains_key(platform),
        "config": cfg,
        "builtin": builtin_config(platform),
    }))
}

fn apply_config_patch(cfg: &mut OAuth2Config, patch: &Value) -> Result<(), String> {
    fn set(dst: &mut String, patch: &Value, key: &str) {
        if let Some(v) = patch.get(key).and_then(Value::as_str) {
            *dst = v.trim().to_string();
        }
    }
    set(&mut cfg.authorize_url, patch, "authorizeUrl");
    set(&mut cfg.token_url, patch, "tokenUrl");
    set(&mut cfg.userinfo_url, patch, "userinfoUrl");
    set(&mut cfg.client_id, patch, "clientId");
    set(&mut cfg.client_secret, patch, "clientSecret");
    set(&mut cfg.scope, patch, "scope");
    set(&mut cfg.redirect_path, patch, "redirectPath");
    set(&mut cfg.token_auth_method, patch, "tokenAuthMethod");
    set(&mut cfg.extra_auth_params, patch, "extraAuthParams");
    set(&mut cfg.credential_file, patch, "credentialFile");
    set(&mut cfg.credential_json, patch, "credentialJson");
    set(&mut cfg.note, patch, "note");
    if !cfg.authorize_url.is_empty() && !is_https_or_http(&cfg.authorize_url) {
        return Err("授权端点必须是 https://（本地调试可用 http://127.0.0.1）".into());
    }
    if !cfg.token_url.is_empty() && !is_https_or_http(&cfg.token_url) {
        return Err("令牌端点必须是 https://（本地调试可用 http://127.0.0.1）".into());
    }
    if !cfg.extra_auth_params.is_empty()
        && serde_json::from_str::<Value>(&cfg.extra_auth_params)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .is_none()
    {
        return Err("附加授权参数必须是 JSON 对象，例如 {\"access_type\":\"offline\"}".into());
    }
    if !matches!(
        cfg.token_auth_method.as_str(),
        "none" | "client_secret_post" | "client_secret_basic"
    ) {
        return Err("令牌认证方式只能是 none / client_secret_post / client_secret_basic".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// PKCE / URL 编解码 / 回调解析（纯逻辑，便于单测）
// ---------------------------------------------------------------------------

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn pct_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (
                    (bytes[i + 1] as char).to_digit(16),
                    (bytes[i + 2] as char).to_digit(16),
                ) {
                    out.push((hi * 16 + lo) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect()
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    if x.len() != y.len() {
        return false;
    }
    let mut diff = 0u8;
    for (l, r) in x.iter().zip(y.iter()) {
        diff |= l ^ r;
    }
    diff == 0
}

fn build_authorize_url(
    cfg: &OAuth2Config,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    let mut pairs: Vec<(String, String)> = vec![
        ("response_type".into(), "code".into()),
        ("client_id".into(), cfg.client_id.trim().into()),
        ("redirect_uri".into(), redirect_uri.into()),
        ("code_challenge".into(), code_challenge.into()),
        ("code_challenge_method".into(), "S256".into()),
        ("state".into(), state.into()),
    ];
    if !cfg.scope.trim().is_empty() {
        pairs.push(("scope".into(), cfg.scope.trim().into()));
    }
    if let Ok(extra) = serde_json::from_str::<Value>(&cfg.extra_auth_params) {
        if let Some(obj) = extra.as_object() {
            for (k, v) in obj {
                let value = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => continue,
                    other => other.to_string(),
                };
                pairs.push((k.clone(), value));
            }
        }
    }
    let query = pairs
        .into_iter()
        .map(|(k, v)| format!("{}={}", pct_encode(&k), pct_encode(&v)))
        .collect::<Vec<_>>()
        .join("&");
    let sep = if cfg.authorize_url.contains('?') { '&' } else { '?' };
    format!("{}{}{}", cfg.authorize_url, sep, query)
}

/// 解析回环服务器收到的一行 HTTP 请求：`GET /callback?code=...&state=... HTTP/1.1`。
fn parse_callback_request(request_line: &str) -> Option<(String, HashMap<String, String>)> {
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?;
    if !method.eq_ignore_ascii_case("GET") {
        return None;
    }
    let target = parts.next()?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    Some((path.to_string(), parse_query(query)))
}

// ---------------------------------------------------------------------------
// Token / 用户资料 / 凭据写回
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OAuth2Token {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub token_type: String,
    pub expires_in: Option<i64>,
    pub scope: Option<String>,
    pub raw: Value,
}

fn pick_str(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| v.get(*k))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn normalize_token(raw: Value) -> Result<OAuth2Token, String> {
    let obj = if raw.is_string() {
        // GitHub 等令牌端点在 Accept 非 JSON 时返回 form-urlencoded 字符串。
        let mut map = serde_json::Map::new();
        for (k, v) in parse_query(raw.as_str().unwrap_or("")) {
            map.insert(k, Value::String(v));
        }
        Value::Object(map)
    } else {
        raw
    };
    let access_token = pick_str(&obj, &["access_token", "accessToken"])
        .ok_or_else(|| "令牌端点未返回 access_token".to_string())?;
    Ok(OAuth2Token {
        access_token,
        refresh_token: pick_str(&obj, &["refresh_token", "refreshToken"]),
        id_token: pick_str(&obj, &["id_token", "idToken"]),
        token_type: pick_str(&obj, &["token_type", "tokenType"]).unwrap_or_else(|| "Bearer".into()),
        expires_in: obj
            .get("expires_in")
            .or_else(|| obj.get("expiresIn"))
            .and_then(Value::as_i64),
        scope: pick_str(&obj, &["scope"]),
        raw: obj,
    })
}

async fn post_form(
    client: &reqwest::Client,
    url: &str,
    params: &[(&str, &str)],
    basic: Option<(&str, &str)>,
) -> Result<Value, String> {
    let mut req = client
        .post(url)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .form(params);
    if let Some((id, secret)) = basic {
        req = req.basic_auth(id, Some(secret));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("请求令牌端点失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("令牌端点返回 HTTP {status}：{}", text.chars().take(300).collect::<String>()));
    }
    if let Ok(v) = serde_json::from_str::<Value>(&text) {
        return Ok(v);
    }
    Ok(Value::String(text))
}

async fn exchange_code(
    client: &reqwest::Client,
    cfg: &OAuth2Config,
    redirect_uri: &str,
    verifier: &str,
    code: &str,
) -> Result<OAuth2Token, String> {
    let mut params: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("code_verifier", verifier),
        ("client_id", cfg.client_id.trim()),
    ];
    let secret = cfg.client_secret.trim();
    let basic = match cfg.token_auth_method.as_str() {
        "client_secret_basic" => {
            if !secret.is_empty() {
                Some((cfg.client_id.trim(), secret))
            } else {
                None
            }
        }
        "client_secret_post" => {
            if !secret.is_empty() {
                params.push(("client_secret", secret));
            }
            None
        }
        _ => None,
    };
    let raw = post_form(client, cfg.token_url.trim(), &params, basic).await?;
    normalize_token(raw)
}

async fn refresh_token(
    client: &reqwest::Client,
    cfg: &OAuth2Config,
    refresh: &str,
) -> Result<OAuth2Token, String> {
    let mut params: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh),
        ("client_id", cfg.client_id.trim()),
    ];
    let secret = cfg.client_secret.trim();
    let basic = match cfg.token_auth_method.as_str() {
        "client_secret_basic" => {
            if !secret.is_empty() {
                Some((cfg.client_id.trim(), secret))
            } else {
                None
            }
        }
        "client_secret_post" => {
            if !secret.is_empty() {
                params.push(("client_secret", secret));
            }
            None
        }
        _ => None,
    };
    let raw = post_form(client, cfg.token_url.trim(), &params, basic).await?;
    let mut token = normalize_token(raw)?;
    if token.refresh_token.is_none() {
        token.refresh_token = Some(refresh.to_string());
    }
    Ok(token)
}

/// 解析 JWT 中间段（仅用于展示账号标识，不做签名校验——授权依据始终是 token 端点响应）。
fn id_token_claims(id_token: &str) -> Option<Value> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .or_else(|_| general_purpose::URL_SAFE.decode(payload))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    uid: Option<String>,
    nickname: Option<String>,
    email: Option<String>,
}

fn profile_from_value(v: &Value) -> Profile {
    let claims = v
        .get("id_token")
        .and_then(Value::as_str)
        .and_then(id_token_claims);
    let source = claims.as_ref().unwrap_or(v);
    Profile {
        uid: pick_str(v, &["sub", "uid", "id", "login", "preferred_username"])
            .or_else(|| pick_str(source, &["sub", "uid", "id", "login", "preferred_username"])),
        nickname: pick_str(v, &["name", "nickname", "login", "preferred_username"])
            .or_else(|| pick_str(source, &["name", "nickname", "login", "preferred_username"])),
        email: pick_str(v, &["email", "user_email"])
            .or_else(|| pick_str(source, &["email"])),
    }
}

async fn fetch_profile(client: &reqwest::Client, cfg: &OAuth2Config, token: &OAuth2Token) -> Profile {
    if cfg.userinfo_url.trim().is_empty() {
        return profile_from_value(&json!({ "id_token": token.id_token }));
    }
    let auth = format!("Bearer {}", token.access_token);
    let resp = client
        .get(cfg.userinfo_url.trim())
        .header("Authorization", auth)
        .header("Accept", "application/json")
        .send()
        .await;
    if let Ok(resp) = resp {
        if resp.status().is_success() {
            if let Ok(v) = resp.json::<Value>().await {
                let p = profile_from_value(&v);
                if p.uid.is_some() || p.email.is_some() {
                    return p;
                }
            }
        }
    }
    profile_from_value(&json!({ "id_token": token.id_token }))
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        paths::home_dir().join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// 平台内置凭据文件（仅填已核实格式；其余要求用户在配置里指定）。
fn builtin_credential_file(platform: &str) -> Option<PathBuf> {
    match platform {
        "gemini-cli" => Some(paths::home_dir().join(".gemini").join("oauth_creds.json")),
        _ => None,
    }
}

fn credential_target(platform: &str, cfg: &OAuth2Config, home_override: Option<&Path>) -> Option<PathBuf> {
    if !cfg.credential_file.trim().is_empty() {
        let p = expand_home(cfg.credential_file.trim());
        return if p.is_absolute() {
            Some(p)
        } else {
            let default_home = paths::home_dir();
            let base = home_override.unwrap_or(default_home.as_path());
            Some(base.join(p))
        };
    }
    let builtin = builtin_credential_file(platform)?;
    if let Some(home) = home_override {
        // 测试隔离：把 ~/.gemini 重定向到临时 home。
        let rel = builtin.strip_prefix(paths::home_dir()).ok()?;
        Some(home.join(rel))
    } else {
        Some(builtin)
    }
}

/// 替换凭据模板占位符；内置格式按已核实的平台原生结构生成。
pub fn render_credential(platform: &str, cfg: &OAuth2Config, token: &OAuth2Token) -> String {
    if !cfg.credential_json.trim().is_empty() {
        let expiry_ms = chrono::Utc::now().timestamp_millis()
            + token.expires_in.unwrap_or(3600) * 1000;
        let replacements: HashMap<&str, String> = [
            ("{{access_token}}", token.access_token.clone()),
            ("{{refresh_token}}", token.refresh_token.clone().unwrap_or_default()),
            ("{{id_token}}", token.id_token.clone().unwrap_or_default()),
            ("{{token_type}}", token.token_type.clone()),
            ("{{scope}}", token.scope.clone().unwrap_or_default()),
            ("{{expires_in}}", token.expires_in.unwrap_or(3600).to_string()),
            ("{{expiry_date}}", expiry_ms.to_string()),
        ]
        .into_iter()
        .collect();
        let mut out = cfg.credential_json.clone();
        for (k, v) in replacements {
            out = out.replace(k, &v.replace('\\', "\\\\").replace('"', "\\\""));
        }
        return out;
    }
    match platform {
        "gemini-cli" => {
            let expiry = chrono::Utc::now().timestamp_millis()
                + token.expires_in.unwrap_or(3600) * 1000
                - 60_000;
            let mut obj = serde_json::Map::new();
            obj.insert("access_token".into(), json!(token.access_token));
            if let Some(r) = &token.refresh_token {
                obj.insert("refresh_token".into(), json!(r));
            }
            if let Some(id) = &token.id_token {
                obj.insert("id_token".into(), json!(id));
            }
            obj.insert("token_type".into(), json!(token.token_type));
            obj.insert(
                "scope".into(),
                json!(token.scope.clone().unwrap_or_else(|| cfg.scope.clone())),
            );
            obj.insert("expiry_date".into(), json!(expiry));
            serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// 写回平台原始凭据；返回写回路径。开启「操作前自动备份」时先备份目标文件。
fn write_credential(
    platform: &str,
    cfg: &OAuth2Config,
    token: &OAuth2Token,
    home_override: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let Some(target) = credential_target(platform, cfg, home_override) else {
        return Ok(None);
    };
    let content = render_credential(platform, cfg, token);
    if content.trim().is_empty() {
        return Err(format!(
            "平台 {platform} 未配置凭据写回格式，请在设置页填写 credentialFile 与 credentialJson"
        ));
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(&content) {
        if !parsed.is_object() {
            return Err("凭据模板必须生成 JSON 对象".into());
        }
    } else {
        return Err("凭据模板生成的不是合法 JSON，请检查引号与占位符".into());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("凭据目录创建失败：{e}"))?;
    }
    if target.is_file() && settings::backup_enabled() {
        let backup_root = paths::home_dir()
            .join(".nexum")
            .join("backups")
            .join("oauth2")
            .join(platform)
            .join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string());
        let _ = std::fs::create_dir_all(&backup_root);
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("credential.json");
        let _ = std::fs::copy(&target, backup_root.join(name));
    }
    fsutil::durable_write_str(&target, &content)
        .map_err(|e| format!("写回平台凭据失败（{}）：{e}", target.display()))?;

    // Gemini CLI 以 settings.json 的 selectedAuthType 区分 OAuth 登录与 API Key。
    if platform == "gemini-cli" {
        let settings_path = target.parent().map(|d| d.join("settings.json"));
        if let Some(path) = settings_path {
            if path.is_file() {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    if let Ok(mut v) = serde_json::from_str::<Value>(&text) {
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert("selectedAuthType".into(), json!("oauth-personal"));
                            let _ = fsutil::durable_write_str(
                                &path,
                                &serde_json::to_string_pretty(&v).unwrap_or_default(),
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(Some(target))
}

/// 这些平台的账号列表来自 WorkBuddy 账号库（`accounts::*`），而不是工具档案库。
fn uses_account_library(platform: &str) -> bool {
    matches!(
        platform,
        "workbuddy" | "codebuddy-ide" | "codebuddy-cli" | "vscode-codebuddy"
    )
}

/// 让平台工具自身识别新凭据，进入对应账号档案；失败只记录为 warning，不否定授权结果。
fn capture_after_write(platform: &str, name: &str, result: &mut Value) {
    if uses_account_library(platform) {
        return; // 账号库由 save_collected 处理
    }
    if tool_accounts::is_supported(platform) {
        match tool_accounts::capture(platform, name, "OAuth 2.0 登录") {
            Ok(payload) => {
                result["payload"] = payload;
            }
            Err(e) => {
                let mut warnings: Vec<Value> = result["warnings"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                warnings.push(json!(format!("凭据已写回，但生成账号档案失败：{e}")));
                result["warnings"] = json!(warnings);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 登录会话状态机
// ---------------------------------------------------------------------------

struct Callback {
    code: Option<String>,
    error: Option<String>,
}

struct OAuth2Session {
    platform: String,
    cfg: OAuth2Config,
    redirect_uri: String,
    state: String,
    code_verifier: String,
    expires_at: i64,
    listener: TcpListener,
    callback: Option<Callback>,
    done: bool,
    result: Option<Value>,
    error: Option<String>,
}

static SESSIONS: OnceLock<Mutex<HashMap<String, OAuth2Session>>> = OnceLock::new();

fn sessions() -> &'static Mutex<HashMap<String, OAuth2Session>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// 发起一次标准 OAuth 2.0 授权码 + PKCE 登录。
pub async fn oauth2_start(platform: String) -> Result<Value, String> {
    let platform = platform.trim().to_string();
    let cfg = effective_config(&platform, &load_overrides());
    if !cfg.is_ready() {
        return Err(format!(
            "平台 {platform} 尚未配置 OAuth 2.0：请在「设置 → OAuth 2.0 平台配置」填写授权端点、令牌端点与 Client ID / Client Secret"
        ));
    }
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("本地回调端口绑定失败：{e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("本地回调端口配置失败：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("读取回调端口失败：{e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}{}", cfg.redirect_path);
    let state = random_token();
    let code_verifier = random_token();
    let challenge = pkce_challenge(&code_verifier);
    let authorization_uri = build_authorize_url(&cfg, &redirect_uri, &state, &challenge);

    let login_id = format!("nx2_{}", uuid::Uuid::new_v4().simple());
    sessions().lock().unwrap().insert(
        login_id.clone(),
        OAuth2Session {
            platform: platform.clone(),
            cfg,
            redirect_uri: redirect_uri.clone(),
            state,
            code_verifier,
            expires_at: now_secs() + TIMEOUT_SECONDS,
            listener,
            callback: None,
            done: false,
            result: None,
            error: None,
        },
    );
    Ok(json!({
        "loginId": login_id,
        "platform": platform,
        "authorizationUri": authorization_uri,
        "redirectUri": redirect_uri,
        "expiresIn": TIMEOUT_SECONDS,
    }))
}

fn write_http_response(stream: &mut std::net::TcpStream, ok: bool) {
    let body = if ok { CALLBACK_OK_HTML } else { CALLBACK_ERR_HTML };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}",
        status = if ok { 200 } else { 400 },
        reason = if ok { "OK" } else { "Bad Request" },
        len = body.len(),
    );
    use std::io::Write;
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

/// 非阻塞读取一次本地回调；无连接返回 None。
fn try_accept_callback(session: &mut OAuth2Session) -> Option<Callback> {
    let (mut stream, _) = session.listener.accept().ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    use std::io::Read;
    let mut buf = [0u8; 8192];
    let mut read = 0usize;
    while read < buf.len() {
        match stream.read(&mut buf[read..]) {
            Ok(0) => break,
            Ok(n) => {
                read += n;
                if buf[..read].windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf[..read]);
    let first_line = text.lines().next().unwrap_or("");
    let Some((path, query)) = parse_callback_request(first_line) else {
        write_http_response(&mut stream, false);
        return Some(Callback { code: None, error: Some("回调请求格式无效".into()) });
    };
    if !path.starts_with(&session.cfg.redirect_path) {
        write_http_response(&mut stream, false);
        return None;
    }
    let state = query.get("state").cloned().unwrap_or_default();
    let valid = constant_time_eq(&state, &session.state);
    let callback = Callback {
        code: query.get("code").cloned(),
        error: query
            .get("error")
            .cloned()
            .or_else(|| (!valid).then(|| "state 校验失败，已拒绝本次授权回调".to_string())),
    };
    write_http_response(&mut stream, valid && callback.code.is_some() && callback.error.is_none());
    Some(callback)
}

fn finish_error(login_id: &str, error: String) -> Value {
    if let Some(s) = sessions().lock().unwrap().get_mut(login_id) {
        s.done = true;
        s.error = Some(error.clone());
    }
    json!({ "done": true, "error": error })
}

/// 轮询回调状态并完成令牌交换 / 凭据写回 / 账号入库。
pub async fn oauth2_poll(login_id: String) -> Value {
    let callback = {
        let mut map = sessions().lock().unwrap();
        let Some(s) = map.get_mut(&login_id) else {
            return json!({ "done": true, "error": "登录请求不存在或已失效，请重新发起" });
        };
        if s.done {
            return json!({
                "done": true,
                "result": s.result.clone(),
                "error": s.error.clone(),
            });
        }
        if now_secs() > s.expires_at {
            s.done = true;
            s.error = Some("授权已超时，请重新发起".into());
            return json!({ "done": true, "error": "授权已超时，请重新发起" });
        }
        if s.callback.is_none() {
            s.callback = try_accept_callback(s);
        }
        match s.callback.as_ref() {
            None => return json!({ "done": false }),
            Some(cb) => {
                let platform = s.platform.clone();
                let cfg = s.cfg.clone();
                let redirect_uri = s.redirect_uri.clone();
                let verifier = s.code_verifier.clone();
                (platform, cfg, redirect_uri, verifier, cb.code.clone(), cb.error.clone())
            }
        }
    };
    let (platform, cfg, redirect_uri, verifier, code, error) = callback;
    if let Some(error) = error {
        return finish_error(&login_id, format!("授权未完成：{error}"));
    }
    let Some(code) = code else {
        return finish_error(&login_id, "授权回调缺少 code".into());
    };
    let Ok(client) = net::client(settings::proxy().as_deref()) else {
        return json!({ "done": false });
    };
    let token = match exchange_code(&client, &cfg, &redirect_uri, &verifier, &code).await {
        Ok(t) => t,
        Err(e) => return finish_error(&login_id, e),
    };
    let profile = fetch_profile(&client, &cfg, &token).await;
    let display_name = profile
        .nickname
        .clone()
        .or_else(|| profile.email.clone())
        .or_else(|| profile.uid.clone())
        .unwrap_or_else(|| "OAuth 2.0 账号".to_string());
    let credential = match write_credential(&platform, &cfg, &token, None) {
        Ok(p) => p,
        Err(e) => return finish_error(&login_id, e),
    };

    let mut result = json!({
        "platform": platform,
        "name": display_name,
        "uid": profile.uid,
        "email": profile.email,
        "credentialFile": credential.as_ref().map(|p| p.to_string_lossy().to_string()),
        "warnings": [],
    });
    if uses_account_library(&platform) {
        let uid = profile.uid.unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        let collected = json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "uid": uid,
            "nickname": profile.nickname,
            "email": profile.email,
            "source": "oauth2",
            "access_token": token.access_token,
            "refresh_token": token.refresh_token,
            "token_type": token.token_type,
            "auth_raw": token.raw,
            "createdAt": chrono::Utc::now().timestamp_millis(),
            "refreshedAt": chrono::Utc::now().timestamp_millis(),
        });
        match accounts::save_collected(collected) {
            Ok(payload) => result["payload"] = payload,
            Err(e) => return finish_error(&login_id, format!("保存账号失败：{e}")),
        }
    } else {
        capture_after_write(&platform, &display_name, &mut result);
    }
    if let Some(s) = sessions().lock().unwrap().get_mut(&login_id) {
        s.done = true;
        s.result = Some(result.clone());
    }
    json!({ "done": true, "result": result })
}

/// 取消一次进行中的授权（释放回环监听端口）。
pub fn oauth2_cancel(login_id: &str) -> Value {
    let removed = sessions().lock().unwrap().remove(login_id).is_some();
    json!({ "ok": removed })
}

/// 使用账号库中的 refresh_token 刷新令牌并写回平台原始凭据。
pub async fn oauth2_refresh(platform: &str, uid: &str) -> Result<Value, String> {
    let cfg = effective_config(platform, &load_overrides());
    if cfg.token_url.trim().is_empty() || cfg.client_id.trim().is_empty() {
        return Err("该平台未配置 OAuth 2.0 令牌端点与 Client ID，无法刷新".into());
    }
    let account = accounts::find_by_uid(uid)
        .ok_or_else(|| "账号库中未找到该账号".to_string())?;
    let refresh = account
        .get("refresh_token")
        .or_else(|| account.get("refreshToken"))
        .or_else(|| account.get("auth_raw").and_then(|r| r.get("refresh_token")))
        .or_else(|| account.get("auth_raw").and_then(|r| r.get("refreshToken")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "该账号没有 refresh_token，请重新授权".to_string())?
        .to_string();
    let client = net::client(settings::proxy().as_deref())?;
    let token = refresh_token(&client, &cfg, &refresh).await?;
    let credential = write_credential(platform, &cfg, &token, None)?;
    Ok(json!({
        "ok": true,
        "platform": platform,
        "uid": uid,
        "credentialFile": credential.as_ref().map(|p| p.to_string_lossy().to_string()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc7636_vector() {
        // RFC 7636 Appendix B 测试向量
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn authorize_url_contains_pkce_state_and_extra_params() {
        let cfg = OAuth2Config {
            authorize_url: "https://auth.example.com/authorize".into(),
            client_id: "cid-1".into(),
            scope: "openid email".into(),
            extra_auth_params: r#"{"access_type":"offline"}"#.into(),
            ..Default::default()
        };
        let url = build_authorize_url(&cfg, "http://127.0.0.1:1234/callback", "st-1", "ch-1");
        assert!(url.starts_with("https://auth.example.com/authorize?"));
        for part in [
            "response_type=code",
            "client_id=cid-1",
            "redirect_uri=http%3A%2F%2F127.0.0.1%3A1234%2Fcallback",
            "code_challenge=ch-1",
            "code_challenge_method=S256",
            "state=st-1",
            "scope=openid%20email",
            "access_type=offline",
        ] {
            assert!(url.contains(part), "missing {part} in {url}");
        }
    }

    #[test]
    fn callback_request_parses_query_and_decodes_utf8() {
        let (path, q) = parse_callback_request(
            "GET /oauth2callback?code=a%2Bb&state=st%201&error=access_denied HTTP/1.1",
        )
        .unwrap();
        assert_eq!(path, "/oauth2callback");
        assert_eq!(q.get("code").map(String::as_str), Some("a+b"));
        assert_eq!(q.get("state").map(String::as_str), Some("st 1"));
        assert_eq!(q.get("error").map(String::as_str), Some("access_denied"));
        assert!(parse_callback_request("POST /callback HTTP/1.1").is_none());
    }

    #[test]
    fn normalize_token_handles_json_and_form_responses() {
        let json_tok = normalize_token(json!({
            "accessToken": "at-1",
            "refresh_token": "rt-1",
            "expires_in": 3600
        }))
        .unwrap();
        assert_eq!(json_tok.access_token, "at-1");
        assert_eq!(json_tok.refresh_token.as_deref(), Some("rt-1"));

        let form_tok = normalize_token(Value::String(
            "access_token=at-2&scope=read%3Auser&token_type=bearer".into(),
        ))
        .unwrap();
        assert_eq!(form_tok.access_token, "at-2");
        assert_eq!(form_tok.scope.as_deref(), Some("read:user"));
        assert!(normalize_token(json!({"error": "invalid_grant"})).is_err());
    }

    #[test]
    fn builtin_configs_never_embed_client_credentials() {
        // 源码不内置任何 Client ID / Secret（公开客户端凭据也会触发 GitHub 推送保护），
        // 端点、作用域与写回格式照常内置；凭据由设置页或环境变量提供。
        for id in platform_registry::all_platform_ids() {
            let cfg = builtin_config(id);
            assert!(cfg.client_id.is_empty(), "{id} 不得在源码内置 Client ID");
            assert!(cfg.client_secret.is_empty(), "{id} 不得在源码内置 Client Secret");
        }
        let gemini = builtin_config("gemini-cli");
        assert_eq!(gemini.redirect_path, "/oauth2callback");
        assert_eq!(gemini.token_url, "https://oauth2.googleapis.com/token");
        let copilot = builtin_config("copilot-cli");
        assert!(copilot.authorize_url.contains("github.com/login/oauth/authorize"));
    }

    #[test]
    fn ready_only_after_credentials_are_configured() {
        // 没有任何内置平台在源码里自带凭据；未提供凭据时都不就绪。
        for id in platform_registry::all_platform_ids() {
            assert!(!builtin_config(id).is_ready(), "{id} 不应在源码内置凭据后就绪");
        }
        // 环境变量提供客户端凭据后，Gemini CLI 就绪（端点与作用域已内置）。
        let from_env = effective_config_with("gemini-cli", &Overrides::default(), &|k| match k {
            GEMINI_CLIENT_ID_ENV => Some("env-client-id".to_string()),
            GEMINI_CLIENT_SECRET_ENV => Some("env-client-secret".to_string()),
            _ => None,
        });
        assert!(from_env.is_ready());
        assert_eq!(from_env.client_id, "env-client-id");
        assert_eq!(from_env.client_secret, "env-client-secret");
        // 设置页保存的配置优先于环境变量。
        let mut overrides = Overrides::default();
        let mut saved = builtin_config("gemini-cli");
        saved.client_id = "cfg-client-id".into();
        saved.client_secret = "cfg-client-secret".into();
        overrides.platforms.insert("gemini-cli".to_string(), saved);
        let from_cfg = effective_config_with("gemini-cli", &overrides, &|k| match k {
            GEMINI_CLIENT_ID_ENV => Some("env-client-id".to_string()),
            _ => None,
        });
        assert!(from_cfg.is_ready());
        assert_eq!(from_cfg.client_id, "cfg-client-id");
        assert_eq!(from_cfg.client_secret, "cfg-client-secret");
        // 环境变量只对 Gemini CLI 生效，其他平台不会因此就绪。
        let copilot = effective_config_with("copilot-cli", &Overrides::default(), &|k| match k {
            GEMINI_CLIENT_ID_ENV => Some("env-client-id".to_string()),
            _ => None,
        });
        assert!(!copilot.is_ready());
    }

    #[test]
    fn config_override_merges_without_touching_real_file() {
        let mut base = builtin_config("copilot-cli");
        let patch = OAuth2Config {
            client_id: "my-client".into(),
            ..Default::default()
        };
        merge_config(&mut base, &patch);
        assert_eq!(base.client_id, "my-client");
        assert_eq!(base.token_url, "https://github.com/login/oauth/access_token");
    }

    #[test]
    fn render_credential_gemini_and_custom_template() {
        let token = OAuth2Token {
            access_token: "at".into(),
            refresh_token: Some("rt".into()),
            id_token: Some("idt".into()),
            token_type: "Bearer".into(),
            expires_in: Some(3600),
            scope: Some("scope-a".into()),
            raw: json!({}),
        };
        let gemini_cfg = builtin_config("gemini-cli");
        let rendered: Value =
            serde_json::from_str(&render_credential("gemini-cli", &gemini_cfg, &token)).unwrap();
        assert_eq!(rendered["access_token"], "at");
        assert_eq!(rendered["refresh_token"], "rt");
        assert_eq!(rendered["id_token"], "idt");
        assert_eq!(rendered["scope"], "scope-a");
        assert!(rendered["expiry_date"].as_i64().unwrap() > 1_700_000_000_000);

        let custom = OAuth2Config {
            credential_json: r#"{"token":"{{access_token}}","refresh":"{{refresh_token}}"}"#.into(),
            ..Default::default()
        };
        let rendered: Value =
            serde_json::from_str(&render_credential("codex", &custom, &token)).unwrap();
        assert_eq!(rendered["token"], "at");
        assert_eq!(rendered["refresh"], "rt");
    }

    #[test]
    fn write_credential_respects_backup_setting_and_writes_native_format() {
        let home = std::env::temp_dir().join(format!("nexum-oauth2-home-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&home).unwrap();
        let cfg = builtin_config("gemini-cli");
        let token = OAuth2Token {
            access_token: "at-new".into(),
            refresh_token: Some("rt-new".into()),
            id_token: None,
            token_type: "Bearer".into(),
            expires_in: Some(3600),
            scope: None,
            raw: json!({}),
        };
        let target = credential_target("gemini-cli", &cfg, Some(&home)).unwrap();
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, r#"{"access_token":"at-old"}"#).unwrap();
        {
            let _g = settings::backup_override(false);
            let written = write_credential("gemini-cli", &cfg, &token, Some(&home)).unwrap();
            assert_eq!(written.as_deref(), Some(target.as_path()));
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
            assert_eq!(v["access_token"], "at-new");
        }
        let _ = std::fs::remove_dir_all(&home);
    }
}
