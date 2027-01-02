//! CodeBuddy CLI 账号切换：维护 `~/.codebuddy/settings.json` 的 env 认证与档位缓存。
//!
//! 写入 `env.CODEBUDDY_AUTH_TOKEN`，并按账号档位维护区域环境：
//! - 国内版：`CODEBUDDY_INTERNET_ENVIRONMENT = internal`，移除 `CODEBUDDY_BASE_URL`；
//! - 国际版：`CODEBUDDY_INTERNET_ENVIRONMENT = public`，
//!   `CODEBUDDY_BASE_URL = https://www.codebuddy.ai/v2`。
//!
//! 同时同步 `~/.codebuddy/local_storage` 里的环境 / 端点缓存（否则 CLI 仍按旧档位请求），
//! 并在切换前关闭正在运行的 CLI 进程（先关后写，避免旧进程继续持旧 key）。
//! 当前账号记录在 `~/.codebuddy-rotate/state.json`（`activeAccountId` / `active`）。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::platforms::workbuddy::accounts;
use crate::platforms::codebuddy::accounts::ide::plain_token_or_error;
use crate::fsutil;
use crate::platforms::workbuddy::paths::{self, Variant};
use crate::infrastructure::system::tool_process;

const ROTATE_DIR: &str = ".codebuddy-rotate";
const STATE_FILE: &str = "state.json";
const SETTINGS_DIR: &str = ".codebuddy";
const SETTINGS_FILE: &str = "settings.json";

const CODEBUDDY_AUTH_TOKEN: &str = "CODEBUDDY_AUTH_TOKEN";
const CODEBUDDY_INTERNET_ENVIRONMENT: &str = "CODEBUDDY_INTERNET_ENVIRONMENT";
const CODEBUDDY_BASE_URL: &str = "CODEBUDDY_BASE_URL";
const CN_INTERNET_ENVIRONMENT: &str = "internal";
const AI_INTERNET_ENVIRONMENT: &str = "public";
const CN_CLI_ENDPOINT: &str = "https://copilot.tencent.com";
const AI_CLI_ENDPOINT: &str = "https://www.codebuddy.ai";
/// CLI 的 OpenAI 兼容接口是 `${endpoint}/v2`；写门户根地址会 405。
const AI_CLI_OPENAI_BASE_URL: &str = "https://www.codebuddy.ai/v2";

const CLI_ENV_CACHE_KEY: &str = "CodeBuddy-Environment-Cache";
const CLI_ENDPOINT_CACHE_KEY: &str = "CodeBuddy-Endpoint-Cache";
const CLI_PRODUCT_CACHE_KEY: &str = "CodeBuddy-Product-Cache";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn rotate_dir() -> PathBuf {
    paths::home_dir().join(ROTATE_DIR)
}

fn state_path() -> PathBuf {
    rotate_dir().join(STATE_FILE)
}

pub fn settings_path() -> PathBuf {
    paths::home_dir().join(SETTINGS_DIR).join(SETTINGS_FILE)
}

// ---------------------------------------------------------------------------
// JSON / env 读写辅助
// ---------------------------------------------------------------------------

