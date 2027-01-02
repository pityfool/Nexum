//! WorkBuddy 数据根与登录态路径解析。
//!
//! 只覆盖本工具需要的最小集合：数据库、映射库、登录态文件、projects 目录。
//! 国内版数据根为 `~/.workbuddy`，国际版为 `~/.workbuddy-ai`。

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Cn,
    Ai,
}

impl Variant {
    pub fn as_str(self) -> &'static str {
        match self {
            Variant::Cn => "cn",
            Variant::Ai => "ai",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "ai" => Variant::Ai,
            _ => Variant::Cn,
        }
    }

    fn data_root_name(self) -> &'static str {
        match self {
            Variant::Cn => ".workbuddy",
            Variant::Ai => ".workbuddy-ai",
        }
    }

    fn auth_file_name(self) -> &'static str {
        match self {
            Variant::Cn => "workbuddy-desktop.info",
            Variant::Ai => "workbuddy-desktop-ai.info",
        }
    }

    pub fn data_root(self) -> PathBuf {
        home_dir().join(self.data_root_name())
    }

    /// 登录态文件：新版在 `<data_root>/auth/<name>`，旧版在 `<data_root>/<name>`。
    /// 两处都不存在时返回新路径（便于报错定位）。
    pub fn auth_file(self) -> PathBuf {
        let root = self.data_root();
        let nested = root.join("auth").join(self.auth_file_name());
        if nested.is_file() {
            return nested;
        }
        let flat = root.join(self.auth_file_name());
        if flat.is_file() {
            return flat;
        }
        nested
    }

    pub fn workbuddy_db(self) -> PathBuf {
        self.data_root().join("workbuddy.db")
    }
}

pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// 扫描数据根下所有 `edge-sync-mapping*.db`，返回版本号最大者。
/// 客户端版本演进会改文件名（实测 v2/v3/v4 并存），不能写死。
pub fn edge_sync_db(root: &PathBuf) -> PathBuf {
    let fallback = root.join("edge-sync-mapping.db");
    let mut best: Option<(u64, PathBuf)> = None;
    let Ok(read) = std::fs::read_dir(root) else {
        return fallback;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("edge-sync-mapping") || !name.ends_with(".db") {
            continue;
        }
        let version = name
            .strip_prefix("edge-sync-mapping")
            .and_then(|s| s.strip_suffix(".db"))
            .and_then(|mid| {
                if mid.is_empty() {
                    Some(0)
                } else {
                    mid.strip_prefix("-v").and_then(|d| d.parse::<u64>().ok())
                }
            })
            .unwrap_or(0);
        if path.is_file() && best.as_ref().is_none_or(|(v, _)| version >= *v) {
            best = Some((version, path));
        }
    }
    best.map(|(_, p)| p).unwrap_or(fallback)
}
