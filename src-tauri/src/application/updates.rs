//! 应用更新检查：读取 GitHub Releases 最新版本并与当前版本比较。
//!
//! 只做「检查 + 指路下载」，不在应用内自动替换可执行文件（避免签名/权限问题）。
//! 有新版本时前端展示更新说明与下载按钮（直链安装包 + 打开发布页）。

use std::cmp::Ordering;

use serde_json::{json, Value};

use crate::application::settings;
use crate::net;

/// GitHub 仓库（owner/name）。
pub const REPO: &str = "pityfool/Nexum";

fn api_latest_url() -> String {
    format!("https://api.github.com/repos/{REPO}/releases/latest")
}

fn parse_part(s: &str) -> Vec<u64> {
    s.split(['.', '-', '+'])
        .map(|p| {
            p.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
        })
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect()
}

/// 比较版本号：按数字段逐段比较；`-` 之后的预发布标记按「预发布 < 正式」处理。
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let (a_core, a_pre) = split_pre(a);
    let (b_core, b_pre) = split_pre(b);
    let pa = parse_part(a_core);
    let pb = parse_part(b_core);
    let len = pa.len().max(pb.len());
    for i in 0..len {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y {
            return x.cmp(&y);
        }
    }
    match (a_pre.is_empty(), b_pre.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => a_pre.cmp(b_pre),
    }
}

fn split_pre(v: &str) -> (&str, &str) {
    match v.trim().trim_start_matches(['v', 'V']).split_once('-') {
        Some((core, pre)) => (core, pre),
        None => (v.trim().trim_start_matches(['v', 'V']), ""),
    }
}

