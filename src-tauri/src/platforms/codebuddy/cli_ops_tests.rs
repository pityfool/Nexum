//! CodeBuddy CLI 会话编排切片的回归测试（只碰临时目录，不读写真实用户数据）。
//!
//! 用例从 `tool_sessions::tests` 的 CLI 场景移植而来，环境改由 [`CliOpsEnv`] 注入，
//! 不依赖全局 `settings::backup_override`。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{json, Value};

use super::cli_ops::{
    delete_cli, list_cli, migrate_cli, parse_cli_key, restore_cli, transcript_cli, update_cli,
    CliOpsEnv, SOURCE_CODEBUDDY_CLI,
};
use super::cli_read::scan_cli_session;
use super::ext_ops::composite_key;
use super::paths::cli_project_dir_name;
use super::state::load_local_state;

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_root(tag: &str) -> TempRoot {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "nexum-codebuddy-cli-{tag}-{}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0),
        n
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempRoot(dir)
}

fn env_at(base: &Path, backup_enabled: bool) -> CliOpsEnv {
    CliOpsEnv::new(
        base.join("projects"),
        base.join("state.json"),
        base.join("trash").join("tool-sessions-cli"),
        base.join("backups"),
        backup_enabled,
    )
}

fn write_cli_session(proj_dir: &Path, sid: &str, messages: &[(&str, &str)]) -> PathBuf {
    std::fs::create_dir_all(proj_dir).unwrap();
    let path = proj_dir.join(format!("{sid}.jsonl"));
    let mut lines = vec![serde_json::to_string(&json!({
        "type": "session-meta",
        "cwd": "e:/project/demo",
    }))
    .unwrap()];
    lines.push(
        serde_json::to_string(&json!({
            "type": "ai-title",
            "title": "自动标题",
        }))
        .unwrap(),
    );
    for (i, (role, text)) in messages.iter().enumerate() {
        lines.push(
            serde_json::to_string(&json!({
                "type": "message",
                "role": role,
                "content": text,
                "timestamp": 1796000000000i64 + i as i64,
            }))
            .unwrap(),
        );
    }
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    path
}

fn cli_key(proj: &str, sid: &str) -> String {
    composite_key(SOURCE_CODEBUDDY_CLI, "", proj, "", sid)
}

fn only_entry(dir: &Path) -> PathBuf {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    assert_eq!(entries.len(), 1, "期望目录里只有一项：{}", dir.display());
    entries.remove(0)
}

