//! VS Code 内 CodeBuddy 扩展（`tencent-cloud.coding-copilot`）账号切换。
//!
//! 复用 Nexum 账号库中的明文 token，写入 VS Code 用户数据目录
//! （`%APPDATA%\Code` / `~/Library/Application Support/Code` / `$XDG_CONFIG_HOME/Code`）
//! 下 `User/globalStorage/state.vscdb` 的 Safe Storage secret。
//!
//! 写入前 VS Code 必须完全退出：`restart = true` 时执行
//! 「优雅退出 → 等待进程退出 → 注入 → 重新打开」，超时只报错、**绝不强杀**。
//! 扩展从未登录（`state.vscdb` 无会话 secret 行）时按新会话载荷写入，不要求先登录一次。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::platforms::workbuddy::accounts;
use crate::platforms::workbuddy::accounts::auth_file;
use crate::platforms::codebuddy::accounts::ide::{
    codebuddy_domain_for, match_account_for_token, parse_token_from_secret, plain_token_or_error,
};
use crate::fsutil;
#[cfg(target_os = "macos")]
use crate::platforms::workbuddy::paths;
use crate::infrastructure::secure_storage::{
    has_secret_row_for, inject_secret_for, read_secret_for, state_db_path_for,
    VscodeSafeStorageTarget,
};
use crate::infrastructure::system::tool_process;

const STATE_FILE: &str = "vscode_ext.json";
/// VS Code 扩展的 marketplace id（= secret key 中的 `extensionId`）。
const EXTENSION_ID: &str = "tencent-cloud.coding-copilot";
/// 扩展写入 globalState 的 id 前缀（= 载荷顶层 `id`）。
const PAYLOAD_ID: &str = "Tencent-Cloud.coding-copilot";
/// 等待 VS Code 退出的上限（秒）：超时只报错，不强杀。
const VSCODE_CLOSE_TIMEOUT_SECS: u64 = 60;
const RUNNING_MANUAL_HINT: &str =
    "检测到 VS Code 正在运行，请先完全退出后再切换，否则写入会被 VS Code 覆盖。";

