//! 官方认证文件 `workbuddy-desktop(-ai).info` 的读写（账号切换用）。
//!
//! 结构是四段 JSON：`{ account, accounts, allAccounts, auth }`。
//! - `account`    当前生效账号资料（uid/nickname/...）
//! - `auth`       当前生效凭据（accessToken/refreshToken/...）
//! - `accounts` / `allAccounts`  登录过/已知的账号列表
//!
//! 关键点（协议约束）：
//! - token 可能是**明文字符串**，也可能是 WorkBuddy 5.6+ 的 **`{$wbEncrypted, envelope}`
//!   加密信封**；信封必须原样写回，由 WorkBuddy 自行解密，**不能强转字符串**（否则毁登录态）。
//! - 写入走「临时文件 → fsync → rename」原子写，并**写后按值校验** accessToken。
//! - 写入成功后要清理官方退出标记 `<auth_file>.logged-out`，否则 WorkBuddy 仍视为未登录。
//! - 切换前先备份当前 `.info`。

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::platforms::workbuddy::accounts::auth;
use crate::fsutil;
use crate::platforms::workbuddy::paths::Variant;

/// 取非空字符串字段。
fn get_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 读取凭证型字段：明文字符串或 `{$wbEncrypted}` 加密信封均可，其他类型返回 None。
/// 空串按「没有值」处理。
fn secret_value(v: &Value, key: &str) -> Option<Value> {
    match v.get(key) {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(Value::String(s.clone())),
        Some(o @ Value::Object(map)) if map.contains_key("$wbEncrypted") => Some(o.clone()),
        _ => None,
    }
}

