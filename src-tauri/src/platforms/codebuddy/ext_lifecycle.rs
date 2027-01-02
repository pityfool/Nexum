//! CodeBuddy 扩展会话的生命周期编排：软删、恢复与彻底删除。
//!
//! - 软删：目录记录写 `deleted_at`；旧版仅索引会话从历史索引摘除，原始条目暂存本地状态。
//!   批量逐条容错并回报 `failed`，不中断整批。
//! - 恢复：目录记录清 `deleted_at` / `archived_at`；旧版仅索引会话从本地暂存写回历史索引。
//! - 彻底删除：先备份（受 `backup_enabled` 控制）再清理数据库行与关联表、历史索引、本地状态、
//!   历史正文目录，以及按 `uid / workspace` 归属定位的 5.1 jsonl 正文与配套文件。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::infrastructure::fs_store::{copy_path, remove_path};

use super::ext_ops::{composite_key, now_or_epoch, state_entry, ExtOpsEnv};
use super::ext_write::open_ext_write;
use super::index::{remove_conv_from_index, remove_conv_entry_from_index, write_json_atomic};
use super::legacy::{
    db_err, fetch_ext_row, inspect_ext_conv, next_revision, read_json, EXT_UPDATED_BY,
};
use super::migrate::{backup_ext_db, purge_ext_references};
use super::paths::{
    ext_conv_dir, ext_db_path, ext_index_path, parse_ext_key, resolve_ext_jsonl, ExtKey,
};
use super::sqlite::{in_transaction, open_rw};
use super::state::{load_local_state, save_local_state, state_get, state_remove};

/// 批量删除扩展会话：`hard = false` 软删（可恢复），`hard = true` 先备份再彻底删除。
pub(crate) fn delete_ext(
    env: &ExtOpsEnv,
    source: &str,
    session_keys: &[String],
    hard: bool,
) -> Result<Value, String> {
    if session_keys.is_empty() {
        return Err("没有选中会话".to_string());
    }
    let mut keys: Vec<ExtKey> = Vec::with_capacity(session_keys.len());
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_ext_key(source, raw)?;
        if seen.insert(format!("{}|{}|{}|{}", key.uid, key.ns, key.ws, key.conv_id)) {
            keys.push(key);
        }
    }
    if hard {
        let backup_dir = env.new_backup_dir("ext-delete");
        hard_delete_ext(env, source, &keys, &backup_dir)
    } else {
        soft_delete_ext(env, source, &keys)
    }
}

pub(crate) fn soft_delete_ext(
    env: &ExtOpsEnv,
    source: &str,
    keys: &[ExtKey],
) -> Result<Value, String> {
    let root = env.ext_root()?;
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let mut failed: Vec<String> = Vec::new();
    let now = now_or_epoch();
    for key in keys {
        // P1：逐条容错，单条异常不得中断整批导致「前面已改 db、本地状态未落盘」的部分生效
        let one: Result<(), String> = (|| {
            let ctx = inspect_ext_conv(root, source, key)?;
            if let Some((conn, row)) = open_ext_write(root, source, key, &ctx, &env.cli_projects)? {
                if row.deleted_at.is_some() {
                    return Ok(());
                }
                let did = in_transaction(&conn, || {
                    let rev = next_revision(&conn)?;
                    let changes = conn
                        .execute(
                            "UPDATE conversations SET deleted_at = ?1, revision = ?2, updated_by = ?3 \
                             WHERE id = ?4 AND user_id = ?5 AND deleted_at IS NULL AND revision = ?6",
                            params![now, rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                        )
                        .map_err(db_err)?;
                    if changes != 1 {
                        return Err("会话已被其他程序修改，请刷新后重试".to_string());
                    }
                    Ok(true)
                })?;
                if did {
                    changed += 1;
                }
                return Ok(());
            }
            // 旧版仅索引会话：从历史索引摘除，原始条目暂存到本地状态
            let session_key = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
            let already_deleted = state_get(&state, "sessions", &session_key)
                .and_then(|v| v.get("deletedAt"))
                .and_then(|v| v.as_i64())
                .is_some();
            if already_deleted {
                return Ok(());
            }
            let stash = remove_conv_entry_from_index(root, source, key)?;
            let stash = stash.unwrap_or_else(|| {
                json!({
                    "id": key.conv_id,
                    "name": ctx.name,
                    "createdAt": ctx.created_at,
                    "lastMessageAt": ctx.last_message_at,
                    "type": ctx.kind,
                })
            });
            let entry = state_entry(&mut state, "sessions", &session_key);
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("stash".to_string(), stash);
                obj.insert("deletedAt".to_string(), json!(now));
            }
            state_dirty = true;
            changed += 1;
            Ok(())
        })();
        if let Err(e) = one {
            failed.push(format!("会话处理失败：{e}"));
        }
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({
        "ok": failed.is_empty(),
        "changed": changed,
        "failed": failed,
    }))
}