/// VS Code CodeBuddy 扩展目标描述符。
const VSCODE_TARGET: VscodeSafeStorageTarget = VscodeSafeStorageTarget {
    data_dir_resolver: vscode_data_dir,
    display_name: "VS Code",
    secret_item_prefix_extension_id: EXTENSION_ID,
    secret_key: "Tencent-Cloud.coding-copilot.new.accessToken",
    macos_keychain_service: "Code Safe Storage",
    linux_secret_tool_app_names: &["Code", "code"],
};

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 解析 VS Code 官方版用户数据目录。
fn vscode_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        Some(paths::home_dir().join("Library/Application Support/Code"))
    }
    #[cfg(target_os = "windows")]
    {
        dirs::data_dir().map(|d| d.join("Code"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        dirs::config_dir().map(|d| d.join("Code"))
    }
}

/// VS Code state.vscdb 路径（只读探测，不创建文件）。
pub fn vscode_ext_state_db_path() -> Option<PathBuf> {
    state_db_path_for(&VSCODE_TARGET)
}

fn state_path() -> PathBuf {
    accounts::store_dir().join(STATE_FILE)
}

fn load_state() -> Value {
    std::fs::read_to_string(state_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object)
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

fn set_active_account_id(account_id: &str) -> Result<(), String> {
    let mut state = load_state();
    if !state.is_object() {
        state = json!({});
    }
    if let Some(obj) = state.as_object_mut() {
        obj.insert("activeAccountId".to_string(), json!(account_id));
        obj.insert("updatedAt".to_string(), json!(now_ms()));
    }
    save_state(&state)
}

fn active_account_id_from_state() -> Option<String> {
    load_state()
        .get("activeAccountId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 把底层解密错误翻译成更明确的用户文案（尤其非 `v10` 前缀的场景）。
fn describe_secret_error(err: String) -> String {
    if err.contains("Unexpected ciphertext prefix")
        || err.contains("Unsupported Linux ciphertext prefix")
    {
        format!(
            "{err}\n\n检测到 VS Code 使用了当前版本不支持的 Safe Storage 加密前缀（可能是 Chromium 127+ 的 v20 app-bound 加密）。目前仅支持 v10，请反馈该问题。"
        )
    } else {
        err
    }
}

/// 注入失败的文案映射：钥匙串 / Safe Storage 缺失时补一条可操作提示。
fn describe_inject_error(err: String) -> String {
    if err.contains("Safe Storage") || err.contains("Keychain") {
        format!(
            "注入登录状态失败：{err}\n\n请先手动打开 VS Code 并登录一次 CodeBuddy 插件，确保系统凭据存储中存在「Code Safe Storage」条目后再试。"
        )
    } else {
        err
    }
}

// ---------------------------------------------------------------------------
// 会话 JSON 构造（merge 策略）
// ---------------------------------------------------------------------------

/// 账号条目的匹配键：优先 `uid`，缺失时回退 `id`（均取非空字符串）。
fn account_entry_key(entry: &Value) -> Option<&str> {
    entry
        .get("uid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            entry
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
}

/// 构造写入 VS Code 扩展 secret 的会话 JSON（merge 策略）。
///
/// 先以既有明文为底（保留 `accounts[]` / `auth` 等扩展私有字段），仅覆盖账号身份相关的
/// 顶层键与 `auth` 内的凭据键；读不到既有 secret（未登录）时退化为新建完整载荷。
pub fn build_ext_session_json(acc: &Value, existing: Option<&str>) -> String {
    let uid = accounts::str_field_of(acc, "uid").unwrap_or_default();
    let variant = accounts::variant_of_account(acc);
    let domain = codebuddy_domain_for(
        accounts::str_field_of(acc, "domain")
            .unwrap_or_default()
            .as_str(),
        variant,
    );
    let refresh_token = accounts::str_field_of(acc, "refresh_token").unwrap_or_default();
    let access_token = accounts::plain_access_token(acc).unwrap_or_default();
    let token_type =
        accounts::str_field_of(acc, "token_type").unwrap_or_else(|| "Bearer".to_string());
    let expires_at = acc.get("expiresAt").and_then(|v| v.as_i64()).unwrap_or(0);
    let refresh_expires_at = acc.get("refreshExpiresAt").and_then(|v| v.as_i64());

    let mut root: serde_json::Map<String, Value> = existing
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    // 目标账号条目：显式 lastLogin=true，供顶层 account 与 accounts[] upsert 复用。
    let mut account_obj = auth_file::build_account_obj(acc);
    if let Some(map) = account_obj.as_object_mut() {
        map.insert("lastLogin".to_string(), json!(true));
    }

    // auth 同样走 merge：保留扩展私有键（scope / sessionState / notBeforePolicy 等）。
    let mut auth: serde_json::Map<String, Value> = root
        .get("auth")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    auth.insert("accessToken".to_string(), json!(access_token));
    auth.insert("refreshToken".to_string(), json!(refresh_token));
    auth.insert("tokenType".to_string(), json!(token_type));
    auth.insert("domain".to_string(), json!(domain));
    auth.insert("expiresAt".to_string(), json!(expires_at));
    auth.insert("expiresIn".to_string(), json!(expires_at));
    auth.insert("refreshExpiresIn".to_string(), json!(0));
    match refresh_expires_at {
        Some(value) => {
            auth.insert("refreshExpiresAt".to_string(), json!(value));
        }
        None if !auth.contains_key("refreshExpiresAt") => {
            auth.insert("refreshExpiresAt".to_string(), json!(0));
        }
        None => {}
    }
    auth.insert("lastRefreshTime".to_string(), json!(now_ms()));

    root.insert("id".to_string(), json!(PAYLOAD_ID));
    root.insert("token".to_string(), json!(access_token));
    root.insert("refreshToken".to_string(), json!(refresh_token));
    root.insert("expiresAt".to_string(), json!(expires_at));
    root.insert("domain".to_string(), json!(domain));
    root.insert(
        "accessToken".to_string(),
        json!(format!("{uid}+{access_token}")),
    );
    root.insert("converted".to_string(), json!(true));
    root.insert("account".to_string(), account_obj.clone());
    root.insert("auth".to_string(), Value::Object(auth));

    // accounts[] upsert：保留其他账号条目，当前账号标记 lastLogin=true。
    let target_key = account_entry_key(&account_obj).map(str::to_string);
    let has_accounts_array = root.get("accounts").map(Value::is_array).unwrap_or(false);
    if has_accounts_array {
        if let Some(entries) = root.get_mut("accounts").and_then(Value::as_array_mut) {
            for entry in entries.iter_mut() {
                if let Some(map) = entry.as_object_mut() {
                    map.insert("lastLogin".to_string(), json!(false));
                }
            }
            let matched = target_key.as_deref().and_then(|key| {
                entries
                    .iter()
                    .position(|entry| account_entry_key(entry) == Some(key))
            });
            match matched {
                Some(index) => entries[index] = account_obj,
                None => entries.push(account_obj),
            }
        }
    } else {
        root.insert("accounts".to_string(), json!([account_obj]));
    }

    Value::Object(root).to_string()
}

// ---------------------------------------------------------------------------
// 进程探测 / 关闭 / 启动
// ---------------------------------------------------------------------------

/// 精确映像名：`Code`（忽略 .exe / 路径 / 大小写），排除 Insiders / CodeBuddy 等。
#[cfg_attr(not(windows), allow(dead_code))]
fn is_code_image_name(name: &str) -> bool {
    tool_process::image_stem(name).eq_ignore_ascii_case("Code")
}

#[cfg_attr(not(windows), allow(dead_code))]
fn keep_code_row(row: &tool_process::ProcRow) -> bool {
    let file_name = row
        .exe
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if tool_process::is_self_or_helper(&row.name) || tool_process::is_self_or_helper(file_name) {
        return false;
    }
    is_code_image_name(&row.name) || is_code_image_name(file_name)
}

/// Linux 命令行是否属于 VS Code 主进程（排除 Insiders / VSCodium / Cursor 等变体）。
#[allow(dead_code)]
fn linux_cmdline_is_code(cmdline: &str) -> bool {
    let lower = cmdline.to_ascii_lowercase();
    if lower.contains("nexum") || lower.contains("wb-switch") || lower.contains("workbuddy-switch")
    {
        return false;
    }
    if lower.contains("crashpad") || lower.contains("--type=") {
        return false;
    }
    if lower.contains("code-insiders")
        || lower.contains("vscodium")
        || lower.contains("codium")
        || lower.contains("cursor")
        || lower.contains("windsurf")
        || lower.contains("codebuddy")
    {
        return false;
    }
    lower.contains("/code/code")
        || lower.contains("/bin/code")
        || lower.contains("visual studio code")
}

#[allow(dead_code)]
fn macos_bundle_from_cmdline(cmdline: &str) -> Option<PathBuf> {
    let marker = "Visual Studio Code.app";
    let pos = cmdline.find(marker)?;
    let end = pos + marker.len();
    let before = &cmdline[..pos];
    let start = before
        .rfind(" /")
        .map(|i| i + 1)
        .or_else(|| before.starts_with('/').then_some(0))
        .unwrap_or(0);
    let raw = cmdline[start..end].trim_matches('"');
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

/// 关闭前采集的 VS Code 运行实例快照（必须在关闭前采集，退出后进程表里没有启动路径）。
#[derive(Debug)]
struct RunningInstance {
    pids: Vec<u32>,
    main_exe: Option<PathBuf>,
    macos_bundle: Option<PathBuf>,
}

impl RunningInstance {
    fn running(&self) -> bool {
        !self.pids.is_empty()
    }

    fn launch_target(&self) -> Option<&Path> {
        self.macos_bundle.as_deref().or(self.main_exe.as_deref())
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn windows_fallback_code_exe() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            candidates.push(PathBuf::from(&local).join(r"Programs\Microsoft VS Code\Code.exe"));
        }
        for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = std::env::var_os(variable) {
                candidates.push(PathBuf::from(root).join(r"Microsoft VS Code\Code.exe"));
            }
        }
        candidates.into_iter().find(|p| p.is_file())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn running_instance() -> RunningInstance {
    let rows = tool_process::list_processes();
    let mut pids = Vec::new();
    #[allow(unused_mut)]
    let mut main_exe: Option<PathBuf> = None;
    #[allow(unused_mut)]
    let mut macos_bundle: Option<PathBuf> = None;

    for row in rows.iter() {
        if row.pid == std::process::id() {
            continue;
        }
        let matched = {
            #[cfg(target_os = "windows")]
            {
                keep_code_row(row)
            }
            #[cfg(target_os = "macos")]
            {
                row.cmdline.contains("Visual Studio Code.app/Contents/MacOS")
            }
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            {
                linux_cmdline_is_code(&row.cmdline)
                    || row
                        .name
                        .eq_ignore_ascii_case("code")
            }
        };
        if !matched {
            continue;
        }
        pids.push(row.pid);
        if main_exe.is_none() {
            main_exe = row.exe.clone();
        }
        #[cfg(target_os = "macos")]
        if macos_bundle.is_none() {
            macos_bundle = macos_bundle_from_cmdline(&row.cmdline);
        }
    }

    #[cfg(windows)]
    if main_exe.is_none() && !pids.is_empty() {
        main_exe = windows_fallback_code_exe();
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    if main_exe.is_none() && !pids.is_empty() {
        main_exe = Some(PathBuf::from("code"));
    }

    RunningInstance {
        pids,
        main_exe,
        macos_bundle,
    }
}

/// VS Code 是否在运行。
pub fn is_vscode_running() -> bool {
    running_instance().running()
}

fn close_timeout_error(alive: &[u32]) -> String {
    let pids: Vec<String> = alive.iter().map(|pid| pid.to_string()).collect();
    format!(
        "等待 VS Code 退出超时（仍有进程运行: {}）。请在 VS Code 中处理保存提示；若你在等待期间重新打开过 VS Code，请退出后重试。",
        pids.join(", ")
    )
}

/// 优雅关闭 VS Code 并等待进程消失；超时返回可读错误，**绝不强杀**。
fn close_vscode(pids: &[u32], timeout_secs: u64) -> Result<(), String> {
    if pids.is_empty() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        // 走原生退出流程：保存提示 / 热退出保护由 VS Code 自己负责。
        let _ = std::process::Command::new("osascript")
            .args(["-e", r#"quit app id "com.microsoft.VSCode""#])
            .output();
    }
    #[cfg(not(target_os = "macos"))]
    {
        for pid in pids {
            tool_process::kill_pid(*pid, false);
        }
    }
    let alive = tool_process::wait_pids_gone(pids, Duration::from_secs(timeout_secs.max(1)));
    if alive.is_empty() {
        Ok(())
    } else {
        Err(close_timeout_error(&alive))
    }
}

/// 重新打开 VS Code：只用关闭前记录的路径，不依赖 `code` CLI / PATH。
fn launch_vscode(inst: &RunningInstance) -> Result<(), String> {
    let Some(target) = inst.launch_target() else {
        return Err("未能记录 VS Code 可执行文件路径，请手动打开 VS Code".to_string());
    };
    #[cfg(target_os = "macos")]
    {
        if target.is_dir() || target.extension().map(|e| e == "app").unwrap_or(false) {
            let app = target.to_string_lossy().into_owned();
            let out = std::process::Command::new("open")
                .arg(&app)
                .output()
                .map_err(|e| format!("重新打开 VS Code 失败: {e}（路径: {app}）"))?;
            if out.status.success() {
                return Ok(());
            }
            let reason = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!(
                "重新打开 VS Code 失败: {}（路径: {app}）",
                if reason.is_empty() {
                    format!("open 退出码 {}", out.status.code().unwrap_or(-1))
                } else {
                    reason
                }
            ));
        }
    }
    tool_process::spawn_detached(target, "VS Code")
}

/// 关闭前采集的实例快照（不透明句柄），交给调用方持有，供关闭后的重开复用。
#[derive(Debug)]
pub struct ClosedEditor(RunningInstance);

/// 关闭决策 + 执行：未运行 → `Ok(None)`；运行中且 `restart=false` → `Err`；
/// 运行中且 `restart=true` → 优雅退出后返回关闭前快照。
pub fn close_vscode_for_switch(restart: bool) -> Result<Option<ClosedEditor>, String> {
    close_vscode_for_switch_with(running_instance(), restart)
}

fn close_vscode_for_switch_with(
    inst: RunningInstance,
    restart: bool,
) -> Result<Option<ClosedEditor>, String> {
    if !inst.running() {
        return Ok(None);
    }
    if !restart {
        return Err(RUNNING_MANUAL_HINT.to_string());
    }
    close_vscode(&inst.pids, VSCODE_CLOSE_TIMEOUT_SECS)?;
    Ok(Some(ClosedEditor(inst)))
}

/// best-effort 重新打开本次由我们关闭的编辑器。
pub fn relaunch_closed_editor(closed: &ClosedEditor) -> Result<(), String> {
    launch_vscode(&closed.0)
}

fn switch_message(name: &str, restarted: bool, relaunch_error: Option<&str>) -> String {
    match (restarted, relaunch_error) {
        (true, _) => {
            format!("已写入 VS Code CodeBuddy 插件凭据（{name}），VS Code 已重新打开。")
        }
        (false, Some(err)) => format!(
            "已写入 VS Code CodeBuddy 插件凭据（{name}），但自动重新打开 VS Code 失败：{err}；请手动打开 VS Code 生效。"
        ),
        (false, None) => {
            format!("已写入 VS Code CodeBuddy 插件凭据（{name}）；请打开 VS Code 生效。")
        }
    }
}

// ---------------------------------------------------------------------------
// 状态 / 切换 / 检测
// ---------------------------------------------------------------------------

/// 状态：是否安装（数据目录存在）、扩展是否安装、是否运行、是否登录（只读）、当前账号。
pub fn status() -> Value {
    let data_dir = vscode_data_dir();
    let db_path = vscode_ext_state_db_path();
    let installed = data_dir.as_ref().map(|p| p.exists()).unwrap_or(false);
    let extension_installed = data_dir
        .as_ref()
        .map(|d| d.join("User").join("globalStorage").join(EXTENSION_ID).exists())
        .unwrap_or(false);
    let db_exists = db_path.as_ref().map(|p| p.exists()).unwrap_or(false);
    let running = is_vscode_running();
    // 登录态 = state.vscdb 里是否存在会话 secret 行：只查 key、不解密。
    let logged_in = has_secret_row_for(&VSCODE_TARGET, data_dir.as_deref()).unwrap_or(false);

    let mut active_account_id = active_account_id_from_state();
    let mut active_account_name: Option<String> = None;
    if let Some(id) = active_account_id.clone() {
        if let Some(acc) = accounts::find_by_uid(&id) {
            active_account_name = Some(accounts::display_name_of(&acc));
        } else {
            active_account_id = None;
        }
    }

    json!({
        "installed": installed,
        "extensionInstalled": extension_installed,
        "running": running,
        "loggedIn": logged_in,
        "dataDir": data_dir.map(|p| p.to_string_lossy().to_string()),
        "dbPath": db_path.map(|p| p.to_string_lossy().to_string()),
        "dbExists": db_exists,
        "activeAccountId": active_account_id,
        "activeAccountName": active_account_name,
        "detectedFrom": "state",
        "statePath": state_path().to_string_lossy(),
    })
}

/// 切换前置校验（账号 / 明文 token / 数据目录 / state.vscdb）。
pub(crate) fn validate_switch_target(uid: &str) -> Result<(Value, PathBuf), String> {
    let acc = accounts::find_by_uid(uid).ok_or_else(|| format!("账号不存在: {uid}"))?;
    let token = plain_token_or_error(&acc, "VS Code CodeBuddy 插件")?;
    if token.trim().is_empty() {
        return Err("账号 access_token 为空".to_string());
    }

    let data_dir = vscode_data_dir().ok_or_else(|| "无法定位 VS Code 数据目录".to_string())?;
    if !data_dir.exists() {
        return Err(format!(
            "未找到 VS Code 用户数据目录（{}）。请先手动打开 VS Code 并安装 CodeBuddy 插件后重试。",
            data_dir.display()
        ));
    }

    let db_path =
        vscode_ext_state_db_path().ok_or_else(|| "无法定位 VS Code 数据目录".to_string())?;
    if !db_path.exists() {
        return Err(format!(
            "未找到 VS Code 状态数据库（{}）。请先手动打开一次 VS Code（无需先登录插件）后重试。",
            db_path.display()
        ));
    }

    Ok((acc, data_dir))
}

/// 编辑器已按需关闭后的切换主体：读既有会话 → 注入 → 记录当前账号 → 重开。
pub fn switch_account_after_close(
    uid: &str,
    closed: Option<ClosedEditor>,
) -> Result<Value, String> {
    match switch_account_after_close_inner(uid, closed.as_ref()) {
        Ok(value) => Ok(value),
        Err(error) => Err(relaunch_closed_on_error(
            closed.as_ref(),
            relaunch_closed_editor,
            error,
        )),
    }
}

fn relaunch_closed_on_error(
    closed: Option<&ClosedEditor>,
    relaunch: impl FnOnce(&ClosedEditor) -> Result<(), String>,
    error: String,
) -> String {
    match closed {
        None => error,
        Some(closed) => match relaunch(closed) {
            Ok(()) => error,
            Err(launch_error) => format!("{error}\n\n{launch_error}"),
        },
    }
}

fn switch_account_after_close_inner(
    uid: &str,
    closed: Option<&ClosedEditor>,
) -> Result<Value, String> {
    let (acc, data_dir) = validate_switch_target(uid)?;

    let existing_secret =
        read_secret_for(&VSCODE_TARGET, Some(&data_dir)).map_err(describe_secret_error)?;
    let existing_session = existing_secret.is_some();
    let session = build_ext_session_json(&acc, existing_secret.as_deref());

    let db_path =
        inject_secret_for(&VSCODE_TARGET, &session, Some(&data_dir)).map_err(describe_inject_error)?;

    set_active_account_id(uid)?;

    let mut restarted = false;
    let mut relaunch_error: Option<String> = None;
    if let Some(closed) = closed {
        match relaunch_closed_editor(closed) {
            Ok(()) => restarted = true,
            Err(err) => relaunch_error = Some(err),
        }
    }

    let closed_by_us = closed.is_some();
    let name = accounts::display_name_of(&acc);
    let message = switch_message(&name, restarted, relaunch_error.as_deref());

    Ok(json!({
        "ok": true,
        "account": name,
        "accountId": uid,
        "dbPath": db_path.to_string_lossy(),
        "restarted": restarted,
        "closedByUs": closed_by_us,
        "existingSession": existing_session,
        "message": message,
    }))
}

/// 切换 VS Code CodeBuddy 扩展账号：先校验（不关编辑器）→ 关闭决策 → 注入并重开。
pub fn switch_account(uid: &str, restart: bool) -> Result<Value, String> {
    validate_switch_target(uid)?;
    let closed = close_vscode_for_switch(restart)?;
    switch_account_after_close(uid, closed)
}

/// 从本机 VS Code 扩展读取当前 token；能匹配账号库则返回匹配信息。
pub fn detect_current_account() -> Result<Value, String> {
    let secret = read_secret_for(&VSCODE_TARGET, None).map_err(describe_secret_error)?;
    let Some(secret) = secret else {
        return Ok(json!({
            "ok": true,
            "found": false,
            "matched": false,
            "message": "本机 VS Code 未找到 CodeBuddy 插件登录 secret",
        }));
    };
    let Some((uid, token)) = parse_token_from_secret(&secret) else {
        return Err("本地 VS Code CodeBuddy 插件登录信息解析失败".to_string());
    };
    if let Some(acc) = match_account_for_token(uid.as_deref(), &token) {
        let id = accounts::str_field_of(&acc, "uid").unwrap_or_default();
        if !id.is_empty() {
            let _ = set_active_account_id(&id);
        }
        return Ok(json!({
            "ok": true,
            "found": true,
            "matched": true,
            "accountId": id,
            "accountName": accounts::display_name_of(&acc),
            "uid": uid,
            "message": format!("本机 VS Code 当前登录：{}", accounts::display_name_of(&acc)),
        }));
    }
    Ok(json!({
        "ok": true,
        "found": true,
        "matched": false,
        "uid": uid,
        "message": "本机 VS Code 已登录 CodeBuddy 插件，但账号库中无匹配账号；可先用「从本机导入」或扫码登录同步账号后再切换。",
    }))
}

/// 当前登录 VS Code CodeBuddy 扩展的账号 uid。
#[allow(dead_code)]
pub fn active_ext_uid() -> Option<String> {
    if let Ok(Some(secret)) = read_secret_for(&VSCODE_TARGET, None) {
        if let Some((Some(uid), _token)) = parse_token_from_secret(&secret) {
            let uid = uid.trim().to_string();
            if !uid.is_empty() {
                return Some(uid);
            }
        }
    }
    active_account_id_from_state()
        .and_then(|id| accounts::find_by_uid(&id))
        .and_then(|acc| accounts::str_field_of(&acc, "uid"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ext_session_json_uses_uid_plus_token_and_vscode_id() {
        let acc = json!({
            "uid": "u-42",
            "nickname": "测试",
            "access_token": "tok-abc",
            "refresh_token": "rt-1",
            "domain": "www.codebuddy.cn",
            "expiresAt": 1234567890_i64,
        });
        let v: Value = serde_json::from_str(&build_ext_session_json(&acc, None)).unwrap();
        assert_eq!(v["id"], "Tencent-Cloud.coding-copilot");
        assert_eq!(v["accessToken"], "u-42+tok-abc");
        assert_eq!(v["token"], "tok-abc");
        assert_eq!(v["auth"]["accessToken"], "tok-abc");
        assert_eq!(v["account"]["uid"], "u-42");
        assert_eq!(v["converted"], true);
        assert_eq!(v["accounts"].as_array().map(|a| a.len()), Some(1));
    }

    #[test]
    fn ext_session_json_normalizes_workbuddy_domain() {
        let acc = json!({
            "uid": "u-9",
            "nickname": "张佳",
            "access_token": "tok-9",
            "domain": "www.workbuddy.cn",
        });
        let v: Value = serde_json::from_str(&build_ext_session_json(&acc, None)).unwrap();
        assert_eq!(v["domain"], "www.codebuddy.cn");
        assert_eq!(v["auth"]["domain"], "www.codebuddy.cn");

        let corp = json!({
            "uid": "u-c",
            "access_token": "tok-c",
            "domain": "corp.example.com",
        });
        let vc: Value = serde_json::from_str(&build_ext_session_json(&corp, None)).unwrap();
        assert_eq!(vc["domain"], "corp.example.com");
    }

    #[test]
    fn ext_session_json_merge_upserts_accounts_and_preserves_fields() {
        let acc = json!({
            "uid": "u-99",
            "nickname": "新账号",
            "access_token": "tok-new",
            "refresh_token": "rt-new",
            "domain": "www.codebuddy.cn",
            "expiresAt": 42_i64,
            "refreshExpiresAt": 1_700_000_000_000_i64,
        });
        let existing = r#"{"accounts":[{"uid":"old","lastLogin":true}],"id":"Tencent-Cloud.coding-copilot","craftSettings":{"x":1},"converted":true,"auth":{"accessToken":"tok-old","scope":"all","sessionState":"logged_in","notBeforePolicy":0,"refreshExpiresAt":111,"expiresIn":5184000}}"#;
        let v: Value =
            serde_json::from_str(&build_ext_session_json(&acc, Some(existing))).unwrap();
        assert_eq!(v["accessToken"], "u-99+tok-new");
        assert_eq!(v["account"]["uid"], "u-99");
        assert_eq!(v["account"]["lastLogin"], true);
        assert_eq!(v["accounts"][0]["uid"], "old");
        assert_eq!(v["accounts"][0]["lastLogin"], false);
        assert_eq!(v["accounts"][1]["uid"], "u-99");
        assert_eq!(v["accounts"][1]["lastLogin"], true);
        assert_eq!(v["accounts"].as_array().map(|a| a.len()), Some(2));
        assert_eq!(v["craftSettings"]["x"], 1);
        assert_eq!(v["auth"]["scope"], "all");
        assert_eq!(v["auth"]["sessionState"], "logged_in");
        assert_eq!(v["auth"]["notBeforePolicy"], 0);
        assert_eq!(v["auth"]["accessToken"], "tok-new");
        assert_eq!(v["auth"]["refreshToken"], "rt-new");
        assert_eq!(v["auth"]["tokenType"], "Bearer");
        assert_eq!(v["auth"]["domain"], "www.codebuddy.cn");
        assert_eq!(v["auth"]["expiresAt"], 42);
        assert_eq!(v["auth"]["refreshExpiresAt"], 1_700_000_000_000_i64);
        assert_eq!(v["auth"]["expiresIn"], 42);
        assert_eq!(v["auth"]["refreshExpiresIn"], 0);
    }

    #[test]
    fn ext_session_json_keeps_existing_auth_refresh_expires_at() {
        let acc = json!({
            "uid": "u-7",
            "nickname": "无 refreshExpiresAt",
            "access_token": "tok-7",
            "domain": "www.codebuddy.cn",
            "expiresAt": 7_i64,
        });
        let existing = r#"{"auth":{"refreshExpiresAt":777,"scope":"all"}}"#;
        let v: Value =
            serde_json::from_str(&build_ext_session_json(&acc, Some(existing))).unwrap();
        assert_eq!(v["auth"]["refreshExpiresAt"], 777);
        assert_eq!(v["auth"]["scope"], "all");
    }

    #[test]
    fn close_decision_matches_contract() {
        // 未运行 → Ok(None)，不主动拉起
        let idle = RunningInstance {
            pids: Vec::new(),
            main_exe: None,
            macos_bundle: None,
        };
        assert!(close_vscode_for_switch_with(idle, false).unwrap().is_none());

        // 运行中且未允许重启 → 报错且不触碰进程
        let running = RunningInstance {
            pids: vec![999_999],
            main_exe: None,
            macos_bundle: None,
        };
        let err = close_vscode_for_switch_with(running, false).unwrap_err();
        assert!(err.contains("正在运行"));
    }

    #[test]
    fn code_image_name_excludes_variants() {
        assert!(is_code_image_name(r"C:\Apps\Code.exe"));
        assert!(is_code_image_name("Code"));
        assert!(!is_code_image_name("Code - Insiders"));
        assert!(!is_code_image_name("CodeBuddy CN"));
        assert!(!is_code_image_name("CodeBuddy"));
    }

    #[test]
    fn linux_cmdline_detection_excludes_variants_and_helpers() {
        assert!(linux_cmdline_is_code("/usr/share/code/code --unity-launch"));
        assert!(!linux_cmdline_is_code(
            "/usr/share/code/code --type=renderer --enable-sandbox"
        ));
        assert!(!linux_cmdline_is_code(
            "/usr/share/code-insiders/code-insiders"
        ));
        assert!(!linux_cmdline_is_code("/opt/codebuddy/codebuddy"));
    }
}
