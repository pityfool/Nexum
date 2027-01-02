//! CodeBuddy IDE（桌面客户端）账号切换：国内版 `CodeBuddy CN` 与国际版 `CodeBuddy`。
//!
//! 复用 Nexum 账号库中的 token（要求明文 `access_token`），按账号档位选择目标客户端：
//! 国内版账号 → CodeBuddy CN，国际版账号 → CodeBuddy。写入客户端 `state.vscdb`
//! 的 Safe Storage secret（见 [`crate::safe_storage`]），并可选关闭 / 重启 IDE。
//!
//! 注意：Electron 客户端会把 `ItemTable` 全量缓存在内存中，运行中写入会被覆盖，
//! 因此运行中切换必须勾选「关闭并重启」，否则直接报错拒绝写入。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::platforms::workbuddy::accounts;
use crate::fsutil;
use crate::platforms::workbuddy::paths::Variant;
use crate::infrastructure::secure_storage as safe_storage;
use crate::infrastructure::secure_storage::CodeBuddyIdeFlavor;
use crate::infrastructure::system::tool_process;

const STATE_FILE: &str = "codebuddy_ide.json";
const CN_CODEBUDDY_DOMAIN: &str = "www.codebuddy.cn";
const AI_CODEBUDDY_DOMAIN: &str = "www.codebuddy.ai";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn state_path() -> PathBuf {
    accounts::store_dir().join(STATE_FILE)
}

fn load_state() -> Value {
    std::fs::read_to_string(state_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}))
}

fn save_state(state: &Value) -> Result<(), String> {
    let path = state_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let content = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    fsutil::durable_write_str(&path, &content).map_err(|e| e.to_string())
}

fn variant_key(variant: Variant) -> &'static str {
    variant.as_str()
}

pub fn flavor_from_variant(variant: Variant) -> CodeBuddyIdeFlavor {
    match variant {
        Variant::Cn => CodeBuddyIdeFlavor::Cn,
        Variant::Ai => CodeBuddyIdeFlavor::Intl,
    }
}

fn flavor_variant(flavor: CodeBuddyIdeFlavor) -> Variant {
    match flavor {
        CodeBuddyIdeFlavor::Cn => Variant::Cn,
        CodeBuddyIdeFlavor::Intl => Variant::Ai,
    }
}

fn flavor_label_zh(flavor: CodeBuddyIdeFlavor) -> &'static str {
    match flavor {
        CodeBuddyIdeFlavor::Cn => "国内版",
        CodeBuddyIdeFlavor::Intl => "国际版",
    }
}

