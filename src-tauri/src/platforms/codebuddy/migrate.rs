//! 旧版扩展历史 → 插件 5.1（catalog + JSONL）迁移与运行时绑定自愈。

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::infrastructure::fs_store::copy_path;

use super::index::remove_conv_entry_from_index;
use super::jsonl::convert_ext_conv_to_jsonl;
use super::legacy::{
    db_err, decode_ns_workspace, ext_workspace_of_conv, extract_workspace_hint, load_ext_db_meta,
    next_revision, parse_ts, read_conv_index, read_ext_message, read_json, truncate_chars,
    EXT_UPDATED_BY, MAX_EXT_TITLE_CHARS,
};
use super::now_ms;
use super::paths::{
    ext_db_path, ext_jsonl_path, ext_segment, resolve_ext_jsonl, unsupported_source_error, ExtKey,
};
use super::sqlite::{backup_sqlite, in_transaction, open_rw};
use super::state::{load_local_state, save_local_state, state_get, state_remove};
use super::workspace::workspace_identity;

/// 插件 5.1 的 jsonl 正文对应 `cbc`；若写成 `codebuddy-ide-4`，插件点开会去旧
/// history 做 legacy materialization 而失败，列表能显示标题但正文渲染报错。
pub(crate) const EXT_V51_JSONL_RUNTIME_PROVIDER: &str = "cbc";

/// 迁移引擎需要的全部宿主输入。备份开关由宿主按全局设置传入，模块不读取设置单例。
#[derive(Clone, Debug)]
pub(crate) struct V51Env {
    pub(crate) ext_root: PathBuf,
    pub(crate) cli_projects: PathBuf,
    pub(crate) state_path: PathBuf,
    pub(crate) backup_root: PathBuf,
    pub(crate) backup_enabled: bool,
}

impl V51Env {
    pub(crate) fn new(
        ext_root: impl Into<PathBuf>,
        cli_projects: impl Into<PathBuf>,
        state_path: impl Into<PathBuf>,
        backup_root: impl Into<PathBuf>,
        backup_enabled: bool,
    ) -> Self {
        Self {
            ext_root: ext_root.into(),
            cli_projects: cli_projects.into(),
            state_path: state_path.into(),
            backup_root: backup_root.into(),
            backup_enabled,
        }
    }

    /// 每次操作独立的备份目录（时间戳 + 标签，避免同一秒内覆盖）。
    pub(crate) fn new_backup_dir(&self, tag: &str) -> PathBuf {
        let stamp = format!(
            "{}-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S"),
            now_ms().rem_euclid(1000)
        );
        self.backup_root.join(format!("{stamp}-{tag}"))
    }
}

/// 备份某个账号的 `codebuddy.db`；关闭全局备份开关时返回 `Ok(None)` 且不建目录。
pub(crate) fn backup_ext_db(
    root: &Path,
    source: &str,
    uid: &str,
    backup_dir: &Path,
    backup_enabled: bool,
) -> Result<Option<PathBuf>, String> {
    if !backup_enabled {
        return Ok(None);
    }
    let dbp = ext_db_path(root, source, uid)?;
    let name = format!("codebuddy-{uid}.db");
    backup_sqlite(&dbp, backup_dir, &name).map(Some)
}

/// 删除某条会话在各关联表里的记录（`conversation_runtime_sources` /
/// `catalog_applied_events` / 以及任何带 `conversation_id` 列的表）。
pub(crate) fn purge_ext_references(
    conn: &Connection,
    uid: &str,
    conv_id: &str,
) -> Result<(), String> {
    let mut tables: Vec<String> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(db_err)?;
        for name in rows.flatten() {
            if name != "conversations" {
                tables.push(name);
            }
        }
    }
    for table in tables {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info({quoted})")) else {
            continue;
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
            continue;
        };
        let cols: Vec<String> = rows.flatten().collect();
        if !cols.iter().any(|c| c == "conversation_id") {
            continue;
        }
        let sql = if cols.iter().any(|c| c == "user_id") {
            format!("DELETE FROM {quoted} WHERE conversation_id = ?1 AND user_id = ?2")
        } else {
            format!("DELETE FROM {quoted} WHERE conversation_id = ?1")
        };
        if cols.iter().any(|c| c == "user_id") {
            conn.execute(&sql, params![conv_id, uid]).map_err(db_err)?;
        } else {
            conn.execute(&sql, params![conv_id]).map_err(db_err)?;
        }
    }
    conn.execute(
        "DELETE FROM conversations WHERE id = ?1 AND user_id = ?2",
        params![conv_id, uid],
    )
    .map_err(db_err)?;
    Ok(())
}

