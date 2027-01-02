//! 账号凭据联网校验（第二层探测）：向**平台官方接口**发一次只读鉴权请求，
//! 判断保存的凭据是否仍被平台接受（未过期、未被吊销）。
//!
//! 口径与约束：
//! - 只在用户显式触发时执行，不随列表加载自动联网；
//! - 凭据只发给凭据签发方自己的官方端点（WorkBuddy 国内 / 国际版、Anthropic、Google、OpenAI），
//!   不发给任何第三方；请求头与响应正文都不写日志、不回传前端、不落盘；
//! - 只做只读 GET，不刷新令牌、不改写任何账号文件；
//! - 结果分四类：`valid` 平台确认有效、`invalid` 平台判定失效、`indeterminate` 无法判断
//!   （网络不可达 / 403 地区限制 / 429 / 5xx / 非预期响应）、`unsupported` 该平台或该凭据
//!   形态没有可用的校验方式；
//! - 仅覆盖有稳定公开校验端点的平台：WorkBuddy（国内 / 国际版）与 Claude Code、Gemini CLI、
//!   Codex（API Key）三个 AI 工具；其余平台凭据由各自模型服务商签发，返回 `unsupported`。

use serde_json::Value;

use crate::infrastructure::net;
use crate::platforms::workbuddy::paths::Variant;
use crate::platforms::models as platform_models;
use crate::application::settings;

const PROBE_TIMEOUT_SECONDS: u64 = 12;
const PROBE_CONNECT_TIMEOUT_SECONDS: u64 = 6;

const UNSUPPORTED_TOOL_MSG: &str =
    "该平台凭据由各模型服务商签发，没有统一的校验接口，暂不支持联网校验";

/// WorkBuddy 国内 / 国际版网关接口：未带有效令牌时返回 401，带有效令牌后由业务接口响应
/// （GET 到只接受 POST 的路由通常是 4xx「方法不允许」），因此除 401 外的 4xx 视为已通过鉴权。
const WORKBUDDY_CN_PROBE_URL: &str = "https://www.codebuddy.cn/v2/chat/completions";
const WORKBUDDY_AI_PROBE_URL: &str = "https://www.workbuddy.ai/v2/chat/completions";

/// Claude Code：Anthropic 官方 OAuth 用户信息接口（与 OAuth 2.0 内置配置一致）。
const CLAUDE_PROBE_URL: &str = "https://api.anthropic.com/v1/me";
/// Gemini CLI：Google OAuth 用户信息接口（与 OAuth 2.0 内置配置一致）。
const GEMINI_OAUTH_PROBE_URL: &str = "https://www.googleapis.com/oauth2/v3/userinfo";
/// Gemini CLI：API Key 方式校验模型列表接口。
const GEMINI_API_KEY_PROBE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";
/// Codex：OpenAI API Key 校验模型列表接口。
const CODEX_PROBE_URL: &str = "https://api.openai.com/v1/models";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// 平台确认凭据有效。
    Valid,
    /// 平台判定凭据已失效（过期 / 被吊销 / 已改密）。
    Invalid,
    /// 无法判断（网络不可达、地区限制、限流、平台异常等）。
    Indeterminate,
    /// 该平台或该凭据形态不支持联网校验。
    Unsupported,
}

impl ProbeOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            ProbeOutcome::Valid => "valid",
            ProbeOutcome::Invalid => "invalid",
            ProbeOutcome::Indeterminate => "indeterminate",
            ProbeOutcome::Unsupported => "unsupported",
        }
    }
}

/// 一次校验请求的规格（纯数据，便于单测）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeSpec {
    pub url: String,
    /// 请求头（含凭据）：只用于发往对应官方端点，绝不返回前端或写日志。
    pub headers: Vec<(String, String)>,
    /// 视为「凭据已失效」的 HTTP 状态码。
    pub invalid_statuses: &'static [u16],
    /// 网关型接口：除 401 外，其它 4xx 只说明请求已通过鉴权。
    pub gateway_auth_only: bool,
}

fn bearer_spec(url: &str, token: &str, invalid_statuses: &'static [u16], gateway: bool) -> ProbeSpec {
    ProbeSpec {
        url: url.to_string(),
        headers: vec![
            ("Authorization".to_string(), format!("Bearer {token}")),
            ("Accept".to_string(), "application/json".to_string()),
        ],
        invalid_statuses,
        gateway_auth_only: gateway,
    }
}

// ---------------------------------------------------------------------------
// 结果构造与状态分类
// ---------------------------------------------------------------------------