fn active_account_id(flavor: CodeBuddyIdeFlavor) -> Option<String> {
    let key = variant_key(flavor_variant(flavor));
    load_state()
        .get("activeAccountId")
        .and_then(|m| m.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn set_active_account_id(flavor: CodeBuddyIdeFlavor, uid: &str) -> Result<(), String> {
    let key = variant_key(flavor_variant(flavor));
    let mut state = load_state();
    if !state.is_object() {
        state = json!({});
    }
    if let Some(obj) = state.as_object_mut() {
        let entry = obj
            .entry("activeAccountId".to_string())
            .or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        if let Some(map) = entry.as_object_mut() {
            map.insert(key.to_string(), json!(uid));
        }
        obj.insert("updatedAt".to_string(), json!(now_ms()));
    }
    save_state(&state)
}

#[cfg(windows)]
fn cached_app_path(flavor: CodeBuddyIdeFlavor) -> Option<PathBuf> {
    let key = variant_key(flavor_variant(flavor));
    load_state()
        .get("appPath")
        .and_then(|m| m.get(key))
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

#[cfg(windows)]
fn save_app_path(flavor: CodeBuddyIdeFlavor, path: &Path) {
    let key = variant_key(flavor_variant(flavor));
    let mut state = load_state();
    if let Some(obj) = state.as_object_mut() {
        let entry = obj.entry("appPath".to_string()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        if let Some(map) = entry.as_object_mut() {
            map.insert(key.to_string(), json!(path.to_string_lossy()));
        }
    }
    let _ = save_state(&state);
}

// ---------------------------------------------------------------------------
// 产品域 / 会话 JSON / token 解析（vscode_ext 复用）
// ---------------------------------------------------------------------------

/// 注入 CodeBuddy 系目标前的产品域规范化：WorkBuddy 产品域映射为 CodeBuddy 域，
/// 空域按档位补默认域，其它（企业自建 / iOA / 已是 codebuddy 域）原样透传。
pub fn codebuddy_domain_for(domain: &str, variant: Variant) -> String {
    let trimmed = domain.trim();
    if trimmed.is_empty() {
        return match variant {
            Variant::Cn => CN_CODEBUDDY_DOMAIN,
            Variant::Ai => AI_CODEBUDDY_DOMAIN,
        }
        .to_string();
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "www.workbuddy.cn" | "workbuddy.cn" => CN_CODEBUDDY_DOMAIN.to_string(),
        "www.workbuddy.ai" | "workbuddy.ai" => AI_CODEBUDDY_DOMAIN.to_string(),
        _ => trimmed.to_string(),
    }
}

/// 取可用于注入其它工具的明文 access_token；加密信封给出明确说明。
pub fn plain_token_or_error(acc: &Value, target_label: &str) -> Result<String, String> {
    if let Some(token) = accounts::plain_access_token(acc) {
        return Ok(token);
    }
    if acc.get("access_token").map(|v| v.is_object()).unwrap_or(false) {
        return Err(format!(
            "该账号的凭据是 WorkBuddy 加密信封（$wbEncrypted），无法解密后写入 {target_label}；请改用保存了明文凭据的账号（重新扫码登录）。"
        ));
    }
    Err(format!("账号缺少 access_token，无法写入 {target_label}"))
}

/// 构造注入到 CodeBuddy IDE 的会话 JSON（与客户端登录态写入结构一致）。
pub fn build_session_json(acc: &Value, variant: Variant) -> String {
    let uid = accounts::str_field_of(acc, "uid").unwrap_or_default();
    let nickname = accounts::str_field_of(acc, "nickname").unwrap_or_default();
    let enterprise_id = accounts::str_field_of(acc, "enterpriseId")
        .or_else(|| accounts::str_field_of(acc, "enterprise_id"))
        .unwrap_or_default();
    let enterprise_name = accounts::str_field_of(acc, "enterpriseName")
        .or_else(|| accounts::str_field_of(acc, "enterprise_name"))
        .unwrap_or_default();
    let domain = codebuddy_domain_for(
        accounts::str_field_of(acc, "domain")
            .unwrap_or_default()
            .as_str(),
        variant,
    );
    let refresh_token = accounts::str_field_of(acc, "refresh_token").unwrap_or_default();
    let access_token = accounts::plain_access_token(acc).unwrap_or_default();
    let token_type = accounts::str_field_of(acc, "token_type").unwrap_or_else(|| "Bearer".to_string());
    let expires_at = acc.get("expiresAt").and_then(|v| v.as_i64()).unwrap_or(0);
    let payload_id = match variant {
        Variant::Cn => "Tencent-Cloud.genie-ide-cn",
        Variant::Ai => "Tencent-Cloud.genie-ide",
    };

    json!({
        "id": payload_id,
        "token": access_token,
        "refreshToken": refresh_token,
        "expiresAt": expires_at,
        "domain": domain,
        "accessToken": format!("{uid}+{access_token}"),
        "converted": true,
        "account": {
            "id": uid,
            "uid": uid,
            "label": nickname,
            "nickname": nickname,
            "enterpriseId": enterprise_id,
            "enterpriseName": enterprise_name,
            "pluginEnabled": true,
            "lastLogin": true,
        },
        "auth": {
            "accessToken": access_token,
            "refreshToken": refresh_token,
            "tokenType": token_type,
            "domain": domain,
            "expiresAt": expires_at,
            "expiresIn": expires_at,
            "refreshExpiresIn": 0,
            "refreshExpiresAt": 0,
            "lastRefreshTime": now_ms(),
        }
    })
    .to_string()
}

/// 从 secret 明文（JSON 或 `uid+token`）解析出 `(uid, access_token)`。
pub fn parse_token_from_secret(secret: &str) -> Option<(Option<String>, String)> {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        let token = value
            .get("token")
            .or_else(|| value.get("access_token"))
            .or_else(|| value.get("accessToken"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                value
                    .get("auth")
                    .and_then(|a| a.get("accessToken").or_else(|| a.get("access_token")))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })?;
        let uid = value
            .get("uid")
            .or_else(|| value.pointer("/account/uid"))
            .or_else(|| value.pointer("/account/id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some((prefix, suffix)) = token.split_once('+') {
            let suffix = suffix.trim();
            if !suffix.is_empty() {
                let uid = uid.or_else(|| {
                    let p = prefix.trim();
                    if p.is_empty() {
                        None
                    } else {
                        Some(p.to_string())
                    }
                });
                return Some((uid, suffix.to_string()));
            }
        }
        return Some((uid, token));
    }
    if let Some((prefix, suffix)) = trimmed.split_once('+') {
        let suffix = suffix.trim();
        if !suffix.is_empty() {
            let p = prefix.trim();
            let uid = if p.is_empty() {
                None
            } else {
                Some(p.to_string())
            };
            return Some((uid, suffix.to_string()));
        }
    }
    Some((None, trimmed.to_string()))
}

/// 在账号库中按 uid / access_token 匹配账号。
pub fn match_account_for_token(uid: Option<&str>, token: &str) -> Option<Value> {
    let accounts = accounts::all();
    if let Some(uid) = uid.filter(|s| !s.is_empty()) {
        if let Some(acc) = accounts
            .iter()
            .find(|a| accounts::str_field_of(a, "uid").as_deref() == Some(uid))
        {
            return Some(acc.clone());
        }
    }
    accounts
        .into_iter()
        .find(|a| accounts::plain_access_token(a).as_deref() == Some(token))
}

// ---------------------------------------------------------------------------
// 进程与安装路径
// ---------------------------------------------------------------------------

/// 可执行文件路径是否属于指定档位的 IDE。
pub fn exe_matches_flavor(path: &str, flavor: CodeBuddyIdeFlavor) -> bool {
    let stem = tool_process::image_stem(path);
    let cn_dir = tool_process::path_has_dir(path, "CodeBuddy CN");
    match flavor {
        CodeBuddyIdeFlavor::Cn => {
            stem.eq_ignore_ascii_case("CodeBuddy CN")
                || (stem.eq_ignore_ascii_case("CodeBuddy") && cn_dir)
        }
        CodeBuddyIdeFlavor::Intl => stem.eq_ignore_ascii_case("CodeBuddy") && !cn_dir,
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn unix_cmdline_matches_flavor(cmdline: &str, flavor: CodeBuddyIdeFlavor) -> bool {
    let lower = cmdline.to_ascii_lowercase();
    if lower.contains("nexum") || lower.contains("crashpad") {
        return false;
    }
    // 排除 CodeBuddy CLI（命令行里带 codebuddy-code / .codebuddy 配置目录）
    if lower.contains("codebuddy-code") || lower.contains(".codebuddy") {
        return false;
    }
    let cn_dir = lower.contains("codebuddy cn");
    match flavor {
        CodeBuddyIdeFlavor::Cn => {
            cn_dir || lower.contains("codebuddy-cn") || lower.contains("codebuddycn")
        }
        CodeBuddyIdeFlavor::Intl => {
            !cn_dir
                && !lower.contains("codebuddy-cn")
                && !lower.contains("codebuddycn")
                && lower.contains("codebuddy")
        }
    }
}

/// 当前运行中的指定档位 IDE 进程。
fn flavor_processes(flavor: CodeBuddyIdeFlavor) -> Vec<tool_process::ProcRow> {
    let self_pid = std::process::id();
    let rows = tool_process::list_processes();
    rows.iter()
        .filter(|row| {
            if row.pid == self_pid {
                return false;
            }
            if tool_process::is_self_or_helper(&row.name) {
                return false;
            }
            let exe_str = row
                .exe
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let file_name = exe_str.rsplit(['\\', '/']).next().unwrap_or("").trim();
            if tool_process::is_self_or_helper(file_name) {
                return false;
            }
            if exe_matches_flavor(&row.name, flavor)
                || (!file_name.is_empty() && exe_matches_flavor(file_name, flavor))
                || (!exe_str.is_empty() && exe_matches_flavor(&exe_str, flavor))
            {
                return true;
            }
            #[cfg(not(windows))]
            {
                if unix_cmdline_matches_flavor(&row.cmdline, flavor) {
                    return true;
                }
            }
            false
        })
        .cloned()
        .collect()
}

pub fn is_running(flavor: CodeBuddyIdeFlavor) -> bool {
    !flavor_processes(flavor).is_empty()
}

#[cfg(windows)]
fn clean_display_icon(line: &str) -> Option<String> {
    let mut s = line.trim().trim_matches('"').to_string();
    if let Some(idx) = s.rfind(',') {
        let tail = s[idx + 1..].trim();
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            s = s[..idx].trim().trim_matches('"').to_string();
        }
    }
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(windows)]
fn windows_registry_candidates() -> Vec<PathBuf> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    // 注册表扫描需要起一次 PowerShell（数百毫秒），结果按 TTL 缓存，避免每次刷新状态都重扫。
    static CACHE: Mutex<Option<(Instant, Vec<PathBuf>)>> = Mutex::new(None);
    const TTL: Duration = Duration::from_secs(90);
    {
        let guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, list)) = guard.as_ref() {
            if at.elapsed() < TTL {
                return list.clone();
            }
        }
    }
    let Some(out) = scan_windows_registry_candidates() else {
        return Vec::new();
    };
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((Instant::now(), out.clone()));
    out
}

/// 真正执行注册表扫描；PowerShell 失败 / 超时返回 `None`（不写入缓存）。
#[cfg(windows)]
fn scan_windows_registry_candidates() -> Option<Vec<PathBuf>> {
    let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$out = @()
$names = @('CodeBuddy CN.exe', 'CodeBuddy.exe')
$appHives = @(
  'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths',
  'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths',
  'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths'
)
foreach ($hive in $appHives) {
  foreach ($n in $names) {
    $key = Join-Path $hive $n
    $props = Get-ItemProperty -LiteralPath $key
    if ($props) {
      $def = $props.'(default)'
      if ($def) { $out += [string]$def }
      if ($props.Path) { $out += [string](Join-Path $props.Path $n) }
    }
  }
}
$unHives = @(
  'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall',
  'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall',
  'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall'
)
foreach ($hive in $unHives) {
  Get-ChildItem -LiteralPath $hive | ForEach-Object {
    $dn = $_.GetValue('DisplayName')
    if (-not $dn) { return }
    $dnl = [string]$dn
    if ($dnl -notmatch 'CodeBuddy') { return }
    if ($dnl -match 'workbuddy-switch|wb-switch|Nexum') { return }
    $icon = $_.GetValue('DisplayIcon')
    if ($icon) { $out += [string]$icon }
    $loc = $_.GetValue('InstallLocation')
    if ($loc) {
      $out += [string](Join-Path $loc 'CodeBuddy CN.exe')
      $out += [string](Join-Path $loc 'CodeBuddy.exe')
    }
  }
}
$out | ForEach-Object { $_ }
"#;
    let stdout = tool_process::run_powershell(script, 8)?;
    let mut out = Vec::new();
    for line in stdout.lines() {
        let Some(parsed) = clean_display_icon(line) else {
            continue;
        };
        let pb = PathBuf::from(parsed);
        if !out.iter().any(|e| e == &pb) {
            out.push(pb);
        }
    }
    Some(out)
}

#[cfg(windows)]
fn windows_fallback_candidates(flavor: CodeBuddyIdeFlavor) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if !out.iter().any(|e| e == &p) {
            out.push(p);
        }
    };
    let (folder, exe_names): (&str, &[&str]) = match flavor {
        CodeBuddyIdeFlavor::Cn => ("CodeBuddy CN", &["CodeBuddy CN.exe", "CodeBuddy.exe"]),
        CodeBuddyIdeFlavor::Intl => ("CodeBuddy", &["CodeBuddy.exe"]),
    };
    let mut push_under = |base: PathBuf| {
        for exe in exe_names {
            push(base.join(folder).join(exe));
        }
    };
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            push_under(PathBuf::from(local.trim()).join("Programs"));
        }
    }
    if let Ok(pf) = std::env::var("PROGRAMFILES") {
        if !pf.trim().is_empty() {
            push_under(PathBuf::from(pf.trim()));
        }
    }
    if let Ok(pf86) = std::env::var("PROGRAMFILES(X86)") {
        if !pf86.trim().is_empty() {
            push_under(PathBuf::from(pf86.trim()));
        }
    }
    for drive in ['C', 'D', 'E', 'F'] {
        push_under(PathBuf::from(format!("{drive}:\\Program Files")));
    }
    out
}

