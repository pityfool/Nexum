//! CodeBuddy CLI 会话编排入口（列表 / 正文 / 更新 / 回收站 / 工作目录迁移）。
//!
//! 存储布局：`~/.codebuddy/projects/<cli_project_dir_name(cwd)>/<sessionId>.jsonl`
//! （`type == "message"` 行；`custom-title` 行为重命名记录；同目录还有
//! `<sid>.file-rollback.ndjson`、`<sid>/` 侧目录与 `~/.codebuddy/file-history/<sid>/`）。
//!
//! 本模块负责环境注入、复合键解析、CLI 路径拼接与删除 / 迁移编排：
//! - 列表 / 正文读取在 [`super::cli_read`]；
//! - 更新（重命名 / 置顶）在 [`super::cli_write`]；
//! - 软删 / 恢复 / 彻底删除在 [`super::cli_lifecycle`]。
//!
//! 不依赖 `tool_sessions::ToolEnv`：路径、回收站根与备份开关全部由 [`CliOpsEnv`] 注入，
//! 宿主接线时把 `ToolEnv` 的字段与 `settings::backup_enabled()` 填进来即可。

use std::collections::HashSet;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::infrastructure::fs_store::{copy_path, move_path, remove_path};

use super::ext_ops::rewrite_cli_cwd;
use super::paths::{cli_project_dir_name, safe_segment};

// 统一门面：宿主接线后直接经 `codebuddy::cli_ops::*` 调用，无需分别记住三个子模块。
#[allow(unused_imports)]
pub(crate) use super::cli_lifecycle::{hard_delete_cli, restore_cli, soft_delete_cli};
#[allow(unused_imports)]
pub(crate) use super::cli_read::{list_cli, transcript_cli};
#[allow(unused_imports)]
pub(crate) use super::cli_write::update_cli;

/// CodeBuddy CLI 来源标识（工具会话复合键第 1 段）。
pub(crate) const SOURCE_CODEBUDDY_CLI: &str = "codebuddy-cli";

/// 一次 CLI 会话操作涉及的全部本机路径与备份开关。
///
/// 由宿主按真实环境或测试临时目录构造，模块内部不读取全局设置单例。
#[derive(Clone, Debug)]
pub(crate) struct CliOpsEnv {
    pub(crate) cli_projects: PathBuf,
    pub(crate) state_path: PathBuf,
    pub(crate) cli_trash_root: PathBuf,
    pub(crate) backup_root: PathBuf,
    pub(crate) backup_enabled: bool,
}

