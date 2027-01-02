//! 轻量 HTTP 客户端封装（OAuth 扫码登录 / 应用更新检查共用）。
//!
//! 统一超时、User-Agent 与可选代理：代理留空时跟随系统/环境变量；
//! 设置页填写代理后（如 `http://127.0.0.1:7890`）所有出站请求都走该代理。

use std::time::Duration;

use serde_json::Value;

pub fn client(proxy: Option<&str>) -> Result<reqwest::Client, String> {
    client_with_timeout(proxy, Duration::from_secs(20), Duration::from_secs(10))
}

/// 自定义超时的客户端（账号凭据联网校验等不希望长时间卡住界面的场景）。
pub fn client_with_timeout(
    proxy: Option<&str>,
    timeout: Duration,
    connect_timeout: Duration,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(connect_timeout)
        .user_agent(format!("Nexum/{}", env!("CARGO_PKG_VERSION")));
    if let Some(proxy) = proxy.map(str::trim).filter(|p| !p.is_empty()) {
        let px = reqwest::Proxy::all(proxy).map_err(|e| format!("代理地址无效：{e}"))?;
        builder = builder.proxy(px);
    }
    builder.build().map_err(|e| format!("网络客户端初始化失败：{e}"))
}

/// 发送一次请求并解析 JSON；传输失败或非 JSON 响应统一转成 `{code:-1, message}`，
/// 与官方接口的错误结构保持一致，调用方只需看 `code`。
pub async fn request_json(
    client: &reqwest::Client,
    method: &str,
    url: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> Value {
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut req = client.request(method, url).header("Content-Type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if status.is_success() {
                serde_json::from_str(&text).unwrap_or(Value::Null)
            } else {
                serde_json::from_str(&text).unwrap_or_else(|_| {
                    serde_json::json!({
                        "code": status.as_u16(),
                        "message": format!("服务返回 HTTP {}", status.as_u16()),
                    })
                })
            }
        }
        Err(e) => serde_json::json!({
            "code": -1,
            "message": format!("网络请求失败：{e}"),
        }),
    }
}