#[cfg(windows)]
fn windows_app_path(flavor: CodeBuddyIdeFlavor) -> Option<PathBuf> {
    if let Some(cached) = cached_app_path(flavor) {
        return Some(cached);
    }
    // 运行中进程的真实 exe 路径优先
    for row in flavor_processes(flavor) {
        if let Some(exe) = row.exe {
            if exe.is_file() && exe_matches_flavor(&exe.to_string_lossy(), flavor) {
                save_app_path(flavor, &exe);
                return Some(exe);
            }
        }
    }
    for p in windows_registry_candidates() {
        if p.is_file() && exe_matches_flavor(&p.to_string_lossy(), flavor) {
            save_app_path(flavor, &p);
            return Some(p);
        }
    }
    for p in windows_fallback_candidates(flavor) {
        if p.is_file() && exe_matches_flavor(&p.to_string_lossy(), flavor) {
            save_app_path(flavor, &p);
            return Some(p);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn macos_app_path(flavor: CodeBuddyIdeFlavor) -> Option<PathBuf> {
    let name = match flavor {
        CodeBuddyIdeFlavor::Cn => "CodeBuddy CN.app",
        CodeBuddyIdeFlavor::Intl => "CodeBuddy.app",
    };
    let candidates = [
        PathBuf::from("/Applications").join(name),
        crate::platforms::workbuddy::paths::home_dir().join("Applications").join(name),
    ];
    candidates.into_iter().find(|p| p.exists())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn unix_app_path(flavor: CodeBuddyIdeFlavor) -> Option<PathBuf> {
    let names: &[&str] = match flavor {
        CodeBuddyIdeFlavor::Cn => &["codebuddy-cn", "codebuddycn", "buddycn"],
        CodeBuddyIdeFlavor::Intl => &["codebuddy"],
    };
    for name in names {
        let output = std::process::Command::new("which").arg(name).output().ok()?;
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
    }
    None
}

/// 解析指定档位 IDE 的可执行文件 / 应用路径。
pub fn app_path(flavor: CodeBuddyIdeFlavor) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        windows_app_path(flavor)
    }
    #[cfg(target_os = "macos")]
    {
        macos_app_path(flavor)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        unix_app_path(flavor)
    }
}

fn close(flavor: CodeBuddyIdeFlavor, timeout: Duration) -> Result<(), String> {
    let rows = flavor_processes(flavor);
    let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
    tool_process::close_pids(
        &pids,
        timeout,
        &format!("{} IDE", flavor.product_label()),
    )
}

fn launch(flavor: CodeBuddyIdeFlavor) -> Result<(), String> {
    let app = app_path(flavor).ok_or_else(|| {
        format!(
            "未找到 {} 程序。请先手动打开一次 {} 后重试。",
            flavor.product_label(),
            flavor.product_label()
        )
    })?;
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .args(["-a", &app.to_string_lossy()])
            .status()
            .map_err(|e| format!("启动 {} 失败：{e}", flavor.product_label()))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("启动 {} 失败（open 退出码 {:?}）", flavor.product_label(), status.code()))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        tool_process::spawn_detached(&app, &format!("{} IDE", flavor.product_label()))
    }
}

