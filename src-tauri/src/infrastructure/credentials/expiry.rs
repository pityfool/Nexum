//! 账号凭据有效期探测（纯本机时间判断，不联网）。
//!
//! 口径：
//! - 能从保存的凭据里解析出访问令牌到期时间（`expiresAt` / `expiry_date` / `expires` 等）时，
//!   按本机当前时间判定：未到期 → `valid`；剩余不足 [`EXPIRING_WINDOW_MS`] → `expiring`；
//!   已到期但仍有可用的刷新令牌 → `refreshable`（可自动续期，不算失效）；否则 → `expired`；
//! - 只有 API Key、加密信封，或配置里没有记录到期时间 → `unknown`（无法判断）；
//! - 账号根本没有保存凭据 → `missing`。
//!
//! 只读取 Nexum 自己保存的账号记录 / 快照，不访问网络，也不改写任何文件。

use serde_json::{Map, Value};

use crate::platforms::models as platform_models;

/// 到期前预警窗口：剩余不足 7 天视为「即将过期」。
pub const EXPIRING_WINDOW_MS: i64 = 7 * 24 * 3600 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialState {
    /// 访问令牌仍在有效期内，且不在预警窗口内。
    Valid,
    /// 访问令牌仍在有效期内，但即将到期。
    Expiring,
    /// 访问令牌已过期，但刷新令牌仍可用（可续期）。
    Refreshable,
    /// 访问令牌已过期，且没有可用刷新令牌 / 刷新令牌也已过期。
    Expired,
    /// 保存了凭据，但没有可解析的到期时间（API Key、加密信封等）。
    Unknown,
    /// 账号没有保存登录凭据（仅迁移 / 占位）。
    Missing,
}

impl CredentialState {
    pub fn as_str(self) -> &'static str {
        match self {
            CredentialState::Valid => "valid",
            CredentialState::Expiring => "expiring",
            CredentialState::Refreshable => "refreshable",
            CredentialState::Expired => "expired",
            CredentialState::Unknown => "unknown",
            CredentialState::Missing => "missing",
        }
    }

    /// 严重程度（多份凭据同时存在时取最需要提醒的那份）。
    fn severity(self) -> u8 {
        match self {
            CredentialState::Expired => 5,
            CredentialState::Refreshable => 4,
            CredentialState::Expiring => 3,
            CredentialState::Valid => 2,
            CredentialState::Unknown => 1,
            CredentialState::Missing => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialInfo {
    pub state: CredentialState,
    /// 访问令牌到期时间（毫秒时间戳）。
    pub expires_at: Option<i64>,
    /// 刷新令牌到期时间（毫秒时间戳）。
    pub refresh_expires_at: Option<i64>,
    /// 是否保存了刷新令牌。
    pub has_refresh: bool,
}

impl CredentialInfo {
    pub fn missing() -> Self {
        Self {
            state: CredentialState::Missing,
            expires_at: None,
            refresh_expires_at: None,
            has_refresh: false,
        }
    }

    pub fn unknown() -> Self {
        Self {
            state: CredentialState::Unknown,
            expires_at: None,
            refresh_expires_at: None,
            has_refresh: false,
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "state": self.state.as_str(),
            "expiresAt": self.expires_at,
            "refreshExpiresAt": self.refresh_expires_at,
            "hasRefresh": self.has_refresh,
        })
    }
}

// ---------------------------------------------------------------------------
// 时间戳与状态判定
// ---------------------------------------------------------------------------

/// 归一化纪元时间戳：10 位以内按秒换算成毫秒，其余按毫秒原样使用。
fn normalize_epoch(n: i64) -> Option<i64> {
    if n <= 0 {
        return None;
    }
    if n < 100_000_000_000 {
        Some(n * 1000)
    } else {
        Some(n)
    }
}

/// 解析到期时间：数字（秒 / 毫秒）、数字字符串或 RFC 3339 时间字符串。
fn parse_timestamp(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .and_then(normalize_epoch),
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                return None;
            }
            if let Ok(n) = s.parse::<i64>() {
                return normalize_epoch(n);
            }
            if let Ok(f) = s.parse::<f64>() {
                return normalize_epoch(f as i64);
            }
            chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|dt| dt.timestamp_millis())
                .filter(|ms| *ms > 0)
        }
        _ => None,
    }
}