impl CliOpsEnv {
    pub(crate) fn new(
        cli_projects: impl Into<PathBuf>,
        state_path: impl Into<PathBuf>,
        cli_trash_root: impl Into<PathBuf>,
        backup_root: impl Into<PathBuf>,
        backup_enabled: bool,
    ) -> Self {
        Self {
            cli_projects: cli_projects.into(),
            state_path: state_path.into(),
            cli_trash_root: cli_trash_root.into(),
            backup_root: backup_root.into(),
            backup_enabled,
        }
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

/// CLI 复合键 `codebuddy-cli||<proj>||<sid>` 中真正参与定位的两段。
#[derive(Debug)]
pub(crate) struct CliKey {
    pub(crate) proj: String,
    pub(crate) sid: String,
}

/// 解析并校验 CLI 会话复合键；错误文案与宿主 `tool_sessions::parse_cli_key` 保持一致。
pub(crate) fn parse_cli_key(session_key: &str) -> Result<CliKey, String> {
    let key = session_key.trim();
    if key.is_empty() {
        return Err("缺少会话 id".to_string());
    }
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != 5 {
        return Err("会话 id 格式无效".to_string());
    }
    if !parts[0].is_empty() && parts[0] != SOURCE_CODEBUDDY_CLI {
        return Err("会话来源与 id 不匹配".to_string());
    }
    let (proj, sid) = (parts[2], parts[4]);
    if proj.is_empty() || sid.is_empty() {
        return Err("会话 id 缺少定位信息".to_string());
    }
    if !safe_segment(proj) || !safe_segment(sid) {
        return Err("会话 id 中的路径片段无效".to_string());
    }
    Ok(CliKey {
        proj: proj.to_string(),
        sid: sid.to_string(),
    })
}

/// 会话正文路径：`<cli_projects>/<proj>/<sid>.jsonl`。
pub(crate) fn cli_session_path(env: &CliOpsEnv, key: &CliKey) -> PathBuf {
    env.cli_projects
        .join(&key.proj)
        .join(format!("{}.jsonl", key.sid))
}

/// 会话文件回滚记录路径：`<cli_projects>/<proj>/<sid>.file-rollback.ndjson`。
pub(crate) fn cli_rollback_path(env: &CliOpsEnv, key: &CliKey) -> PathBuf {
    env.cli_projects
        .join(&key.proj)
        .join(format!("{}.file-rollback.ndjson", key.sid))
}

/// 会话侧目录路径：`<cli_projects>/<proj>/<sid>/`。
pub(crate) fn cli_side_dir(env: &CliOpsEnv, key: &CliKey) -> PathBuf {
    env.cli_projects.join(&key.proj).join(&key.sid)
}

/// 文件历史目录：`<cli_projects 的父目录>/file-history/<sid>/`
/// （默认即 `~/.codebuddy/file-history/<sid>/`）。
pub(crate) fn cli_file_history_dir(env: &CliOpsEnv, sid: &str) -> Option<PathBuf> {
    env.cli_projects
        .parent()
        .map(|p| p.join("file-history").join(sid))
}

/// 删除 CLI 会话（宿主 `delete` 适配器入口）：解析 / 去重复合键后走软删或硬删。
///
/// `hard = false` 移入回收站（可恢复）；`hard = true` 先备份再彻底删除。
/// 空清单校验由宿主完成，这里保持原适配器语义（空清单返回 `changed = 0`）。
pub(crate) fn delete_cli(
    env: &CliOpsEnv,
    session_keys: &[String],
    hard: bool,
) -> Result<Value, String> {
    let mut keys: Vec<CliKey> = Vec::with_capacity(session_keys.len());
    let mut seen: HashSet<String> = HashSet::new();
    for raw in session_keys {
        let key = parse_cli_key(raw)?;
        if seen.insert(format!("{}|{}", key.proj, key.sid)) {
            keys.push(key);
        }
    }
    if hard {
        let backup_dir = env.new_backup_dir("cli-delete");
        hard_delete_cli(env, &keys, &backup_dir)
    } else {
        soft_delete_cli(env, &keys)
    }
}

/// 迁移一条 CLI 会话的工作目录（真写平台原始数据：改写 jsonl 每行 `cwd` 并搬到新项目目录）。
///
/// 顺序与宿主 `tool_sessions::migrate_cli` 一致：先按 `env.backup_enabled` 备份原文件 /
/// 回滚记录 / 侧目录，再建目标项目目录、做同名冲突预检（`目标位置已存在同名会话文件`），
/// 然后逐行改写 `cwd` 写入目标文件，最后搬移附属文件、移除旧文件并清理空的旧项目目录。
pub(crate) fn migrate_cli(
    env: &CliOpsEnv,
    session_id: &str,
    new_ws: &str,
) -> Result<Value, String> {
    let key = parse_cli_key(session_id)?;
    let old_file = cli_session_path(env, &key);
    if !old_file.is_file() {
        return Err(format!("未找到会话文件：{}", old_file.display()));
    }
    let old_rollback = cli_rollback_path(env, &key);
    let old_side = cli_side_dir(env, &key);

    let new_proj = cli_project_dir_name(new_ws);
    let new_dir = env.cli_projects.join(&new_proj);
    let new_file = new_dir.join(format!("{}.jsonl", key.sid));

    let do_backup = env.backup_enabled;
    let backup_dir = env.new_backup_dir("workspace-migrate");
    let dst = backup_dir.join("cli");
    if do_backup {
        copy_path(&old_file, &dst.join(format!("{}.jsonl", key.sid)))?;
        if old_rollback.is_file() {
            let _ = copy_path(
                &old_rollback,
                &dst.join(format!("{}.file-rollback.ndjson", key.sid)),
            );
        }
        if old_side.is_dir() {
            let _ = copy_path(&old_side, &dst.join(&key.sid));
        }
    }

    std::fs::create_dir_all(&new_dir).map_err(|e| format!("创建目标项目目录失败：{e}"))?;
    if new_file.exists() && new_file != old_file {
        return Err(format!("目标位置已存在同名会话文件：{}", new_file.display()));
    }
    rewrite_cli_cwd(&old_file, &new_file, new_ws)?;

    if old_file != new_file {
        if old_rollback.is_file() {
            let _ = move_path(
                &old_rollback,
                &new_dir.join(format!("{}.file-rollback.ndjson", key.sid)),
            );
        }
        if old_side.is_dir() {
            let _ = move_path(&old_side, &new_dir.join(&key.sid));
        }
        let _ = remove_path(&old_file);
        let old_proj_dir = env.cli_projects.join(&key.proj);
        if old_proj_dir.is_dir()
            && std::fs::read_dir(&old_proj_dir)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false)
        {
            let _ = std::fs::remove_dir(&old_proj_dir);
        }
    }

    Ok(json!({
        "ok": true,
        "changed": true,
        "source": SOURCE_CODEBUDDY_CLI,
        "sessionId": session_id,
        "from": key.proj,
        "to": new_proj,
        "oldDir": old_file.display().to_string(),
        "newDir": new_file.display().to_string(),
        "backup": do_backup.then(|| backup_dir.display().to_string()),
        "steps": if do_backup {
            vec!["已备份 CLI 会话文件", "已改写每行 cwd 并搬移文件"]
        } else {
            vec!["已改写每行 cwd 并搬移文件"]
        },
        "warnings": [],
    }))
}