fn read_json_file(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn load_state() -> Value {
    read_json_file(&state_path())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn clean_bearer_token(token: &str) -> &str {
    let token = token.trim();
    if token == "Bearer" {
        return "";
    }
    token.strip_prefix("Bearer ").unwrap_or(token).trim()
}

fn settings_env_token(value: &Value) -> Option<&str> {
    settings_env_value(value, CODEBUDDY_AUTH_TOKEN)
}

fn settings_env_value<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get("env")
        .and_then(Value::as_object)
        .and_then(|env| env.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

fn process_env_token_present() -> bool {
    std::env::var_os(CODEBUDDY_AUTH_TOKEN)
        .is_some_and(|token| !token.to_string_lossy().trim().is_empty())
}

fn process_internet_environment() -> Option<String> {
    std::env::var(CODEBUDDY_INTERNET_ENVIRONMENT)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn ensure_no_process_env_override() -> Result<(), String> {
    if process_env_token_present() {
        return Err(auth_config_error(
            "环境阶段",
            "检测到进程环境变量 CODEBUDDY_AUTH_TOKEN；它会覆盖 settings.json，请先删除该用户或系统环境变量并重启应用与 CodeBuddy CLI",
        ));
    }
    Ok(())
}

fn ensure_region_env_compatible(variant: Variant) -> Result<(), String> {
    let Some(value) = process_internet_environment() else {
        return Ok(());
    };
    let is_cn_env =
        value.eq_ignore_ascii_case(CN_INTERNET_ENVIRONMENT) || value.eq_ignore_ascii_case("ioa");
    let is_ai_env = value.eq_ignore_ascii_case(AI_INTERNET_ENVIRONMENT)
        || value.eq_ignore_ascii_case("external");
    let conflict = match variant {
        Variant::Cn => !is_cn_env,
        Variant::Ai => is_cn_env || !(is_ai_env || value.is_empty()),
    };
    if conflict {
        return Err(auth_config_error(
            "环境阶段",
            "检测到进程环境变量 CODEBUDDY_INTERNET_ENVIRONMENT 与所选账号档位冲突；它会覆盖 settings.json，请先删除该用户或系统环境变量并重启应用与 CodeBuddy CLI",
        ));
    }
    Ok(())
}

fn env_object_mut(value: &mut Value) -> Result<&mut serde_json::Map<String, Value>, String> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| "CodeBuddy settings.json 顶层不是对象".to_string())?;
    let env = object.entry("env").or_insert_with(|| json!({}));
    env.as_object_mut()
        .ok_or_else(|| "CodeBuddy settings.json 的 env 字段不是对象".to_string())
}

fn write_settings_env_token(value: &mut Value, token: &str) -> Result<(), String> {
    let env = env_object_mut(value)?;
    env.insert(CODEBUDDY_AUTH_TOKEN.to_string(), json!(token));
    Ok(())
}

fn apply_cli_region_env(value: &mut Value, variant: Variant) -> Result<(), String> {
    let env = env_object_mut(value)?;
    match variant {
        Variant::Cn => {
            env.insert(
                CODEBUDDY_INTERNET_ENVIRONMENT.to_string(),
                json!(CN_INTERNET_ENVIRONMENT),
            );
            env.remove(CODEBUDDY_BASE_URL);
        }
        Variant::Ai => {
            env.insert(
                CODEBUDDY_INTERNET_ENVIRONMENT.to_string(),
                json!(AI_INTERNET_ENVIRONMENT),
            );
            env.insert(
                CODEBUDDY_BASE_URL.to_string(),
                json!(AI_CLI_OPENAI_BASE_URL),
            );
        }
    }
    Ok(())
}

fn auth_config_error(stage: &str, cause: &str) -> String {
    format!("CodeBuddy CLI 认证配置失败（{stage}）：{cause}")
}

fn restore_file(path: &Path, previous: Option<&str>) {
    match previous {
        Some(previous) => {
            let _ = fsutil::durable_write_str(path, previous);
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn prepare_settings_env_update(
    settings: &Path,
    token: &str,
    variant: Variant,
) -> Result<(Option<String>, Value), String> {
    let previous = std::fs::read_to_string(settings).ok();
    let mut value = previous
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| "CodeBuddy settings.json 不是有效 JSON".to_string())?
        .unwrap_or_else(|| json!({}));
    write_settings_env_token(&mut value, clean_bearer_token(token))?;
    apply_cli_region_env(&mut value, variant)?;
    Ok((previous, value))
}

fn persist_settings_at(settings: &Path, value: &Value) -> Result<(), String> {
    let content = serde_json::to_string_pretty(value)
        .map_err(|_| auth_config_error("配置阶段", "无法生成 CodeBuddy settings.json"))?;
    if let Some(parent) = settings.parent() {
        std::fs::create_dir_all(parent).map_err(|_| {
            auth_config_error(
                "配置阶段",
                "无法创建 CodeBuddy 配置目录，请检查用户目录权限",
            )
        })?;
    }
    fsutil::durable_write_str(settings, &content).map_err(|_| {
        auth_config_error(
            "配置阶段",
            "无法写入 CodeBuddy settings.json，请检查文件权限",
        )
    })
}

fn validate_persisted_env_token_at(settings: &Path, expected_token: &str) -> Result<(), String> {
    let persisted = read_json_file(settings)
        .ok_or_else(|| auth_config_error("配置阶段", "写入后无法重新读取 CodeBuddy settings.json"))?;
    if settings_env_token(&persisted).map(clean_bearer_token)
        != Some(clean_bearer_token(expected_token))
    {
        return Err(auth_config_error(
            "配置阶段",
            "写入后的认证信息与所选账号不一致",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// CLI 运行时缓存（local_storage）
// ---------------------------------------------------------------------------

fn cli_local_storage_dir_for_settings(settings: &Path) -> PathBuf {
    settings.parent().unwrap_or(settings).join("local_storage")
}

fn cli_cache_filename(key: &str) -> &'static str {
    match key {
        CLI_ENV_CACHE_KEY => "entry_3bab4ce61838088127d444e4cc042d6d.info",
        CLI_ENDPOINT_CACHE_KEY => "entry_933d5543e80177622c17a73869c0fad7.info",
        CLI_PRODUCT_CACHE_KEY => "entry_604f48c944053e01d9546675443286c1.info",
        _ => "entry_unknown.info",
    }
}

fn write_cli_json_string_cache(path: &Path, value: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| {
            auth_config_error(
                "配置阶段",
                "无法创建 CodeBuddy CLI 缓存目录，请检查用户目录权限",
            )
        })?;
    }
    let content = serde_json::to_string(&json!(value))
        .map_err(|_| auth_config_error("配置阶段", "无法生成 CodeBuddy CLI 缓存"))?;
    fsutil::durable_write_str(path, &content)
        .map_err(|_| auth_config_error("配置阶段", "无法写入 CodeBuddy CLI 缓存，请检查文件权限"))
}

fn sync_cli_runtime_cache_at(storage_dir: &Path, variant: Variant) -> Result<(), String> {
    let env_path = storage_dir.join(cli_cache_filename(CLI_ENV_CACHE_KEY));
    let endpoint_path = storage_dir.join(cli_cache_filename(CLI_ENDPOINT_CACHE_KEY));
    let product_path = storage_dir.join(cli_cache_filename(CLI_PRODUCT_CACHE_KEY));
    // 产品包缓存按环境选 product.internal.json / product.json；切档位必须丢掉。
    let _ = std::fs::remove_file(&product_path);
    match variant {
        Variant::Cn => {
            write_cli_json_string_cache(&env_path, CN_INTERNET_ENVIRONMENT)?;
            write_cli_json_string_cache(&endpoint_path, CN_CLI_ENDPOINT)?;
        }
        Variant::Ai => {
            write_cli_json_string_cache(&env_path, AI_INTERNET_ENVIRONMENT)?;
            write_cli_json_string_cache(&endpoint_path, AI_CLI_ENDPOINT)?;
        }
    }
    Ok(())
}

fn sync_cli_runtime_cache(settings: &Path, variant: Variant) -> Result<(), String> {
    sync_cli_runtime_cache_at(&cli_local_storage_dir_for_settings(settings), variant)
}

// ---------------------------------------------------------------------------
// 账号索引
// ---------------------------------------------------------------------------

fn account_uid(acc: &Value) -> Option<String> {
    accounts::str_field_of(acc, "uid")
}

fn account_index(accounts: &[Value], account_id: &str) -> Option<usize> {
    let id = account_id.trim();
    if id.is_empty() {
        return None;
    }
    accounts.iter().position(|acc| {
        account_uid(acc).as_deref() == Some(id)
            || accounts::str_field_of(acc, "id").as_deref() == Some(id)
    })
}

fn state_account_index(state: &Value, accounts: &[Value]) -> Option<usize> {
    if accounts.is_empty() {
        return None;
    }
    if let Some(active_id) = state.get("activeAccountId").and_then(Value::as_str) {
        if let Some(found) = account_index(accounts, active_id) {
            return Some(found);
        }
    }
    let index = state
        .get("active")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .rem_euclid(accounts.len() as i64) as usize;
    accounts.get(index).map(|_| index)
}

fn account_index_by_token(accounts: &[Value], token: &str) -> Option<usize> {
    let expected = clean_bearer_token(token);
    if expected.is_empty() {
        return None;
    }
    accounts.iter().position(|acc| {
        accounts::plain_access_token(acc)
            .map(|actual| clean_bearer_token(&actual) == expected)
            .unwrap_or(false)
    })
}

fn current_cli_variant(accounts: &[Value], settings: &Value) -> Option<Variant> {
    let index = settings_env_token(settings).and_then(|t| account_index_by_token(accounts, t))?;
    accounts.get(index).map(accounts::variant_of_account)
}

// ---------------------------------------------------------------------------
// CLI 进程
// ---------------------------------------------------------------------------

/// 只认 CodeBuddy CLI / prewarm 的包路径，排除 IDE（`.app` / `Programs\CodeBuddy`）
/// 和本工具。禁止用 `codebuddy` 单字去匹配。
pub fn is_codebuddy_cli_process_args(args: &str) -> bool {
    let lower = args.to_ascii_lowercase();
    if lower.contains("nexum") || lower.contains("wb-switch") || lower.contains("workbuddy-switch") {
        return false;
    }
    if lower.contains(".app/contents/") {
        return false;
    }
    if lower.contains("codebuddy cn") || lower.contains("codebuddycn") {
        return false;
    }
    if lower.contains("\\programs\\codebuddy\\") || lower.contains("/programs/codebuddy/") {
        return false;
    }
    lower.contains("@tencent-ai/codebuddy-code")
        || lower.contains("codebuddy-code/dist-server")
        || lower.contains("codebuddy-code\\dist-server")
        || lower.contains("codebuddy-code/bin/")
        || lower.contains("codebuddy-code\\bin\\")
        || lower.contains("/bin/codebuddy")
        || lower.contains("\\bin\\codebuddy")
        || lower.contains("codebuddy.cmd")
        || lower.contains("cbc-prewarm")
}

fn cli_pids() -> Vec<u32> {
    let self_pid = std::process::id();
    let mut pids = Vec::new();
    for row in tool_process::list_processes().iter() {
        if row.pid == self_pid || pids.contains(&row.pid) {
            continue;
        }
        if is_codebuddy_cli_process_args(&row.cmdline) {
            pids.push(row.pid);
        }
    }
    pids
}

/// 关闭正在运行的 CLI（先优雅 3 秒，再强杀）；返回关闭的进程数。失败不阻断切换。
fn close_running_cli() -> usize {
    let pids = cli_pids();
    if pids.is_empty() {
        return 0;
    }
    for pid in &pids {
        tool_process::kill_pid(*pid, false);
    }
    let remaining = tool_process::wait_pids_gone(&pids, Duration::from_secs(3));
    for pid in &remaining {
        tool_process::kill_pid(*pid, true);
    }
    let _ = tool_process::wait_pids_gone(&remaining, Duration::from_secs(2));
    pids.len()
}

fn after_close_error(error: String, closed_count: usize) -> String {
    if closed_count == 0 {
        return error;
    }
    format!("{error}；已关闭 {closed_count} 个正在运行的 CodeBuddy CLI，但账号未切换成功，请重试")
}

fn region_switch_message(variant: Variant, region_changed: bool, closed_count: usize) -> String {
    let region = if variant == Variant::Ai { "国际版" } else { "国内版" };
    match (region_changed, closed_count) {
        (true, 0) => format!("已切换到{region}。未发现正在运行的 CodeBuddy CLI，新开会话即可"),
        (true, closed_count) => format!(
            "已切换到{region}并关闭正在运行的 CodeBuddy CLI（{closed_count} 个进程）。请重新打开 CLI 后再发会话"
        ),
        (false, 0) => "CodeBuddy CLI 默认账号已更新。未发现正在运行的 CodeBuddy CLI，新开会话即可".to_string(),
        (false, closed_count) => format!(
            "CodeBuddy CLI 默认账号已更新，并关闭正在运行的 CodeBuddy CLI（{closed_count} 个进程）。请重新打开 CLI 后再发会话"
        ),
    }
}

// ---------------------------------------------------------------------------
// 对外接口
// ---------------------------------------------------------------------------

/// 返回脱敏的 CLI 状态（不返回 token）。
pub fn status() -> Value {
    let accounts = accounts::all();
    let state = load_state();
    let settings = read_json_file(&settings_path()).unwrap_or_else(|| json!({}));
    let env_token = settings_env_token(&settings);
    let env_configured = env_token.is_some();
    let environment_override = process_env_token_present();
    let active = env_token.and_then(|token| account_index_by_token(&accounts, token));
    let expected_active = state_account_index(&state, &accounts);
    let active_account = active.and_then(|index| accounts.get(index));
    let running = cli_pids();
    let sync_pending = env_configured && active.is_none() && expected_active.is_some();
    json!({
        "configured": env_configured && !environment_override,
        "authMode": "settings-env",
        "environmentOverride": environment_override,
        "settingsPresent": settings_path().is_file(),
        "settingsPath": settings_path().to_string_lossy(),
        "statePath": state_path().to_string_lossy(),
        "region": settings_env_value(&settings, CODEBUDDY_INTERNET_ENVIRONMENT),
        "activeIndex": active,
        "activeAccountId": active_account.and_then(account_uid),
        "activeAccountName": active_account.map(accounts::display_name_of),
        "activeAccountVariant": active_account.map(|a| accounts::variant_of_account(a).as_str()),
        "expectedAccountId": expected_active
            .and_then(|index| accounts.get(index))
            .and_then(account_uid),
        "syncPending": sync_pending,
        "accountCount": accounts.len(),
        "running": !running.is_empty(),
        "runningCount": running.len(),
    })
}

/// 读取本机 CLI 当前配置的 token 并匹配账号库。
pub fn detect_current_account() -> Value {
    let settings = read_json_file(&settings_path()).unwrap_or_else(|| json!({}));
    let Some(token) = settings_env_token(&settings) else {
        return json!({
            "ok": true,
            "found": false,
            "matched": false,
            "message": "本机 CodeBuddy CLI 尚未配置认证 token（~/.codebuddy/settings.json）",
        });
    };
    let accounts = accounts::all();
    if let Some(index) = account_index_by_token(&accounts, token) {
        let acc = &accounts[index];
        let uid = account_uid(acc).unwrap_or_default();
        if !uid.is_empty() {
            let _ = set_active_account(index, &uid);
        }
        return json!({
            "ok": true,
            "found": true,
            "matched": true,
            "accountId": uid,
            "accountName": accounts::display_name_of(acc),
            "message": format!("本机 CodeBuddy CLI 当前登录：{}", accounts::display_name_of(acc)),
        });
    }
    json!({
        "ok": true,
        "found": true,
        "matched": false,
        "message": "本机 CodeBuddy CLI 已配置认证，但账号库中无匹配账号；可先在 WorkBuddy 中捕获该账号后再切换。",
    })
}

fn set_active_account(index: usize, uid: &str) -> Result<(), String> {
    let mut state = load_state();
    if !state.is_object() {
        state = json!({});
    }
    if let Some(obj) = state.as_object_mut() {
        obj.insert("active".to_string(), json!(index));
        obj.insert("activeAccountId".to_string(), json!(uid));
        obj.insert("updatedAt".to_string(), json!(now_ms()));
    }
    let dir = rotate_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|_| auth_config_error("状态阶段", "无法创建 CLI 账号状态目录，请检查用户目录权限"))?;
    let content = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;
    fsutil::durable_write_str(&state_path(), &content)
        .map_err(|_| auth_config_error("状态阶段", "无法写入所选 CLI 账号状态，请检查文件权限"))
}

/// 切换 CodeBuddy CLI 默认账号：校验 → 关闭 CLI → 写 state → 写 settings 并回读校验 → 同步缓存。
pub fn switch_account(uid: &str) -> Result<Value, String> {
    ensure_no_process_env_override()?;

    let accounts = accounts::all();
    let index = account_index(&accounts, uid).ok_or_else(|| format!("账号不存在：{uid}"))?;
    let acc = &accounts[index];
    let canonical_uid = account_uid(acc).ok_or_else(|| "账号缺少 uid".to_string())?;
    let variant = accounts::variant_of_account(acc);
    ensure_region_env_compatible(variant)?;

    let raw_token = plain_token_or_error(acc, "CodeBuddy CLI")?;
    let token = clean_bearer_token(&raw_token).to_string();
    if token.is_empty() {
        return Err(auth_config_error(
            "账号阶段",
            "所选账号没有可用的认证信息，请先重新登录或刷新 Token",
        ));
    }

    // 先纯内存生成新 settings（无效 JSON / 缺 token 等前置错误不会造成「CLI 已关、账号没切」）。
    let settings = settings_path();
    let previous_settings_json = read_json_file(&settings).unwrap_or_else(|| json!({}));
    let previous_variant = current_cli_variant(&accounts, &previous_settings_json);
    let (previous_settings, settings_value) = prepare_settings_env_update(&settings, &token, variant)?;

    // 目录先建好，后续写入阶段尽量不再留失败点。
    std::fs::create_dir_all(rotate_dir()).map_err(|_| {
        auth_config_error("状态阶段", "无法创建 CLI 账号状态目录，请检查用户目录权限")
    })?;

    let previous_state = std::fs::read_to_string(state_path()).ok();
    let mut state = load_state();
    if !state.is_object() {
        state = json!({});
    }
    if let Some(obj) = state.as_object_mut() {
        obj.insert("active".to_string(), json!(index));
        obj.insert("activeAccountId".to_string(), json!(canonical_uid));
        obj.insert("updatedAt".to_string(), json!(now_ms()));
    }
    let state_content = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;

    // 顺序关键点：关闭在前、写 state 在后，避免「新 state + 旧进程仍活」。
    let closed_count = close_running_cli();
    if let Err(err) = fsutil::durable_write_str(&state_path(), &state_content) {
        return Err(after_close_error(
            auth_config_error("状态阶段", &format!("无法写入所选 CLI 账号状态：{err}")),
            closed_count,
        ));
    }

    let commit = persist_settings_at(&settings, &settings_value)
        .and_then(|_| validate_persisted_env_token_at(&settings, &token))
        .and_then(|_| sync_cli_runtime_cache(&settings, variant));
    if let Err(error) = commit {
        restore_file(&settings, previous_settings.as_deref());
        restore_file(&state_path(), previous_state.as_deref());
        return Err(after_close_error(error, closed_count));
    }

    // 原 settings 里没有可匹配的账号时（首次配置）按「档位已变化」提示。
    let region_changed = previous_variant.map(|v| v != variant).unwrap_or(true);

    Ok(json!({
        "ok": true,
        "configured": true,
        "synced": true,
        "verified": true,
        "authMode": "settings-env",
        "activeIndex": index,
        "accountId": canonical_uid,
        "account": accounts::display_name_of(acc),
        "variant": variant.as_str(),
        "regionChanged": region_changed,
        "cliClosed": closed_count > 0,
        "closedProcessCount": closed_count,
        "settingsPath": settings.to_string_lossy(),
        "message": region_switch_message(variant, region_changed, closed_count),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn test_dir() -> PathBuf {
        std::env::temp_dir().join(format!("nexum-codebuddy-cli-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn cli_process_args_match_package_and_skip_ide() {
        assert!(is_codebuddy_cli_process_args(
            "node /Users/me/.nvm/versions/node/v22.20.0/lib/node_modules/@tencent-ai/codebuddy-code/dist-server/codebuddy.js"
        ));
        assert!(is_codebuddy_cli_process_args(
            "node C:\\Users\\me\\AppData\\Roaming\\npm\\node_modules\\@tencent-ai\\codebuddy-code\\bin\\codebuddy"
        ));
        assert!(is_codebuddy_cli_process_args(
            "/Users/me/.nvm/versions/node/v22.20.0/lib/node_modules/@tencent-ai/codebuddy-code/bin/cbc-prewarm"
        ));
        assert!(is_codebuddy_cli_process_args(
            "node /Users/me/.nvm/versions/node/v22.20.0/bin/codebuddy --acp"
        ));
        assert!(!is_codebuddy_cli_process_args(
            "/Applications/CodeBuddy.app/Contents/MacOS/CodeBuddy"
        ));
        assert!(!is_codebuddy_cli_process_args(
            "/Applications/CodeBuddy CN.app/Contents/MacOS/CodeBuddy CN"
        ));
        assert!(!is_codebuddy_cli_process_args(
            r"C:\Users\me\AppData\Local\Programs\CodeBuddy\CodeBuddy.exe"
        ));
        assert!(!is_codebuddy_cli_process_args(
            "node /Users/me/Documents/github-project/nexum/src-tauri"
        ));
    }

    #[test]
    fn apply_cli_region_env_writes_internal_for_cn_and_public_for_ai() {
        let mut settings = json!({
            "env": {
                "HTTPS_PROXY": "http://127.0.0.1:7890",
                CODEBUDDY_INTERNET_ENVIRONMENT: "internal",
                CODEBUDDY_BASE_URL: AI_CLI_ENDPOINT
            }
        });
        apply_cli_region_env(&mut settings, Variant::Ai).unwrap();
        assert_eq!(
            settings["env"][CODEBUDDY_INTERNET_ENVIRONMENT],
            AI_INTERNET_ENVIRONMENT
        );
        assert_eq!(settings["env"][CODEBUDDY_BASE_URL], AI_CLI_OPENAI_BASE_URL);
        assert_eq!(settings["env"]["HTTPS_PROXY"], "http://127.0.0.1:7890");
        apply_cli_region_env(&mut settings, Variant::Cn).unwrap();
        assert_eq!(
            settings["env"][CODEBUDDY_INTERNET_ENVIRONMENT],
            CN_INTERNET_ENVIRONMENT
        );
        assert!(settings["env"].get(CODEBUDDY_BASE_URL).is_none());
    }

    #[test]
    fn settings_env_token_preserves_other_fields() {
        let mut settings = json!({
            "apiKeyHelper": "C:/Users/tester/bin/helper.cmd",
            "trustedDirectories": ["C:/Users/tester"],
            "env": { "HTTPS_PROXY": "http://127.0.0.1:7890" }
        });
        write_settings_env_token(&mut settings, "RAW_SECRET").unwrap();
        assert_eq!(settings_env_token(&settings), Some("RAW_SECRET"));
        assert_eq!(
            settings["apiKeyHelper"],
            "C:/Users/tester/bin/helper.cmd"
        );
        assert_eq!(settings["env"]["HTTPS_PROXY"], "http://127.0.0.1:7890");
        assert_eq!(settings["env"][CODEBUDDY_AUTH_TOKEN], "RAW_SECRET");
    }

    #[test]
    fn settings_env_token_rejects_non_object_env() {
        let mut settings = json!({"env": "invalid"});
        let error = write_settings_env_token(&mut settings, "SECRET").unwrap_err();
        assert!(error.contains("env 字段不是对象"));
        assert!(!error.contains("SECRET"));
    }

    #[test]
    fn settings_update_roundtrips_and_preserves_existing_fields() {
        let dir = test_dir();
        let settings = dir.join(".codebuddy").join("settings.json");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(
            &settings,
            r#"{
  "trustedDirectories": ["C:/Users/tester"],
  "env": { "HTTPS_PROXY": "http://127.0.0.1:7890" }
}"#,
        )
        .unwrap();

        let (previous, value) =
            prepare_settings_env_update(&settings, "Bearer RAW_SECRET", Variant::Cn).unwrap();
        persist_settings_at(&settings, &value).unwrap();
        validate_persisted_env_token_at(&settings, "RAW_SECRET").unwrap();
        sync_cli_runtime_cache(&settings, Variant::Cn).unwrap();

        let persisted = read_json_file(&settings).unwrap();
        assert_eq!(settings_env_token(&persisted), Some("RAW_SECRET"));
        assert_eq!(persisted["trustedDirectories"][0], "C:/Users/tester");
        assert_eq!(persisted["env"]["HTTPS_PROXY"], "http://127.0.0.1:7890");
        assert_eq!(
            persisted["env"][CODEBUDDY_INTERNET_ENVIRONMENT],
            CN_INTERNET_ENVIRONMENT
        );
        let _ = previous;
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_settings_file_is_not_overwritten_or_leaked() {
        let dir = test_dir();
        let settings = dir.join("settings.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&settings, "not-json SECRET_ON_DISK").unwrap();

        let error = prepare_settings_env_update(&settings, "NEW_SECRET", Variant::Cn).unwrap_err();
        assert!(error.contains("不是有效 JSON"));
        assert!(!error.contains("NEW_SECRET"));
        assert!(!error.contains("SECRET_ON_DISK"));
        assert_eq!(
            fs::read_to_string(&settings).unwrap(),
            "not-json SECRET_ON_DISK"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sync_cli_runtime_cache_rewrites_endpoint_and_drops_product_cache() {
        let dir = test_dir().join("local_storage");
        fs::create_dir_all(&dir).unwrap();
        let env_path = dir.join(cli_cache_filename(CLI_ENV_CACHE_KEY));
        let endpoint_path = dir.join(cli_cache_filename(CLI_ENDPOINT_CACHE_KEY));
        let product_path = dir.join(cli_cache_filename(CLI_PRODUCT_CACHE_KEY));
        fs::write(&env_path, "\"internal\"").unwrap();
        fs::write(&endpoint_path, "\"https://copilot.tencent.com\"").unwrap();
        fs::write(&product_path, "gzip-placeholder").unwrap();

        sync_cli_runtime_cache_at(&dir, Variant::Ai).unwrap();
        assert!(!product_path.exists());
        assert_eq!(
            fs::read_to_string(&env_path).unwrap(),
            serde_json::to_string(&json!(AI_INTERNET_ENVIRONMENT)).unwrap()
        );
        assert_eq!(
            fs::read_to_string(&endpoint_path).unwrap(),
            serde_json::to_string(&json!(AI_CLI_ENDPOINT)).unwrap()
        );

        sync_cli_runtime_cache_at(&dir, Variant::Cn).unwrap();
        assert_eq!(
            fs::read_to_string(&env_path).unwrap(),
            serde_json::to_string(&json!(CN_INTERNET_ENVIRONMENT)).unwrap()
        );
        assert_eq!(
            fs::read_to_string(&endpoint_path).unwrap(),
            serde_json::to_string(&json!(CN_CLI_ENDPOINT)).unwrap()
        );
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn account_lookup_by_token_and_state_index() {
        let accounts = vec![
            json!({"uid": "u1", "access_token": "TOKEN_ONE"}),
            json!({"uid": "u2", "access_token": "TOKEN_TWO"}),
        ];
        assert_eq!(
            account_index_by_token(&accounts, "Bearer TOKEN_TWO"),
            Some(1)
        );
        assert_eq!(account_index_by_token(&accounts, "UNKNOWN"), None);
        assert_eq!(account_index(&accounts, "u2"), Some(1));
        let state = json!({"active": 0, "activeAccountId": "u2"});
        assert_eq!(state_account_index(&state, &accounts), Some(1));
        // 索引越界自动回绕
        let state = json!({"active": 5});
        assert_eq!(state_account_index(&state, &accounts), Some(1));
        assert_eq!(state_account_index(&json!({"active": 0}), &[]), None);
    }

    #[test]
    fn region_switch_message_mentions_closed_count() {
        assert!(region_switch_message(Variant::Ai, true, 2).contains("关闭正在运行的 CodeBuddy CLI（2 个进程）"));
        assert!(!region_switch_message(Variant::Cn, false, 0).contains("关闭"));
        assert!(after_close_error("boom".into(), 3).contains("已关闭 3 个"));
        assert_eq!(after_close_error("boom".into(), 0), "boom");
    }
}