fn parse_ts(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 读取认证文件根对象；不存在或解析失败返回 None。
pub fn read_auth_file_at(path: &Path) -> Option<Value> {
    if !path.exists() {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 读取指定档位当前生效的登录态快照（尊重 `.logged-out` 标记）。
pub fn live_auth_snapshot(variant: Variant) -> Option<Value> {
    let path = variant.auth_file();
    if auth::logout_marker_path(&path).exists() {
        return None;
    }
    read_auth_file_at(&path)
}

/// 备份当前认证文件到备份目录，返回备份路径。文件不存在返回 None。
pub fn backup_auth_file(variant: Variant, backup_dir: &Path) -> Option<PathBuf> {
    if !crate::application::settings::backup_enabled() {
        return None;
    }
    let path = variant.auth_file();
    if !path.is_file() {
        return None;
    }
    std::fs::create_dir_all(backup_dir).ok()?;
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dest = backup_dir.join(format!(
        "{}.{ts}.info",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("auth")
    ));
    std::fs::copy(&path, &dest).ok()?;
    Some(dest)
}

/// 从账号库记录构造官方 `account` 字段（优先用 profile_raw，补齐必要默认值）。
pub(crate) fn build_account_obj(acc: &Value) -> Value {
    let mut obj: Map<String, Value> = match acc.get("profile_raw") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    obj.insert(
        "uid".to_string(),
        acc.get("uid").cloned().unwrap_or_else(|| json!("")),
    );
    if obj.get("nickname").is_none() {
        if let Some(n) = acc.get("nickname") {
            obj.insert("nickname".to_string(), n.clone());
        }
    }
    let defaults: [(&str, Value); 18] = [
        ("type", json!("personal")),
        ("accountType", json!("")),
        ("idp", json!("")),
        ("oneidAccountId", json!("")),
        ("areaInfoComplete", json!(false)),
        ("isCurrentOneIdEnterprise", json!(false)),
        ("isCurrentOneIdPersonal", json!(false)),
        ("isFirstLogin", json!(false)),
        ("isCreator", json!(false)),
        ("isAdmin", json!(false)),
        ("uin", json!("")),
        ("phoneNumber", json!("")),
        ("lastLogin", json!(true)),
        ("pluginEnabled", json!(true)),
        ("logOutEnable", json!(false)),
        (
            "deployStatus",
            json!({"statusCode": 0, "statusMsg": "", "detailMsg": ""}),
        ),
        ("sso", json!({"domain": "", "domainModifiedTimes": 0})),
        ("wecomStatus", json!("non_wecom")),
    ];
    for (k, v) in defaults {
        obj.entry(k.to_string()).or_insert(v);
    }
    Value::Object(obj)
}

/// 从账号库记录构造官方 `auth` 字段。
fn build_auth_obj(acc: &Value) -> Value {
    let mut obj: Map<String, Value> = Map::new();
    // 优先复用 auth_raw 里已有的其它字段（scope/sessionState/...），再覆盖关键项。
    if let Some(Value::Object(m)) = acc.get("auth_raw") {
        let inner = match m.get("auth") {
            Some(Value::Object(im)) => im.clone(),
            _ => m.clone(),
        };
        for (k, v) in inner {
            // 不复制 auth_raw 里可能过期的 token，下面统一覆盖。
            if k != "accessToken" && k != "refreshToken" && k != "access_token" && k != "refresh_token"
            {
                obj.insert(k, v);
            }
        }
    }
    let token_type = acc
        .get("token_type")
        .and_then(Value::as_str)
        .unwrap_or("Bearer")
        .to_string();
    let now = now_ms();
    obj.insert(
        "accessToken".to_string(),
        secret_value(acc, "access_token").unwrap_or_else(|| json!("")),
    );
    obj.insert(
        "refreshToken".to_string(),
        secret_value(acc, "refresh_token").unwrap_or_else(|| json!("")),
    );
    obj.insert("tokenType".to_string(), json!(token_type));
    obj.insert(
        "domain".to_string(),
        json!(get_str(acc, "domain").unwrap_or_default()),
    );
    obj.insert("lastRefreshTime".to_string(), json!(now));
    obj.entry("scope".to_string())
        .or_insert_with(|| json!("openid profile offline_access email"));

    if let Some(expires_at) = acc.get("expiresAt").and_then(Value::as_i64) {
        obj.insert("expiresAt".to_string(), json!(expires_at));
        obj.insert(
            "expiresIn".to_string(),
            json!(((expires_at - now) / 1000).max(0)),
        );
        let refresh_exp = acc
            .get("refreshExpiresAt")
            .and_then(Value::as_i64)
            .unwrap_or(expires_at);
        obj.entry("refreshExpiresAt".to_string())
            .or_insert_with(|| json!(refresh_exp));
        obj.insert(
            "refreshExpiresIn".to_string(),
            json!(((refresh_exp - now) / 1000).max(0)),
        );
    } else {
        obj.entry("expiresIn".to_string()).or_insert_with(|| json!(0));
        obj.entry("refreshExpiresIn".to_string())
            .or_insert_with(|| json!(0));
    }
    obj.entry("notBeforePolicy".to_string())
        .or_insert_with(|| json!(0));
    obj.entry("sessionState".to_string())
        .or_insert_with(|| json!(""));
    Value::Object(obj)
}

/// 把当前已登录账号信息合并进已知账号列表（按 uid 去重，替换目标项）。
fn merge_all_accounts(existing: &Value, target_account: &Value) -> Vec<Value> {
    let mut merged: Vec<Value> = Vec::new();
    let push_unique = |merged: &mut Vec<Value>, item: &Value| {
        let id = item
            .get("uid")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| item.get("id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()));
        let dup = id.is_some_and(|id| {
            merged.iter().any(|e| {
                e.get("uid")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| e.get("id").and_then(Value::as_str))
                    == Some(id)
            })
        });
        if !dup {
            merged.push(item.clone());
        }
    };
    for key in ["allAccounts", "accounts"] {
        if let Some(list) = existing.get(key).and_then(Value::as_array) {
            for item in list {
                push_unique(&mut merged, item);
            }
        }
    }
    let target_uid = get_str(target_account, "uid").unwrap_or_default();
    let mut replaced = false;
    for item in &mut merged {
        if !target_uid.is_empty() && item.get("uid").and_then(Value::as_str) == Some(&target_uid) {
            *item = target_account.clone();
            replaced = true;
            break;
        }
    }
    if !replaced {
        merged.push(target_account.clone());
    }
    merged
}

/// 原子写入认证文件并写后校验 + 清理退出标记。
fn write_auth_root_at(path: &Path, root: &Value, expected_access: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let content = serde_json::to_string_pretty(root).map_err(|e| e.to_string())?;
    if let Err(e) = fsutil::durable_write_str(path, &content) {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            return Err("无权限写入认证文件：请检查文件是否只读或被占用，并确认当前用户对认证文件及其目录有写权限".to_string());
        }
        return Err(format!("写入认证文件失败：{e}"));
    }
    // 写后校验：按值比较（token 可能是明文或加密信封）。
    let written = read_auth_file_at(path).ok_or_else(|| "认证文件写后读取失败".to_string())?;
    let written_token = written
        .get("auth")
        .and_then(|a| a.get("accessToken"))
        .cloned()
        .unwrap_or(Value::Null);
    if &written_token != expected_access {
        return Err("认证文件写后校验失败：accessToken 与预期不一致".to_string());
    }
    // 清理退出标记，否则 WorkBuddy 仍视为未登录。
    let marker = auth::logout_marker_path(path);
    match std::fs::remove_file(&marker) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("清理 WorkBuddy 退出标记失败（{}）：{e}", marker.display())),
    }
    Ok(())
}

