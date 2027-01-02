//! 用系统默认方式打开链接或目录（不引入额外插件）。
//!
//! 只允许打开 http(s) 链接与本地目录，避免被当作任意命令执行入口。

use std::path::Path;
use std::process::Command;

pub fn open_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("只允许打开 http/https 链接".to_string());
    }
    open_target(url)
}

pub fn open_dir(path: &Path) -> Result<(), String> {
    let path = path.to_string_lossy().to_string();
    open_target(&path)
}

#[cfg(target_os = "windows")]
fn open_target(target: &str) -> Result<(), String> {
    // URL 交给协议处理器；目录交给资源管理器。
    let result = if target.starts_with("http://") || target.starts_with("https://") {
        Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", target])
            .spawn()
    } else {
        Command::new("explorer").arg(target).spawn()
    };
    result.map(|_| ()).map_err(|e| format!("打开失败：{e}"))
}

#[cfg(target_os = "macos")]
fn open_target(target: &str) -> Result<(), String> {
    Command::new("open")
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打开失败：{e}"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn open_target(target: &str) -> Result<(), String> {
    Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打开失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_http_urls() {
        assert!(open_url("file:///etc/passwd").is_err());
        assert!(open_url("javascript:alert(1)").is_err());
        assert!(open_url("cmd://calc").is_err());
    }
}
