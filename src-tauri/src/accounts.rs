//! 本工具账号库（`~/.nexum/accounts.json`）。
//!
//! **格式为同构 JSON 数组**，每元素一个账号对象，可直接导出/导入备份。
//!
//! ⚠️ 因为要支持「一键切换登录」，账号记录里会保存**完整凭据**（`access_token` /
//! `refresh_token` / `auth_raw` / `workbuddy_auth` 快照）。这些是**本机敏感数据**：
//! - 只存放在用户本机 `~/.nexum/accounts.json`，**不上传、不联网**；
//! - 请勿把该文件或导出的账号文件提交到公开仓库 / 发给他人（等同交出登录态）；
//! - 导出的账号文件同样含凭据，请妥善保管。
//!
//! 本工具用到的关键字段：`uid`（迁移目标 / 切换目标）、`variant`、以及切换所需的凭据字段。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::auth_file;
use crate::fsutil;
use crate::paths::{self, Variant};

pub fn store_dir() -> PathBuf {
    paths::home_dir().join(".nexum")
}

pub fn accounts_file() -> PathBuf {
    store_dir().join("accounts.json")
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn load_vec() -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(accounts_file()) else {
        return Vec::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(items)) => items,
        _ => Vec::new(),
    }
}

fn save_vec(list: &[Value]) -> Result<(), String> {
    let dir = store_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("账号库目录创建失败：{e}"))?;
    let content = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    fsutil::durable_write_str(&accounts_file(), &content).map_err(|e| format!("账号库保存失败：{e}"))
}