#[test]
fn cli_list_rename_pin_soft_delete_restore_and_hard_delete() {
    let root = temp_root("lifecycle");
    let base = &root.0;
    let env = env_at(base, true);
    let proj = "e-project-demo";
    let sid = "sess0001";
    let proj_dir = env.cli_projects.join(proj);
    let file = write_cli_session(
        &proj_dir,
        sid,
        &[("user", "帮我看看这个项目"), ("assistant", "好的")],
    );
    // 侧目录、回滚记录与 file-history（clients 共用 ~/.codebuddy 父目录）
    std::fs::create_dir_all(proj_dir.join(sid).join("tool-results")).unwrap();
    std::fs::write(proj_dir.join(format!("{sid}.file-rollback.ndjson")), "{}\n").unwrap();
    let fh = base.join("file-history").join(sid);
    std::fs::create_dir_all(&fh).unwrap();
    std::fs::write(fh.join("v1"), "snapshot").unwrap();

    // 列表：标题 / 工作目录 / 可编辑标记与返回形状
    let list = list_cli(&env).unwrap();
    assert_eq!(list["source"], SOURCE_CODEBUDDY_CLI);
    assert_eq!(list["sourceLabel"], "CodeBuddy CLI");
    assert_eq!(list["found"], true);
    assert_eq!(list["total"], 1);
    assert_eq!(list["root"], env.cli_projects.to_string_lossy().as_ref());
    let s = &list["sessions"][0];
    assert_eq!(s["title"], "自动标题");
    assert_eq!(s["rawTitle"], "自动标题");
    assert!(s["customTitle"].is_null());
    assert_eq!(s["workspace"], "e:/project/demo");
    assert_eq!(s["cwdLabel"], "demo");
    assert_eq!(s["messageCount"], 2);
    assert_eq!(s["canEdit"], true);
    assert!(s["deletedAt"].is_null());

    let key = cli_key(proj, sid);
    let original = std::fs::read_to_string(&file).unwrap();
    // 重命名 → 先备份再追加 custom-title
    let r = update_cli(&env, &key, &json!({ "title": "手动标题" })).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["id"], key);
    assert_eq!(r["updated"], 1);
    assert_eq!(r["customTitle"], "手动标题");
    assert_eq!(r["pinned"], false);
    assert!(r["revision"].is_null());
    assert_eq!(r["storage"], "jsonl");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\"custom-title\""));
    assert_eq!(
        scan_cli_session(&file).custom_title.as_deref(),
        Some("手动标题")
    );
    let backup_dir = only_entry(&env.backup_root);
    assert!(backup_dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .ends_with("-cli-rename"));
    assert_eq!(
        std::fs::read_to_string(backup_dir.join(format!("{sid}.jsonl"))).unwrap(),
        original,
        "重命名前的备份应等于原始 jsonl"
    );

    // 置顶 → 本地状态（不重写 jsonl）
    let before_pin = std::fs::read_to_string(&file).unwrap();
    let r = update_cli(&env, &key, &json!({ "pin": true })).unwrap();
    assert_eq!(r["pinned"], true);
    assert_eq!(r["updated"], 1);
    assert_eq!(r["customTitle"], "手动标题");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before_pin);
    let list = list_cli(&env).unwrap();
    assert_eq!(list["sessions"][0]["convId"], sid);
    assert_eq!(list["sessions"][0]["pinned"], true);
    assert!(list["sessions"][0]["pinnedAt"].is_i64());

    // 清空标题 → 去掉全部 custom-title 行，其它行原样保留
    let r = update_cli(&env, &key, &json!({ "title": null })).unwrap();
    assert!(r["customTitle"].is_null());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("custom-title"));
    assert!(text.contains("帮我看看这个项目"));
    assert!(text.contains("自动标题"));
    let list = list_cli(&env).unwrap();
    assert_eq!(list["sessions"][0]["title"], "自动标题");
    assert_eq!(list["sessions"][0]["pinned"], true);

    // 软删 → 会话文件、回滚记录、侧目录、file-history 全部移入 Nexum 回收站
    let r = delete_cli(&env, std::slice::from_ref(&key), false).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["changed"], 1);
    assert!(!file.exists());
    assert!(!proj_dir.join(sid).exists());
    assert!(!proj_dir.join(format!("{sid}.file-rollback.ndjson")).exists());
    assert!(!fh.exists());
    let trash_dir = only_entry(&env.cli_trash_root);
    assert!(trash_dir.join("session.jsonl").is_file());
    assert!(trash_dir.join("session.file-rollback.ndjson").is_file());
    assert!(trash_dir.join("side").join("tool-results").is_dir());
    assert!(trash_dir.join("file-history").join("v1").is_file());
    let list = list_cli(&env).unwrap();
    let trashed = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["convId"] == sid)
        .cloned()
        .unwrap();
    assert!(trashed["deletedAt"].is_i64());
    assert_eq!(trashed["title"], "自动标题");
    assert_eq!(trashed["workspace"], "e:/project/demo");
    assert_eq!(trashed["messageCount"], 2);

    // 回收站中的会话拒绝修改；重复软删幂等
    let err = update_cli(&env, &key, &json!({ "title": "x" })).unwrap_err();
    assert_eq!(err, "这条会话已在回收站中，请先恢复后再修改");
    let again = delete_cli(&env, std::slice::from_ref(&key), false).unwrap();
    assert_eq!(again["changed"], 0);

    // 恢复 → 文件与附属目录移回原位，状态条目移除
    let r = restore_cli(&env, std::slice::from_ref(&key)).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["changed"], 1);
    assert!(file.is_file());
    assert!(proj_dir.join(sid).join("tool-results").is_dir());
    assert!(proj_dir.join(format!("{sid}.file-rollback.ndjson")).is_file());
    assert!(fh.join("v1").is_file());
    assert!(!trash_dir.exists());
    let list = list_cli(&env).unwrap();
    assert_eq!(list["total"], 1);
    assert!(list["sessions"][0]["deletedAt"].is_null());

    // 彻底删除 → 备份后删除文件与状态
    let r = delete_cli(&env, std::slice::from_ref(&key), true).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["changed"], 1);
    assert_eq!(r["filesRemoved"], 4);
    assert!(r["backup"].is_string());
    assert!(r["warnings"].as_array().unwrap().is_empty());
    assert!(!file.exists());
    assert!(!fh.exists());
    let backed = PathBuf::from(r["backup"].as_str().unwrap());
    assert!(backed.join("session.jsonl").is_file());
    assert!(backed.join("session.file-rollback.ndjson").is_file());
    assert!(backed.join("side").join("tool-results").is_dir());
    assert!(backed.join("file-history").join("v1").is_file());
    let state = load_local_state(&env.state_path);
    assert!(state["sessions"].get(&key).is_none());
    assert!(state["cliTrash"].get(&key).is_none());
    let list = list_cli(&env).unwrap();
    assert_eq!(list["found"], false);
    assert_eq!(list["total"], 0);
}

