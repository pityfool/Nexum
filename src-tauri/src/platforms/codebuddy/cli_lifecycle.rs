//! CodeBuddy CLI 会话的回收站生命周期：软删 / 恢复 / 彻底删除。
//!
//! - 软删：把 `<sid>.jsonl`、`<sid>.file-rollback.ndjson`、`<sid>/` 侧目录与
//!   `~/.codebuddy/file-history/<sid>/` 一并移入 `cli_trash_root/<proj>--<sid>--<now>/`，
//!   快照写入本地状态 `cliTrash[<复合 id>]`；中途失败回滚已搬移的项并清理回收站目录。
//! - 恢复：按快照里的 `dir` 把上述文件移回原位，任一失败回滚已搬移的项；目标已存在同名
//!   会话文件时先报错，不覆盖。恢复成功后移除 `cliTrash` 条目。
//! - 彻底删除：`env.backup_enabled` 为真时先把回收站目录或原始文件复制到
//!   `backup_dir`（由宿主 `delete_cli` 用 `new_backup_dir("cli-delete")` 生成），再删除；
//!   备份 / 删除单项失败记入 `warnings`，不中断整批。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::infrastructure::fs_store::{copy_path, move_path, remove_path};

use super::cli_ops::{
    cli_file_history_dir, cli_rollback_path, cli_session_path, cli_side_dir, parse_cli_key,
    CliKey, CliOpsEnv, SOURCE_CODEBUDDY_CLI,
};
use super::cli_read::{cli_auto_title, scan_cli_session, CliInfo};
use super::ext_ops::{composite_key, now_or_epoch, state_entry};
use super::paths::safe_segment;
use super::state::{load_local_state, save_local_state, state_get, state_remove};

/// 软删前生成的回收站元数据快照（文件已移走，列表用快照展示标题 / 时间 / 消息数）。
fn cli_trash_snapshot(key: &CliKey, info: &CliInfo, file: &Path, now: i64) -> Value {
    let auto_title = cli_auto_title(info);
    let custom_title = info.custom_title.clone().filter(|t| !t.is_empty());
    let created_at = if info.created_at > 0 {
        info.created_at
    } else {
        info.last_ts
    };
    let mtime = std::fs::metadata(file)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let last_message_at = if info.last_ts > 0 {
        info.last_ts
    } else {
        mtime
    };
    json!({
        "sid": key.sid,
        "proj": key.proj,
        "customTitle": custom_title,
        "rawTitle": auto_title,
        "workspace": info.cwd,
        "createdAt": created_at,
        "lastMessageAt": last_message_at,
        "messageCount": info.message_count,
        "type": "craft",
        "deletedAt": now,
    })
}