/// 把账号记录写入官方认证文件（切换的核心）。
///
/// 优先原样恢复账号自带的 `workbuddy_auth` 全文快照（含 WorkBuddy 自己刷新出的加密信封），
/// 这样切回该账号时不会用旧明文覆盖成失效登录态；没有可用快照时按字段重建。
pub fn write_account_to_auth_file_at(acc: &Value, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let existing = read_auth_file_at(path).unwrap_or_else(|| json!({}));

    // 1) 可用的全文快照：uid 匹配且有 token → 原样恢复，仅刷新账号列表。
    if let Some(snapshot) = restorable_snapshot_for_account(acc) {
        let mut session = snapshot;
        let target_account = session
            .get("account")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| build_account_obj(acc));
        let merged = merge_all_accounts(&existing, &target_account);
        session["allAccounts"] = json!(merged);
        session["accounts"] = json!(merged);
        let expected = session
            .get("auth")
            .and_then(|a| a.get("accessToken"))
            .cloned()
            .unwrap_or(Value::Null);
        return write_auth_root_at(path, &session, &expected);
    }

    // 2) 字段重建：account + auth + 合并账号列表。
    let account_obj = build_account_obj(acc);
    let auth_obj = build_auth_obj(acc);
    let merged = merge_all_accounts(&existing, &account_obj);
    let session = json!({
        "account": &account_obj,
        "auth": &auth_obj,
        "accounts": &merged,
        "allAccounts": &merged,
    });
    let expected = auth_obj.get("accessToken").cloned().unwrap_or(Value::Null);
    write_auth_root_at(path, &session, &expected)
}

pub fn write_account_to_auth_file(acc: &Value, variant: Variant) -> Result<(), String> {
    write_account_to_auth_file_at(acc, &variant.auth_file())
}

/// 账号自带的官方快照是否可原样恢复：uid 匹配、有 accessToken。
fn restorable_snapshot_for_account(acc: &Value) -> Option<Value> {
    let uid = get_str(acc, "uid")?;
    let snapshot = acc.get("workbuddy_auth").filter(|v| v.is_object())?;
    if auth::snapshot_account_uid(snapshot).as_deref() != Some(uid.as_str()) {
        return None;
    }
    let has_access = secret_value(snapshot.get("auth").unwrap_or(&Value::Null), "accessToken")
        .or_else(|| secret_value(snapshot.get("auth").unwrap_or(&Value::Null), "access_token"))
        .is_some();
    if !has_access {
        return None;
    }
    Some(snapshot.clone())
}