// ---------------------------------------------------------------------------
// 状态 / 检测 / 切换
// ---------------------------------------------------------------------------

fn flavor_status(flavor: CodeBuddyIdeFlavor) -> Value {
    let data_dir = flavor.data_dir();
    let db_path = flavor.state_db_path();
    let app = app_path(flavor);
    let installed = app.is_some();
    let db_exists = db_path.as_ref().map(|p| p.exists()).unwrap_or(false);
    let running = is_running(flavor);
    let logged_in =
        safe_storage::has_secret_row_for(flavor.target(), data_dir.as_deref()).unwrap_or(false);

    let mut active_account_id = active_account_id(flavor);
    let mut active_account_name: Option<String> = None;
    if let Some(uid) = active_account_id.clone() {
        match accounts::find_by_uid(&uid) {
            Some(acc) => active_account_name = Some(accounts::display_name_of(&acc)),
            None => active_account_id = None,
        }
    }

    json!({
        "variant": variant_key(flavor_variant(flavor)),
        "label": flavor_label_zh(flavor),
        "product": flavor.product_label(),
        "installed": installed,
        "running": running,
        "loggedIn": logged_in,
        "dataDir": data_dir.map(|p| p.to_string_lossy().to_string()),
        "dbPath": db_path.map(|p| p.to_string_lossy().to_string()),
        "dbExists": db_exists,
        "appPath": app.map(|p| p.to_string_lossy().to_string()),
        "activeAccountId": active_account_id,
        "activeAccountName": active_account_name,
    })
}