fn uid_of(acc: &Value) -> Option<String> {
    acc.get("uid")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn str_field(acc: &Value, key: &str) -> Option<String> {
    acc.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 是否含有可用于切换的凭据（明文或加密信封）。
fn has_token(acc: &Value) -> bool {
    acc.get("access_token")
        .map(|v| match v {
            Value::String(s) => !s.trim().is_empty(),
            Value::Object(_) => true,
            _ => false,
        })
        .unwrap_or(false)
}

/// 档位：`variant` 字段优先，其次 `domain` 后缀（`.workbuddy.ai` → 国际版）。
fn variant_of(acc: &Value) -> Variant {
    if let Some(raw) = str_field(acc, "variant") {
        return Variant::from_str(&raw);
    }
    let domain = str_field(acc, "domain").unwrap_or_default();
    if domain.to_ascii_lowercase().ends_with(".workbuddy.ai")
        || domain.to_ascii_lowercase().contains("workbuddy.ai")
    {
        Variant::Ai
    } else {
        Variant::Cn
    }
}

/// 展示名：优先 displayName → email → nickname → uid。
/// 昵称缺失时用「未命名账号 + uid 前 8 位」，避免直接暴露整串 uid。
fn display_name(acc: &Value) -> String {
    let field = str_field(acc, "displayField");
    let by_field = match field.as_deref() {
        Some("note") => str_field(acc, "note"),
        Some("phone") => str_field(acc, "phoneNumber"),
        _ => None,
    };
    by_field
        .or_else(|| str_field(acc, "email"))
        .or_else(|| str_field(acc, "nickname"))
        .or_else(|| uid_of(acc).map(|uid| format!("未命名账号 {}", short(&uid))))
        .unwrap_or_else(|| "unknown".to_string())
}

/// 空值判定：null 或去空白后为空字符串。
fn is_empty_val(v: &Value) -> bool {
    v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())
}

fn has_nickname(acc: &Value) -> bool {
    str_field(acc, "nickname").is_some()
}

/// 从本机 WorkBuddy 运行日志里尽力找回账号昵称。
///
/// WorkBuddy 5.6+ 会把登录态里的 `nickname` 存成 `$wbEncrypted` 加密信封，本工具无法解密；
/// 但 WorkBuddy 自己写出的遥测日志里带有 `userId → userNickname`。仅在账号库缺少昵称时
/// 读取本机日志补充，找到后写回账号库（纯本机读取，不联网、不上传）。
/// 从单行 WorkBuddy 日志（`[TelemetryDebug] ... payload={...}`）中提取 `userId → 昵称`。
fn nickname_from_log_line(line: &str, uids: &HashSet<String>) -> Option<(String, String)> {
    if !line.contains("userNickname") && !line.contains("\"username\"") {
        return None;
    }
    if !uids.iter().any(|uid| line.contains(uid.as_str())) {
        return None;
    }
    let root = serde_json::from_str::<Value>(line).ok()?;
    let messages = root.get("message").and_then(Value::as_array)?;
    for m in messages.iter().filter_map(Value::as_str) {
        let Some(idx) = m.find("payload={") else {
            continue;
        };
        let Ok(payload) = serde_json::from_str::<Value>(&m[idx + "payload=".len()..]) else {
            continue;
        };
        let Some(uid) = payload.get("userId").and_then(Value::as_str) else {
            continue;
        };
        if !uids.contains(uid) {
            continue;
        }
        let nick = payload
            .get("userNickname")
            .and_then(Value::as_str)
            .or_else(|| payload.get("username").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        return Some((uid.to_string(), nick.to_string()));
    }
    None
}

fn recover_nicknames_from_logs(uids: &HashSet<String>) -> HashMap<String, String> {
    let mut found: HashMap<String, String> = HashMap::new();
    if uids.is_empty() {
        return found;
    }
    for variant in [Variant::Cn, Variant::Ai] {
        let dir = variant.data_root().join("logs");
        for name in ["main.log", "main.old.log"] {
            let Ok(file) = std::fs::File::open(dir.join(name)) else {
                continue;
            };
            let reader = std::io::BufReader::new(file);
            for line in std::io::BufRead::lines(reader).map_while(Result::ok) {
                if let Some((uid, nick)) = nickname_from_log_line(&line, uids) {
                    found.entry(uid).or_insert(nick);
                }
            }
        }
    }
    found
}

/// 账号库里缺昵称的账号，尝试从本机 WorkBuddy 日志补齐；有变化返回 true。
fn backfill_nicknames(list: &mut [Value]) -> bool {
    let missing: HashSet<String> = list
        .iter()
        .filter(|a| !has_nickname(a))
        .filter_map(uid_of)
        .collect();
    if missing.is_empty() {
        return false;
    }
    let found = recover_nicknames_from_logs(&missing);
    if found.is_empty() {
        return false;
    }
    let mut changed = false;
    for acc in list.iter_mut() {
        let Some(uid) = uid_of(acc) else { continue };
        if has_nickname(acc) {
            continue;
        }
        let Some(name) = found.get(&uid) else { continue };
        acc["nickname"] = json!(name);
        if str_field(acc, "displayField").is_none() {
            acc["displayField"] = json!("nickname");
        }
        changed = true;
    }
    changed
}

fn short(uid: &str) -> String {
    uid.chars().take(8).collect()
}

/// 按 uid 取展示名（找不到则回退 uid）。
pub fn name_for_uid(uid: &str) -> String {
    load_vec_with_names()
        .iter()
        .find(|a| uid_of(a).as_deref() == Some(uid.trim()))
        .map(display_name)
        .unwrap_or_else(|| uid.to_string())
}

/// 读取账号库并在有账号缺昵称时尝试从本机 WorkBuddy 日志补齐（补到则写回）。
fn load_vec_with_names() -> Vec<Value> {
    let mut list = load_vec();
    if backfill_nicknames(&mut list) {
        let _ = save_vec(&list);
    }
    list
}

/// 按 uid 取整条账号记录（切换时读取凭据）。
pub fn find_by_uid(uid: &str) -> Option<Value> {
    load_vec()
        .into_iter()
        .find(|a| uid_of(a).as_deref() == Some(uid.trim()))
}

/// 前端展示结构（含当前登录标记、是否含凭据可切换）。
pub fn list_payload() -> Value {
    let current_cn = crate::auth::current_uid(Variant::Cn);
    let current_ai = crate::auth::current_uid(Variant::Ai);
    // 加密信封读不出昵称时，从本机 WorkBuddy 日志补齐并写回，避免展示成 uid。
    let list = load_vec_with_names();
    let items: Vec<Value> = list
        .iter()
        .filter_map(|acc| {
            let uid = uid_of(acc)?;
            let v = variant_of(acc);
            let is_current = match v {
                Variant::Cn => current_cn.as_deref() == Some(uid.as_str()),
                Variant::Ai => current_ai.as_deref() == Some(uid.as_str()),
            };
            Some(json!({
                "uid": uid,
                "name": display_name(acc),
                "variant": v.as_str(),
                "note": str_field(acc, "note").unwrap_or_default(),
                "email": str_field(acc, "email").unwrap_or_default(),
                "phone": str_field(acc, "phoneNumber")
                    .or_else(|| str_field(acc, "phone"))
                    .unwrap_or_default(),
                "source": str_field(acc, "source").unwrap_or_default(),
                "isCurrent": is_current,
                "shortUid": short(&uid),
                "hasToken": has_token(acc),
                "createdAt": acc.get("createdAt").and_then(Value::as_i64),
            }))
        })
        .collect();
    json!({
        "accounts": items,
        "currentUidCn": current_cn,
        "currentUidAi": current_ai,
        "accountsFile": accounts_file().to_string_lossy(),
    })
}

/// 捕获当前登录账号（读取 `.info` 全量登录态，含凭据）并 upsert 进账号库。
/// 已存在则更新凭据与展示信息，不重复添加。
pub fn capture_current(variant: &str) -> Result<Value, String> {
    let v = Variant::from_str(variant);
    let snapshot = auth_file::live_auth_snapshot(v)
        .ok_or_else(|| "未检测到 WorkBuddy 当前登录账号（可能已退出登录）".to_string())?;
    let captured = auth_file::account_from_snapshot(&snapshot, v)
        .ok_or_else(|| "当前登录态缺少 accessToken，无法保存为可切换账号".to_string())?;
    let uid = uid_of(&captured).ok_or_else(|| "登录态缺少 uid".to_string())?;

    let mut list = load_vec();
    if let Some(idx) = list
        .iter()
        .position(|a| uid_of(a).as_deref() == Some(uid.as_str()))
    {
        // 保留原有 id / note / createdAt / source；昵称、邮箱、手机号在登录态里可能是
        // `$wbEncrypted` 加密信封（读不出明文），新值缺失时保留账号库原值，避免把显示名清空。
        let mut merged = captured;
        for key in ["id", "note", "createdAt", "source"] {
            if let Some(prev) = list[idx].get(key).filter(|v| !is_empty_val(v)) {
                merged[key] = prev.clone();
            }
        }
        for key in ["nickname", "email", "phoneNumber", "phone", "displayField"] {
            let fresh_missing = merged.get(key).is_none_or(is_empty_val);
            if fresh_missing {
                if let Some(prev) = list[idx].get(key).filter(|v| !is_empty_val(v)) {
                    merged[key] = prev.clone();
                }
            }
        }
        list[idx] = merged;
    } else {
        list.push(captured);
    }
    save_vec(&list)?;
    Ok(list_payload())
}

/// 保存 OAuth 扫码登录采集到的账号记录：按 uid upsert，保留原有 id / note / createdAt。
pub fn save_collected(collected: Value) -> Result<Value, String> {
    let uid = uid_of(&collected).ok_or_else(|| "采集结果缺少 uid".to_string())?;
    let mut list = load_vec();
    if let Some(idx) = list
        .iter()
        .position(|a| uid_of(a).as_deref() == Some(uid.as_str()))
    {
        let mut merged = collected;
        for key in ["id", "note", "createdAt"] {
            if let Some(prev) = list[idx].get(key).filter(|v| !is_empty_val(v)) {
                merged[key] = prev.clone();
            }
        }
        // OAuth 资料缺昵称 / 邮箱时保留账号库原值，避免覆盖掉已有显示名。
        for key in ["nickname", "email"] {
            let fresh_missing = merged.get(key).is_none_or(is_empty_val);
            if fresh_missing {
                if let Some(prev) = list[idx].get(key).filter(|v| !is_empty_val(v)) {
                    merged[key] = prev.clone();
                }
            }
        }
        list[idx] = merged;
    } else {
        list.push(collected);
    }
    save_vec(&list)?;
    Ok(list_payload())
}

/// 迁移确认文案校验：接受来源账号展示名或 uid 前 8 位（两者之一即可）。
pub fn confirm_matches(uid: &str, input: &str) -> bool {
    let input = input.trim();
    if input.is_empty() {
        return false;
    }
    input == short(uid) || input == name_for_uid(uid)
}

/// 手动添加账号（无凭据，仅作迁移目标 / 占位，不能用于切换）。
pub fn add(uid: &str, name: &str, variant: &str, note: &str) -> Result<Value, String> {
    let uid = uid.trim().to_string();
    if uid.is_empty() {
        return Err("uid 不能为空".to_string());
    }
    let mut list = load_vec();
    if list.iter().any(|a| uid_of(a).as_deref() == Some(uid.as_str())) {
        return Err("该账号已存在".to_string());
    }
    let v = Variant::from_str(variant);
    let name = name.trim();
    list.push(json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "uid": uid,
        "variant": v.as_str(),
        "nickname": if name.is_empty() { short(&uid) } else { name.to_string() },
        "displayField": "nickname",
        "note": note.trim(),
        "createdAt": now_ms(),
    }));
    save_vec(&list)?;
    Ok(list_payload())
}