/// 按当前时间判定凭据状态（纯函数，便于测试）。
pub fn evaluate(
    now_ms: i64,
    expires_at: Option<i64>,
    refresh_expires_at: Option<i64>,
    has_refresh: bool,
) -> CredentialState {
    let Some(exp) = expires_at else {
        return CredentialState::Unknown;
    };
    if exp > now_ms.saturating_add(EXPIRING_WINDOW_MS) {
        return CredentialState::Valid;
    }
    if exp > now_ms {
        return CredentialState::Expiring;
    }
    if has_refresh {
        match refresh_expires_at {
            Some(r) if r <= now_ms => CredentialState::Expired,
            _ => CredentialState::Refreshable,
        }
    } else {
        CredentialState::Expired
    }
}

// ---------------------------------------------------------------------------
// WorkBuddy 账号库记录
// ---------------------------------------------------------------------------

/// 凭据字段里有值（非空字符串或 `$wbEncrypted` 这类非空对象）。
fn value_present(v: &Value) -> bool {
    match v {
        Value::String(s) => !s.trim().is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => false,
    }
}

fn normalize_key(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_refresh_token_key(norm: &str) -> bool {
    norm == "refresh" || norm.ends_with("refreshtoken")
}

fn is_refresh_expiry_key(norm: &str) -> bool {
    norm.contains("refresh") && norm.contains("expir")
}

fn is_access_expiry_key(norm: &str) -> bool {
    if norm.contains("refresh") || norm.contains("expiresin") || norm.contains("expirein") {
        return false;
    }
    norm.contains("expir") || matches!(norm, "validuntil" | "validto" | "exptime")
}

fn is_token_key(norm: &str) -> bool {
    matches!(norm, "access" | "apikey" | "secret")
        || norm.ends_with("token")
        || norm.ends_with("apikey")
}

/// 账号库记录里可能带到期时间的对象：顶层字段优先，其次账号自带的登录态全文快照。
fn account_objects(acc: &Value) -> Vec<&Map<String, Value>> {
    let mut out = Vec::new();
    if let Some(m) = acc.as_object() {
        out.push(m);
    }
    for key in ["workbuddy_auth", "auth_raw"] {
        if let Some(root) = acc.get(key).and_then(Value::as_object) {
            out.push(root);
            if let Some(auth) = root.get("auth").and_then(Value::as_object) {
                out.push(auth);
            }
        }
    }
    out
}

/// 从 WorkBuddy 账号库记录里提取凭据有效期信息。
pub fn workbuddy_account_info(acc: &Value, now_ms: i64) -> CredentialInfo {
    // 与 accounts::has_token 同口径：access_token 为明文或加密信封即视为已保存凭据。
    let has_token = acc.get("access_token").is_some_and(value_present);
    if !has_token {
        return CredentialInfo::missing();
    }
    let mut expires_at: Option<i64> = None;
    let mut refresh_expires_at: Option<i64> = None;
    let mut has_refresh = false;
    for obj in account_objects(acc) {
        for (k, v) in obj {
            let norm = normalize_key(k);
            if norm.is_empty() {
                continue;
            }
            if is_refresh_expiry_key(&norm) {
                if refresh_expires_at.is_none() {
                    refresh_expires_at = parse_timestamp(v);
                }
                if refresh_expires_at.is_some() {
                    has_refresh = true;
                }
            } else if is_access_expiry_key(&norm) {
                if expires_at.is_none() {
                    expires_at = parse_timestamp(v);
                }
            } else if is_refresh_token_key(&norm) && value_present(v) {
                has_refresh = true;
            }
        }
    }
    let state = evaluate(now_ms, expires_at, refresh_expires_at, has_refresh);
    CredentialInfo {
        state,
        expires_at,
        refresh_expires_at,
        has_refresh,
    }
}

// ---------------------------------------------------------------------------
// 工具账号快照文件扫描
// ---------------------------------------------------------------------------

struct Candidate {
    expires_at: i64,
    refresh_expires_at: Option<i64>,
    has_refresh: bool,
}

/// 扫描一份工具账号快照（`(文件 key, 文件内容)` 列表），推断凭据有效期。
///
/// 解析顺序按文件类型：TOML / YAML / `.env` / JSON(含 JSONC 注释)；解析失败或无扩展名时
/// 回退到逐行 `key = value` / `key: value` 文本扫描。无法判断时返回 `unknown`。
pub fn scan_snapshot(blobs: &[(String, Vec<u8>)], now_ms: i64) -> CredentialInfo {
    if blobs.is_empty() {
        return CredentialInfo::missing();
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    for (key, bytes) in blobs {
        collect_file(key, bytes, &mut candidates);
    }
    let mut best: Option<CredentialInfo> = None;
    for c in candidates {
        let state = evaluate(now_ms, Some(c.expires_at), c.refresh_expires_at, c.has_refresh);
        let info = CredentialInfo {
            state,
            expires_at: Some(c.expires_at),
            refresh_expires_at: c.refresh_expires_at,
            has_refresh: c.has_refresh,
        };
        let replace = match &best {
            None => true,
            Some(b) => {
                let (ns, bs) = (state.severity(), b.state.severity());
                ns > bs || (ns == bs && info.expires_at > b.expires_at)
            }
        };
        if replace {
            best = Some(info);
        }
    }
    best.unwrap_or_else(CredentialInfo::unknown)
}

fn collect_file(key: &str, bytes: &[u8], out: &mut Vec<Candidate>) {
    // 跳过二进制文件与过大的文件，只看配置文本。
    if bytes.is_empty() || bytes.len() > 512 * 1024 || bytes.contains(&0) {
        return;
    }
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.is_empty() {
        return;
    }
    let lower = key.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let parsed: Option<Value> = if name.ends_with(".toml") {
        toml::from_str::<toml::Value>(trimmed)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
    } else if name.ends_with(".yaml") || name.ends_with(".yml") {
        serde_yaml::from_str::<serde_yaml::Value>(trimmed)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
    } else if name == ".env" || name.starts_with(".env") || name.ends_with(".env") {
        None
    } else if name.ends_with(".json") || name.ends_with(".jsonc") || trimmed.starts_with('{') || trimmed.starts_with('[') {
        serde_json::from_str::<Value>(trimmed)
            .ok()
            .or_else(|| serde_json::from_str::<Value>(&platform_models::strip_jsonc(trimmed)).ok())
    } else {
        None
    };
    if let Some(v) = parsed {
        walk_json(&v, out);
        return;
    }
    // `.env` 或无法解析成结构化配置的文本：按行抽取键值对后统一判定。
    let map = line_map(trimmed);
    if let Some(c) = candidate_from_map(&map) {
        out.push(c);
    }
}

fn walk_json(value: &Value, out: &mut Vec<Candidate>) {
    match value {
        Value::Object(map) => {
            if let Some(c) = candidate_from_map(map) {
                out.push(c);
            }
            for v in map.values() {
                walk_json(v, out);
            }
        }
        Value::Array(items) => {
            for v in items {
                walk_json(v, out);
            }
        }
        _ => {}
    }
}

/// 从一组键值里找「访问令牌到期时间 + 刷新令牌」候选；缺少令牌类字段时忽略，避免把
/// 无关配置里的 `expires` 字段误判成登录凭据。
fn candidate_from_map(map: &Map<String, Value>) -> Option<Candidate> {
    let mut expires_at: Option<i64> = None;
    let mut refresh_expires_at: Option<i64> = None;
    let mut has_token = false;
    let mut has_refresh = false;
    for (k, v) in map {
        let norm = normalize_key(k);
        if norm.is_empty() {
            continue;
        }
        if is_refresh_expiry_key(&norm) {
            if let Some(ts) = parse_timestamp(v) {
                refresh_expires_at = Some(ts);
                has_refresh = true;
            }
            continue;
        }
        if is_access_expiry_key(&norm) {
            if expires_at.is_none() {
                expires_at = parse_timestamp(v);
            }
            continue;
        }
        if is_refresh_token_key(&norm) {
            if value_present(v) {
                has_refresh = true;
                has_token = true;
            }
            continue;
        }
        if is_token_key(&norm) && value_present(v) {
            has_token = true;
        }
    }
    let expires_at = expires_at?;
    if !has_token && !has_refresh {
        return None;
    }
    Some(Candidate {
        expires_at,
        refresh_expires_at,
        has_refresh,
    })
}

/// 逐行解析 `key = value` / `key: value`（支持 `export ` 前缀与引号）。
fn line_map(text: &str) -> Map<String, Value> {
    let mut map = Map::new();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches("- ").trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim();
        let idx = match (line.find('='), line.find(':')) {
            (Some(i), Some(j)) => i.min(j),
            (Some(i), None) => i,
            (None, Some(j)) => j,
            (None, None) => continue,
        };
        let key = line[..idx].trim().trim_matches('"').trim_matches('\'').trim();
        if key.is_empty() || key.contains(' ') {
            continue;
        }
        let value = line[idx + 1..]
            .trim()
            .trim_end_matches(',')
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .trim();
        if value.is_empty() {
            continue;
        }
        map.entry(key.to_string())
            .or_insert_with(|| Value::String(value.to_string()));
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 24 * 3600 * 1000;

    fn blobs(pairs: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn parses_seconds_millis_numeric_string_and_rfc3339() {
        assert_eq!(parse_timestamp(&json!(1_800_000_000_i64)), Some(1_800_000_000_000));
        assert_eq!(parse_timestamp(&json!(1_800_000_000_500_i64)), Some(1_800_000_000_500));
        assert_eq!(parse_timestamp(&json!("1800000000")), Some(1_800_000_000_000));
        assert_eq!(
            parse_timestamp(&json!("2030-01-01T00:00:00Z")),
            Some(1_893_456_000_000)
        );
        assert_eq!(parse_timestamp(&json!(0)), None);
        assert_eq!(parse_timestamp(&json!("not a time")), None);
        assert_eq!(parse_timestamp(&Value::Null), None);
    }

    #[test]
    fn evaluate_covers_valid_expiring_refreshable_and_expired() {
        assert_eq!(evaluate(NOW, None, None, false), CredentialState::Unknown);
        assert_eq!(evaluate(NOW, Some(NOW + 30 * DAY), None, false), CredentialState::Valid);
        assert_eq!(evaluate(NOW, Some(NOW + 2 * DAY), None, false), CredentialState::Expiring);
        // 已过期、无刷新令牌 → 已过期
        assert_eq!(evaluate(NOW, Some(NOW - 1), None, false), CredentialState::Expired);
        // 已过期、有刷新令牌且未记录刷新令牌到期时间 → 可续期
        assert_eq!(evaluate(NOW, Some(NOW - 1), None, true), CredentialState::Refreshable);
        // 已过期、刷新令牌仍有效 → 可续期
        assert_eq!(
            evaluate(NOW, Some(NOW - 1), Some(NOW + DAY), true),
            CredentialState::Refreshable
        );
        // 已过期、刷新令牌也过期 → 已过期
        assert_eq!(
            evaluate(NOW, Some(NOW - 1), Some(NOW - DAY), true),
            CredentialState::Expired
        );
    }

    #[test]
    fn workbuddy_account_states() {
        // 有效
        let valid = json!({
            "access_token": "tok",
            "refresh_token": "ref",
            "expiresAt": NOW + 30 * DAY,
            "refreshExpiresAt": NOW + 60 * DAY,
        });
        let info = workbuddy_account_info(&valid, NOW);
        assert_eq!(info.state, CredentialState::Valid);
        assert_eq!(info.expires_at, Some(NOW + 30 * DAY));
        assert!(info.has_refresh);

        // 访问令牌已过期但刷新令牌有效 → 可续期
        let refreshable = json!({
            "access_token": "tok",
            "refresh_token": "ref",
            "expiresAt": NOW - DAY,
            "refreshExpiresAt": NOW + 30 * DAY,
        });
        assert_eq!(workbuddy_account_info(&refreshable, NOW).state, CredentialState::Refreshable);

        // 刷新令牌也过期 → 已过期
        let expired = json!({
            "access_token": "tok",
            "refresh_token": "ref",
            "expiresAt": NOW - DAY,
            "refreshExpiresAt": NOW - DAY,
        });
        assert_eq!(workbuddy_account_info(&expired, NOW).state, CredentialState::Expired);

        // 没有凭据 → missing
        let missing = json!({"uid": "u", "access_token": ""});
        assert_eq!(workbuddy_account_info(&missing, NOW).state, CredentialState::Missing);

        // 加密信封且无到期时间 → unknown
        let encrypted = json!({"access_token": {"$wbEncrypted": true, "envelope": "x"}});
        assert_eq!(workbuddy_account_info(&encrypted, NOW).state, CredentialState::Unknown);

        // 顶层缺字段时回退到 workbuddy_auth.auth
        let nested = json!({
            "access_token": "tok",
            "workbuddy_auth": {
                "auth": {"expiresAt": NOW - 2 * DAY, "refreshToken": "ref"}
            }
        });
        assert_eq!(workbuddy_account_info(&nested, NOW).state, CredentialState::Refreshable);
    }

    #[test]
    fn scans_claude_and_gemini_credentials() {
        // Claude Code：claudeAiOauth 对象内带 expiresAt（毫秒）
        let claude = blobs(&[(
            "credentials.json",
            &format!(
                r#"{{"claudeAiOauth":{{"accessToken":"tok","refreshToken":"ref","expiresAt":{}}}}}"#,
                NOW + 30 * DAY
            ),
        )]);
        let info = scan_snapshot(&claude, NOW);
        assert_eq!(info.state, CredentialState::Valid);
        assert!(info.has_refresh);

        // Gemini CLI：expiry_date（毫秒）
        let gemini = blobs(&[(
            "oauth_creds.json",
            &format!(
                r#"{{"access_token":"tok","refresh_token":"ref","expiry_date":{}}}"#,
                NOW - DAY
            ),
        )]);
        assert_eq!(scan_snapshot(&gemini, NOW).state, CredentialState::Refreshable);
    }

    #[test]
    fn scans_nested_opencode_auth_and_ignores_relative_expires_in() {
        // OpenCode：按 provider 嵌套，expires 为毫秒
        let opencode = blobs(&[(
            "auth.json",
            &format!(
                r#"{{"anthropic":{{"type":"oauth","access":"tok","refresh":"ref","expires":{}}},"other":{{"type":"api","key":"sk-xx"}}}}"#,
                NOW - DAY
            ),
        )]);
        let info = scan_snapshot(&opencode, NOW);
        assert_eq!(info.state, CredentialState::Refreshable);
        assert_eq!(info.expires_at, Some(NOW - DAY));

        // expires_in 是相对秒数，不能当成绝对到期时间
        let relative = blobs(&[(
            "oauth_creds.json",
            r#"{"access_token":"tok","expires_in":3600,"token_type":"Bearer"}"#,
        )]);
        assert_eq!(scan_snapshot(&relative, NOW).state, CredentialState::Unknown);
    }

    #[test]
    fn scans_jsonc_toml_yaml_and_dotenv() {
        // JSONC 注释
        let jsonc = blobs(&[(
            "opencode.jsonc",
            &format!(
                "{{\n  // oauth\n  \"accessToken\": \"tok\",\n  \"expiresAt\": {},\n}}",
                NOW - DAY
            ),
        )]);
        assert_eq!(scan_snapshot(&jsonc, NOW).state, CredentialState::Expired);

        // TOML：显式键值
        let toml_blob = blobs(&[(
            "credentials.toml",
            &format!(
                "access_token = \"tok\"\nrefresh_token = \"ref\"\nexpires_at = {}\n",
                NOW + 30 * DAY
            ),
        )]);
        assert_eq!(scan_snapshot(&toml_blob, NOW).state, CredentialState::Valid);

        // YAML
        let yaml_blob = blobs(&[(
            ".credentials.yaml",
            &format!("token: tok\nexpires_at: {}\n", NOW + 2 * DAY),
        )]);
        assert_eq!(scan_snapshot(&yaml_blob, NOW).state, CredentialState::Expiring);

        // .env 只有 API Key → 无法判断
        let dotenv = blobs(&[(".env", "ANTHROPIC_API_KEY=sk-ant-xxxx\n")]);
        assert_eq!(scan_snapshot(&dotenv, NOW).state, CredentialState::Unknown);
    }

    #[test]
    fn ignores_expiry_without_token_and_picks_worst_candidate() {
        // 无关配置里的 expires 不能误判为凭据过期
        let noise = blobs(&[("config.json", &format!(r#"{{"cache":{{"expiresAt":{}}}}}"#, NOW - DAY))]);
        assert_eq!(scan_snapshot(&noise, NOW).state, CredentialState::Unknown);

        // 同一快照里一个有效 oauth、一个已过期 oauth → 取更需要提醒的
        let mixed = blobs(&[(
            "auth.json",
            &format!(
                r#"{{"a":{{"access_token":"t1","expires_at":{}}},"b":{{"access_token":"t2","expires_at":{}}}}}"#,
                NOW + 30 * DAY,
                NOW - DAY
            ),
        )]);
        assert_eq!(scan_snapshot(&mixed, NOW).state, CredentialState::Expired);

        // 空快照 → missing
        assert_eq!(scan_snapshot(&[], NOW).state, CredentialState::Missing);
    }

    #[test]
    fn json_serializes_expected_fields() {
        let info = CredentialInfo {
            state: CredentialState::Expiring,
            expires_at: Some(NOW),
            refresh_expires_at: None,
            has_refresh: true,
        };
        assert_eq!(
            info.to_json(),
            json!({
                "state": "expiring",
                "expiresAt": NOW,
                "refreshExpiresAt": null,
                "hasRefresh": true,
            })
        );
    }
}
