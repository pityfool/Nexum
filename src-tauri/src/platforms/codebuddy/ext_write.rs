//! CodeBuddy 扩展会话的更新编排（重命名 / 置顶）与扩展目录写入辅助。
//!
//! 写入策略与扩展 catalog 命令保持一致：
//! - 目录里有记录（或能确定工作区路径、可按扩展导入格式补建记录）时写 `codebuddy.db`：
//!   先递增 `catalog_metadata.head_revision`、按旧 `revision` 做条件更新、`updated_by = nexum`；
//! - 旧版仅索引会话（没有目录记录、也无法确定工作区路径）直接改 `<ws>/index.json`
//!   （`name` / `nameSource: "user"`），自定义标题、置顶与回收站暂存记在本地状态文件。

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::ext_ops::{composite_key, state_entry, ExtOpsEnv};
use super::index::write_json_atomic;
use super::legacy::{
    db_err, fetch_ext_row, inspect_ext_conv, next_revision, read_json, truncate_chars,
    ExtConvCtx, ExtDbMeta, EXT_IDE_MAIN_RUNTIME_PROVIDER, EXT_UPDATED_BY, MAX_EXT_TITLE_CHARS,
};
use super::migrate::EXT_V51_JSONL_RUNTIME_PROVIDER;
use super::paths::{
    ext_db_path, ext_index_path, parse_ext_key, resolve_ext_jsonl, ExtKey,
};
use super::sqlite::{in_transaction, open_rw};
use super::state::{load_local_state, save_local_state, state_get};
use super::workspace::workspace_identity;

fn validate_title(title: &str, max_chars: usize) -> Result<String, String> {
    let trimmed = title.trim();
    if trimmed.chars().count() > max_chars {
        return Err(format!("标题不能超过 {max_chars} 个字符"));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("标题不能包含换行或控制字符".to_string());
    }
    Ok(trimmed.to_string())
}

fn parse_title_patch(patch: &Value, max_chars: usize) -> Result<Option<Option<String>>, String> {
    match patch.get("title") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => {
            let clean = validate_title(s, max_chars)?;
            Ok(Some((!clean.is_empty()).then_some(clean)))
        }
        Some(_) => Err("标题参数无效".to_string()),
    }
}

fn parse_pin_patch(patch: &Value) -> Result<Option<bool>, String> {
    match patch.get("pin") {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err("置顶参数无效".to_string()),
    }
}

/// 读取已有目录记录；旧版只在历史索引里的会话按扩展导入格式补一条（需要工作区路径）。
fn ensure_ext_row(
    conn: &Connection,
    key: &ExtKey,
    ctx: &ExtConvCtx,
    runtime_provider: &str,
) -> Result<ExtDbMeta, String> {
    if let Some(row) = fetch_ext_row(conn, &key.uid, &key.conv_id)? {
        return Ok(row);
    }
    let workspace = ctx
        .workspace
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            "无法确定这条会话的工作区路径（历史记录里缺少工作区信息），暂时不能写入扩展会话目录".to_string()
        })?;
    let (wkey, wuri, wauth, wdisplay) = workspace_identity(&workspace)?;
    let now = super::now_ms();
    let created = if ctx.created_at > 0 { ctx.created_at } else { now };
    let last = if ctx.last_message_at > 0 {
        ctx.last_message_at
    } else {
        created
    };
    let kind = if ctx.kind.trim().is_empty() {
        "craft"
    } else {
        ctx.kind.trim()
    };
    let name = truncate_chars(ctx.name.trim(), MAX_EXT_TITLE_CHARS);
    let rev = next_revision(conn)?;
    conn.execute(
        "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
         workspace_authority, workspace_display_name, type, title, custom_title, created_at, \
         last_message_at, pinned, pinned_at, status, is_playground, revision, updated_by, \
         runtime_provider, runtime_session_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?11, 0, NULL, 'Pending', 0, ?12, ?13, ?14, ?15)",
        params![
            key.conv_id,
            key.uid,
            workspace.trim(),
            wkey,
            wuri,
            wauth,
            wdisplay,
            kind,
            name,
            created,
            last,
            rev,
            EXT_UPDATED_BY,
            runtime_provider,
            key.conv_id,
        ],
    )
    .map_err(db_err)?;
    if runtime_provider == EXT_V51_JSONL_RUNTIME_PROVIDER {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO conversation_runtime_sources \
             (user_id, authority, provider, runtime_session_id, conversation_id, registered_at) \
             VALUES (?1, '', ?2, ?3, ?3, ?4)",
            params![key.uid, runtime_provider, key.conv_id, super::now_ms()],
        );
    }
    fetch_ext_row(conn, &key.uid, &key.conv_id)?
        .ok_or_else(|| "写入扩展会话目录后未能读回这条会话".to_string())
}