pub fn update(
    uid: &str,
    name: Option<String>,
    note: Option<String>,
    variant: Option<String>,
) -> Result<Value, String> {
    let uid = uid.trim().to_string();
    let mut list = load_vec();
    let mut found = false;
    for acc in list.iter_mut() {
        if uid_of(acc).as_deref() == Some(uid.as_str()) {
            found = true;
            if let Some(n) = &name {
                acc["nickname"] = json!(n.trim());
                acc["displayField"] = json!("nickname");
            }
            if let Some(n) = &note {
                acc["note"] = json!(n.trim());
            }
            if let Some(v) = &variant {
                acc["variant"] = json!(Variant::from_str(v).as_str());
            }
        }
    }
    if !found {
        return Err("账号不存在".to_string());
    }
    save_vec(&list)?;
    Ok(list_payload())
}

pub fn remove(uid: &str) -> Result<Value, String> {
    let uid = uid.trim().to_string();
    let mut list = load_vec();
    let before = list.len();
    list.retain(|a| uid_of(a).as_deref() != Some(uid.as_str()));
    if list.len() == before {
        return Err("账号不存在".to_string());
    }
    save_vec(&list)?;
    Ok(list_payload())
}

/// 导出账号库到指定路径（同构 JSON 数组格式）。返回条数。
pub fn export_to_path(path: &str) -> Result<usize, String> {
    let list = load_vec();
    let content = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
    fsutil::durable_write_str(Path::new(path), &content)
        .map_err(|e| format!("导出写入失败：{e}"))?;
    Ok(list.len())
}