/// 两个档位（cn = 国内版 CodeBuddy CN，ai = 国际版 CodeBuddy）的状态。
pub fn status() -> Value {
    json!({
        "cn": flavor_status(CodeBuddyIdeFlavor::Cn),
        "ai": flavor_status(CodeBuddyIdeFlavor::Intl),
    })
}

fn describe_inject_error(err: String, flavor: CodeBuddyIdeFlavor) -> String {
    if err.contains("Safe Storage") || err.contains("Keychain") {
        format!(
            "注入登录状态失败：{err}\n\n请先手动打开 {} 并登录一次，确保系统凭据存储中存在「{} Safe Storage」条目后再试。",
            flavor.product_label(),
            flavor.product_label()
        )
    } else {
        err
    }
}

/// 切换 CodeBuddy IDE 账号：按账号档位选国内版 / 国际版客户端，关闭 → 注入 → 重启。
pub fn switch_account(uid: &str, restart: bool) -> Result<Value, String> {
    let acc = accounts::find_by_uid(uid)
        .ok_or_else(|| format!("账号库中没有该账号：{uid}"))?;
    let variant = accounts::variant_of_account(&acc);
    let flavor = flavor_from_variant(variant);
    let label = flavor.product_label();
    let token = plain_token_or_error(&acc, &format!("CodeBuddy IDE（{label}）"))?;
    if token.is_empty() {
        return Err("账号 access_token 为空".to_string());
    }

    let data_dir = flavor.data_dir().ok_or_else(|| "无法定位 CodeBuddy IDE 数据目录".to_string())?;
    if !data_dir.exists() {
        return Err(format!(
            "未找到 {label} 用户数据目录（{}）。请先手动打开 {label} 并登录一次。",
            data_dir.display()
        ));
    }

    // 运行中且未勾选自动重启：Electron 内存态会覆盖外部写入，直接拒绝，避免「看起来成功」。
    let running = is_running(flavor);
    if running && !restart {
        return Err(format!(
            "检测到 {label} 正在运行，请先完全退出，或勾选「关闭并重启」后再切换。"
        ));
    }
    let closed_by_us = if running && restart {
        close(flavor, Duration::from_secs(20))?;
        true
    } else {
        false
    };

    let session = build_session_json(&acc, variant);
    let db_path = safe_storage::inject_secret_for(flavor.target(), &session, Some(&data_dir))
        .map_err(|err| describe_inject_error(err, flavor))?;

    let mut restarted = false;
    let mut relaunch_error: Option<String> = None;
    if closed_by_us {
        match launch(flavor) {
            Ok(()) => restarted = true,
            Err(err) => relaunch_error = Some(err),
        }
    }

    // 写入成功后再记录当前账号，避免注入失败却留下错误的活动账号标记。
    set_active_account_id(flavor, uid)?;

    let name = accounts::display_name_of(&acc);
    let message = if restarted {
        format!("已切换 CodeBuddy IDE（{label}）到 {name} 并重启。")
    } else if let Some(err) = relaunch_error.as_deref() {
        format!("已写入 CodeBuddy IDE（{label}）凭据（{name}），但自动启动失败：{err}；请手动打开 {label} 生效。")
    } else if running && restart {
        format!("已写入 CodeBuddy IDE（{label}）凭据（{name}）；请手动重启 {label} 生效。")
    } else {
        format!("已写入 CodeBuddy IDE（{label}）凭据（{name}）；请打开 {label} 生效。")
    };

    Ok(json!({
        "ok": true,
        "account": name,
        "accountId": uid,
        "variant": variant.as_str(),
        "product": label,
        "dbPath": db_path.to_string_lossy(),
        "restarted": restarted,
        "closedByUs": closed_by_us,
        "message": message,
    }))
}