/// 软删一批 CLI 会话：逐条移动文件并写快照；已在回收站里的跳过，文件缺失时报错。
pub(crate) fn soft_delete_cli(env: &CliOpsEnv, keys: &[CliKey]) -> Result<Value, String> {
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let now = now_or_epoch();
    for key in keys {
        let id = composite_key(SOURCE_CODEBUDDY_CLI, "", &key.proj, "", &key.sid);
        if state.get("cliTrash").and_then(|m| m.get(&id)).is_some() {
            continue;
        }
        let file = cli_session_path(env, key);
        if !file.is_file() {
            return Err("会话不存在：CLI 会话记录文件不存在".to_string());
        }
        let info = scan_cli_session(&file);
        let mut snapshot = cli_trash_snapshot(key, &info, &file, now);
        let dir_name = format!("{}--{}--{}", key.proj, key.sid, now);
        let trash_dir = env.cli_trash_root.join(&dir_name);
        let mut moves: Vec<(PathBuf, PathBuf)> = vec![(file.clone(), trash_dir.join("session.jsonl"))];
        let rollback = cli_rollback_path(env, key);
        if rollback.is_file() {
            moves.push((rollback, trash_dir.join("session.file-rollback.ndjson")));
        }
        let side = cli_side_dir(env, key);
        if std::fs::symlink_metadata(&side).is_ok() {
            moves.push((side, trash_dir.join("side")));
        }
        if let Some(fh) = cli_file_history_dir(env, &key.sid) {
            if std::fs::symlink_metadata(&fh).is_ok() {
                moves.push((fh, trash_dir.join("file-history")));
            }
        }
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut failed: Option<String> = None;
        for (src, dst) in &moves {
            match move_path(src, dst) {
                Ok(()) => done.push((src.clone(), dst.clone())),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failed {
            for (src, dst) in done.into_iter().rev() {
                let _ = move_path(&dst, &src);
            }
            let _ = remove_path(&trash_dir);
            return Err(format!("移入回收站失败：{e}"));
        }
        snapshot["dir"] = Value::String(dir_name);
        *state_entry(&mut state, "cliTrash", &id) = snapshot;
        state_dirty = true;
        changed += 1;
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({ "ok": true, "changed": changed }))
}

/// 从回收站恢复一批 CLI 会话（按快照 `dir` 定位；批内按复合 id 去重）。
pub(crate) fn restore_cli(env: &CliOpsEnv, session_keys: &[String]) -> Result<Value, String> {
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_cli_key(raw)?;
        let id = composite_key(SOURCE_CODEBUDDY_CLI, "", &key.proj, "", &key.sid);
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(entry) = state
            .get("cliTrash")
            .and_then(|m| m.get(&id))
            .cloned()
        else {
            return Err("回收站里没有这条 CLI 会话，无法恢复".to_string());
        };
        let dir_name = entry.get("dir").and_then(|v| v.as_str()).unwrap_or("");
        if dir_name.is_empty() || !safe_segment(dir_name) {
            return Err("回收站记录损坏，无法恢复".to_string());
        }
        let trash_dir = env.cli_trash_root.join(dir_name);
        let target_file = cli_session_path(env, &key);
        if target_file.exists() {
            return Err(format!(
                "无法恢复：原位置已存在同名会话文件（{}）",
                target_file.display()
            ));
        }
        let mut moves: Vec<(PathBuf, PathBuf)> = vec![
            (trash_dir.join("session.jsonl"), target_file),
            (
                trash_dir.join("session.file-rollback.ndjson"),
                cli_rollback_path(env, &key),
            ),
            (trash_dir.join("side"), cli_side_dir(env, &key)),
        ];
        if let Some(fh) = cli_file_history_dir(env, &key.sid) {
            moves.push((trash_dir.join("file-history"), fh));
        }
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut failed: Option<String> = None;
        for (src, dst) in &moves {
            if std::fs::symlink_metadata(src).is_err() {
                continue;
            }
            match move_path(src, dst) {
                Ok(()) => done.push((src.clone(), dst.clone())),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failed {
            for (src, dst) in done.into_iter().rev() {
                let _ = move_path(&dst, &src);
            }
            return Err(format!("恢复会话文件失败：{e}"));
        }
        let _ = remove_path(&trash_dir);
        state_remove(&mut state, "cliTrash", &id);
        state_dirty = true;
        changed += 1;
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({ "ok": true, "changed": changed }))
}

/// 彻底删除一批 CLI 会话：备份（受 `env.backup_enabled` 控制）后移除回收站目录或原始文件，
/// 并清理本地状态里的置顶 / 回收站条目；单项失败记 `warnings` 不中断整批。
pub(crate) fn hard_delete_cli(
    env: &CliOpsEnv,
    keys: &[CliKey],
    backup_dir: &Path,
) -> Result<Value, String> {
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let mut files_removed = 0usize;
    let mut warnings: Vec<String> = Vec::new();
    let mut backup_path: Option<String> = None;
    let do_backup = env.backup_enabled;
    for key in keys {
        let id = composite_key(SOURCE_CODEBUDDY_CLI, "", &key.proj, "", &key.sid);
        let trashed = state.get("cliTrash").and_then(|m| m.get(&id)).cloned();
        let file = cli_session_path(env, key);
        if trashed.is_none() && !file.is_file() {
            if state_get(&state, "sessions", &id).is_some() {
                state_remove(&mut state, "sessions", &id);
                state_dirty = true;
                changed += 1;
                continue;
            }
            return Err("会话不存在：CLI 会话记录文件不存在".to_string());
        }
        let dest = backup_dir.join(format!("{}--{}", key.proj, key.sid));
        if do_backup {
            std::fs::create_dir_all(backup_dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
            if backup_path.is_none() {
                backup_path = Some(dest.to_string_lossy().to_string());
            }
        }
        if let Some(t) = &trashed {
            let dir_name = t.get("dir").and_then(|v| v.as_str()).unwrap_or("");
            if !dir_name.is_empty() && safe_segment(dir_name) {
                let trash_dir = env.cli_trash_root.join(dir_name);
                if trash_dir.exists() {
                    if do_backup {
                        if let Err(e) = copy_path(&trash_dir, &dest) {
                            warnings.push(format!("会话 {} 备份失败：{e}", key.sid));
                        }
                    }
                    match remove_path(&trash_dir) {
                        Ok(()) => files_removed += 1,
                        Err(e) => warnings.push(format!(
                            "会话 {} 的回收站文件删除失败：{e}",
                            key.sid
                        )),
                    }
                }
            }
            state_remove(&mut state, "cliTrash", &id);
            state_dirty = true;
        } else {
            let rollback = cli_rollback_path(env, key);
            let side = cli_side_dir(env, key);
            let mut items: Vec<(PathBuf, &str)> = vec![
                (file.clone(), "session.jsonl"),
                (rollback, "session.file-rollback.ndjson"),
                (side, "side"),
            ];
            let fh = cli_file_history_dir(env, &key.sid);
            if let Some(fh) = &fh {
                items.push((fh.clone(), "file-history"));
            }
            for (src, name) in items {
                if std::fs::symlink_metadata(&src).is_err() {
                    continue;
                }
                if do_backup {
                    let dst = dest.join(name);
                    if let Err(e) = copy_path(&src, &dst) {
                        warnings.push(format!("会话 {} 的 {} 备份失败：{e}", key.sid, name));
                    }
                }
                match remove_path(&src) {
                    Ok(()) => files_removed += 1,
                    Err(e) => warnings.push(format!(
                        "会话 {} 的 {} 删除失败：{e}",
                        key.sid, name
                    )),
                }
            }
        }
        if state_remove(&mut state, "sessions", &id) {
            state_dirty = true;
        }
        changed += 1;
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({
        "ok": true,
        "changed": changed,
        "filesRemoved": files_removed,
        "backup": backup_path,
        "warnings": warnings,
    }))
}
