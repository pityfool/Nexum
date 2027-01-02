//! CodeBuddy CLI 会话的更新编排（重命名 / 置顶）。
//!
//! - 重命名：向 `<sid>.jsonl` 追加 `custom-title` 记录（与 CLI / 扩展读取规则一致）；
//!   清空标题（`title: null` 或空串）时先备份再去掉全部旧 `custom-title` 记录；
//! - 置顶：只写本地状态 `~/.nexum/tool-sessions-state.json` 的 `sessions[<复合 id>]`；
//! - 回收站中的会话拒绝修改，错误文案与宿主一致。

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::cli_ops::{cli_session_path, parse_cli_key, CliOpsEnv, SOURCE_CODEBUDDY_CLI};
use super::cli_read::scan_cli_session;
use super::ext_ops::{composite_key, state_entry};
use super::state::{load_local_state, save_local_state, state_get};

/// CLI 自定义标题最大字符数（与宿主 `tool_sessions::MAX_CLI_TITLE_CHARS` 一致）。
pub(crate) const MAX_CLI_TITLE_CHARS: usize = 200;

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

/// 置顶状态写入本地状态的 `sessions[<复合 id>]`：首次置顶记 `pinnedAt`，取消置顶清掉它。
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

/// 备份单个会话文件（调用方已按 `env.backup_enabled` 判定；关闭时不会走到这里）。
fn backup_file(src: &Path, backup_dir: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    std::fs::create_dir_all(backup_dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    let dest = backup_dir.join(name);
    std::fs::copy(src, &dest).map_err(|e| format!("备份文件失败：{e}"))?;
    Ok(Some(dest))
}

/// 向 CLI 会话 jsonl 追加一条 `custom-title` 记录（与扩展 / CLI 自身格式一致）。
pub(crate) fn append_cli_custom_title(
    file: &Path,
    sid: &str,
    title: &str,
    cwd: Option<&str>,
) -> Result<(), String> {
    let needs_newline = match std::fs::metadata(file) {
        Ok(m) if m.len() > 0 => {
            let mut f = File::open(file).map_err(|e| format!("读取会话文件失败：{e}"))?;
            f.seek(SeekFrom::End(-1))
                .map_err(|e| format!("读取会话文件失败：{e}"))?;
            let mut b = [0u8; 1];
            f.read_exact(&mut b)
                .map_err(|e| format!("读取会话文件失败：{e}"))?;
            b[0] != b'\n'
        }
        _ => false,
    };
    let mut rec = json!({
        "type": "custom-title",
        "id": uuid::Uuid::new_v4().to_string(),
        "timestamp": super::now_ms(),
        "customTitle": title,
        "sessionId": sid,
    });
    if let Some(cwd) = cwd.filter(|s| !s.trim().is_empty()) {
        rec["cwd"] = Value::String(cwd.to_string());
    }
    let mut line = serde_json::to_string(&rec).map_err(|e| format!("序列化标题记录失败：{e}"))?;
    line.push('\n');
    let mut f = OpenOptions::new()
        .append(true)
        .open(file)
        .map_err(|e| format!("写入会话文件失败：{e}"))?;
    if needs_newline {
        f.write_all(b"\n")
            .map_err(|e| format!("写入会话文件失败：{e}"))?;
    }
    f.write_all(line.as_bytes())
        .map_err(|e| format!("写入会话文件失败：{e}"))?;
    f.sync_all().map_err(|e| format!("保存会话文件失败：{e}"))?;
    Ok(())
}

/// 移除 jsonl 里所有 `custom-title` 记录（清空自定义标题），其它行原样保留。
pub(crate) fn strip_cli_custom_title(file: &Path) -> Result<(), String> {
    let input = File::open(file).map_err(|e| format!("读取会话文件失败：{e}"))?;
    let mut reader = BufReader::with_capacity(256 * 1024, input);
    let tmp = file.with_extension("jsonl.nexum-tmp");
    let out = File::create(&tmp).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut writer = BufWriter::new(out);
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取会话文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.contains("custom-title") {
            if let Ok(obj) = serde_json::from_str::<Value>(trimmed) {
                if obj.get("type").and_then(|v| v.as_str()) == Some("custom-title") {
                    continue;
                }
            }
        }
        writer
            .write_all(line.as_bytes())
            .map_err(|e| format!("写入临时文件失败：{e}"))?;
    }
    writer
        .flush()
        .map_err(|e| format!("写入临时文件失败：{e}"))?;
    drop(writer);
    std::fs::rename(&tmp, file).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换会话文件失败：{e}")
    })
}

/// 修改 CLI 会话：`patch` 支持 `title`（留空 / null 恢复默认标题）与 `pin`（置顶 / 取消置顶）。
///
/// 返回 `{ ok, id, updated, customTitle, pinned, revision, storage: "jsonl" }`；
/// 重命名前在 `env.backup_enabled` 为真时备份原 jsonl 到 `backup_root/<时间>-cli-rename/`，
/// 关闭时跳过备份且不创建备份目录。置顶只写本地状态。
pub(crate) fn update_cli(
    env: &CliOpsEnv,
    session_key: &str,
    patch: &Value,
) -> Result<Value, String> {
    let key = parse_cli_key(session_key)?;
    let title_patch = parse_title_patch(patch, MAX_CLI_TITLE_CHARS)?;
    let pin_patch = parse_pin_patch(patch)?;
    if title_patch.is_none() && pin_patch.is_none() {
        return Err("没有可更新的字段".to_string());
    }
    let id = composite_key(SOURCE_CODEBUDDY_CLI, "", &key.proj, "", &key.sid);
    let mut state = load_local_state(&env.state_path);
    if state.get("cliTrash").and_then(|m| m.get(&id)).is_some() {
        return Err("这条会话已在回收站中，请先恢复后再修改".to_string());
    }
    let file = cli_session_path(env, &key);
    if !file.is_file() {
        return Err("会话不存在：CLI 会话记录文件不存在".to_string());
    }
    let info = scan_cli_session(&file);
    let mut updated = 0usize;
    if let Some(next_title) = &title_patch {
        // 修改前先备份原始 jsonl（受注入的备份开关控制）
        if env.backup_enabled {
            let backup_dir = env.new_backup_dir("cli-rename");
            let _ = backup_file(&file, &backup_dir, &format!("{}.jsonl", key.sid))?;
        }
        match next_title {
            Some(title) => {
                append_cli_custom_title(&file, &key.sid, title, info.cwd.as_deref())?
            }
            None => strip_cli_custom_title(&file)?,
        }
        updated += 1;
    }
    if let Some(pinned) = pin_patch {
        set_state_pinned(&mut state, &id, pinned);
        updated += 1;
    }
    if pin_patch.is_some() {
        save_local_state(&env.state_path, &state)?;
    }
    let info = scan_cli_session(&file);
    let custom_title = info.custom_title.clone().filter(|t| !t.is_empty());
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
        "storage": "jsonl",
    }))
}