/// 从文件路径导入账号（读取 → 解析 → 去重合并）。返回 (payload, 新增, 跳过)。
pub fn import_from_path(path: &str) -> Result<(Value, usize, usize), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读取文件失败：{e}"))?;
    import_from_text(&text)
}

/// 从 JSON 文本导入账号（数组或单个对象），按 uid 去重合并。返回 (payload, 新增, 跳过)。
/// 凭据字段完整保留（切换需要），请确保导入的是可信来源的账号文件。
pub fn import_from_text(text: &str) -> Result<(Value, usize, usize), String> {
    let parsed: Value =
        serde_json::from_str(text).map_err(|e| format!("文件不是合法 JSON：{e}"))?;
    let incoming: Vec<Value> = match parsed {
        Value::Array(items) => items,
        Value::Object(_) => vec![parsed],
        _ => return Err("文件内容既不是账号数组也不是账号对象".to_string()),
    };
    let mut list = load_vec();
    let existing: HashSet<String> = list.iter().filter_map(uid_of).collect();
    let mut imported = 0usize;
    let mut skipped = 0usize;
    for acc in incoming {
        let Some(uid) = uid_of(&acc) else {
            skipped += 1;
            continue;
        };
        if existing.contains(&uid) {
            skipped += 1;
            continue;
        }
        let mut obj = acc;
        if obj.get("variant").is_none() {
            obj["variant"] = json!(variant_of(&obj).as_str());
        }
        list.push(obj);
        imported += 1;
    }
    save_vec(&list)?;
    Ok((list_payload(), imported, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_token_detects_string_and_envelope() {
        assert!(has_token(&json!({"access_token": "abc"})));
        assert!(has_token(&json!({"access_token": {"$wbEncrypted": 1, "envelope": "x"}})));
        assert!(!has_token(&json!({"access_token": ""})));
        assert!(!has_token(&json!({"access_token": "   "})));
        assert!(!has_token(&json!({})));
    }

    #[test]
    fn variant_from_domain_fallback() {
        assert_eq!(variant_of(&json!({"domain": "www.workbuddy.ai"})), Variant::Ai);
        assert_eq!(variant_of(&json!({"domain": "www.codebuddy.cn"})), Variant::Cn);
        assert_eq!(variant_of(&json!({"variant": "ai"})), Variant::Ai);
    }

    #[test]
    fn display_name_falls_back_to_friendly_placeholder() {
        let acc = json!({"uid": "3c6e341e-0575-40a1-bb99-c25c9b1a072c", "nickname": null});
        assert_eq!(display_name(&acc), "未命名账号 3c6e341e");
        let named = json!({"uid": "u", "nickname": "Pity fool"});
        assert_eq!(display_name(&named), "Pity fool");
        // 加密信封形态的昵称不能直接当字符串展示
        let enc = json!({"uid": "u", "nickname": {"$wbEncrypted": 1, "envelope": "x"}});
        assert!(display_name(&enc).starts_with("未命名账号"));
    }

    #[test]
    fn parses_nickname_from_workbuddy_log_line() {
        let payload = json!({
            "eventCode": "plugin_status",
            "userId": "41fdcf69-b5b8-4198-bd93-5f1cc61e9044",
            "username": "Pity fool",
            "userNickname": "Pity fool"
        });
        let log = json!({
            "timestamp": "2026-12-25T03:52:17.457Z",
            "level": "info",
            "scope": "celljs",
            "message": [format!("[Report Service] [TelemetryDebug] report payload={payload}")]
        });
        let line = serde_json::to_string(&log).unwrap();
        let mut uids = HashSet::new();
        uids.insert("41fdcf69-b5b8-4198-bd93-5f1cc61e9044".to_string());
        let parsed = nickname_from_log_line(&line, &uids).unwrap();
        assert_eq!(parsed.0, "41fdcf69-b5b8-4198-bd93-5f1cc61e9044");
        assert_eq!(parsed.1, "Pity fool");

        let mut other = HashSet::new();
        other.insert("someone-else".to_string());
        assert!(nickname_from_log_line(&line, &other).is_none());
    }
}