#[test]
fn cli_list_skips_empty_and_rollback_files() {
    let root = temp_root("list-filter");
    let env = env_at(&root.0, true);
    let proj_dir = env.cli_projects.join("e-project-demo");
    // 只有 session-meta 的空会话不展示
    std::fs::create_dir_all(&proj_dir).unwrap();
    std::fs::write(
        proj_dir.join("empty.jsonl"),
        "{\"type\":\"session-meta\",\"cwd\":\"e:/project/demo\"}\n",
    )
    .unwrap();
    // file-rollback 文件不是会话
    write_cli_session(&proj_dir, "sess-a", &[("user", "hi")]);
    std::fs::write(
        proj_dir.join("sess-a.file-rollback.ndjson"),
        "{\"type\":\"message\",\"role\":\"user\",\"content\":\"x\"}\n",
    )
    .unwrap();
    let list = list_cli(&env).unwrap();
    let sessions = list["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["convId"], "sess-a");
}

#[test]
fn cli_transcript_paginates_and_reports_missing() {
    let root = temp_root("transcript");
    let env = env_at(&root.0, true);
    let proj = "e-project-demo";
    let sid = "sess-t1";
    write_cli_session(
        &env.cli_projects.join(proj),
        sid,
        &[("user", "你好"), ("assistant", "你好，有什么可以帮你")],
    );
    let key = cli_key(proj, sid);
    let page = transcript_cli(&env, &key, None, Some(1)).unwrap();
    assert_eq!(page["source"], SOURCE_CODEBUDDY_CLI);
    assert_eq!(page["sessionId"], key);
    assert_eq!(page["found"], true);
    assert_eq!(page["count"], 1);
    assert_eq!(page["totalMessages"], 2);
    assert_eq!(page["hasMore"], true);
    assert_eq!(page["nextCursor"], 1);
    assert_eq!(page["questions"].as_array().unwrap().len(), 1);
    assert_eq!(page["messages"][0]["role"], "assistant");

    let cursor = page["nextCursor"].as_u64().map(|v| v as usize);
    let older = transcript_cli(&env, &key, cursor, Some(1)).unwrap();
    assert_eq!(older["count"], 1);
    assert_eq!(older["hasMore"], false);
    assert!(older["nextCursor"].is_null());
    assert!(older["questions"].as_array().unwrap().is_empty());
    assert_eq!(older["messages"][0]["role"], "user");

    // 找不到文件不报错，found=false
    let missing = transcript_cli(&env, &cli_key(proj, "nope"), None, None).unwrap();
    assert_eq!(missing["found"], false);
    assert_eq!(missing["count"], 0);
    // 非法键错误文案
    assert_eq!(
        transcript_cli(&env, "bad", None, None).unwrap_err(),
        "会话 id 格式无效"
    );
    assert_eq!(
        transcript_cli(&env, "codebuddy-cli|||x|", None, None).unwrap_err(),
        "会话 id 缺少定位信息"
    );
    assert_eq!(
        transcript_cli(&env, "vscode-ext||p||s", None, None).unwrap_err(),
        "会话来源与 id 不匹配"
    );
}

#[test]
fn cli_migrate_rewrites_cwd_and_moves_file_and_attachments() {
    let root = temp_root("migrate");
    let base = &root.0;
    let env = env_at(base, true);
    let old_proj = "e-project-old";
    let sid = "sess-1";
    let proj_dir = env.cli_projects.join(old_proj);
    std::fs::create_dir_all(&proj_dir).unwrap();
    let file = proj_dir.join(format!("{sid}.jsonl"));
    let lines = vec![
        json!({"type":"session-meta","id":"m0","sessionId":sid,"cwd":"e:/project/old"}),
        json!({"type":"message","id":"m1","role":"user","sessionId":sid,"cwd":"e:/project/old","content":"hi"}),
    ];
    let mut body = String::new();
    for l in &lines {
        body.push_str(&serde_json::to_string(l).unwrap());
        body.push('\n');
    }
    std::fs::write(&file, &body).unwrap();
    std::fs::write(proj_dir.join(format!("{sid}.file-rollback.ndjson")), "{}\n").unwrap();
    std::fs::create_dir_all(proj_dir.join(sid)).unwrap();
    std::fs::write(proj_dir.join(sid).join("tool-results.txt"), "r").unwrap();

    let key = cli_key(old_proj, sid);
    let new_ws = "E:/project/new";
    let r = migrate_cli(&env, &key, new_ws).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["changed"], true);
    assert_eq!(r["source"], SOURCE_CODEBUDDY_CLI);
    assert_eq!(r["sessionId"], key);
    assert_eq!(r["from"], old_proj);
    let new_proj = cli_project_dir_name(new_ws);
    assert_eq!(new_proj, "e-project-new");
    assert_eq!(r["to"], new_proj);
    let new_file = env.cli_projects.join(&new_proj).join(format!("{sid}.jsonl"));
    assert_eq!(r["oldDir"], file.display().to_string());
    assert_eq!(r["newDir"], new_file.display().to_string());
    assert!(r["backup"].is_string());
    assert_eq!(r["steps"].as_array().unwrap().len(), 2);
    assert!(r["warnings"].as_array().unwrap().is_empty());

    assert!(new_file.is_file(), "文件应搬到新项目目录");
    assert!(!file.exists(), "旧文件应移除");
    assert!(!proj_dir.exists(), "旧空项目目录应被清理");
    let new_dir = env.cli_projects.join(&new_proj);
    assert!(new_dir
        .join(format!("{sid}.file-rollback.ndjson"))
        .is_file());
    assert!(new_dir.join(sid).join("tool-results.txt").is_file());

    // 所有行的 cwd 都应改成新路径
    let content = std::fs::read_to_string(&new_file).unwrap();
    assert_eq!(content.lines().count(), 2);
    for line in content.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        assert_eq!(v["cwd"], new_ws);
    }

    // 备份目录里保留了旧文件、回滚记录与侧目录
    let backup_dir = PathBuf::from(r["backup"].as_str().unwrap());
    assert!(backup_dir.join("cli").join(format!("{sid}.jsonl")).is_file());
    assert_eq!(
        std::fs::read_to_string(backup_dir.join("cli").join(format!("{sid}.jsonl"))).unwrap(),
        body
    );
    assert!(backup_dir
        .join("cli")
        .join(format!("{sid}.file-rollback.ndjson"))
        .is_file());
    assert!(backup_dir.join("cli").join(sid).join("tool-results.txt").is_file());
}