/// 当前编译目标平台的安装包匹配（只知道「自己的」平台，无需读远端元数据）。
///
/// 返回按优先级排列的匹配闭包列表，取第一个命中的资源：
/// - Windows：优先 `-setup.exe`，其次 `.msi`
/// - macOS：优先当前架构的 `.dmg`，其次任意 `.dmg`
/// - Linux：`.AppImage` / `.deb` / `.rpm` / `.tar.gz`
fn pick_asset_for_current_platform<'a, F>(assets: &'a [Value], name_of: &F) -> Option<&'a Value>
where
    F: Fn(& &Value) -> String,
{
    #[cfg(target_os = "windows")]
    {
        let rules: [&dyn Fn(&str) -> bool; 2] = [
            &|n: &str| n.ends_with("-setup.exe"),
            &|n: &str| n.ends_with(".msi"),
        ];
        for rule in rules {
            if let Some(a) = assets.iter().find(|a| rule(&name_of(a))) {
                return Some(a);
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        let arch_arm = cfg!(any(target_arch = "aarch64", target_arch = "arm"));
        let arch_hit = |n: &str| {
            if arch_arm {
                n.contains("aarch64") || n.contains("arm64")
            } else {
                n.contains("x64") || n.contains("x86_64") || n.contains("intel")
            }
        };
        // 先按架构精确命中 .dmg，再退回任意 .dmg。
        assets
            .iter()
            .find(|a| {
                let n = name_of(a);
                n.ends_with(".dmg") && arch_hit(&n)
            })
            .or_else(|| assets.iter().find(|a| name_of(a).ends_with(".dmg")))
    }
    #[cfg(target_os = "linux")]
    {
        let rules: [&dyn Fn(&str) -> bool; 4] = [
            &|n: &str| n.ends_with(".appimage"),
            &|n: &str| n.ends_with(".deb"),
            &|n: &str| n.ends_with(".rpm"),
            &|n: &str| n.ends_with(".tar.gz"),
        ];
        for rule in rules {
            if let Some(a) = assets.iter().find(|a| rule(&name_of(a))) {
                return Some(a);
            }
        }
        None
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (assets, name_of);
        None
    }
}

/// 从 GitHub Release JSON 里提取给前端展示的精简结构。
fn parse_release(release: &Value, current: &str) -> Value {
    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    let has_update = !latest.is_empty() && compare_versions(&latest, current) == Ordering::Greater;

    let assets: Vec<Value> = release
        .get("assets")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let name = a.get("name").and_then(Value::as_str)?;
                    Some(json!({
                        "name": name,
                        "size": a.get("size").and_then(Value::as_u64).unwrap_or(0),
                        "url": a.get("browser_download_url").and_then(Value::as_str).unwrap_or(""),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    // 按当前运行平台（含架构）挑选合适的安装包作为主下载按钮，
    // 避免把 Windows 的 .exe 推荐给 macOS / Linux 用户。找不到平台专属包时退回第一个资源。
    let name_of = |a: &&Value| a["name"].as_str().unwrap_or("").to_ascii_lowercase();
    let pick = pick_asset_for_current_platform(&assets, &name_of).or_else(|| assets.first());

    json!({
        "current": current,
        "latest": latest,
        "hasUpdate": has_update,
        "tag": tag,
        "title": release.get("name").and_then(Value::as_str).unwrap_or(""),
        "url": release.get("html_url").and_then(Value::as_str).unwrap_or(""),
        "notes": release.get("body").and_then(Value::as_str).unwrap_or(""),
        "publishedAt": release.get("published_at").and_then(Value::as_str).unwrap_or(""),
        "prerelease": release.get("prerelease").and_then(Value::as_bool).unwrap_or(false),
        "assets": assets,
        "downloadUrl": pick.map(|p| p["url"].clone()).unwrap_or(Value::Null),
        "downloadName": pick.map(|p| p["name"].clone()).unwrap_or(Value::Null),
    })
}

/// 检查更新（网络失败时返回 `{ok:false, error}`，不抛错，方便界面友好提示）。
pub async fn check() -> Value {
    let current = env!("CARGO_PKG_VERSION");
    let client = match net::client(settings::proxy().as_deref()) {
        Ok(c) => c,
        Err(e) => return json!({ "ok": false, "current": current, "error": e }),
    };
    let resp = client
        .get(api_latest_url())
        .header("Accept", "application/vnd.github+json")
        .send()
        .await;
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            return json!({
                "ok": false,
                "current": current,
                "error": format!("无法连接更新服务：{e}"),
            })
        }
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if status.as_u16() == 404 {
        return json!({
            "ok": false,
            "current": current,
            "error": "仓库尚未发布任何版本（GitHub Release 为空）",
        });
    }
    if !status.is_success() {
        let hint = if status.as_u16() == 403 || status.as_u16() == 429 {
            "（可能是请求过于频繁，请稍后再试）"
        } else {
            ""
        };
        return json!({
            "ok": false,
            "current": current,
            "error": format!("更新服务返回 HTTP {}{hint}", status.as_u16()),
        });
    }
    let release: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            return json!({ "ok": false, "current": current, "error": "更新服务返回了无法解析的内容" })
        }
    };
    let mut out = parse_release(&release, current);
    out["ok"] = json!(true);
    out["checkedAt"] = json!(chrono::Utc::now().timestamp_millis());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare_handles_numeric_not_lexical() {
        assert_eq!(compare_versions("0.10.0", "0.9.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.0.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("0.2.0", "0.2.1"), Ordering::Less);
        assert_eq!(compare_versions("v1.2.3", "1.2.3"), Ordering::Equal);
        assert_eq!(compare_versions("0.2.0-beta.1", "0.2.0"), Ordering::Less);
        assert_eq!(compare_versions("0.2.0", "0.2.0-beta.1"), Ordering::Greater);
    }

    #[test]
    fn parse_release_extracts_installer_and_update_flag() {
        let release = json!({
            "tag_name": "v0.3.0",
            "name": "Nexum 0.3.0",
            "html_url": "https://github.com/pityfool/Nexum/releases/tag/v0.3.0",
            "body": "changelog",
            "published_at": "2026-01-01T00:00:00Z",
            "assets": [
                {"name": "Nexum_0.3.0_x64_en-US.msi", "size": 10, "browser_download_url": "https://x/a.msi"},
                {"name": "Nexum_0.3.0_x64-setup.exe", "size": 20, "browser_download_url": "https://x/setup.exe"},
                {"name": "Nexum_0.3.0_aarch64.dmg", "size": 30, "browser_download_url": "https://x/aarch64.dmg"},
                {"name": "Nexum_0.3.0_x64.AppImage", "size": 40, "browser_download_url": "https://x/x64.AppImage"}
            ]
        });
        let out = parse_release(&release, "0.2.0");
        assert_eq!(out["hasUpdate"], true);
        assert_eq!(out["latest"], "0.3.0");
        // 主下载包按当前运行平台挑选，不会把 Windows 的 exe 推荐给 macOS / Linux。
        #[cfg(target_os = "windows")]
        assert_eq!(out["downloadName"], "Nexum_0.3.0_x64-setup.exe");
        #[cfg(target_os = "macos")]
        assert!(out["downloadName"].as_str().unwrap_or("").ends_with(".dmg"));
        #[cfg(target_os = "linux")]
        assert!(out["downloadName"].as_str().unwrap_or("").ends_with(".AppImage"));
        let same = parse_release(&release, "0.3.0");
        assert_eq!(same["hasUpdate"], false);
    }

    #[test]
    fn pick_asset_matches_current_platform() {
        let name_of = |a: &&Value| a["name"].as_str().unwrap_or("").to_ascii_lowercase();
        let assets = vec![
            json!({"name": "Nexum_1.0.0_x64_en-US.msi"}),
            json!({"name": "Nexum_1.0.0_x64-setup.exe"}),
            json!({"name": "Nexum_1.0.0_aarch64.dmg"}),
            json!({"name": "Nexum_1.0.0_x64.AppImage"}),
        ];
        let picked = pick_asset_for_current_platform(&assets, &name_of)
            .and_then(|a| a["name"].as_str())
            .unwrap_or("");
        #[cfg(target_os = "windows")]
        assert_eq!(picked, "Nexum_1.0.0_x64-setup.exe");
        #[cfg(target_os = "macos")]
        assert!(picked.ends_with(".dmg"));
        #[cfg(target_os = "linux")]
        assert!(picked.ends_with(".AppImage"));
    }
}
