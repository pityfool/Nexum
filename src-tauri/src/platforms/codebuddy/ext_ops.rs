//! CodeBuddy 扩展（VS Code 插件 / CodeBuddy IDE）CRUD 编排入口。
//!
//! 本模块只负责环境注入、跨文件共用的小工具与工作区迁移编排：
//! - 列表 / 正文读取在 [`super::ext_read`]；
//! - 更新（重命名 / 置顶）在 [`super::ext_write`]；
//! - 软删 / 恢复 / 彻底删除在 [`super::ext_lifecycle`]。
//!
//! 不依赖 `tool_sessions::ToolEnv`：所有路径与备份开关都由 [`ExtOpsEnv`] 注入，
//! 宿主接线时把 `ToolEnv` 的字段与 `settings::backup_enabled()` 填进来即可。

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::infrastructure::fs_store::{copy_path, move_path, remove_path};

use super::index::{find_ext_ws_dirs_with_conv, move_ext_dir, remove_ext_index_entry};
use super::legacy::{decode_ns_workspace, ext_workspace_of_conv, inspect_ext_conv};
use super::migrate::backup_ext_db;
use super::paths::{
    cli_project_dir_name, ext_db_path, ext_segment, ext_workspace_hash, ext_ws_dir, fs_path_norm,
    parse_ext_key, resolve_ext_jsonl, unsupported_source_error,
};
use super::workspace::{rewrite_conv_message_workspace, update_ext_workspace_columns};

// 统一门面：宿主接线后直接经 `codebuddy::ext_ops::*` 调用，无需分别记住三个子模块。
#[allow(unused_imports)]
pub(crate) use super::ext_lifecycle::{delete_ext, hard_delete_ext, restore_ext, soft_delete_ext};
#[allow(unused_imports)]
pub(crate) use super::ext_read::{list_ext, transcript_ext_at};
#[allow(unused_imports)]
pub(crate) use super::ext_write::update_ext;

/// 一次扩展会话操作涉及的全部本机路径与备份开关。
///
/// 由宿主按真实环境或测试临时目录构造，模块内部不读取全局设置单例。
#[derive(Clone, Debug)]
pub(crate) struct ExtOpsEnv {
    pub(crate) ext_root: Option<PathBuf>,
    pub(crate) cli_projects: PathBuf,
    pub(crate) state_path: PathBuf,
    pub(crate) backup_root: PathBuf,
    pub(crate) backup_enabled: bool,
}

impl ExtOpsEnv {
    pub(crate) fn new(
        ext_root: Option<PathBuf>,
        cli_projects: impl Into<PathBuf>,
        state_path: impl Into<PathBuf>,
        backup_root: impl Into<PathBuf>,
        backup_enabled: bool,
    ) -> Self {
        Self {
            ext_root,
            cli_projects: cli_projects.into(),
            state_path: state_path.into(),
            backup_root: backup_root.into(),
            backup_enabled,
        }
    }

    /// 扩展数据根；缺失时报与宿主一致的错误文案。
    pub(crate) fn ext_root(&self) -> Result<&Path, String> {
        self.ext_root
            .as_deref()
            .ok_or_else(|| "找不到本机数据目录".to_string())
    }

    /// 每次操作独立的备份目录（时间戳 + 标签，避免同一秒内覆盖）。
    pub(crate) fn new_backup_dir(&self, tag: &str) -> PathBuf {
        let stamp = format!(
            "{}-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S"),
            super::now_ms().rem_euclid(1000)
        );
        self.backup_root.join(format!("{stamp}-{tag}"))
    }
}

/// 与宿主 `tool_sessions::source_label` 对扩展来源一致的展示标签。
pub(crate) fn source_label(source: &str) -> &'static str {
    match source.trim() {
        "vscode-ext" => "VS Code CodeBuddy 插件",
        "codebuddy-ide" => "CodeBuddy IDE",
        "codebuddy-cli" => "CodeBuddy CLI",
        _ => "工具会话",
    }
}

pub(crate) fn composite_key(source: &str, uid: &str, ns: &str, ws: &str, conv_id: &str) -> String {
    format!("{source}|{uid}|{ns}|{ws}|{conv_id}")
}

/// 取出（必要时创建）本地状态里的一个条目。
pub(crate) fn state_entry<'a>(state: &'a mut Value, section: &str, key: &str) -> &'a mut Value {
    let obj = state.as_object_mut().expect("state 必须是对象");
    let sec = obj
        .entry(section.to_string())
        .or_insert_with(|| json!({}));
    if !sec.is_object() {
        *sec = json!({});
    }
    let map = sec.as_object_mut().expect("section 必须是对象");
    map.entry(key.to_string()).or_insert_with(|| json!({}));
    map.get_mut(key).expect("条目必须存在")
}