/// 打开扩展目录并取得（必要时按导入格式补建）会话记录；无法使用扩展目录
/// （数据库文件不存在或无法确定工作区路径）时返回 `None`，改走历史索引 + 本地状态。
pub(crate) fn open_ext_write(
    root: &std::path::Path,
    source: &str,
    key: &ExtKey,
    ctx: &ExtConvCtx,
    cli_projects: &std::path::Path,
) -> Result<Option<(Connection, ExtDbMeta)>, String> {
    let dbp = ext_db_path(root, source, &key.uid)?;
    if !dbp.is_file() {
        return Ok(None);
    }
    let conn = open_rw(&dbp)?;
    if let Some(row) = fetch_ext_row(&conn, &key.uid, &key.conv_id)? {
        return Ok(Some((conn, row)));
    }
    let Some(workspace) = ctx
        .workspace
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if workspace_identity(workspace).is_err() {
        return Ok(None);
    }
    // P1：正文已在 5.1 jsonl 时补建的行必须绑 `cbc`；仍只有旧 history 目录才绑 `codebuddy-ide-4`
    let provider = if resolve_ext_jsonl(cli_projects, Some(workspace), &key.conv_id).is_some() {
        EXT_V51_JSONL_RUNTIME_PROVIDER
    } else {
        EXT_IDE_MAIN_RUNTIME_PROVIDER
    };
    let row = in_transaction(&conn, || ensure_ext_row(&conn, key, ctx, provider))?;
    Ok(Some((conn, row)))
}

/// 修改 `<ws>/index.json` 中指定会话条目的字段；返回是否找到该条目。
fn edit_index_entry(
    root: &std::path::Path,
    source: &str,
    key: &ExtKey,
    edit: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> Result<bool, String> {
    let index_path = ext_index_path(root, source, key)?;
    let Some(mut index) = read_json(&index_path) else {
        return Ok(false);
    };
    let Some(convs) = index.get_mut("conversations").and_then(|v| v.as_array_mut()) else {
        return Ok(false);
    };
    let Some(entry) = convs
        .iter_mut()
        .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(key.conv_id.as_str()))
    else {
        return Ok(false);
    };
    let Some(obj) = entry.as_object_mut() else {
        return Ok(false);
    };
    edit(obj);
    write_json_atomic(&index_path, &index)?;
    Ok(true)
}