fn result_json(
    outcome: ProbeOutcome,
    http_status: Option<u16>,
    message: impl Into<String>,
    checked_at: i64,
) -> Value {
    serde_json::json!({
        "outcome": outcome.as_str(),
        "httpStatus": http_status,
        "message": message.into(),
        "checkedAt": checked_at,
    })
}

fn unsupported_result(message: impl Into<String>) -> Value {
    result_json(
        ProbeOutcome::Unsupported,
        None,
        message,
        chrono::Utc::now().timestamp_millis(),
    )
}

/// 按 HTTP 状态码分类（纯函数）。`spec` 决定失效状态码与网关型规则。
pub fn classify(spec: &ProbeSpec, status: u16) -> (ProbeOutcome, String) {
    if (200..300).contains(&status) {
        return (
            ProbeOutcome::Valid,
            "联网校验通过：平台确认该凭据有效".to_string(),
        );
    }
    if spec.invalid_statuses.contains(&status) {
        return (
            ProbeOutcome::Invalid,
            "联网校验未通过：平台判定该凭据已失效，请重新登录并更新凭据".to_string(),
        );
    }
    match status {
        403 => (
            ProbeOutcome::Indeterminate,
            "平台拒绝访问（HTTP 403），可能受地区限制或权限不足，暂时无法判断凭据状态".to_string(),
        ),
        429 => (
            ProbeOutcome::Indeterminate,
            "平台请求过于频繁（HTTP 429），请稍后再试".to_string(),
        ),
        500..=599 => (
            ProbeOutcome::Indeterminate,
            format!("平台服务暂时不可用（HTTP {status}），请稍后再试"),
        ),
        _ if spec.gateway_auth_only && (400..500).contains(&status) => (
            ProbeOutcome::Valid,
            "联网校验通过：请求已通过平台鉴权".to_string(),
        ),
        _ => (
            ProbeOutcome::Indeterminate,
            format!("平台返回 HTTP {status}，无法判断凭据状态"),
        ),
    }
}

// ---------------------------------------------------------------------------
// 平台规格：WorkBuddy 账号库
// ---------------------------------------------------------------------------

/// WorkBuddy 账号的校验规格：仅支持明文令牌；`$wbEncrypted` 加密信封无法解密，返回说明。
pub fn workbuddy_probe_spec(acc: &Value) -> Result<ProbeSpec, String> {
    let token = crate::platforms::workbuddy::accounts::plain_access_token(acc).ok_or_else(|| {
        "该账号只保存了加密凭据或未保存凭据，无法联网校验".to_string()
    })?;
    let url = match crate::platforms::workbuddy::accounts::variant_of_account(acc) {
        Variant::Cn => WORKBUDDY_CN_PROBE_URL,
        Variant::Ai => WORKBUDDY_AI_PROBE_URL,
    };
    Ok(bearer_spec(url, &token, &[401], true))
}

/// 联网校验 WorkBuddy 账号库里的某条账号。
pub async fn probe_workbuddy(uid: &str) -> Result<Value, String> {
    let acc = crate::platforms::workbuddy::accounts::find_by_uid(uid)
        .ok_or_else(|| "未找到该账号，可能已被移除".to_string())?;
    match workbuddy_probe_spec(&acc) {
        Ok(spec) => Ok(send_probe(&spec).await),
        Err(reason) => Ok(unsupported_result(reason)),
    }
}

// ---------------------------------------------------------------------------
// 平台规格：AI 工具账号快照
// ---------------------------------------------------------------------------

/// 该 AI 工具是否内置联网校验规格（前端据此决定是否显示「联网检测」按钮）。
pub fn supports_tool(tool: &str) -> bool {
    matches!(tool, "claude-code" | "gemini-cli" | "codex")
}

/// 联网校验某工具账号档案保存的快照凭据。
pub async fn probe_tool(tool: &str, id: &str) -> Result<Value, String> {
    if !crate::platforms::agents::accounts::is_supported(tool) {
        return Err(format!("不支持的平台：{tool}"));
    }
    if !supports_tool(tool) {
        return Ok(unsupported_result(UNSUPPORTED_TOOL_MSG));
    }
    let blobs = crate::platforms::agents::accounts::snapshot_blobs(tool, id)?;
    match tool_probe_spec(tool, &blobs) {
        Ok(spec) => Ok(send_probe(&spec).await),
        Err(reason) => Ok(unsupported_result(reason)),
    }
}