pub(crate) fn now_or_epoch() -> i64 {
    super::now_ms()
}

/// 迁移一条扩展会话的工作目录（真写平台原始数据：历史目录 / 索引 / 5.1 正文 / 数据库列）。
pub(crate) fn migrate_ext(
    env: &ExtOpsEnv,
    source: &str,
    session_id: &str,
    new_ws: &str,
) -> Result<Value, String> {
    let key = parse_ext_key(source, session_id)?;
    let root = env.ext_root()?;
    let seg = ext_segment(source).ok_or_else(|| unsupported_source_error(source))?;

    let old_ws_dir = ext_ws_dir(root, source, &key)?;
    let old_conv_dir = old_ws_dir.join(&key.conv_id);
    let new_hash = ext_workspace_hash(new_ws);
    let ns_is_ws = decode_ns_workspace(&key.ns).is_some();
    let new_ns = if ns_is_ws {
        // default 账号：ns = base64(旧工作区路径)，需按新路径重算。
        // 与扩展一致：小写盘符 + 正斜杠（真实数据如 `ZTovcHJvamVjdC9ibGVuZGVyLTNEcHk=` → `e:/project/blender-3Dpy`）。
        use base64::{engine::general_purpose, Engine as _};
        let ns_path = fs_path_norm(new_ws).replace('\\', "/");
        general_purpose::STANDARD.encode(ns_path.as_bytes())
    } else {
        key.ns.clone()
    };
    let new_ws_dir = root
        .join(&key.uid)
        .join(seg)
        .join(&new_ns)
        .join("history")
        .join(&new_hash);
    let new_conv_dir = new_ws_dir.join(&key.conv_id);

    let ctx = inspect_ext_conv(root, source, &key).ok();
    let old_workspace = ctx.as_ref().and_then(|c| c.workspace.clone());

    // P1：先按归属预检 5.1 正文目标冲突，避免在旧目录 / 索引已搬移后才报错造成半迁移
    let jsonl_workspace = old_workspace.clone().or_else(|| {
        ext_workspace_of_conv(root, source, &key.uid, &key.ns, &key.ws, &key.conv_id)
    });
    let old_jsonl = resolve_ext_jsonl(&env.cli_projects, jsonl_workspace.as_deref(), &key.conv_id);
    let new_jsonl_path = env
        .cli_projects
        .join(cli_project_dir_name(new_ws))
        .join(format!("{}.jsonl", key.conv_id));
    if let Some(ref old) = old_jsonl {
        if old != &new_jsonl_path && new_jsonl_path.exists() {
            return Err(format!(
                "目标工作区已存在同名 5.1 会话文件：{}",
                new_jsonl_path.display()
            ));
        }
    }

    // 工作区、旧目录、ns 与 5.1 正文都已经在目标位置时，才直接返回。
    // 注意：必须同时满足「目录一致 / ns 一致 / jsonl 一致」——否则第一次迁移落进
    // 错误位置时，再次迁移会因为「工作区没变」被提前挡回，永远修不好（P2）。
    let same_workspace = old_workspace
        .as_deref()
        .map(|w| fs_path_norm(w).eq_ignore_ascii_case(&fs_path_norm(new_ws)))
        .unwrap_or(false);
    let ns_ok = if ns_is_ws {
        decode_ns_workspace(&key.ns)
            .map(|w| fs_path_norm(&w).eq_ignore_ascii_case(&fs_path_norm(new_ws)))
            .unwrap_or(false)
    } else {
        true
    };
    let jsonl_ok = old_jsonl
        .as_deref()
        .map(|p| p == new_jsonl_path)
        .unwrap_or(true);
    if same_workspace && ns_ok && jsonl_ok && old_ws_dir == new_ws_dir {
        return Ok(json!({
            "ok": true, "changed": false,
            "source": source, "sessionId": session_id,
            "from": old_workspace, "to": new_ws,
            "steps": ["工作目录未变化，无需迁移"],
            "warnings": [],
            "backup": Value::Null,
        }));
    }

    let do_backup = env.backup_enabled;
    let backup_dir = env.new_backup_dir("workspace-migrate");
    if do_backup {
        std::fs::create_dir_all(&backup_dir).map_err(|e| format!("创建迁移备份目录失败：{e}"))?;
    }
    let mut steps: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    // 1) 备份数据库与会话正文目录
    let db_path = ext_db_path(root, source, &key.uid)?;
    if do_backup {
        if db_path.is_file() {
            let _ = backup_ext_db(root, source, &key.uid, &backup_dir, env.backup_enabled)?;
            steps.push("已备份 codebuddy.db".to_string());
        }
        if old_conv_dir.is_dir() {
            let dst = backup_dir.join("conv").join(&key.conv_id);
            copy_path(&old_conv_dir, &dst)?;
            steps.push("已备份会话正文目录".to_string());
        }
    }

    // 2) 搬会话正文目录并合并历史索引（源=重命名后的哈希目录，目标=用户要迁到的新目录，
    //    两者都可能有 data，按「读→合并→清理源」进行，绝不直接报错覆盖）
    let mut physically_moved = false;
    let mut index_changed = false;
    if old_conv_dir.is_dir() || old_ws_dir.is_dir() {
        if old_ws_dir == new_ws_dir {
            steps.push("正文目录位置未变，跳过搬移".to_string());
        } else {
            let (moved, idx_changed) =
                move_ext_dir(&old_ws_dir, &new_ws_dir, &key.conv_id, &new_hash)?;
            physically_moved = moved;
            index_changed = idx_changed;
            if physically_moved {
                steps.push(format!("会话正文目录已搬至 / 合并到 {}", new_ws_dir.display()));
            } else {
                steps.push(format!(
                    "会话正文已在目标工作区目录中，无需搬移（{}）",
                    new_ws_dir.display()
                ));
            }
        }
    } else {
        warnings.push("未找到旧会话正文目录，仅更新索引 / 数据库".to_string());
    }

    // 2.2) 插件 5.1 正文：`~/.codebuddy/projects/<cwd编码>/<convId>.jsonl`。
    //      换工作区时与 db 行一起搬到新工作区对应的项目目录，并逐行改写 cwd；
    //      两代正文并存时（旧 history 目录 + 5.1 jsonl）两边都迁，保证任一读取方都能找到。
    let mut jsonl_moved = false;
    if let Some(old_jsonl) = old_jsonl {
        let new_proj_dir = env.cli_projects.join(cli_project_dir_name(new_ws));
        let new_jsonl = new_proj_dir.join(format!("{}.jsonl", key.conv_id));
        if old_jsonl != new_jsonl {
            if new_jsonl.exists() {
                return Err(format!(
                    "目标工作区已存在同名 5.1 会话文件：{}",
                    new_jsonl.display()
                ));
            }
            let backup_cli = backup_dir.join("cli");
            if do_backup {
                std::fs::create_dir_all(&backup_cli)
                    .map_err(|e| format!("创建迁移备份目录失败：{e}"))?;
                copy_path(&old_jsonl, &backup_cli.join(format!("{}.jsonl", key.conv_id)))?;
            }
            std::fs::create_dir_all(&new_proj_dir)
                .map_err(|e| format!("创建目标项目目录失败：{e}"))?;
            if let Err(e) = rewrite_cli_cwd(&old_jsonl, &new_jsonl, new_ws) {
                let _ = remove_path(&new_jsonl);
                return Err(e);
            }
            let old_rollback = old_jsonl.with_file_name(format!(
                "{}.file-rollback.ndjson",
                key.conv_id
            ));
            if old_rollback.is_file() {
                let _ = move_path(
                    &old_rollback,
                    &new_proj_dir.join(format!("{}.file-rollback.ndjson", key.conv_id)),
                );
            }
            if let Some(old_parent) = old_jsonl.parent() {
                let old_side = old_parent.join(&key.conv_id);
                if old_side.is_dir() {
                    if do_backup {
                        let _ = copy_path(&old_side, &backup_cli.join(&key.conv_id));
                    }
                    let _ = move_path(&old_side, &new_proj_dir.join(&key.conv_id));
                }
            }
            let _ = remove_path(&old_jsonl);
            jsonl_moved = true;
            steps.push(format!("5.1 会话正文已迁到 {}", new_jsonl.display()));
        }
    }

    // 2.5) 清理其它哈希目录里残留的同一条索引条目。
    //      历史迁移（或旧版本只搬目录没删旧索引）会让同一条会话同时挂在旧、新两个哈希目录里，
    //      列表里就会出现两条（旧的那条还读不到正文 / 工作区），这里顺手清干净。
    let mut stale_indexes_cleaned = 0usize;
    for dir in find_ext_ws_dirs_with_conv(root, source, &key.uid, &key.conv_id) {
        if dir == new_ws_dir {
            continue;
        }
        if remove_ext_index_entry(&dir.join("index.json"), &key.conv_id).unwrap_or(false) {
            stale_indexes_cleaned += 1;
        }
    }
    if stale_indexes_cleaned > 0 {
        steps.push(format!(
            "已清理 {stale_indexes_cleaned} 个旧哈希目录里残留的索引条目"
        ));
    }

    // 3) 改写数据库工作区列
    let mut db_updated = false;
    if db_path.is_file() {
        match update_ext_workspace_columns(&db_path, &key, new_ws) {
            Ok(0) => {
                // 会话只存在于历史索引、数据库没有对应行：这是正常的「旧版索引」会话。
                warnings.push(
                    "这条会话只存在于历史索引，codebuddy.db 里没有对应记录，已改好索引与目录（原平台按工作区重新扫描即可）"
                        .to_string(),
                );
                steps.push("已更新历史索引与目录（数据库无对应行，跳过）".to_string());
            }
            Ok(_) => {
                db_updated = true;
                steps.push("已改写 codebuddy.db 工作区列并递增 revision".to_string());
            }
            Err(e) => return Err(e),
        }
    } else {
        warnings.push("该账号没有 codebuddy.db，仅处理历史目录与索引".to_string());
    }

    // 4) 改写会话正文里内嵌的「Workspace Folder:」工作区提示（列表正是从这里兜底读工作区）。
    //    在「所有出现过这条会话的哈希目录」里找正文，避免旧目录被搬走 / 改名后漏改。
    let from_ws_for_hint: Option<String> = old_workspace
        .clone()
        .filter(|w| !w.trim().is_empty());
    let mut hint_targets: Vec<PathBuf> = Vec::new();
    for ws_dir in find_ext_ws_dirs_with_conv(root, source, &key.uid, &key.conv_id) {
        let cd = ws_dir.join(&key.conv_id);
        if cd.is_dir() && !hint_targets.contains(&cd) {
            hint_targets.push(cd);
        }
    }
    if new_conv_dir.is_dir() && !hint_targets.contains(&new_conv_dir) {
        hint_targets.push(new_conv_dir.clone());
    }
    if old_conv_dir.is_dir() && !hint_targets.contains(&old_conv_dir) {
        hint_targets.push(old_conv_dir.clone());
    }
    let mut msg_files_rewritten = 0usize;
    for dir in &hint_targets {
        msg_files_rewritten +=
            rewrite_conv_message_workspace(dir, from_ws_for_hint.as_deref(), new_ws);
    }
    if msg_files_rewritten > 0 {
        steps.push(format!("已改写 {} 个消息文件里的工作区提示", msg_files_rewritten));
    }

    // 5) 本地状态里的该会话复合键若引用了旧 ns，清理旧键（如果有 stash 等）
    let _ = source;

    let changed = physically_moved
        || index_changed
        || stale_indexes_cleaned > 0
        || db_updated
        || msg_files_rewritten > 0
        || jsonl_moved;
    Ok(json!({
        "ok": true,
        "changed": changed,
        "source": source,
        "sessionId": session_id,
        "from": old_workspace,
        "to": new_ws,
        "oldDir": old_conv_dir.display().to_string(),
        "newDir": new_conv_dir.display().to_string(),
        "backup": do_backup.then(|| backup_dir.display().to_string()),
        "steps": steps,
        "warnings": warnings,
    }))
}

