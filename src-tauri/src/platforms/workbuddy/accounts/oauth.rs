//! OAuth 扫码登录采集（WorkBuddy 国内版 / 国际版）。
//!
//! 流程：向官方申请 state → 浏览器打开授权页扫码/登录 → 轮询换取 token →
//! 拉取账号资料 → 写入账号库（含凭据，可直接一键切换）。
//!
//! 关键约束：
//! - 每个 `loginId` 记住发起时的档位，轮询必须沿用该档位拼域名与 `platform`；
//! - 响应 `domain` 与发起档位不符时拒绝入库（否则切号后客户端登录态会失效）；
//! - 授权链接 10 分钟过期，超时后结束本次轮询。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

use crate::platforms::workbuddy::accounts;
use crate::infrastructure::net;
use crate::platforms::workbuddy::paths::Variant;
use crate::application::settings;

const API_PREFIX: &str = "/v2/plugin";
const OAUTH_TIMEOUT_SECONDS: i64 = 600;
const CN_API_ENDPOINT: &str = "https://www.codebuddy.cn";
const AI_API_ENDPOINT: &str = "https://www.workbuddy.ai";

struct OAuthInfo {
    variant: Variant,
    state: String,
    expires_at: i64,
    done: bool,
    result: Option<Value>,
    error: Option<String>,
}

static OAUTH_STATES: OnceLock<Mutex<HashMap<String, OAuthInfo>>> = OnceLock::new();

fn oauth_states() -> &'static Mutex<HashMap<String, OAuthInfo>> {
    OAUTH_STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn api_endpoint(variant: Variant) -> &'static str {
    match variant {
        Variant::Cn => CN_API_ENDPOINT,
        Variant::Ai => AI_API_ENDPOINT,
    }
}

fn oauth_platform(variant: Variant) -> &'static str {
    match variant {
        Variant::Cn => "workbuddy",
        Variant::Ai => "workbuddy-ai",
    }
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn state_url(variant: Variant) -> String {
    format!(
        "{}{}/auth/state?platform={}",
        api_endpoint(variant),
        API_PREFIX,
        oauth_platform(variant)
    )
}

fn token_url(variant: Variant, state: &str) -> String {
    format!("{}{}/auth/token?state={state}", api_endpoint(variant), API_PREFIX)
}

fn account_url(variant: Variant, state: &str) -> String {
    format!("{}{}/login/account?state={state}", api_endpoint(variant), API_PREFIX)
}

/// 档位一致性校验：响应 `domain` 与发起档位不符时拒绝入库。
fn domain_mismatch(variant: Variant, domain: &str) -> Option<String> {
    let domain = domain.trim();
    if domain.is_empty() {
        return None;
    }
    let is_ai = domain.to_ascii_lowercase().ends_with(".workbuddy.ai");
    let ok = match variant {
        Variant::Ai => is_ai,
        Variant::Cn => !is_ai,
    };
    if ok {
        None
    } else {
        Some(format!(
            "登录响应的 domain（{domain}）与{}档位不符，已拒绝入库",
            if variant == Variant::Ai { "国际版" } else { "国内版" }
        ))
    }
}

/// 发起 OAuth 登录：申请 state，返回 loginId / verificationUri / expiresIn。
pub async fn oauth_start(variant: String) -> Result<Value, String> {
    let variant = Variant::from_str(&variant);
    let client = net::client(settings::proxy().as_deref())?;
    let resp = net::request_json(&client, "POST", &state_url(variant), Some(json!({})), &[]).await;
    let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
    let state = data
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if state.is_empty() {
        let message = resp
            .get("message")
            .and_then(Value::as_str)
            .map(|s| s.to_string())
            .unwrap_or_else(|| "官方登录接口未返回 state".to_string());
        return Err(message);
    }
    let auth_url = data
        .get("authUrl")
        .and_then(Value::as_str)
        .or_else(|| data.get("auth_url").and_then(Value::as_str))
        .or_else(|| data.get("url").and_then(Value::as_str))
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{}/login?state={state}", api_endpoint(variant)));

    let login_id = format!("nx_{}", uuid::Uuid::new_v4().simple());
    oauth_states().lock().unwrap().insert(
        login_id.clone(),
        OAuthInfo {
            variant,
            state,
            expires_at: now_secs() + OAUTH_TIMEOUT_SECONDS,
            done: false,
            result: None,
            error: None,
        },
    );

    Ok(json!({
        "loginId": login_id,
        "verificationUri": auth_url,
        "expiresIn": OAUTH_TIMEOUT_SECONDS,
    }))
}

fn fail_oauth(login_id: &str, error: String) -> Value {
    if let Some(info) = oauth_states().lock().unwrap().get_mut(login_id) {
        info.done = true;
        info.error = Some(error.clone());
    }
    json!({ "done": true, "error": error })
}