fn detect_flavor(flavor: CodeBuddyIdeFlavor) -> Value {
    let label = flavor.product_label();
    match safe_storage::read_secret_for(flavor.target(), None) {
        Ok(Some(secret)) => {
            let Some((uid, token)) = parse_token_from_secret(&secret) else {
                return json!({
                    "found": true,
                    "matched": false,
                    "message": format!("本机 {label} 登录信息解析失败"),
                });
            };
            if let Some(acc) = match_account_for_token(uid.as_deref(), &token) {
                let acc_uid = accounts::str_field_of(&acc, "uid").unwrap_or_default();
                if !acc_uid.is_empty() {
                    let _ = set_active_account_id(flavor, &acc_uid);
                }
                json!({
                    "found": true,
                    "matched": true,
                    "accountId": acc_uid,
                    "accountName": accounts::display_name_of(&acc),
                    "uid": uid,
                    "message": format!("本机 {label} 当前登录：{}", accounts::display_name_of(&acc)),
                })
            } else {
                json!({
                    "found": true,
                    "matched": false,
                    "uid": uid,
                    "message": format!("本机 {label} 已登录，但账号库中无匹配账号；可先在 WorkBuddy 中捕获该账号后再切换。"),
                })
            }
        }
        Ok(None) => json!({
            "found": false,
            "matched": false,
            "message": format!("本机 {label} 未找到登录 secret"),
        }),
        Err(err) => json!({
            "found": false,
            "matched": false,
            "message": format!("读取本机 {label} 登录信息失败：{err}"),
        }),
    }
}

