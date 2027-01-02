//! 登录态读取：只取当前账号 uid，不写 token。
//!
//! 与 WorkBuddy 官方口径一致：存在退出标记（`<auth_file>.logged-out`）时视为未登录，
//! 即使残留旧的 `.info` 文件。写入侧见 `auth_file.rs`。

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::platforms::workbuddy::paths::Variant;

/// 官方退出标记：在完整认证文件名后追加 `.logged-out` 后缀
/// （不能替换 `.info` 扩展名，WorkBuddy 是按完整文件名 + 后缀判断的）。
pub fn logout_marker_path(auth_file: &Path) -> PathBuf {
    let mut marker = auth_file.as_os_str().to_os_string();
    marker.push(".logged-out");
    PathBuf::from(marker)
}

/// 当前登录账号 uid（无登录态返回 None）。
pub fn current_uid(variant: Variant) -> Option<String> {
    current_uid_at(&variant.auth_file())
}

pub fn current_uid_at(auth_file: &Path) -> Option<String> {
    // 退出标记：客户端登出后残留旧文件，不能再当成已登录。
    if logout_marker_path(auth_file).exists() {
        return None;
    }
    let text = std::fs::read_to_string(auth_file).ok()?;
    let root: Value = serde_json::from_str(&text).ok()?;
    snapshot_account_uid(&root)
}

/// 从官方登录态根对象提取当前账号 uid（`account.uid` 优先，兼容根级 uid / account.id）。
pub fn snapshot_account_uid(root: &Value) -> Option<String> {
    let pick = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    root.get("account")
        .and_then(|a| pick(a, "uid"))
        .or_else(|| pick(root, "uid"))
        .or_else(|| root.get("account").and_then(|a| pick(a, "id")))
        .or_else(|| pick(root, "id"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn logout_marker_appends_suffix_not_replaces_extension() {
        let p = Path::new("/x/auth/workbuddy-desktop.info");
        let m = logout_marker_path(p);
        assert_eq!(
            m.file_name().unwrap().to_str().unwrap(),
            "workbuddy-desktop.info.logged-out"
        );
    }

    #[test]
    fn snapshot_uid_prefers_account_uid() {
        let root = json!({"account": {"uid": "u-1", "id": "other"}, "uid": "root-uid"});
        assert_eq!(snapshot_account_uid(&root).as_deref(), Some("u-1"));
        let root2 = json!({"uid": "root-uid"});
        assert_eq!(snapshot_account_uid(&root2).as_deref(), Some("root-uid"));
        let root3 = json!({"account": {"uid": "  "}});
        assert_eq!(snapshot_account_uid(&root3), None);
    }
}
