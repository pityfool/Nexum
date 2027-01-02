//! CodeBuddy 扩展目录、5.1 JSONL 路径与归属校验。

use std::path::{Path, PathBuf};

/// 扩展类来源在扩展数据根下的目录段（`VSCode` / `CodeBuddyIDE`），CLI 来源没有目录段。
pub(crate) fn ext_segment(source: &str) -> Option<&'static str> {
    match source.trim() {
        "vscode-ext" => Some("VSCode"),
        "codebuddy-ide" => Some("CodeBuddyIDE"),
        _ => None,
    }
}

pub(crate) fn unsupported_source_error(source: &str) -> String {
    format!("不支持的会话来源: {source}")
}

/// 对齐 VS Code `path.normalize(URI.file(p).fsPath)`：反斜杠、折叠重复分隔符、去尾部 `\`。
///
/// 关键：`URI.file(p).fsPath` 在 Windows 上会把盘符转小写（`E:\x` → `e:\x`），扩展的
/// `hashIdeMainWorkspace` 正是拿它的 md5 当历史目录名。若这里保留大写盘符，用户输入的
/// `E:\project\X` 会算出另一个哈希，迁移后的会话就落进扩展永远不会读取的目录里。
pub(crate) fn fs_path_norm(workspace: &str) -> String {
    let mut s = workspace.trim().replace('/', "\\");
    while s.contains("\\\\") {
        s = s.replace("\\\\", "\\");
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let lower = (bytes[0] as char).to_ascii_lowercase();
        s.replace_range(0..1, &lower.to_string());
    }
    s
}

/// 扩展历史目录的 `wsHash`：`md5(path.normalize(URI.file(ws).fsPath))`。
pub(crate) fn ext_workspace_hash(workspace: &str) -> String {
    crate::infrastructure::hashing::md5::md5_hex(fs_path_norm(workspace).as_bytes())
}

/// CLI / 插件 5.1 项目目录名：cwd 去掉 `:`，`\` 与 `/` 换成 `-`。
///
/// 先按 `fs_path_norm` 归一（盘符转小写、去尾分隔符），与插件 5.1 实际写出的目录名一致。
pub(crate) fn cli_project_dir_name(cwd: &str) -> String {
    fs_path_norm(cwd).replace(':', "").replace(['\\', '/'], "-")
}

/// 校验路径片段（工作区哈希 / 会话 id），避免拼接路径越出扩展数据目录。
pub(crate) fn safe_segment(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 200
        && !trimmed.starts_with('.')
        && !trimmed.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '|' | '*' | '?' | '"' | '<' | '>')
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtKey {
    pub(crate) uid: String,
    pub(crate) ns: String,
    pub(crate) ws: String,
    pub(crate) conv_id: String,
}

pub(crate) fn parse_ext_key(source: &str, session_key: &str) -> Result<ExtKey, String> {
    let key = session_key.trim();
    if key.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != 5 {
        return Err("会话 id 格式无效".to_string());
    }
    if !parts[0].is_empty() && parts[0] != source {
        return Err("会话来源与 id 不匹配".to_string());
    }
    let (uid, ns, ws, conv_id) = (parts[1], parts[2], parts[3], parts[4]);
    if uid.is_empty() || ns.is_empty() || ws.is_empty() || conv_id.is_empty() {
        return Err("会话 id 缺少定位信息".to_string());
    }
    if !safe_segment(uid) || !safe_segment(ws) || !safe_segment(conv_id) {
        return Err("会话 id 中的路径片段无效".to_string());
    }
    Ok(ExtKey {
        uid: uid.to_string(),
        ns: ns.to_string(),
        ws: ws.to_string(),
        conv_id: conv_id.to_string(),
    })
}

/// 扩展数据库路径：`<root>/<uid>/<VSCode|CodeBuddyIDE>/codebuddy.db`。
pub(crate) fn ext_db_path(root: &Path, source: &str, uid: &str) -> Result<PathBuf, String> {
    let segment = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;
    Ok(root.join(uid).join(segment).join("codebuddy.db"))
}

/// 历史会话目录：`<root>/<uid>/<seg>/<ns>/history/<ws>/<convId>`。
pub(crate) fn ext_conv_dir(root: &Path, source: &str, key: &ExtKey) -> Result<PathBuf, String> {
    let segment = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;
    Ok(root
        .join(&key.uid)
        .join(segment)
        .join(&key.ns)
        .join("history")
        .join(&key.ws)
        .join(&key.conv_id))
}

pub(crate) fn ext_ws_dir(root: &Path, source: &str, key: &ExtKey) -> Result<PathBuf, String> {
    Ok(ext_conv_dir(root, source, key)?
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default())
}

pub(crate) fn ext_index_path(root: &Path, source: &str, key: &ExtKey) -> Result<PathBuf, String> {
    Ok(ext_ws_dir(root, source, key)?.join("index.json"))
}

/// 插件 5.1（catalog 版）正文路径：`~/.codebuddy/projects/<cwd 编码>/<convId>.jsonl`。
pub(crate) fn ext_jsonl_path(cli_projects: &Path, workspace: &str, conv_id: &str) -> PathBuf {
    cli_projects
        .join(cli_project_dir_name(workspace))
        .join(format!("{conv_id}.jsonl"))
}

/// 按 convId 在 `~/.codebuddy/projects` 下查找 5.1 正文文件（不依赖是否知道工作区路径）。
/// 仅用于候选探测；所有读写归属敏感的场景必须经 [`resolve_ext_jsonl`] 校验。
pub(crate) fn find_ext_jsonl(cli_projects: &Path, conv_id: &str) -> Option<PathBuf> {
    let file_name = format!("{conv_id}.jsonl");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let dirs = std::fs::read_dir(cli_projects).ok()?;
    for d in dirs.flatten() {
        let path = d.path().join(&file_name);
        if !path.is_file() {
            continue;
        }
        let mtime = path
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
            best = Some((mtime, path));
        }
    }
    best.map(|(_, p)| p)
}

/// 按 `uid / workspace` 归属精确定位一条扩展会话的 5.1 正文。
///
/// 优先精确路径；仅当候选所在项目目录与预期目录名完全一致时才接受兜底命中
/// （兼容插件写入的 cwd 写法差异）。
pub(crate) fn resolve_ext_jsonl(
    cli_projects: &Path,
    workspace: Option<&str>,
    conv_id: &str,
) -> Option<PathBuf> {
    let ws = workspace?.trim();
    if ws.is_empty() || conv_id.is_empty() {
        return None;
    }
    let expected = ext_jsonl_path(cli_projects, ws, conv_id);
    if expected.is_file() {
        return Some(expected);
    }
    let expected_dir = cli_project_dir_name(ws);
    let candidate = find_ext_jsonl(cli_projects, conv_id)?;
    let parent_ok = candidate
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|n| n == expected_dir)
        .unwrap_or(false);
    parent_ok.then_some(candidate)
}