/// 备份单个历史索引文件（受 `backup_enabled` 控制；关闭时不建目录、返回 `Ok(None)`）。
fn backup_file(
    src: &Path,
    backup_dir: &Path,
    name: &str,
    backup_enabled: bool,
) -> Result<Option<PathBuf>, String> {
    if !backup_enabled {
        return Ok(None);
    }
    std::fs::create_dir_all(backup_dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    let dest = backup_dir.join(name);
    std::fs::copy(src, &dest).map_err(|e| format!("备份文件失败：{e}"))?;
    Ok(Some(dest))
}

pub(crate) fn hard_delete_ext(
    env: &ExtOpsEnv,
    source: &str,
    keys: &[ExtKey],
    backup_dir: &Path,
) -> Result<Value, String> {
    let root = env.ext_root()?;
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut backed_up: HashSet<String> = HashSet::new();
    let mut backup_path: Option<String> = None;
    let mut changed = 0usize;
    let mut files_removed = 0usize;
    let mut warnings: Vec<String> = Vec::new();

    for key in keys {
        let ctx = inspect_ext_conv(root, source, key);
        let dbp = ext_db_path(root, source, &key.uid)?;
        let conv_dir = ext_conv_dir(root, source, key)?;
        let session_key = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
        let state_entry_exists = state_get(&state, "sessions", &session_key)
            .map(|v| v.as_object().map(|o| !o.is_empty()).unwrap_or(false))
            .unwrap_or(false);
        // P0：5.1 正文必须按当前 uid / workspace 归属定位，防止同 cid 的 CLI 或其它工作区文件被误删
        let db_workspace = if dbp.is_file() {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            Connection::open_with_flags(&dbp, flags).ok()
        } else {
            None
        }
        .and_then(|conn| fetch_ext_row(&conn, &key.uid, &key.conv_id).ok().flatten())
        .and_then(|row| row.workspace);
        let jsonl = resolve_ext_jsonl(
            &env.cli_projects,
            db_workspace
                .as_deref()
                .or_else(|| ctx.as_ref().ok().and_then(|c| c.workspace.as_deref())),
            &key.conv_id,
        );
        if ctx.is_err()
            && !dbp.is_file()
            && !conv_dir.is_dir()
            && jsonl.is_none()
            && !state_entry_exists
        {
            return Err("会话不存在：扩展历史目录中没有找到这条会话".to_string());
        }
        let mut existed = false;
        if dbp.is_file() {
            let conn = open_rw(&dbp)?;
            if fetch_ext_row(&conn, &key.uid, &key.conv_id)?.is_some() {
                if backed_up.insert(key.uid.clone()) {
                    if let Some(path) =
                        backup_ext_db(root, source, &key.uid, backup_dir, env.backup_enabled)?
                    {
                        backup_path = Some(path.to_string_lossy().to_string());
                    }
                }
                in_transaction(&conn, || {
                    purge_ext_references(&conn, &key.uid, &key.conv_id)
                })?;
                existed = true;
            }
        }
        // 备份并清理历史索引条目
        let index_path = ext_index_path(root, source, key)?;
        if index_path.is_file() {
            let name = format!("index-{}-{}.json", key.ws, key.conv_id);
            match backup_file(&index_path, backup_dir, &name, env.backup_enabled) {
                Ok(Some(path)) => {
                    if backup_path.is_none() {
                        backup_path = Some(path.to_string_lossy().to_string());
                    }
                }
                Ok(None) => {}
                Err(e) => warnings.push(format!("会话 {} 的历史索引备份失败：{e}", key.conv_id)),
            }
        }
        match remove_conv_from_index(root, source, key) {
            Ok(true) => existed = true,
            Ok(false) => {}
            Err(e) => warnings.push(format!("会话 {} 的索引清理失败：{e}", key.conv_id)),
        }
        // 清理本地状态（自定义标题 / 置顶 / 回收站暂存）
        if state_remove(&mut state, "sessions", &session_key) {
            state_dirty = true;
            if state_entry_exists {
                existed = true;
            }
        }
        // 删除本地历史会话目录
        let dir_exists =
            ctx.as_ref().map(|c| c.conv_dir_exists).unwrap_or(false) || conv_dir.is_dir();
        if dir_exists {
            match std::fs::symlink_metadata(&conv_dir) {
                Ok(meta) if meta.file_type().is_dir() && !meta.file_type().is_symlink() => {
                    match std::fs::remove_dir_all(&conv_dir) {
                        Ok(()) => {
                            files_removed += 1;
                            existed = true;
                        }
                        Err(e) => warnings.push(format!(
                            "会话 {} 的本地历史目录删除失败：{e}",
                            key.conv_id
                        )),
                    }
                }
                Ok(_) => warnings.push(format!("会话 {} 的本地历史路径不是普通目录，已跳过", key.conv_id)),
                Err(_) => {}
            }
        }
        // 5.1 正文：`~/.codebuddy/projects/<cwd 编码>/<convId>.jsonl` 及其配套文件
        if let Some(jsonl) = jsonl {
            if env.backup_enabled {
                let dst = backup_dir.join("cli").join(format!("{}.jsonl", key.conv_id));
                if let Err(e) = copy_path(&jsonl, &dst) {
                    warnings.push(format!("会话 {} 的 5.1 正文备份失败：{e}", key.conv_id));
                }
            }
            match remove_path(&jsonl) {
                Ok(()) => {
                    files_removed += 1;
                    existed = true;
                }
                Err(e) => warnings.push(format!("会话 {} 的 5.1 正文删除失败：{e}", key.conv_id)),
            }
            let rollback = jsonl.with_file_name(format!("{}.file-rollback.ndjson", key.conv_id));
            if rollback.is_file() {
                let _ = remove_path(&rollback);
            }
            if let Some(parent) = jsonl.parent() {
                let side = parent.join(&key.conv_id);
                if side.is_dir() {
                    let _ = remove_path(&side);
                }
            }
        }
        if existed {
            changed += 1;
        }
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

/// 从回收站恢复扩展会话。
pub(crate) fn restore_ext(
    env: &ExtOpsEnv,
    source: &str,
    session_keys: &[String],
) -> Result<Value, String> {
    if session_keys.is_empty() {
        return Err("没有选中会话".to_string());
    }
    let root = env.ext_root()?;
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;
    let mut changed = 0usize;
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_ext_key(source, raw)?;
        if !seen.insert(format!("{}|{}|{}|{}", key.uid, key.ns, key.ws, key.conv_id)) {
            continue;
        }
        let dbp = ext_db_path(root, source, &key.uid)?;
        if dbp.is_file() {
            let conn = open_rw(&dbp)?;
            if let Some(row) = fetch_ext_row(&conn, &key.uid, &key.conv_id)? {
                if row.deleted_at.is_none() {
                    continue;
                }
                let did = in_transaction(&conn, || {
                    let rev = next_revision(&conn)?;
                    let changes = conn
                        .execute(
                            "UPDATE conversations SET deleted_at = NULL, archived_at = NULL, \
                             revision = ?1, updated_by = ?2 \
                             WHERE id = ?3 AND user_id = ?4 AND deleted_at IS NOT NULL \
                             AND revision = ?5",
                            params![rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                        )
                        .map_err(db_err)?;
                    if changes != 1 {
                        return Err("会话已被其它程序修改，请刷新后重试".to_string());
                    }
                    Ok(true)
                })?;
                if did {
                    changed += 1;
                }
                continue;
            }
        }
        // 旧版仅索引会话：从本地状态取回暂存条目写回历史索引
        let session_key = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
        let deleted = state_get(&state, "sessions", &session_key)
            .and_then(|v| v.get("deletedAt"))
            .and_then(|v| v.as_i64());
        if deleted.is_none() {
            continue;
        }
        let stash = state_get(&state, "sessions", &session_key)
            .and_then(|v| v.get("stash"))
            .cloned();
        if let Some(stash) = stash {
            let index_path = ext_index_path(root, source, &key)?;
            let Some(mut index) = read_json(&index_path) else {
                return Err("找不到扩展历史索引文件，无法恢复会话".to_string());
            };
            let Some(convs) = index.get_mut("conversations").and_then(|v| v.as_array_mut()) else {
                return Err("扩展历史索引格式无效，无法恢复会话".to_string());
            };
            if !convs
                .iter()
                .any(|c| c.get("id").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()))
            {
                convs.push(stash);
            }
            let current_empty = index
                .get("current")
                .and_then(|v| v.as_str())
                .map(|s| s.is_empty())
                .unwrap_or(true);
            if current_empty {
                if let Some(obj) = index.as_object_mut() {
                    obj.insert("current".to_string(), Value::String(key.conv_id.clone()));
                }
            }
            write_json_atomic(&index_path, &index)?;
        }
        let entry = state_entry(&mut state, "sessions", &session_key);
        if let Some(obj) = entry.as_object_mut() {
            obj.remove("deletedAt");
            obj.remove("stash");
        }
        state_dirty = true;
        changed += 1;
    }
    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    Ok(json!({ "ok": true, "changed": changed }))
}