/// 逐行改写 CLI jsonl 里的 `cwd` 字段并写到 `dst`（5.1 正文与 CLI 共用同一格式）。
pub(crate) fn rewrite_cli_cwd(src: &Path, dst: &Path, new_ws: &str) -> Result<(), String> {
    let file = std::fs::File::open(src).map_err(|e| format!("读取会话文件失败：{e}"))?;
    let reader = BufReader::with_capacity(256 * 1024, file);
    let tmp = dst.with_extension("jsonl.nexum-tmp");
    let out = std::fs::File::create(&tmp).map_err(|e| format!("创建目标文件失败：{e}"))?;
    let mut writer = BufWriter::new(out);
    for line in reader.lines() {
        let line = line.map_err(|e| format!("读取行失败：{e}"))?;
        if line.trim().is_empty() {
            writer.write_all(b"\n").map_err(|e| format!("写入失败：{e}"))?;
            continue;
        }
        let out_line = match serde_json::from_str::<Value>(&line) {
            Ok(mut v) if v.get("cwd").map(Value::is_string).unwrap_or(false) => {
                v["cwd"] = Value::String(new_ws.to_string());
                serde_json::to_string(&v).map_err(|e| format!("序列化行失败：{e}"))?
            }
            _ => line,
        };
        writer
            .write_all(out_line.as_bytes())
            .and_then(|_| writer.write_all(b"\n"))
            .map_err(|e| format!("写入失败：{e}"))?;
    }
    writer.flush().map_err(|e| format!("刷新失败：{e}"))?;
    drop(writer);
    std::fs::rename(&tmp, dst).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换会话文件失败：{e}")
    })
}