/// 从快照文件里构造校验规格（纯函数）。`Err` 为面向用户的不支持原因。
pub fn tool_probe_spec(tool: &str, blobs: &[(String, Vec<u8>)]) -> Result<ProbeSpec, String> {
    match tool {
        "claude-code" => {
            let token = blob_json(blobs, "credentials.json")
                .as_ref()
                .and_then(|creds| {
                    str_at(creds, &["claudeAiOauth", "accessToken"])
                        .or_else(|| str_at(creds, &["accessToken"]))
                        .or_else(|| str_at(creds, &["access_token"]))
                })
                .ok_or_else(|| {
                    "快照里没有可联网校验的 OAuth 登录令牌（API Key / 中转站配置暂不支持联网校验）"
                        .to_string()
                })?;
            // 401 表示令牌失效；403 可能是地区限制，按「无法判断」处理。
            Ok(bearer_spec(CLAUDE_PROBE_URL, &token, &[401], false))
        }
        "gemini-cli" => {
            if let Some(creds) = blob_json(blobs, "oauth_creds.json") {
                if let Some(token) = str_at(&creds, &["access_token"])
                    .or_else(|| str_at(&creds, &["accessToken"]))
                {
                    return Ok(bearer_spec(GEMINI_OAUTH_PROBE_URL, &token, &[401], false));
                }
            }
            if let Some(key) = dotenv_value(blobs, &["GEMINI_API_KEY", "GOOGLE_API_KEY"]) {
                return Ok(ProbeSpec {
                    url: GEMINI_API_KEY_PROBE_URL.to_string(),
                    headers: vec![
                        ("x-goog-api-key".to_string(), key),
                        ("Accept".to_string(), "application/json".to_string()),
                    ],
                    invalid_statuses: &[400, 401, 403],
                    gateway_auth_only: false,
                });
            }
            Err("快照里没有可联网校验的 Google 登录令牌或 Gemini API Key".to_string())
        }
        "codex" => {
            let auth = blob_json(blobs, "auth.json")
                .ok_or_else(|| "快照里的 Codex 凭据文件无法解析，无法联网校验".to_string())?;
            if let Some(key) = str_at(&auth, &["OPENAI_API_KEY"]) {
                return Ok(bearer_spec(CODEX_PROBE_URL, &key, &[401], false));
            }
            if str_at(&auth, &["tokens", "access_token"]).is_some() {
                return Err(
                    "该账号使用 ChatGPT 登录令牌，平台没有公开的校验接口，暂不支持联网校验"
                        .to_string(),
                );
            }
            Err("快照里没有可联网校验的 OpenAI API Key".to_string())
        }
        _ => Err(UNSUPPORTED_TOOL_MSG.to_string()),
    }
}

// ---------------------------------------------------------------------------
// 快照内容解析辅助
// ---------------------------------------------------------------------------

fn blob_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > 512 * 1024 || bytes.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn last_segment(key: &str) -> String {
    key.rsplit('/').next().unwrap_or(key).to_ascii_lowercase()
}

/// 同名文件取第一个能解析成 JSON 的快照文件（支持 JSONC 注释）。
fn blob_json(blobs: &[(String, Vec<u8>)], file_name: &str) -> Option<Value> {
    for (key, bytes) in blobs {
        if last_segment(key) != file_name {
            continue;
        }
        let Some(text) = blob_text(bytes) else {
            continue;
        };
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            return Some(v);
        }
        if let Ok(v) = serde_json::from_str::<Value>(&platform_models::strip_jsonc(&text)) {
            return Some(v);
        }
    }
    None
}