/// 从本机 CodeBuddy IDE（国内版 / 国际版）读取当前登录 secret 并匹配账号库。
pub fn detect_current_accounts() -> Value {
    json!({
        "ok": true,
        "cn": detect_flavor(CodeBuddyIdeFlavor::Cn),
        "ai": detect_flavor(CodeBuddyIdeFlavor::Intl),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_json_uses_variant_payload_id_and_uid_plus_token() {
        let acc = json!({
            "uid": "u-42",
            "nickname": "测试",
            "access_token": "tok-abc",
            "refresh_token": "rt-1",
            "domain": "www.workbuddy.cn",
            "expiresAt": 1234567890_i64,
        });
        let cn: Value = serde_json::from_str(&build_session_json(&acc, Variant::Cn)).unwrap();
        assert_eq!(cn["id"], "Tencent-Cloud.genie-ide-cn");
        assert_eq!(cn["accessToken"], "u-42+tok-abc");
        assert_eq!(cn["token"], "tok-abc");
        assert_eq!(cn["auth"]["accessToken"], "tok-abc");
        assert_eq!(cn["domain"], "www.codebuddy.cn");
        assert_eq!(cn["account"]["uid"], "u-42");

        let ai_acc = json!({
            "uid": "u-43",
            "nickname": "intl",
            "access_token": "tok-xyz",
            "domain": "www.workbuddy.ai",
        });
        let intl: Value = serde_json::from_str(&build_session_json(&ai_acc, Variant::Ai)).unwrap();
        assert_eq!(intl["id"], "Tencent-Cloud.genie-ide");
        assert_eq!(intl["domain"], "www.codebuddy.ai");
        assert_eq!(intl["accessToken"], "u-43+tok-xyz");
    }

    #[test]
    fn parse_token_from_uid_plus_form_and_json() {
        let (uid, token) = parse_token_from_secret("uid-1+ACCESS").unwrap();
        assert_eq!(uid.as_deref(), Some("uid-1"));
        assert_eq!(token, "ACCESS");

        let secret = r#"{"token":"T1","accessToken":"u9+T1","account":{"uid":"u9"}}"#;
        let (uid, token) = parse_token_from_secret(secret).unwrap();
        assert_eq!(uid.as_deref(), Some("u9"));
        assert_eq!(token, "T1");
    }

    #[test]
    fn domain_normalizes_workbuddy_product_domains() {
        assert_eq!(codebuddy_domain_for("www.workbuddy.cn", Variant::Cn), "www.codebuddy.cn");
        assert_eq!(codebuddy_domain_for("WWW.WORKBUDDY.AI", Variant::Ai), "www.codebuddy.ai");
        assert_eq!(codebuddy_domain_for("corp.example.com", Variant::Cn), "corp.example.com");
        assert_eq!(codebuddy_domain_for("", Variant::Ai), "www.codebuddy.ai");
    }

    #[test]
    fn exe_matching_distinguishes_cn_and_intl() {
        assert!(exe_matches_flavor(
            r"C:\Users\x\AppData\Local\Programs\CodeBuddy CN\CodeBuddy CN.exe",
            CodeBuddyIdeFlavor::Cn
        ));
        assert!(exe_matches_flavor(
            r"C:\Users\x\AppData\Local\Programs\CodeBuddy CN\CodeBuddy.exe",
            CodeBuddyIdeFlavor::Cn
        ));
        assert!(!exe_matches_flavor(
            r"C:\Users\x\AppData\Local\Programs\CodeBuddy\CodeBuddy.exe",
            CodeBuddyIdeFlavor::Cn
        ));
        assert!(exe_matches_flavor(
            r"C:\Users\x\AppData\Local\Programs\CodeBuddy\CodeBuddy.exe",
            CodeBuddyIdeFlavor::Intl
        ));
        assert!(!exe_matches_flavor(
            r"C:\Users\x\AppData\Local\Programs\CodeBuddy CN\CodeBuddy CN.exe",
            CodeBuddyIdeFlavor::Intl
        ));
    }

    #[test]
    fn plain_token_rejects_encrypted_envelope() {
        let acc = json!({"uid": "u", "access_token": {"$wbEncrypted": "x", "envelope": "y"}});
        let err = plain_token_or_error(&acc, "CodeBuddy CLI").unwrap_err();
        assert!(err.contains("加密信封"));
    }
}