/// 轮询一次官方 token 接口；成功则拉取账号资料并入库。
pub async fn oauth_poll(login_id: String) -> Value {
    let (state, variant) = {
        let mut map = oauth_states().lock().unwrap();
        let Some(info) = map.get_mut(&login_id) else {
            return json!({ "done": true, "error": "登录请求不存在或已失效，请重新发起" });
        };
        if info.done {
            return json!({ "done": true, "result": info.result.clone(), "error": info.error.clone() });
        }
        if now_secs() > info.expires_at {
            info.done = true;
            info.error = Some("登录已超时，请重新发起".to_string());
            return json!({ "done": true, "error": "登录已超时，请重新发起" });
        }
        (info.state.clone(), info.variant)
    };

    let Ok(client) = net::client(settings::proxy().as_deref()) else {
        return json!({ "done": false });
    };

    // 1) state 换 token
    let resp = net::request_json(&client, "GET", &token_url(variant, &state), None, &[]).await;
    let code = resp.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 && code != 200 {
        return json!({ "done": false });
    }
    let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
    let access_token = data
        .get("accessToken")
        .or_else(|| data.get("access_token"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if access_token.is_empty() {
        return json!({ "done": false });
    }

    let domain = data
        .get("domain")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(error) = domain_mismatch(variant, &domain) {
        return fail_oauth(&login_id, error);
    }

    // 2) 拉账号资料
    let auth_header = format!("Bearer {access_token}");
    let mut headers: Vec<(&str, &str)> = vec![("Authorization", auth_header.as_str())];
    if !domain.is_empty() {
        headers.push(("X-Domain", domain.as_str()));
    }
    let acc_resp =
        net::request_json(&client, "GET", &account_url(variant, &state), None, &headers).await;
    let acc_data = acc_resp.get("data").cloned().unwrap_or_else(|| json!({}));

    let profile_domain = acc_data
        .get("domain")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(error) = domain_mismatch(variant, profile_domain) {
        return fail_oauth(&login_id, error);
    }

    let uid = acc_data
        .get("uid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let Some(uid) = uid else {
        return fail_oauth(&login_id, "登录成功但未获取到账号信息，请重试".to_string());
    };
    let email = acc_data
        .get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let nickname = acc_data
        .get("nickname")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let expires_at = norm_ts(data.get("expiresAt").or_else(|| data.get("expires_at"))).or_else(|| {
        data.get("expiresIn")
            .and_then(Value::as_i64)
            .map(|e| now_ms() + e * 1000)
    });
    let refresh_expires_at = norm_ts(
        data.get("refreshExpiresAt")
            .or_else(|| data.get("refresh_expires_at")),
    )
    .or_else(|| {
        data.get("refreshExpiresIn")
            .and_then(Value::as_i64)
            .map(|e| now_ms() + e * 1000)
    });

    let collected = json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "uid": uid,
        "nickname": nickname,
        "email": email,
        "source": "oauth",
        "access_token": access_token,
        "refresh_token": data
            .get("refreshToken")
            .or_else(|| data.get("refresh_token"))
            .and_then(Value::as_str),
        "token_type": data
            .get("tokenType")
            .or_else(|| data.get("token_type"))
            .and_then(Value::as_str)
            .unwrap_or("Bearer"),
        "domain": domain,
        "variant": variant.as_str(),
        "expiresAt": expires_at,
        "refreshExpiresAt": refresh_expires_at,
        "auth_raw": data,
        "profile_raw": acc_data,
        "createdAt": now_ms(),
        "refreshedAt": now_ms(),
    });

    let payload = match accounts::save_collected(collected) {
        Ok(p) => p,
        Err(e) => return fail_oauth(&login_id, format!("保存账号失败：{e}")),
    };

    // 从最新列表里取展示名，保证前端提示与账号列表一致。
    let name = payload
        .get("accounts")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter()
                .find(|a| a.get("uid").and_then(Value::as_str) == Some(uid.as_str()))
                .and_then(|a| a.get("name").and_then(Value::as_str))
                .map(str::to_string)
        })
        .or_else(|| nickname.clone())
        .or_else(|| email.clone())
        .unwrap_or_else(|| "账号".to_string());

    let result = json!({
        "uid": uid,
        "name": name,
        "variant": variant.as_str(),
    });
    if let Some(info) = oauth_states().lock().unwrap().get_mut(&login_id) {
        info.done = true;
        info.result = Some(result.clone());
    }
    json!({ "done": true, "result": result, "payload": payload })
}

fn norm_ts(v: Option<&Value>) -> Option<i64> {
    let mut ts: i64 = match v {
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().map(|f| f as i64)?,
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?,
        _ => return None,
    };
    if ts < 10_000_000_000 {
        ts *= 1000;
    }
    Some(ts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_follow_variant() {
        assert_eq!(
            state_url(Variant::Cn),
            "https://www.codebuddy.cn/v2/plugin/auth/state?platform=workbuddy"
        );
        assert_eq!(
            state_url(Variant::Ai),
            "https://www.workbuddy.ai/v2/plugin/auth/state?platform=workbuddy-ai"
        );
        assert_eq!(
            token_url(Variant::Ai, "st-1"),
            "https://www.workbuddy.ai/v2/plugin/auth/token?state=st-1"
        );
    }

    #[test]
    fn domain_mismatch_rejected_per_variant() {
        assert!(domain_mismatch(Variant::Ai, "www.codebuddy.cn").is_some());
        assert!(domain_mismatch(Variant::Ai, "www.workbuddy.ai").is_none());
        assert!(domain_mismatch(Variant::Cn, "www.workbuddy.ai").is_some());
        assert!(domain_mismatch(Variant::Cn, "www.codebuddy.cn").is_none());
        assert!(domain_mismatch(Variant::Cn, "").is_none());
    }

    #[test]
    fn norm_ts_converts_seconds_to_ms() {
        assert_eq!(norm_ts(Some(&json!(1700000000))), Some(1_700_000_000_000));
        assert_eq!(norm_ts(Some(&json!(1700000000000i64))), Some(1_700_000_000_000));
        assert_eq!(norm_ts(Some(&json!("1700000000"))), Some(1_700_000_000_000));
        assert_eq!(norm_ts(None), None);
    }
}
