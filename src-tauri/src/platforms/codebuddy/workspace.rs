//! CodeBuddy 工作区身份、消息提示改写与数据库工作区列更新。

use std::path::Path;

use rusqlite::params;
use serde_json::Value;

use super::legacy::{db_err, next_revision, EXT_UPDATED_BY};
use super::paths::{fs_path_norm, ExtKey};
use super::sqlite::{in_transaction, open_rw};

fn percent_encode_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.as_bytes() {
        let c = *b;
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn has_uri_scheme(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !b[0].is_ascii_alphabetic() {
        return false;
    }
    let mut i = 1usize;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'+' | b'-' | b'.')) {
        i += 1;
    }
    b.len() > i + 2 && &b[i..i + 3] == b"://"
}

/// 本地路径 → `file:///` URI（盘符大写、冒号编码为 `%3A`，与扩展 `legacyPathToUri` 一致）。
pub(crate) fn path_to_file_uri(path: &str) -> Result<String, String> {
    let normalized = path.trim().replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("//") {
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        let host = parts.next().ok_or_else(|| "工作区路径无效".to_string())?;
        let segs: Vec<String> = parts.map(percent_encode_segment).collect();
        if segs.is_empty() {
            return Err("工作区路径无效".to_string());
        }
        return Ok(format!("file://{host}/{}", segs.join("/")));
    }
    let bytes = normalized.as_bytes();
    let drive = if normalized.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        Some(bytes[0].to_ascii_uppercase() as char)
    } else {
        None
    };
    if drive.is_none() && !normalized.starts_with('/') {
        return Err("工作区路径必须是绝对路径".to_string());
    }
    let body = if drive.is_some() {
        &normalized[2..]
    } else {
        normalized.as_str()
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(d) = drive {
        parts.push(percent_encode_segment(&format!("{d}:")));
    }
    for seg in body.split('/').filter(|s| !s.is_empty()) {
        parts.push(percent_encode_segment(seg));
    }
    if parts.is_empty() {
        return Err("工作区路径无效".to_string());
    }
    Ok(format!("file:///{}", parts.join("/")))
}

/// 兼容扩展 `resolveCatalogWorkspaceIdentity` 的四个字段：
/// `(workspaceKey, workspaceUri, workspaceAuthority, workspaceDisplayName)`。
pub(crate) fn workspace_identity(
    workspace: &str,
) -> Result<(String, String, Option<String>, String), String> {
    let trimmed = workspace.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return Err("工作区路径无效".to_string());
    }
    let uri = if has_uri_scheme(trimmed) {
        trimmed.to_string()
    } else {
        path_to_file_uri(trimmed)?
    };
    let after = uri.split("://").nth(1).unwrap_or("");
    let host = after.split('/').next().unwrap_or("");
    let authority = if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        None
    } else {
        Some(host.to_string())
    };
    let last = uri
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(percent_decode)
        .unwrap_or_else(|| uri.clone());
    let display = if last.is_empty() { uri.clone() } else { last };
    Ok((format!("uri-v1:{uri}"), uri, authority, display))
}

/// 递归改写 JSON 字符串值里的 `Workspace Folder:` 行（其余内容原样保留）。
///
/// 扩展把会话的工作目录以 `Workspace Folder: <path>` 的形式嵌在消息正文的
/// `<user_info>` 上下文块里（`message` 字段还被二次 JSON 编码成字符串）。
pub(crate) fn rewrite_workspace_hint_in_json(
    value: &mut Value,
    from_norm: Option<&str>,
    to: &str,
) -> bool {
    match value {
        Value::String(s) => {
            // 扩展把 message 二次编码成字符串，先尝试把它当内嵌 JSON 递归展开。
            let trimmed = s.trim_start();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                if let Ok(mut inner) = serde_json::from_str::<Value>(s) {
                    if rewrite_workspace_hint_in_json(&mut inner, from_norm, to) {
                        if let Ok(ser) = serde_json::to_string(&inner) {
                            *s = ser;
                            return true;
                        }
                    }
                }
            }
            if let Some(ns) = rewrite_workspace_hint_in_str(s, from_norm, to) {
                *s = ns;
                return true;
            }
            false
        }
        Value::Array(arr) => {
            let mut changed = false;
            for v in arr.iter_mut() {
                changed |= rewrite_workspace_hint_in_json(v, from_norm, to);
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for (_, v) in map.iter_mut() {
                changed |= rewrite_workspace_hint_in_json(v, from_norm, to);
            }
            changed
        }
        _ => false,
    }
}