/// 按插件 5.1 catalog 的列语义插入一条会话目录记录（与插件自带 legacy 导入器一致）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn insert_ext_catalog_row(
    conn: &Connection,
    uid: &str,
    conv_id: &str,
    workspace: &str,
    kind: &str,
    title: &str,
    custom_title: Option<&str>,
    created_at: i64,
    last_message_at: i64,
    pinned: bool,
    pinned_at: Option<i64>,
    deleted_at: Option<i64>,
) -> Result<(), String> {
    let (wkey, wuri, wauth, wdisplay) = workspace_identity(workspace)?;
    let now = now_ms();
    let created = if created_at > 0 { created_at } else { now };
    let last = if last_message_at > 0 {
        last_message_at
    } else {
        created
    };
    let kind = if kind.trim().is_empty() {
        "craft"
    } else {
        kind.trim()
    };
    let title = truncate_chars(title.trim(), MAX_EXT_TITLE_CHARS);
    let custom = custom_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, MAX_EXT_TITLE_CHARS));
    let rev = next_revision(conn)?;
    conn.execute(
        "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
         workspace_authority, workspace_display_name, type, title, custom_title, created_at, \
         last_message_at, pinned, pinned_at, deleted_at, status, is_playground, revision, \
         updated_by, runtime_provider, runtime_session_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 'Pending', 0, \
         ?16, ?17, ?18, ?19)",
        params![
            conv_id,
            uid,
            workspace.trim(),
            wkey,
            wuri,
            wauth,
            wdisplay,
            kind,
            title,
            custom,
            created,
            last,
            i64::from(pinned),
            pinned_at,
            deleted_at,
            rev,
            EXT_UPDATED_BY,
            EXT_V51_JSONL_RUNTIME_PROVIDER,
            conv_id,
        ],
    )
    .map_err(db_err)?;
    // 与插件 5.1 原生 cbc 会话一致：登记 runtime source（表不存在时忽略，不阻塞迁移）
    let _ = conn.execute(
        "INSERT OR IGNORE INTO conversation_runtime_sources \
         (user_id, authority, provider, runtime_session_id, conversation_id, registered_at) \
         VALUES (?1, '', ?2, ?3, ?3, ?4)",
        params![uid, EXT_V51_JSONL_RUNTIME_PROVIDER, conv_id, now_ms()],
    );
    Ok(())
}