#[test]
fn cli_migrate_same_workspace_rewrites_in_place() {
    let root = temp_root("migrate-same");
    let env = env_at(&root.0, true);
    let proj = "e-project-demo";
    let sid = "sess-same";
    let file = write_cli_session(&env.cli_projects.join(proj), sid, &[("user", "hi")]);
    let key = cli_key(proj, sid);
    // 新路径归一后仍是同一个项目目录（仅盘符大小写不同）：原地改写每行的 cwd
    let r = migrate_cli(&env, &key, "E:/project/demo").unwrap();
    assert_eq!(r["changed"], true);
    assert_eq!(r["from"], proj);
    assert_eq!(r["to"], proj);
    assert!(file.is_file());
    let content = std::fs::read_to_string(&file).unwrap();
    let mut seen_cwd = 0;
    for line in content.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        if let Some(cwd) = v.get("cwd").and_then(Value::as_str) {
            assert_eq!(cwd, "E:/project/demo");
            seen_cwd += 1;
        }
    }
    assert_eq!(seen_cwd, 1, "session-meta 行的 cwd 应被改写");
}

#[test]
fn cli_migrate_conflict_keeps_source_and_target_untouched() {
    let root = temp_root("conflict");
    let env = env_at(&root.0, true);
    let old_proj = "e-project-old";
    let sid = "sess-c";
    let old_file = write_cli_session(&env.cli_projects.join(old_proj), sid, &[("user", "hi")]);
    let new_ws = "e:/project/new";
    let new_proj = cli_project_dir_name(new_ws);
    let new_file = env.cli_projects.join(&new_proj).join(format!("{sid}.jsonl"));
    std::fs::create_dir_all(new_file.parent().unwrap()).unwrap();
    std::fs::write(&new_file, "existing\n").unwrap();

    let key = cli_key(old_proj, sid);
    let err = migrate_cli(&env, &key, new_ws).unwrap_err();
    assert!(
        err.starts_with("目标位置已存在同名会话文件："),
        "错误文案应保持原样：{err}"
    );
    assert!(old_file.is_file(), "冲突时旧文件必须保留");
    assert_eq!(
        std::fs::read_to_string(&new_file).unwrap(),
        "existing\n",
        "冲突时目标文件不被覆盖"
    );
    // 原编排先备份再做冲突预检，因此备份目录已生成（保留既有顺序语义）
    assert!(env.backup_root.is_dir());
}