/// 字符串级改写：把 `Workspace Folder:` 行的值换成新路径。
/// `from_norm` 为 Some 时仅当当前值等于旧工作区才改写；None 时该行统一改为新路径。
/// 行终止符兼容真实换行 `\n` 与字面量 `\n`（双引号转义后的两字符）。
pub(crate) fn rewrite_workspace_hint_in_str(
    s: &str,
    from_norm: Option<&str>,
    to: &str,
) -> Option<String> {
    let needle = "Workspace Folder:";
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut changed = false;
    while let Some(pos) = rest.find(needle) {
        out.push_str(&rest[..pos + needle.len()]);
        let after = &rest[pos + needle.len()..];
        let spaces = after.len() - after.trim_start_matches(' ').len();
        out.push_str(&after[..spaces]);
        let val_rest = &after[spaces..];
        let (val, term, consumed) = split_value_line(val_rest);
        let matches = !val.is_empty()
            && fs_path_norm(val) != fs_path_norm(to)
            && from_norm
                .map(|f| fs_path_norm(val).eq_ignore_ascii_case(f))
                .unwrap_or(true);
        if matches {
            out.push_str(to);
            changed = true;
        } else {
            out.push_str(val);
        }
        out.push_str(term);
        rest = &val_rest[consumed..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// 从 `Workspace Folder:` 之后切出 (值, 终止符, 已消费长度)。
fn split_value_line(s: &str) -> (&str, &str, usize) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            return (&s[..i], "\n", i + 1);
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == b'n' {
            return (&s[..i], &s[i..i + 2], i + 2);
        }
        i += 1;
    }
    (s, "", s.len())
}

/// 改写某条会话正文目录里所有消息文件的工作区提示（`Workspace Folder:`）。
/// 返回改写的文件数。只处理能解析为 JSON 的 `*.json`，出错的文件跳过不阻塞迁移。
pub(crate) fn rewrite_conv_message_workspace(
    conv_dir: &Path,
    from_ws: Option<&str>,
    to_ws: &str,
) -> usize {
    if !conv_dir.is_dir() {
        return 0;
    }
    let from_norm = from_ws.map(fs_path_norm);
    let msgs_dir = conv_dir.join("messages");
    let dir = if msgs_dir.is_dir() {
        msgs_dir
    } else {
        conv_dir.to_path_buf()
    };
    let mut count = 0usize;
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if rewrite_workspace_hint_in_json(&mut value, from_norm.as_deref(), to_ws) {
            let serialized = match serde_json::to_string(&value) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let tmp = path.with_extension("json.nexum-tmp");
            if std::fs::write(&tmp, serialized).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                count += 1;
            }
        }
    }
    count
}

/// 改写 `conversations` 的工作区五列，保持乐观锁语义（head_revision +1）。
///
/// 返回受影响行数。`affected == 0` 表示这条会话只存在于历史索引、`codebuddy.db`
/// 里并没有对应行——这是正常情况，调用方据此给出提示即可。
pub(crate) fn update_ext_workspace_columns(
    db_path: &Path,
    key: &ExtKey,
    new_ws: &str,
) -> Result<usize, String> {
    let conn = open_rw(db_path)?;
    let (wkey, wuri, wauth, wdisplay) = workspace_identity(new_ws)?;
    in_transaction(&conn, || {
        let rev = next_revision(&conn)?;
        let affected = conn
            .execute(
                "UPDATE conversations SET workspace = ?1, workspace_key = ?2, workspace_uri = ?3, \
                 workspace_authority = ?4, workspace_display_name = ?5, revision = ?6, \
                 updated_by = ?7 WHERE id = ?8 AND user_id = ?9",
                params![
                    new_ws,
                    wkey,
                    wuri,
                    wauth,
                    wdisplay,
                    rev,
                    EXT_UPDATED_BY,
                    key.conv_id,
                    key.uid
                ],
            )
            .map_err(db_err)?;
        Ok(affected)
    })
}