/// 旧版仅索引会话的重命名：改写历史索引（`name` / `nameSource: "user"`）并记录本地自定义标题。
fn legacy_rename(
    root: &std::path::Path,
    source: &str,
    key: &ExtKey,
    ctx: &ExtConvCtx,
    state: &mut Value,
    title_patch: &Option<Option<String>>,
) -> Result<(usize, Option<String>), String> {
    let session_key = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
    let current_custom = state_get(state, "sessions", &session_key)
        .and_then(|v| v.get("customTitle"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let Some(next_title) = title_patch else {
        return Ok((0, current_custom));
    };
    let fallback_base = (!ctx.name.trim().is_empty()).then(|| ctx.name.clone());
    match next_title {
        Some(title) => {
            let base_name = state_get(state, "sessions", &session_key)
                .and_then(|v| v.get("baseName"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or(fallback_base);
            edit_index_entry(root, source, key, |obj| {
                obj.insert("name".to_string(), Value::String(title.clone()));
                obj.insert("nameSource".to_string(), Value::String("user".to_string()));
            })?;
            let entry = state_entry(state, "sessions", &session_key);
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("customTitle".to_string(), Value::String(title.clone()));
                if let Some(base) = base_name {
                    obj.entry("baseName".to_string())
                        .or_insert(Value::String(base));
                }
            }
            Ok((1, Some(title.clone())))
        }
        None => {
            let base_name = state_get(state, "sessions", &session_key)
                .and_then(|v| v.get("baseName"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or(fallback_base);
            let restored = base_name.unwrap_or_default();
            edit_index_entry(root, source, key, |obj| {
                if restored.is_empty() {
                    obj.remove("name");
                } else {
                    obj.insert("name".to_string(), Value::String(restored.clone()));
                }
                obj.remove("nameSource");
            })?;
            let entry = state_entry(state, "sessions", &session_key);
            if let Some(obj) = entry.as_object_mut() {
                obj.remove("customTitle");
                obj.remove("baseName");
            }
            Ok((1, None))
        }
    }
}

fn set_state_pinned(state: &mut Value, session_key: &str, pinned: bool) {
    let entry = state_entry(state, "sessions", session_key);
    let Some(obj) = entry.as_object_mut() else {
        return;
    };
    obj.insert("pinned".to_string(), Value::Bool(pinned));
    if pinned {
        if !obj.get("pinnedAt").map(Value::is_i64).unwrap_or(false) {
            obj.insert("pinnedAt".to_string(), json!(super::now_ms()));
        }
    } else {
        obj.remove("pinnedAt");
    }
}

/// 修改扩展会话：`patch` 支持 `title`（留空恢复默认标题）与 `pin`（置顶 / 取消置顶）。
///
/// 返回 `{ ok, id, updated, customTitle, pinned, revision, storage }`，
/// `storage` 为 `catalog`（写 `codebuddy.db`）或 `index`（写历史索引 + 本地状态）。
pub(crate) fn update_ext(
    env: &ExtOpsEnv,
    source: &str,
    session_key: &str,
    patch: &Value,
) -> Result<Value, String> {
    let key = parse_ext_key(source, session_key)?;
    let title_patch = parse_title_patch(patch, MAX_EXT_TITLE_CHARS)?;
    let pin_patch = parse_pin_patch(patch)?;
    if title_patch.is_none() && pin_patch.is_none() {
        return Err("没有可更新的字段".to_string());
    }
    let root = env.ext_root()?;
    let id = composite_key(source, &key.uid, &key.ns, &key.ws, &key.conv_id);
    let mut state = load_local_state(&env.state_path);
    let legacy_deleted = state_get(&state, "sessions", &id)
        .and_then(|v| v.get("deletedAt"))
        .and_then(|v| v.as_i64())
        .is_some();
    if legacy_deleted {
        if title_patch.is_some() {
            return Err("这条会话已在回收站中，请先恢复后再重命名".to_string());
        }
        if pin_patch.is_some() {
            return Err("这条会话已在回收站中，请先恢复后再置顶".to_string());
        }
    }
    let ctx = inspect_ext_conv(root, source, &key)?;
    if let Some((conn, row)) = open_ext_write(root, source, &key, &ctx, &env.cli_projects)? {
        let out = in_transaction(&conn, || {
            let mut row = row;
            let mut updated = 0usize;
            let mut custom_title = row.custom_title.clone();
            if let Some(next_title) = &title_patch {
                if row.deleted_at.is_some() {
                    return Err("这条会话已在回收站中，请先恢复后再重命名".to_string());
                }
                let rev = next_revision(&conn)?;
                let changes = conn
                    .execute(
                        "UPDATE conversations SET custom_title = ?1, discovery_empty = 0, \
                         revision = ?2, updated_by = ?3 \
                         WHERE id = ?4 AND user_id = ?5 AND deleted_at IS NULL AND revision = ?6",
                        params![next_title, rev, EXT_UPDATED_BY, key.conv_id, key.uid, row.revision],
                    )
                    .map_err(db_err)?;
                if changes != 1 {
                    return Err("会话已被其它程序修改，请刷新后重试".to_string());
                }
                row.revision = rev;
                row.custom_title = next_title.clone();
                custom_title = next_title.clone();
                updated += 1;
            }
            if let Some(pinned) = pin_patch {
                if row.deleted_at.is_some() {
                    return Err("这条会话已在回收站中，请先恢复后再置顶".to_string());
                }
                let now = super::now_ms();
                let pinned_at = if pinned {
                    Some(row.pinned_at.unwrap_or(now))
                } else {
                    None
                };
                let rev = next_revision(&conn)?;
                let changes = conn
                    .execute(
                        "UPDATE conversations SET pinned = ?1, pinned_at = ?2, pinned_changed_at = ?3, \
                         revision = ?4, updated_by = ?5 \
                         WHERE id = ?6 AND user_id = ?7 AND deleted_at IS NULL AND revision = ?8",
                        params![
                            i64::from(pinned),
                            pinned_at,
                            now,
                            rev,
                            EXT_UPDATED_BY,
                            key.conv_id,
                            key.uid,
                            row.revision
                        ],
                    )
                    .map_err(db_err)?;
                if changes != 1 {
                    return Err("会话已被其它程序修改，请刷新后重试".to_string());
                }
                row.revision = rev;
                row.pinned = pinned;
                row.pinned_at = pinned_at;
                updated += 1;
            }
            Ok((updated, custom_title, row.pinned, row.revision))
        })?;
        return Ok(json!({
            "ok": true,
            "id": id,
            "updated": out.0,
            "customTitle": out.1,
            "pinned": out.2,
            "revision": out.3,
            "storage": "catalog",
        }));
    }

    // 旧版仅索引会话：改写历史索引 + 本地状态
    let mut updated = 0usize;
    let (u, custom_title) = legacy_rename(root, source, &key, &ctx, &mut state, &title_patch)?;
    updated += u;
    if let Some(pinned) = pin_patch {
        set_state_pinned(&mut state, &id, pinned);
        updated += 1;
    }
    save_local_state(&env.state_path, &state)?;
    let pinned = state_get(&state, "sessions", &id)
        .and_then(|v| v.get("pinned"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Ok(json!({
        "ok": true,
        "id": id,
        "updated": updated,
        "customTitle": custom_title,
        "pinned": pinned,
        "revision": null,
        "storage": "index",
    }))
}