/// 把旧版扩展历史会话批量迁移到插件 5.1 的 catalog 存储（`codebuddy.db` + jsonl 正文）。
///
/// 幂等：已存在的 jsonl / db 行不重复创建；成功写入后才备份并删除旧副本。
/// 单条失败完整回滚本次新建的 jsonl 与 db 行，并从备份恢复已删旧会话目录。
/// 任何写回前都按 [`V51Env::backup_enabled`] 备份 `codebuddy.db` 与被删目录。
pub(crate) fn migrate_to_v51(env: &V51Env, source: &str) -> Result<Value, String> {
    let source = source.trim();
    let root = &env.ext_root;
    let segment = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;
    let do_backup = env.backup_enabled;
    let backup_dir = env.new_backup_dir("v51-migrate");
    if do_backup {
        std::fs::create_dir_all(&backup_dir).map_err(|e| format!("创建迁移备份目录失败：{e}"))?;
    }
    let mut state = load_local_state(&env.state_path);
    let mut state_dirty = false;

    let mut migrated = 0usize;
    let mut cleaned_only = 0usize;
    let mut jsonl_written = 0usize;
    let mut rows_inserted = 0usize;
    let mut legacy_cleaned = 0usize;
    let mut skipped: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    let mut backed_up_uids: HashSet<String> = HashSet::new();
    // 按 (uid, convId) 去重，避免不同账号同 cid 时误判「已有 db 行」而跳过插入并删旧副本
    let mut inserted_ids: HashSet<(String, String)> = HashSet::new();

    let mut uid_dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    uid_dirs.sort();

    for uid_dir in uid_dirs {
        let uid = uid_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if uid.is_empty() || uid.eq_ignore_ascii_case("Public") {
            continue;
        }
        let seg_dir = uid_dir.join(segment);
        if !seg_dir.is_dir() {
            continue;
        }
        let dbp = seg_dir.join("codebuddy.db");
        let db_meta = load_ext_db_meta(&dbp);
        let mut ns_dirs: Vec<PathBuf> = std::fs::read_dir(&seg_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        ns_dirs.sort();
        for ns_dir in ns_dirs {
            let ns = ns_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let history = ns_dir.join("history");
            if !history.is_dir() {
                continue;
            }
            let mut ws_dirs: Vec<PathBuf> = std::fs::read_dir(&history)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            ws_dirs.sort();
            for ws_dir in ws_dirs {
                let ws = ws_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let index_path = ws_dir.join("index.json");
                let ws_backup =
                    do_backup.then(|| backup_dir.join("legacy").join(&uid).join(&ns).join(&ws));
                let Some(index_doc) = read_json(&index_path) else {
                    // 索引已不在、只残留插件索引备份或空壳的目录顺手回收（先备份再删）
                    if !cleanup_empty_history_ws(&ws_dir, ws_backup.as_deref()) && ws_dir.is_dir() {
                        skipped.push(json!({
                            "id": format!("ws:{ws}"),
                            "reason": "历史工作区索引已缺失，但目录里仍有未索引的正文，保守跳过"
                        }));
                    }
                    continue;
                };
                let convs = index_doc
                    .get("conversations")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if convs.is_empty() {
                    if !cleanup_empty_history_ws(&ws_dir, ws_backup.as_deref()) {
                        skipped.push(json!({
                            "id": format!("ws:{ws}"),
                            "reason": "历史工作区索引为空，但目录里仍有未索引的正文，保守跳过"
                        }));
                    }
                    continue;
                }
                for conv in &convs {
                    let Some(cid) = conv
                        .get("id")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                    else {
                        continue;
                    };
                    let idx_name = conv
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let idx_is_custom = conv.get("nameSource").and_then(|v| v.as_str())
                        == Some("user")
                        && !idx_name.is_empty();
                    let created_at = parse_ts(conv.get("createdAt"));
                    let last_message_at = parse_ts(conv.get("lastMessageAt")).max(created_at);
                    let kind = conv
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("craft")
                        .to_string();
                    let conv_dir = ws_dir.join(&cid);
                    let session_key = format!("{source}|{uid}|{ns}|{ws}|{cid}");
                    let st = state_get(&state, "sessions", &session_key).cloned();
                    let local_custom = st
                        .as_ref()
                        .and_then(|v| v.get("customTitle"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let local_pinned = st
                        .as_ref()
                        .and_then(|v| v.get("pinned"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let local_pinned_at = st
                        .as_ref()
                        .and_then(|v| v.get("pinnedAt"))
                        .and_then(|v| v.as_i64());
                    let local_deleted = st
                        .as_ref()
                        .and_then(|v| v.get("deletedAt"))
                        .and_then(|v| v.as_i64());
                    let meta_opt = db_meta.get(&cid);
                    let hint_ws = || -> Option<String> {
                        if !conv_dir.is_dir() {
                            return None;
                        }
                        let (_count, first_id) = read_conv_index(&conv_dir);
                        let mid = first_id?;
                        let msg = read_ext_message(&conv_dir, &mid)?;
                        extract_workspace_hint(&msg.text)
                    };
                    let workspace = meta_opt
                        .and_then(|m| m.workspace.clone())
                        .filter(|w| !w.trim().is_empty())
                        .or_else(|| decode_ns_workspace(&ns))
                        .or_else(hint_ws);
                    let Some(workspace) = workspace else {
                        // 没有工作区信息：若旧正文目录与 5.1 正文都不存在（如插件迁移中断
                        // 留下的空壳条目），直接清掉索引残留；正文还在的保守跳过。
                        let jsonl_owned = ext_workspace_of_conv(root, source, &uid, &ns, &ws, &cid)
                            .and_then(|w| resolve_ext_jsonl(&env.cli_projects, Some(&w), &cid));
                        let has_body = conv_dir.is_dir() || jsonl_owned.is_some();
                        if !has_body && meta_opt.is_none() {
                            let key = ExtKey {
                                uid: uid.clone(),
                                ns: ns.clone(),
                                ws: ws.clone(),
                                conv_id: cid.clone(),
                            };
                            match remove_conv_entry_from_index(root, source, &key) {
                                Ok(_) => {
                                    cleaned_only += 1;
                                    legacy_cleaned += 1;
                                    if state_remove(&mut state, "sessions", &session_key) {
                                        state_dirty = true;
                                    }
                                }
                                Err(e) => failed.push(json!({ "id": cid, "error": e })),
                            }
                        } else {
                            skipped.push(json!({
                                "id": cid,
                                "reason": "无法确定工作区路径（历史索引与消息里都没有）"
                            }));
                        }
                        continue;
                    };
                    let db_custom = meta_opt
                        .and_then(|m| m.custom_title.clone())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let db_title = meta_opt
                        .and_then(|m| m.title.clone())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let custom_title = db_custom
                        .or(local_custom)
                        .or_else(|| idx_is_custom.then(|| idx_name.clone()));
                    let auto_title = db_title.unwrap_or_else(|| idx_name.clone());
                    let target_jsonl = ext_jsonl_path(&env.cli_projects, &workspace, &cid);
                    let had_jsonl = target_jsonl.is_file();
                    let had_row =
                        meta_opt.is_some() || inserted_ids.contains(&(uid.clone(), cid.clone()));
                    let key = ExtKey {
                        uid: uid.clone(),
                        ns: ns.clone(),
                        ws: ws.clone(),
                        conv_id: cid.clone(),
                    };

                    // 正文两处都找不到、但 db 里已有目录记录：只清理僵尸索引条目
                    if !conv_dir.is_dir() && !had_jsonl {
                        if !had_row {
                            skipped.push(json!({
                                "id": cid,
                                "reason": "旧正文目录已不存在，也没有 5.1 正文文件"
                            }));
                            continue;
                        }
                        match remove_conv_entry_from_index(root, source, &key) {
                            Ok(_) => {
                                cleaned_only += 1;
                                legacy_cleaned += 1;
                                if state_remove(&mut state, "sessions", &session_key) {
                                    state_dirty = true;
                                }
                            }
                            Err(e) => failed.push(json!({ "id": cid, "error": e })),
                        }
                        continue;
                    }

                    // 记录本条已完成的写入，失败时完整回滚（新 jsonl / 新 db 行 / 已删旧目录）
                    let mut inserted_this_round = false;
                    let mut copied_conv_backup: Option<PathBuf> = None;
                    let outcome: Result<(bool, bool), String> = (|| {
                        let mut wrote = false;
                        if !had_jsonl {
                            convert_ext_conv_to_jsonl(
                                &conv_dir,
                                &cid,
                                &workspace,
                                &auto_title,
                                created_at,
                                &target_jsonl,
                            )?;
                            wrote = true;
                        }
                        let mut inserted = false;
                        if !had_row {
                            let conn = open_rw(&dbp)?;
                            if backed_up_uids.insert(uid.clone()) {
                                backup_ext_db(root, source, &uid, &backup_dir, env.backup_enabled)?;
                            }
                            in_transaction(&conn, || {
                                insert_ext_catalog_row(
                                    &conn,
                                    &uid,
                                    &cid,
                                    &workspace,
                                    &kind,
                                    &auto_title,
                                    custom_title.as_deref(),
                                    created_at,
                                    last_message_at,
                                    local_pinned,
                                    local_pinned_at,
                                    local_deleted,
                                )
                            })?;
                            inserted = true;
                            inserted_this_round = true;
                        }
                        // 旧副本：开启备份时先备份整个旧会话目录，再删除目录与索引条目
                        if conv_dir.is_dir() {
                            if do_backup {
                                let dst = backup_dir
                                    .join("legacy")
                                    .join(&uid)
                                    .join(&ns)
                                    .join(&ws)
                                    .join(&cid);
                                copy_path(&conv_dir, &dst)?;
                                copied_conv_backup = Some(dst);
                            }
                            std::fs::remove_dir_all(&conv_dir)
                                .map_err(|e| format!("删除旧会话目录失败：{e}"))?;
                        }
                        remove_conv_entry_from_index(root, source, &key)?;
                        if state_remove(&mut state, "sessions", &session_key) {
                            state_dirty = true;
                        }
                        Ok((wrote, inserted))
                    })();

                    match outcome {
                        Ok((wrote, inserted)) => {
                            migrated += 1;
                            legacy_cleaned += 1;
                            if wrote {
                                jsonl_written += 1;
                            }
                            if inserted {
                                rows_inserted += 1;
                                inserted_ids.insert((uid.clone(), cid.clone()));
                            }
                        }
                        Err(e) => {
                            // 失败完整回滚：删掉本次新建的 jsonl 与目录行，并从备份恢复已删旧副本
                            if !had_jsonl && target_jsonl.is_file() {
                                let _ = std::fs::remove_file(&target_jsonl);
                            }
                            if inserted_this_round {
                                if let Ok(conn) = open_rw(&dbp) {
                                    let _ = in_transaction(&conn, || {
                                        purge_ext_references(&conn, &uid, &cid)
                                    });
                                }
                            }
                            if let Some(dst) = copied_conv_backup.as_ref() {
                                if !conv_dir.is_dir() && dst.is_dir() {
                                    if let Some(parent) = conv_dir.parent() {
                                        let _ = std::fs::create_dir_all(parent);
                                    }
                                    let _ = copy_path(dst, &conv_dir);
                                }
                            }
                            failed.push(json!({ "id": cid, "error": e }));
                        }
                    }
                }
                // 该工作区旧索引已清空且没有其它文件时回收空目录
                cleanup_empty_history_ws(&ws_dir, ws_backup.as_deref());
            }
        }
    }

    if state_dirty {
        save_local_state(&env.state_path, &state)?;
    }
    // 自愈：已迁移 / 插件历史导入产生但正文已在 5.1 jsonl 的会话，若 provider 仍指向
    // 旧版 history 目录，插件打开时会触发 legacy materialization 失败，统一切回 cbc。
    let runtime_repaired =
        repair_v51_runtime_links(env, source, do_backup.then_some(backup_dir.as_path()));
    Ok(json!({
        "ok": failed.is_empty(),
        "source": source,
        "migrated": migrated,
        "cleanedOnly": cleaned_only,
        "jsonlWritten": jsonl_written,
        "rowsInserted": rows_inserted,
        "runtimeRepaired": runtime_repaired,
        "legacyCleaned": legacy_cleaned,
        "skipped": skipped,
        "failed": failed,
        // 返回整个备份目录，覆盖所有 uid 的数据库与旧会话副本
        "backup": do_backup.then(|| backup_dir.to_string_lossy().to_string()),
    }))
}

/// 旧工作区索引清空后回收目录：把插件自己的 `.index_bak.json` 复制到备份目录后删掉，
/// 再移除 index.json 与目录。
///
/// 安全约束：只有目录里除 `index.json` / `.index_bak.json` 外没有任何条目才允许删除
/// `index.json`；否则这些未列入索引的正文目录会在插件与 Nexum 两侧同时隐身。
/// `.index_bak.json` 备份失败时中止，不删原始文件。返回是否做了回收。
pub(crate) fn cleanup_empty_history_ws(ws_dir: &Path, ws_backup_dir: Option<&Path>) -> bool {
    if !ws_dir.is_dir() {
        return false;
    }
    let index_path = ws_dir.join("index.json");
    let bak = ws_dir.join(".index_bak.json");
    let Ok(rd) = std::fs::read_dir(ws_dir) else {
        return false;
    };
    // 目录里仍有会话正文目录或其它文件时，保守跳过，绝不删索引
    let has_other_entries = rd.flatten().any(|e| {
        let name = e.file_name();
        name != "index.json" && name != ".index_bak.json"
    });
    if has_other_entries {
        return false;
    }
    if index_path.is_file() {
        let empty = read_json(&index_path)
            .and_then(|d| {
                d.get("conversations")
                    .and_then(|v| v.as_array())
                    .map(|a| a.is_empty())
            })
            .unwrap_or(false);
        if !empty {
            return false;
        }
    } else if !bak.is_file() {
        return false;
    }
    // 开启备份时先确保索引备份落盘，再删原文件；关闭备份时仅清理不落盘
    if bak.is_file() {
        if let Some(ws_backup_dir) = ws_backup_dir {
            if std::fs::create_dir_all(ws_backup_dir).is_err()
                || copy_path(&bak, &ws_backup_dir.join(".index_bak.json")).is_err()
            {
                return false;
            }
        }
        let _ = std::fs::remove_file(&bak);
    }
    if index_path.is_file() && std::fs::remove_file(&index_path).is_err() {
        return false;
    }
    std::fs::remove_dir(ws_dir).is_ok()
}

/// 修复已迁移会话的运行时绑定：插件 5.1 按 `runtime_provider` 选择正文读取方式，
/// `codebuddy-ide-4` 会去旧版 history 做 legacy 转换，而 `cbc` 才读 5.1 jsonl。
///
/// 只修「本 uid / workspace 归属的 5.1 正文确实存在且非空合法」的行，切到 `cbc` 并登记
/// `conversation_runtime_sources`。不覆盖插件的 `updated_by`。返回修复条数。
pub(crate) fn repair_v51_runtime_links(
    env: &V51Env,
    source: &str,
    backup_dir: Option<&Path>,
) -> usize {
    let source = source.trim();
    let root = &env.ext_root;
    let Some(segment) = ext_segment(source) else {
        return 0;
    };
    let mut repaired = 0usize;
    let mut uid_dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    uid_dirs.sort();
    for uid_dir in uid_dirs {
        let uid = uid_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if uid.is_empty() || uid.eq_ignore_ascii_case("Public") {
            continue;
        }
        let dbp = uid_dir.join(segment).join("codebuddy.db");
        if !dbp.is_file() {
            continue;
        }
        // 只读挑出候选，避免长时间占用写锁
        let candidates: Vec<(String, Option<String>)> = {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let Ok(ro) = Connection::open_with_flags(&dbp, flags) else {
                continue;
            };
            let Ok(mut stmt) = ro.prepare(
                "SELECT id, workspace FROM conversations WHERE deleted_at IS NULL \
                 AND (runtime_provider IS NULL OR runtime_provider <> ?1)",
            ) else {
                continue;
            };
            stmt.query(params![EXT_V51_JSONL_RUNTIME_PROVIDER])
                .ok()
                .map(|mut rows| {
                    let mut items = Vec::new();
                    while let Ok(Some(r)) = rows.next() {
                        if let (Ok(id), Ok(workspace)) =
                            (r.get::<_, String>(0), r.get::<_, Option<String>>(1))
                        {
                            items.push((id, workspace));
                        }
                    }
                    items
                })
                .unwrap_or_default()
        };
        // 只修「本 uid / workspace 归属的 5.1 正文确实存在且非空合法」的行，
        // 避免按裸 cid 误切仍依赖旧 history 的会话，或把 0 字节文件当成有效正文。
        let with_jsonl: Vec<String> = candidates
            .into_iter()
            .filter(|(cid, workspace)| {
                resolve_ext_jsonl(&env.cli_projects, workspace.as_deref(), cid)
                    .filter(|p| {
                        std::fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
                            && std::fs::File::open(p)
                                .ok()
                                .and_then(|f| BufReader::new(f).lines().next())
                                .and_then(|l| l.ok())
                                .and_then(|l| serde_json::from_str::<Value>(&l).ok())
                                .is_some()
                    })
                    .is_some()
            })
            .map(|(cid, _)| cid)
            .collect();
        if with_jsonl.is_empty() {
            continue;
        }
        if let Some(dir) = backup_dir {
            if backup_ext_db(root, source, &uid, dir, env.backup_enabled).is_err() {
                continue;
            }
        }
        let Ok(conn) = open_rw(&dbp) else {
            continue;
        };
        for cid in with_jsonl {
            let res = in_transaction(&conn, || {
                let rev = next_revision(&conn)?;
                conn.execute(
                    "UPDATE conversations \
                     SET runtime_provider = ?1, runtime_session_id = ?2, revision = ?3 \
                     WHERE id = ?4 AND user_id = ?5 AND deleted_at IS NULL \
                     AND (runtime_provider IS NULL OR runtime_provider <> ?1)",
                    params![EXT_V51_JSONL_RUNTIME_PROVIDER, cid, rev, cid, uid],
                )
                .map_err(db_err)?;
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO conversation_runtime_sources \
                     (user_id, authority, provider, runtime_session_id, conversation_id, registered_at) \
                     VALUES (?1, '', ?2, ?3, ?3, ?4)",
                    params![uid, EXT_V51_JSONL_RUNTIME_PROVIDER, cid, now_ms()],
                );
                Ok(())
            });
            if res.is_ok() {
                repaired += 1;
            }
        }
    }
    repaired
}