/// 读取 JSON 指定路径上的非空字符串（值两端空白会被去掉）。
fn str_at(value: &Value, path: &[&str]) -> Option<String> {
    let mut cur = value;
    for key in path {
        cur = cur.get(*key)?;
    }
    let s = cur.as_str()?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// 从 `.env` 快照里读第一个命中的键（`key=value` / `export key=value`，去引号）。
fn dotenv_value(blobs: &[(String, Vec<u8>)], keys: &[&str]) -> Option<String> {
    for (key, bytes) in blobs {
        let name = last_segment(key);
        if !(name == ".env" || name.starts_with(".env.")) {
            continue;
        }
        let Some(text) = blob_text(bytes) else {
            continue;
        };
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.strip_prefix("export ").unwrap_or(line).trim();
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            if !keys.contains(&k) {
                continue;
            }
            let v = v
                .trim()
                .trim_end_matches(',')
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 实际发送（只读 GET，超时短，丢弃响应正文）
// ---------------------------------------------------------------------------

async fn send_probe(spec: &ProbeSpec) -> Value {
    let checked_at = chrono::Utc::now().timestamp_millis();
    let client = match net::client_with_timeout(
        settings::proxy().as_deref(),
        std::time::Duration::from_secs(PROBE_TIMEOUT_SECONDS),
        std::time::Duration::from_secs(PROBE_CONNECT_TIMEOUT_SECONDS),
    ) {
        Ok(c) => c,
        Err(e) => {
            return result_json(
                ProbeOutcome::Indeterminate,
                None,
                format!("无法发起联网校验：{e}"),
                checked_at,
            )
        }
    };
    let mut req = client.get(&spec.url).header("Accept", "application/json");
    for (k, v) in &spec.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    match req.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            // 响应正文直接丢弃：既不解析也不回传，避免任何敏感信息或大响应进入界面。
            drop(resp);
            let (outcome, message) = classify(spec, status);
            result_json(outcome, Some(status), message, checked_at)
        }
        Err(e) => {
            let reason = if e.is_timeout() {
                "请求超时"
            } else if e.is_connect() {
                "无法建立连接"
            } else {
                "网络请求失败"
            };
            result_json(
                ProbeOutcome::Indeterminate,
                None,
                format!("无法连接平台校验接口（{reason}），请检查网络或代理设置后重试"),
                checked_at,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn blobs(pairs: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect()
    }

    fn header_value<'a>(spec: &'a ProbeSpec, name: &str) -> Option<&'a str> {
        spec.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn workbuddy_spec_uses_variant_endpoint_and_plain_token_only() {
        let cn = json!({"uid": "u1", "variant": "cn", "access_token": "tok-cn"});
        let spec = workbuddy_probe_spec(&cn).unwrap();
        assert_eq!(spec.url, WORKBUDDY_CN_PROBE_URL);
        assert_eq!(header_value(&spec, "Authorization"), Some("Bearer tok-cn"));
        assert!(spec.gateway_auth_only);
        assert_eq!(spec.invalid_statuses, &[401]);

        let ai = json!({"uid": "u2", "variant": "ai", "access_token": "tok-ai"});
        let spec = workbuddy_probe_spec(&ai).unwrap();
        assert_eq!(spec.url, WORKBUDDY_AI_PROBE_URL);
        assert_eq!(header_value(&spec, "Authorization"), Some("Bearer tok-ai"));

        // 加密信封无明文令牌 → 不支持联网校验
        let encrypted = json!({
            "uid": "u3",
            "access_token": {"$wbEncrypted": 1, "envelope": "x"}
        });
        let err = workbuddy_probe_spec(&encrypted).unwrap_err();
        assert!(err.contains("加密"), "{err}");

        let empty = json!({"uid": "u4", "access_token": ""});
        assert!(workbuddy_probe_spec(&empty).is_err());
    }

    #[test]
    fn classify_covers_valid_invalid_and_indeterminate() {
        let gateway = ProbeSpec {
            url: "https://example.test/gateway".into(),
            headers: vec![],
            invalid_statuses: &[401],
            gateway_auth_only: true,
        };
        assert_eq!(classify(&gateway, 200).0, ProbeOutcome::Valid);
        assert_eq!(classify(&gateway, 401).0, ProbeOutcome::Invalid);
        // 网关型：有效令牌下 GET 到只收 POST 的接口会得到 4xx，说明已通过鉴权
        assert_eq!(classify(&gateway, 405).0, ProbeOutcome::Valid);
        assert_eq!(classify(&gateway, 400).0, ProbeOutcome::Valid);
        // 403 / 429 / 5xx 都是无法判断，不能误报失效
        assert_eq!(classify(&gateway, 403).0, ProbeOutcome::Indeterminate);
        assert_eq!(classify(&gateway, 429).0, ProbeOutcome::Indeterminate);
        assert_eq!(classify(&gateway, 502).0, ProbeOutcome::Indeterminate);

        let strict = ProbeSpec {
            url: "https://example.test/user".into(),
            headers: vec![],
            invalid_statuses: &[401],
            gateway_auth_only: false,
        };
        assert_eq!(classify(&strict, 200).0, ProbeOutcome::Valid);
        assert_eq!(classify(&strict, 401).0, ProbeOutcome::Invalid);
        // 非网关：405 / 404 等异常路由不能当成有效
        assert_eq!(classify(&strict, 405).0, ProbeOutcome::Indeterminate);
        assert_eq!(classify(&strict, 404).0, ProbeOutcome::Indeterminate);
        assert_eq!(classify(&strict, 403).0, ProbeOutcome::Indeterminate);

        // Gemini API Key：400 / 401 / 403 均视为失效
        let gemini_key = ProbeSpec {
            url: "https://example.test/models".into(),
            headers: vec![],
            invalid_statuses: &[400, 401, 403],
            gateway_auth_only: false,
        };
        assert_eq!(classify(&gemini_key, 403).0, ProbeOutcome::Invalid);
        assert_eq!(classify(&gemini_key, 400).0, ProbeOutcome::Invalid);
        assert_eq!(classify(&gemini_key, 200).0, ProbeOutcome::Valid);
    }

    #[test]
    fn extracts_claude_gemini_and_codex_credentials() {
        // Claude Code OAuth
        let claude = blobs(&[(
            "credentials.json",
            r#"{"claudeAiOauth":{"accessToken":"claude-tok","refreshToken":"r"}}"#,
        )]);
        let spec = tool_probe_spec("claude-code", &claude).unwrap();
        assert_eq!(spec.url, CLAUDE_PROBE_URL);
        assert_eq!(header_value(&spec, "Authorization"), Some("Bearer claude-tok"));
        assert!(!spec.gateway_auth_only);

        // Gemini CLI OAuth
        let gemini = blobs(&[(
            "oauth_creds.json",
            r#"{"access_token":"gem-tok","refresh_token":"r"}"#,
        )]);
        let spec = tool_probe_spec("gemini-cli", &gemini).unwrap();
        assert_eq!(spec.url, GEMINI_OAUTH_PROBE_URL);
        assert_eq!(header_value(&spec, "Authorization"), Some("Bearer gem-tok"));

        // Gemini CLI API Key（.env）
        let gemini_key = blobs(&[(".env", "export GEMINI_API_KEY=\"gm-key\"\nOTHER=1\n")]);
        let spec = tool_probe_spec("gemini-cli", &gemini_key).unwrap();
        assert_eq!(spec.url, GEMINI_API_KEY_PROBE_URL);
        assert_eq!(header_value(&spec, "x-goog-api-key"), Some("gm-key"));
        assert_eq!(spec.invalid_statuses, &[400, 401, 403]);

        // Codex API Key
        let codex = blobs(&[("auth.json", r#"{"OPENAI_API_KEY":"sk-openai-1"}"#)]);
        let spec = tool_probe_spec("codex", &codex).unwrap();
        assert_eq!(spec.url, CODEX_PROBE_URL);
        assert_eq!(header_value(&spec, "Authorization"), Some("Bearer sk-openai-1"));

        // Codex 仅 ChatGPT 登录令牌 → 明确说明不支持，不误报
        let codex_oauth = blobs(&[(
            "auth.json",
            r#"{"OPENAI_API_KEY":null,"tokens":{"access_token":"chatgpt-tok"}}"#,
        )]);
        let err = tool_probe_spec("codex", &codex_oauth).unwrap_err();
        assert!(err.contains("ChatGPT"), "{err}");
    }

    #[test]
    fn snapshot_forms_without_probe_credentials_are_rejected_cleanly() {
        // Claude 只有 API Key / 中转站令牌且没 OAuth 凭据
        let claude_key = blobs(&[("settings.json", r#"{"env":{"ANTHROPIC_API_KEY":"sk-ant-x"}}"#)]);
        let err = tool_probe_spec("claude-code", &claude_key).unwrap_err();
        assert!(err.contains("OAuth"), "{err}");

        // JSONC 注释也能解析
        let claude_jsonc = blobs(&[(
            "credentials.json",
            "{\n // comment\n \"claudeAiOauth\": {\"accessToken\": \"tok-jsonc\"}\n}",
        )]);
        let spec = tool_probe_spec("claude-code", &claude_jsonc).unwrap();
        assert_eq!(header_value(&spec, "Authorization"), Some("Bearer tok-jsonc"));

        // 空快照 / 其它平台
        assert!(tool_probe_spec("gemini-cli", &[]).is_err());
        assert!(tool_probe_spec("openclaw", &[]).is_err());
        assert!(!supports_tool("openclaw"));
        assert!(supports_tool("claude-code"));
        assert!(supports_tool("gemini-cli"));
        assert!(supports_tool("codex"));

        // 结果 JSON 不包含凭据
        let out = result_json(ProbeOutcome::Invalid, Some(401), "x", 123);
        let text = out.to_string();
        assert!(text.contains("\"outcome\":\"invalid\""));
        assert!(text.contains("\"httpStatus\":401"));
        assert!(!text.contains("Bearer"));
    }
}