/// 从当前生效登录态构造一条账号库记录（捕获当前登录账号，含完整凭据）。
pub fn account_from_snapshot(root: &Value, variant: Variant) -> Option<Value> {
    let account_obj = root
        .get("account")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let auth_obj = root
        .get("auth")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));

    let uid = get_str(&account_obj, "uid")
        .or_else(|| get_str(root, "uid"))
        .or_else(|| get_str(&account_obj, "id"))?;

    let access_token = secret_value(&auth_obj, "accessToken")
        .or_else(|| secret_value(&auth_obj, "access_token"))
        .or_else(|| secret_value(root, "accessToken"))
        .or_else(|| secret_value(root, "access_token"));
    access_token.as_ref()?; // 没有 accessToken 不算可切换账号

    let nickname = secret_value(&account_obj, "nickname")
        .or_else(|| secret_value(root, "nickname"))
        .and_then(|v| v.as_str().map(|s| s.to_string()));
    let refresh_token = secret_value(&auth_obj, "refreshToken")
        .or_else(|| secret_value(&auth_obj, "refresh_token"))
        .or_else(|| secret_value(root, "refreshToken"))
        .or_else(|| secret_value(root, "refresh_token"));
    let token_type = get_str(&auth_obj, "tokenType")
        .or_else(|| get_str(&auth_obj, "token_type"))
        .unwrap_or_else(|| "Bearer".to_string());
    let domain = get_str(root, "domain").or_else(|| get_str(&auth_obj, "domain"));
    let expires_at = parse_ts(auth_obj.get("expiresAt").or_else(|| root.get("expiresAt")));
    let refresh_expires_at = parse_ts(
        auth_obj
            .get("refreshExpiresAt")
            .or_else(|| root.get("refreshExpiresAt")),
    );

    Some(json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "uid": uid,
        "nickname": nickname,
        "email": get_str(&account_obj, "email").or_else(|| get_str(root, "email")),
        "variant": variant.as_str(),
        "access_token": access_token,
        "refresh_token": refresh_token,
        "token_type": token_type,
        "domain": domain,
        "expiresAt": expires_at,
        "refreshExpiresAt": refresh_expires_at,
        "auth_raw": root,
        "profile_raw": account_obj,
        "workbuddy_auth": root,
        "createdAt": now_ms(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("nexum-auth-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn auth_path(&self) -> PathBuf {
            self.0.join("auth").join("workbuddy-desktop.info")
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample_snapshot(uid: &str, access: Value, refresh: Value) -> Value {
        json!({
            "account": {"uid": uid, "nickname": "User"},
            "auth": {"accessToken": access, "refreshToken": refresh, "tokenType": "Bearer",
                     "domain": "www.codebuddy.cn", "scope": "openid profile"},
            "accounts": [{"uid": "other", "nickname": "Other"}],
            "allAccounts": [{"uid": uid, "nickname": "User"}, {"uid": "other", "nickname": "Other"}],
        })
    }

    #[test]
    fn write_clears_logout_marker_and_verifies_token() {
        let dir = TempDir::new();
        let path = dir.auth_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(auth::logout_marker_path(&path), "logged-out").unwrap();

        let acc = json!({
            "uid": "u-1",
            "access_token": "AT-1",
            "refresh_token": "RT-1",
            "nickname": "User",
            "profile_raw": {"uid": "u-1", "nickname": "User"},
        });
        write_account_to_auth_file_at(&acc, &path).unwrap();

        assert!(!auth::logout_marker_path(&path).exists(), "成功切换后必须清理退出标记");
        let root = read_auth_file_at(&path).unwrap();
        assert_eq!(root["auth"]["accessToken"], "AT-1");
        assert_eq!(root["account"]["uid"], "u-1");
        assert!(root["allAccounts"].as_array().unwrap().iter().any(|a| a["uid"] == "u-1"));
    }

    #[test]
    fn encrypted_envelope_is_preserved_verbatim() {
        let dir = TempDir::new();
        let path = dir.auth_path();
        let envelope = json!({"$wbEncrypted": 1, "envelope": "enc-at"});
        let acc = json!({
            "uid": "u-1",
            "access_token": envelope.clone(),
            "refresh_token": json!({"$wbEncrypted": 1, "envelope": "enc-rt"}),
            "profile_raw": {"uid": "u-1"},
        });
        write_account_to_auth_file_at(&acc, &path).unwrap();
        let root = read_auth_file_at(&path).unwrap();
        assert_eq!(root["auth"]["accessToken"], envelope, "加密信封必须原样写回");
    }

    #[test]
    fn restores_full_snapshot_when_available() {
        let dir = TempDir::new();
        let path = dir.auth_path();
        let snapshot = sample_snapshot("u-1", json!("snap-at"), json!("snap-rt"));
        let acc = json!({
            "uid": "u-1",
            "access_token": "plain-old",
            "workbuddy_auth": snapshot,
        });
        write_account_to_auth_file_at(&acc, &path).unwrap();
        let root = read_auth_file_at(&path).unwrap();
        assert_eq!(root["auth"]["accessToken"], "snap-at");
        assert_eq!(root["auth"]["scope"], "openid profile");
    }

    #[test]
    fn account_from_snapshot_requires_access_token() {
        let v = Variant::Cn;
        let no_token = json!({"account": {"uid": "u-1"}, "auth": {}});
        assert!(account_from_snapshot(&no_token, v).is_none());

        let ok = json!({"account": {"uid": "u-1", "nickname": "小明"}, "auth": {"accessToken": "AT"}});
        let acc = account_from_snapshot(&ok, v).unwrap();
        assert_eq!(acc["uid"], "u-1");
        assert_eq!(acc["variant"], "cn");
        assert_eq!(acc["access_token"], "AT");
    }
}