#[test]
fn cli_restore_failure_rolls_back_partial_moves() {
    let root = temp_root("restore-rollback");
    let env = env_at(&root.0, true);
    let proj = "e-project-demo";
    let sid = "sess-rb";
    let file = write_cli_session(&env.cli_projects.join(proj), sid, &[("user", "hi")]);
    std::fs::write(
        env.cli_projects
            .join(proj)
            .join(format!("{sid}.file-rollback.ndjson")),
        "{}\n",
    )
    .unwrap();
    std::fs::create_dir_all(env.cli_projects.join(proj).join(sid)).unwrap();
    std::fs::write(
        env.cli_projects.join(proj).join(sid).join("artifact.txt"),
        "a",
    )
    .unwrap();
    let key = cli_key(proj, sid);
    delete_cli(&env, std::slice::from_ref(&key), false).unwrap();
    // 在回滚记录原位放一个同名目录，制造「第二项恢复失败」（此时 session.jsonl 已先移回）
    let blocker = env
        .cli_projects
        .join(proj)
        .join(format!("{sid}.file-rollback.ndjson"));
    std::fs::create_dir_all(&blocker).unwrap();
    std::fs::write(blocker.join("occupied"), "x").unwrap();
    let err = restore_cli(&env, std::slice::from_ref(&key)).unwrap_err();
    assert!(err.starts_with("恢复会话文件失败："), "{err}");
    // 已移回的文件被回滚到回收站，目标位置不残留半成品
    assert!(!file.exists(), "失败后不应残留已恢复的会话文件");
    let trash_dir = only_entry(&env.cli_trash_root);
    assert!(trash_dir.join("session.jsonl").is_file(), "回收站文件应回滚保留");
    assert!(trash_dir
        .join("session.file-rollback.ndjson")
        .is_file());
    assert!(trash_dir.join("side").is_dir());
    let state = load_local_state(&env.state_path);
    assert!(state["cliTrash"].get(&key).is_some());
    // 清理阻塞后重试恢复成功
    std::fs::remove_dir_all(&blocker).unwrap();
    let r = restore_cli(&env, std::slice::from_ref(&key)).unwrap();
    assert_eq!(r["changed"], 1);
    assert!(file.is_file());
    assert!(blocker.is_file());
    assert!(env.cli_projects.join(proj).join(sid).is_dir());
}

