//! 应用设置（`~/.nexum/settings.json`）与数据目录信息。
//!
//! 设置只保存界面偏好与非敏感项：主题、启动时检查更新、可选网络代理。
//! 凭据仍然只存在 `accounts.json`，不进入设置文件。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{accounts, fsutil};

pub const REPO_URL: &str = "https://github.com/pityfool/Nexum";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// 主题：system / light / dark。
    pub theme: String,
    /// 启动时自动检查更新。
    pub check_updates_on_start: bool,
    /// 可选 HTTP 代理（如 http://127.0.0.1:7890），留空表示跟随系统。
    pub proxy: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            check_updates_on_start: true,
            proxy: String::new(),
        }
    }
}

pub fn settings_file() -> PathBuf {
    accounts::store_dir().join("settings.json")
}

pub fn backups_dir() -> PathBuf {
    accounts::store_dir().join("backups")
}

pub fn load() -> Settings {
    let Ok(text) = std::fs::read_to_string(settings_file()) else {
        return Settings::default();
    };
    let mut s: Settings = serde_json::from_str(&text).unwrap_or_default();
    if !matches!(s.theme.as_str(), "system" | "light" | "dark") {
        s.theme = "system".to_string();
    }
    s.proxy = s.proxy.trim().to_string();
    s
}

pub fn save(s: &Settings) -> Result<(), String> {
    let dir = accounts::store_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("设置目录创建失败：{e}"))?;
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    fsutil::durable_write_str(&settings_file(), &text).map_err(|e| format!("设置保存失败：{e}"))
}

/// 出站请求使用的代理（None 表示跟随系统）。
pub fn proxy() -> Option<String> {
    let p = load().proxy;
    (!p.is_empty()).then_some(p)
}

/// 局部更新设置，返回最新设置。未知字段忽略，非法值报错。
pub fn update(patch: &Value) -> Result<Settings, String> {
    let mut s = load();
    if let Some(theme) = patch.get("theme").and_then(Value::as_str) {
        if !matches!(theme, "system" | "light" | "dark") {
            return Err("主题只能是 system / light / dark".to_string());
        }
        s.theme = theme.to_string();
    }
    if let Some(flag) = patch.get("checkUpdatesOnStart").and_then(Value::as_bool) {
        s.check_updates_on_start = flag;
    }
    if let Some(proxy) = patch.get("proxy").and_then(Value::as_str) {
        let proxy = proxy.trim().to_string();
        if !proxy.is_empty() {
            let ok = reqwest::Proxy::all(&proxy).is_ok();
            if !ok {
                return Err("代理地址格式不正确，示例：http://127.0.0.1:7890".to_string());
            }
        }
        s.proxy = proxy;
    }
    save(&s)?;
    Ok(s)
}

/// 备份目录统计（供设置页展示）。
fn backup_stats() -> (usize, u64) {
    fn walk(dir: &std::path::Path, count: &mut usize, bytes: &mut u64, depth: usize) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                // backups/<kind>/<timestamp>/ 视为一次备份。
                if depth == 1 {
                    *count += 1;
                }
                walk(&path, count, bytes, depth + 1);
            } else if let Ok(meta) = entry.metadata() {
                *bytes += meta.len();
            }
        }
    }
    let mut count = 0usize;
    let mut bytes = 0u64;
    walk(&backups_dir(), &mut count, &mut bytes, 0);
    (count, bytes)
}

/// 设置页所需的完整信息：偏好 + 应用与数据目录概况（不暴露敏感数据）。
pub fn payload() -> Value {
    let s = load();
    let (backup_count, backup_bytes) = backup_stats();
    json!({
        "theme": s.theme,
        "checkUpdatesOnStart": s.check_updates_on_start,
        "proxy": s.proxy,
        "appVersion": env!("CARGO_PKG_VERSION"),
        "repoUrl": REPO_URL,
        "license": "MIT",
        "dataDir": accounts::store_dir().to_string_lossy(),
        "accountsFile": accounts::accounts_file().to_string_lossy(),
        "backupsDir": backups_dir().to_string_lossy(),
        "backupCount": backup_count,
        "backupBytes": backup_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_sane() {
        let s = Settings::default();
        assert_eq!(s.theme, "system");
        assert!(s.check_updates_on_start);
        assert!(s.proxy.is_empty());
    }

    #[test]
    fn rejects_unknown_theme() {
        let err = update(&json!({"theme": "neon"})).unwrap_err();
        assert!(err.contains("主题"));
    }
}