#[test]
fn cli_backup_disabled_skips_rename_migrate_and_delete_backups() {
    let root = temp_root("nobak");
    let env = env_at(&root.0, false);
    let proj = "e-project-demo";
    let sid = "sess-nobak";
    let file = write_cli_session(&env.cli_projects.join(proj), sid, &[("user", "hi")]);
    let key = cli_key(proj, sid);

    // 重命名：开关关闭时不创建备份目录，写操作照常执行
    let r = update_cli(&env, &key, &json!({ "title": "新标题" })).unwrap();
    assert_eq!(r["customTitle"], "新标题");
    assert!(!env.backup_root.exists(), "关闭备份后不应创建备份目录");

    // 迁移：返回 backup=null、steps 只有改写项、不创建备份目录
    let r = migrate_cli(&env, &key, "e:/project/new").unwrap();
    assert_eq!(r["changed"], true);
    assert!(r["backup"].is_null(), "{r}");
    assert_eq!(r["steps"], json!(["已改写每行 cwd 并搬移文件"]));
    assert!(!env.backup_root.exists(), "关闭备份后不应创建备份目录");
    let new_file = env
        .cli_projects
        .join("e-project-new")
        .join(format!("{sid}.jsonl"));
    assert!(new_file.is_file());
    assert!(!file.exists());

    // 彻底删除：返回 backup=null、不创建备份目录、文件照常删除
    let key2 = cli_key("e-project-new", sid);
    let del = delete_cli(&env, &[key2], true).unwrap();
    assert_eq!(del["changed"], 1, "{del}");
    assert!(del["backup"].is_null(), "{del}");
    assert!(!env.backup_root.exists(), "关闭备份后不应创建备份目录");
    assert!(!new_file.exists());
}

#[test]
fn cli_key_validation_and_error_texts() {
    let root = temp_root("keys");
    let env = env_at(&root.0, true);
    assert_eq!(parse_cli_key("").unwrap_err(), "缺少会话 id");
    assert_eq!(
        parse_cli_key("codebuddy-cli|p|s").unwrap_err(),
        "会话 id 格式无效"
    );
    assert_eq!(
        parse_cli_key("vscode-ext||p||s").unwrap_err(),
        "会话来源与 id 不匹配"
    );
    assert_eq!(
        parse_cli_key("codebuddy-cli||||s").unwrap_err(),
        "会话 id 缺少定位信息"
    );
    assert_eq!(
        parse_cli_key("codebuddy-cli||../x||s").unwrap_err(),
        "会话 id 中的路径片段无效"
    );
    assert_eq!(
        parse_cli_key("codebuddy-cli||p||../s").unwrap_err(),
        "会话 id 中的路径片段无效"
    );
    // 兼容第 1 段为空的旧键
    let legacy = parse_cli_key("||p||s").unwrap();
    assert_eq!((legacy.proj.as_str(), legacy.sid.as_str()), ("p", "s"));

    let missing = cli_key("p", "missing");
    assert_eq!(
        delete_cli(&env, std::slice::from_ref(&missing), false).unwrap_err(),
        "会话不存在：CLI 会话记录文件不存在"
    );
    assert_eq!(
        update_cli(&env, &missing, &json!({ "title": "t" })).unwrap_err(),
        "会话不存在：CLI 会话记录文件不存在"
    );
    assert_eq!(
        update_cli(&env, &missing, &json!({})).unwrap_err(),
        "没有可更新的字段"
    );
    assert_eq!(
        update_cli(&env, &missing, &json!({ "title": 5 })).unwrap_err(),
        "标题参数无效"
    );
    assert_eq!(
        update_cli(&env, &missing, &json!({ "pin": "yes" })).unwrap_err(),
        "置顶参数无效"
    );
    let long = "x".repeat(201);
    assert_eq!(
        update_cli(&env, &missing, &json!({ "title": long })).unwrap_err(),
        "标题不能超过 200 个字符"
    );
    assert_eq!(
        update_cli(&env, &missing, &json!({ "title": "a\nb" })).unwrap_err(),
        "标题不能包含换行或控制字符"
    );
    let err = migrate_cli(&env, &missing, "e:/project/new").unwrap_err();
    assert!(err.starts_with("未找到会话文件："), "{err}");
    assert_eq!(
        restore_cli(&env, &[missing]).unwrap_err(),
        "回收站里没有这条 CLI 会话，无法恢复"
    );
    // 空清单保持原适配器语义：changed = 0，不建备份目录
    let r = delete_cli(&env, &[], true).unwrap();
    assert_eq!(r["changed"], 0);
    assert!(r["backup"].is_null());
    assert!(!env.backup_root.exists());
}
