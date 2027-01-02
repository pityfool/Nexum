//! CodeBuddy 扩展 CRUD 编排（`ext_ops` / `ext_read` / `ext_write` / `ext_lifecycle`）的单测。
//!
//! 全部使用临时目录夹具，不触碰真实用户目录；宿主接线时在 `codebuddy/mod.rs` 加
//! `#[cfg(test)] mod ext_ops_tests;` 即可随 `cargo test --lib` 运行。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::ext_ops::{
    delete_ext, list_ext, migrate_ext, restore_ext, transcript_ext_at, update_ext, ExtOpsEnv,
};
use super::legacy::{fetch_ext_row, read_json};
use super::paths::{ext_jsonl_path, ext_workspace_hash, parse_ext_key, ExtKey};
use super::sqlite::backup_sqlite;

struct TempRoot(PathBuf);
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_root(tag: &str) -> TempRoot {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!(
        "nexum-codebuddy-ext-{tag}-{}-{}-{n}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    TempRoot(base)
}

fn write_msg(msg_dir: &Path, id: &str, created: &str, role: &str, content: Value, extra: &Value) {
    let inner = json!({ "role": role, "content": content });
    let outer = json!({
        "id": id, "createdAt": created, "role": role,
        "extra": serde_json::to_string(extra).unwrap(),
        "message": serde_json::to_string(&inner).unwrap(),
    });
    std::fs::write(msg_dir.join(format!("{id}.json")), outer.to_string()).unwrap();
}

fn write_v51_jsonl(path: &Path, conv_id: &str, cwd: &str, user_text: &str, assistant_text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let lines = [
        json!({ "type": "session-meta", "id": format!("{conv_id}-session-meta"), "sessionId": conv_id,
                "timestamp": 1796135160155i64, "cwd": cwd }),
        json!({ "type": "message", "role": "user", "timestamp": 1796135161000i64, "cwd": cwd,
                "content": [{ "type": "text", "text": user_text }] }),
        json!({ "type": "message", "role": "assistant", "timestamp": 1796135162000i64, "cwd": cwd,
                "content": [{ "type": "text", "text": assistant_text }] }),
    ];
    let body: String = lines.iter().map(|l| format!("{}\n", l)).collect();
    std::fs::write(path, body).unwrap();
}

struct Fixture {
    _tmp: TempRoot,
    root: PathBuf,
    backup: PathBuf,
    env: ExtOpsEnv,
    uid: &'static str,
    ns: &'static str,
    ws: &'static str,
    conv_a: &'static str,
    conv_legacy: &'static str,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let tmp = temp_root(tag);
        let base = tmp.0.clone();
        let root = base.join("data");
        let backup = base.join("backups");
        let env = ExtOpsEnv::new(
            Some(root.clone()),
            base.join("cli-projects"),
            base.join("state.json"),
            backup.clone(),
            true,
        );
        let fx = Self {
            _tmp: tmp, root, backup, env,
            uid: "uid-test", ns: "ns-test", ws: "wshash",
            conv_a: "conva0001", conv_legacy: "convlegacy01",
        };
        fx.seed();
        fx
    }

    fn seg_dir(&self) -> PathBuf { self.root.join(self.uid).join("VSCode") }
    fn db_path(&self) -> PathBuf { self.seg_dir().join("codebuddy.db") }
    fn ws_dir(&self) -> PathBuf { self.seg_dir().join(self.ns).join("history").join(self.ws) }

    fn key(&self, conv: &str) -> String {
        format!("vscode-ext|{}|{}|{}|{}", self.uid, self.ns, self.ws, conv)
    }

    fn seed(&self) {
        let ws_dir = self.ws_dir();
        std::fs::create_dir_all(&ws_dir).unwrap();
        for conv in [self.conv_a, self.conv_legacy] {
            let conv_dir = ws_dir.join(conv);
            let msg_dir = conv_dir.join("messages");
            std::fs::create_dir_all(&msg_dir).unwrap();
            let msg_text = format!(
                "<user_info>\nOS Version: win32\nWorkspace Folder: e:/project/demo\n</user_info>\n\n<user_query>\n你好 {conv}\n</user_query>"
            );
            write_msg(
                &msg_dir, "m1", "2026-12-01T14:26:31.069Z", "user",
                json!([{ "type": "text", "text": msg_text }]),
                &json!({ "isHelperMessage": false }),
            );
            let conv_index = json!({
                "messages": [{ "id": "m1", "role": "user", "isComplete": true, "type": "text" }],
                "requests": [],
            });
            std::fs::write(conv_dir.join("index.json"), conv_index.to_string()).unwrap();
        }
        let ws_index = json!({
            "conversations": [
                { "chatMode": "craft", "createdAt": "2026-12-01T14:26:00.155Z", "id": self.conv_a,
                  "lastMessageAt": "2026-12-01T15:06:44.428Z", "name": "原始标题",
                  "selectedModelId": "default-model", "selectionRevision": 1, "type": "craft" },
                { "chatMode": "craft", "createdAt": "2026-12-02T10:00:00.000Z", "id": self.conv_legacy,
                  "lastMessageAt": "2026-12-02T11:00:00.000Z", "name": "旧会话", "type": "craft" }
            ],
            "current": self.conv_a,
        });
        std::fs::write(ws_dir.join("index.json"), ws_index.to_string()).unwrap();

        let conn = Connection::open(self.db_path()).unwrap();
        conn.execute_batch(
            "CREATE TABLE conversations (
                id TEXT PRIMARY KEY, user_id TEXT NOT NULL, workspace TEXT NOT NULL,
                display_cwd TEXT, workspace_key TEXT, workspace_uri TEXT, workspace_authority TEXT,
                workspace_display_name TEXT, type TEXT NOT NULL DEFAULT 'craft',
                title TEXT NOT NULL DEFAULT '', custom_title TEXT,
                created_at INTEGER NOT NULL, last_message_at INTEGER NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0, pinned_at INTEGER, pinned_changed_at INTEGER,
                deleted_at INTEGER, archived_at INTEGER, status TEXT NOT NULL DEFAULT 'Pending',
                is_playground INTEGER NOT NULL DEFAULT 0, revision INTEGER NOT NULL DEFAULT 0,
                updated_by TEXT, runtime_provider TEXT, runtime_session_id TEXT,
                fork_source_id TEXT, fork_source_request_id TEXT,
                discovery_empty INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE conversation_runtime_sources (
                user_id TEXT NOT NULL, authority TEXT NOT NULL, provider TEXT NOT NULL,
                runtime_session_id TEXT NOT NULL, conversation_id TEXT NOT NULL,
                registered_at INTEGER NOT NULL,
                PRIMARY KEY (user_id, authority, provider, runtime_session_id));
            CREATE TABLE catalog_applied_events (
                user_id TEXT NOT NULL, conversation_id TEXT NOT NULL, event_id TEXT NOT NULL,
                event_type TEXT NOT NULL, applied_at INTEGER NOT NULL,
                PRIMARY KEY (user_id, conversation_id, event_id));
            CREATE TABLE catalog_metadata (
                singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                epoch TEXT NOT NULL, head_revision INTEGER NOT NULL CHECK (head_revision >= 0),
                schema_version INTEGER NOT NULL CHECK (schema_version >= 1));
            INSERT INTO catalog_metadata (singleton, epoch, head_revision, schema_version)
                VALUES (1, 'epoch-1', 10, 1);",
        ).unwrap();
        conn.execute(
            "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
             workspace_display_name, type, title, created_at, last_message_at, status, revision, \
             updated_by, runtime_provider, runtime_session_id, discovery_empty) \
             VALUES (?1, ?2, 'e:/project/demo', 'uri-v1:file:///E%3A/project/demo', \
             'file:///E%3A/project/demo', 'demo', 'craft', '原始标题', 1796135160155, \
             1796137604428, 'Completed', 2, 'ide', 'cbc', 'runtime-1', 0)",
            params![self.conv_a, self.uid],
        ).unwrap();
        conn.execute(
            "INSERT INTO conversation_runtime_sources (user_id, authority, provider, \
             runtime_session_id, conversation_id, registered_at) \
             VALUES (?1, '', 'cbc', 'runtime-1', ?2, 1)",
            params![self.uid, self.conv_a],
        ).unwrap();
    }

    fn row(&self, conv: &str) -> Option<super::legacy::ExtDbMeta> {
        fetch_ext_row(&Connection::open(self.db_path()).unwrap(), self.uid, conv).unwrap()
    }

    fn head(&self) -> i64 {
        Connection::open(self.db_path()).unwrap().query_row(
            "SELECT head_revision FROM catalog_metadata WHERE singleton = 1",
            [], |r| r.get(0),
        ).unwrap()
    }

    fn list(&self) -> Value {
        list_ext(&self.env, "vscode-ext").unwrap()
    }

    fn session(&self, conv: &str) -> Value {
        self.list()["sessions"].as_array().unwrap().iter()
            .find(|s| s["convId"] == conv).cloned()
            .unwrap_or_else(|| panic!("列表里找不到会话 {conv}"))
    }

    /// 造一个「只在历史索引里、无法确定工作区路径」的旧版会话（无 db 行、无 Workspace Folder 提示）。
    fn seed_index_only(&self, ws: &str, conv: &str) -> String {
        let ws_dir = self.seg_dir().join(self.ns).join("history").join(ws);
        let conv_dir = ws_dir.join(conv);
        let msg_dir = conv_dir.join("messages");
        std::fs::create_dir_all(&msg_dir).unwrap();
        write_msg(
            &msg_dir, "m1", "2026-12-03T10:00:00.000Z", "user",
            json!([{ "type": "text", "text": "<user_query>无工作区提示</user_query>" }]),
            &json!({ "isHelperMessage": false }),
        );
        std::fs::write(
            conv_dir.join("index.json"),
            json!({ "messages": [{ "id": "m1", "role": "user", "type": "text" }] }).to_string(),
        ).unwrap();
        std::fs::write(
            ws_dir.join("index.json"),
            json!({ "conversations": [{ "id": conv, "name": "旧索引会话",
                "createdAt": "2026-12-03T10:00:00.000Z", "lastMessageAt": "2026-12-03T10:01:00.000Z",
                "type": "craft" }], "current": conv }).to_string(),
        ).unwrap();
        format!("vscode-ext|{}|{}|{}|{}", self.uid, self.ns, ws, conv)
    }

    /// 写一条带 Workspace Folder 提示、但 db 没有对应行的旧版会话（走「仅索引」迁移分支）。
    fn seed_index_only_with_hint(&self, ws: &str, conv: &str) -> String {
        let ws_dir = self.seg_dir().join(self.ns).join("history").join(ws);
        let conv_dir = ws_dir.join(conv);
        let msg_dir = conv_dir.join("messages");
        std::fs::create_dir_all(&msg_dir).unwrap();
        write_msg(
            &msg_dir, "m1", "2026-12-03T10:00:00.000Z", "user",
            json!([{ "type": "text", "text": "<user_info>\nWorkspace Folder: e:/project/demo\n</user_info>\n<user_query>hi</user_query>" }]),
            &json!({ "isHelperMessage": false }),
        );
        std::fs::write(
            conv_dir.join("index.json"),
            json!({ "messages": [{ "id": "m1", "role": "user", "type": "text" }] }).to_string(),
        ).unwrap();
        std::fs::write(
            ws_dir.join("index.json"),
            json!({ "conversations": [{ "id": conv, "name": "仅索引会话", "type": "craft" }], "current": conv }).to_string(),
        ).unwrap();
        format!("vscode-ext|{}|{}|{}|{}", self.uid, self.ns, ws, conv)
    }
}

#[test]
fn list_ext_without_root_reports_not_found() {
    let env = ExtOpsEnv::new(None, "cli-projects", "state.json", "backups", true);
    let r = list_ext(&env, "vscode-ext").unwrap();
    assert_eq!(r["found"], false);
    assert_eq!(r["total"], 0);
    assert_eq!(r["root"], Value::Null);
    assert_eq!(r["sourceLabel"], "VS Code CodeBuddy 插件");
}

#[test]
fn list_ext_reads_both_generations_and_scans_5_1_jsonl() {
    let fx = Fixture::new("list");
    let cid = "convdbonly01";
    let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", cid);
    write_v51_jsonl(&jsonl, cid, "e:/project/demo", "你好 5.1", "回复");
    let mut lines = std::fs::read_to_string(&jsonl).unwrap();
    lines.push_str(&json!({ "type": "ai-title", "title": "5.1 自动标题" }).to_string());
    lines.push('\n');
    std::fs::write(&jsonl, lines).unwrap();
    Connection::open(fx.db_path()).unwrap().execute(
        "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
         workspace_display_name, type, title, created_at, last_message_at, status, revision, \
         updated_by, runtime_provider, runtime_session_id, discovery_empty) \
         VALUES (?1, ?2, 'e:/project/demo', 'uri-v1:file:///E%3A/project/demo', \
         'file:///E%3A/project/demo', 'demo', 'craft', '', 0, 0, 'Completed', 1, 'ide', 'cbc', ?1, 0)",
        params![cid, fx.uid],
    ).unwrap();

    let list = fx.list();
    assert_eq!(list["found"], true);
    assert_eq!(list["total"], 3, "{list}");
    assert_eq!(list["sourceLabel"], "VS Code CodeBuddy 插件");
    let a = fx.session(fx.conv_a);
    assert_eq!(a["dbBacked"], true);
    assert_eq!(a["title"], "原始标题");
    assert_eq!(a["workspace"], "e:/project/demo");
    assert_eq!(a["accountLabel"], fx.uid);
    let legacy = fx.session(fx.conv_legacy);
    assert_eq!(legacy["dbBacked"], false);
    assert_eq!(legacy["workspace"], "e:/project/demo");
    let db_only = fx.session(cid);
    assert_eq!(db_only["dbBacked"], true);
    assert_eq!(db_only["dirExists"], true);
    assert_eq!(db_only["title"], "5.1 自动标题");
    assert_eq!(db_only["messageCount"], 2);
    assert_eq!(db_only["createdAt"], 1796135161000i64);
    assert_eq!(db_only["lastMessageAt"], 1796135162000i64);
    assert_eq!(db_only["cwdLabel"], "demo");
    // 排序：置顶优先、最近活跃时间倒序（conv_legacy 12-02 > conv_a 12-01 15:06 > 5.1 会话 12-01 14:26）
    let ids: Vec<&str> = list["sessions"].as_array().unwrap().iter()
        .map(|s| s["convId"].as_str().unwrap()).collect();
    assert_eq!(ids, vec![fx.conv_legacy, fx.conv_a, cid]);
}

#[test]
fn list_ext_keeps_same_cid_under_two_uids() {
    let fx = Fixture::new("two-uids");
    let uid2 = "uid-other";
    let seg2 = fx.root.join(uid2).join("VSCode");
    std::fs::create_dir_all(&seg2).unwrap();
    backup_sqlite(&fx.db_path(), &seg2, "codebuddy.db").unwrap();
    Connection::open(seg2.join("codebuddy.db")).unwrap()
        .execute("UPDATE conversations SET user_id = ?1", [uid2]).unwrap();
    let ws2 = seg2.join(fx.ns).join("history").join(fx.ws);
    std::fs::create_dir_all(&ws2).unwrap();
    std::fs::write(
        ws2.join("index.json"),
        json!({ "conversations": [{ "id": fx.conv_a, "name": "另一个账号" }], "current": fx.conv_a }).to_string(),
    ).unwrap();

    let list = fx.list();
    let count = list["sessions"].as_array().unwrap().iter()
        .filter(|s| s["convId"] == fx.conv_a).count();
    assert_eq!(count, 2, "同 cid 跨账号不得合并为一条");
}

#[test]
fn transcript_ext_reads_legacy_and_prefers_owned_5_1_jsonl() {
    let fx = Fixture::new("transcript");
    let page = transcript_ext_at(&fx.env, "vscode-ext", fx.uid, fx.ns, fx.ws, fx.conv_a, None, None);
    assert_eq!(page["found"], true, "{page}");
    assert_eq!(page["source"], "vscode-ext");
    assert_eq!(page["sessionId"], fx.key(fx.conv_a));
    assert_eq!(page["totalMessages"], 1);
    assert_eq!(page["messages"][0]["role"], "user");
    assert_eq!(page["messages"][0]["text"], format!("你好 {}", fx.conv_a));
    assert_eq!(page["hasMore"], false);
    // 分页参数原样透传
    let paged = transcript_ext_at(&fx.env, "vscode-ext", fx.uid, fx.ns, fx.ws, fx.conv_a, None, Some(1));
    assert_eq!(paged["count"], 1);
    assert_eq!(paged["totalMessages"], 1);

    // 5.1 正文存在时优先读 jsonl；同 cid 的其它工作区 jsonl 不得串台
    let owned = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
    let alien = ext_jsonl_path(&fx.env.cli_projects, "e:/project/other", fx.conv_a);
    write_v51_jsonl(&owned, fx.conv_a, "e:/project/demo", "本工作区的 5.1 提问", "回复");
    write_v51_jsonl(&alien, fx.conv_a, "e:/project/other", "别的工作区的提问", "回复");
    let page = transcript_ext_at(&fx.env, "vscode-ext", fx.uid, fx.ns, fx.ws, fx.conv_a, None, None);
    let texts: Vec<&str> = page["messages"].as_array().unwrap().iter()
        .map(|m| m["text"].as_str().unwrap()).collect();
    assert!(texts.contains(&"本工作区的 5.1 提问"), "{page}");
    assert!(!texts.contains(&"别的工作区的提问"), "不得读取其它工作区的同名 jsonl: {page}");
    assert_eq!(page["totalMessages"], 2);

    let missing = transcript_ext_at(&fx.env, "vscode-ext", fx.uid, fx.ns, fx.ws, "missing0001", None, None);
    assert_eq!(missing["found"], false);
    assert_eq!(missing["count"], 0);
}

#[test]
fn update_ext_renames_pins_and_restores_default_title() {
    let fx = Fixture::new("update");
    let key = fx.key(fx.conv_a);

    let r = update_ext(&fx.env, "vscode-ext", &key, &json!({ "title": "  新标题  " })).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["updated"], 1);
    assert_eq!(r["customTitle"], "新标题");
    assert_eq!(r["storage"], "catalog");
    assert_eq!(r["revision"], 11);
    assert_eq!(r["id"], key);
    let row = fx.row(fx.conv_a).unwrap();
    assert_eq!(row.custom_title.as_deref(), Some("新标题"));
    assert_eq!(row.revision, 11);
    assert_eq!(fx.head(), 11);
    let s = fx.session(fx.conv_a);
    assert_eq!(s["title"], "新标题");
    assert_eq!(s["rawTitle"], "原始标题");
    assert_eq!(s["customTitle"], "新标题");

    update_ext(&fx.env, "vscode-ext", &key, &json!({ "pin": true })).unwrap();
    let row = fx.row(fx.conv_a).unwrap();
    assert!(row.pinned);
    assert!(row.pinned_at.is_some());
    assert_eq!(row.revision, 12);
    assert_eq!(fx.head(), 12);
    assert_eq!(fx.session(fx.conv_a)["pinned"], true);
    assert_eq!(fx.list()["sessions"][0]["convId"], fx.conv_a);

    // 清空自定义标题 → 恢复默认标题
    let r = update_ext(&fx.env, "vscode-ext", &key, &json!({ "title": "   " })).unwrap();
    assert_eq!(r["customTitle"], Value::Null);
    assert!(fx.row(fx.conv_a).unwrap().custom_title.is_none());
    assert_eq!(fx.session(fx.conv_a)["title"], "原始标题");

    // 取消置顶
    update_ext(&fx.env, "vscode-ext", &key, &json!({ "pin": false })).unwrap();
    let row = fx.row(fx.conv_a).unwrap();
    assert!(!row.pinned);
    assert!(row.pinned_at.is_none());
    assert_eq!(row.revision, 14);
    assert_eq!(fx.head(), 14);
}

#[test]
fn update_ext_rejects_bad_input_and_keeps_texts() {
    let fx = Fixture::new("update-bad");
    let key = fx.key(fx.conv_a);
    assert_eq!(update_ext(&fx.env, "vscode-ext", &key, &json!({})).unwrap_err(), "没有可更新的字段");
    assert_eq!(update_ext(&fx.env, "vscode-ext", &key, &json!({ "title": "x".repeat(121) })).unwrap_err(), "标题不能超过 120 个字符");
    assert_eq!(update_ext(&fx.env, "vscode-ext", &key, &json!({ "title": "a\nb" })).unwrap_err(), "标题不能包含换行或控制字符");
    assert_eq!(update_ext(&fx.env, "vscode-ext", "bad-key", &json!({ "pin": true })).unwrap_err(), "会话 id 格式无效");
    assert_eq!(update_ext(&fx.env, "vscode-ext", &key, &json!({ "pin": "yes" })).unwrap_err(), "置顶参数无效");
    // 失败不改动数据库与版本号
    assert_eq!(fx.head(), 10);
    assert_eq!(fx.row(fx.conv_a).unwrap().revision, 2);
}

#[test]
fn update_ext_legacy_index_only_writes_index_and_state() {
    let fx = Fixture::new("update-index");
    let key = fx.seed_index_only("wsindex", "convindex01");
    let idx_path = fx.seg_dir().join(fx.ns).join("history").join("wsindex").join("index.json");

    let r = update_ext(&fx.env, "vscode-ext", &key, &json!({ "title": "索引改名", "pin": true })).unwrap();
    assert_eq!(r["storage"], "index");
    assert_eq!(r["updated"], 2);
    assert_eq!(r["customTitle"], "索引改名");
    assert_eq!(r["pinned"], true);
    assert_eq!(r["revision"], Value::Null);
    let idx = read_json(&idx_path).unwrap();
    assert_eq!(idx["conversations"][0]["name"], "索引改名");
    assert_eq!(idx["conversations"][0]["nameSource"], "user");
    let state = read_json(&fx.env.state_path).unwrap();
    assert_eq!(state["sessions"][&key]["customTitle"], "索引改名");
    assert_eq!(state["sessions"][&key]["baseName"], "旧索引会话");
    assert_eq!(state["sessions"][&key]["pinned"], true);
    assert!(state["sessions"][&key]["pinnedAt"].is_i64());

    // 清空标题 → 恢复 baseName 并移除 nameSource
    let r = update_ext(&fx.env, "vscode-ext", &key, &json!({ "title": "" })).unwrap();
    assert_eq!(r["customTitle"], Value::Null);
    let idx = read_json(&idx_path).unwrap();
    assert_eq!(idx["conversations"][0]["name"], "旧索引会话");
    assert!(idx["conversations"][0].get("nameSource").is_none());
    let state = read_json(&fx.env.state_path).unwrap();
    assert!(state["sessions"][&key].get("customTitle").is_none());
    assert!(state["sessions"][&key].get("baseName").is_none());

    // 取消置顶移除 pinnedAt
    update_ext(&fx.env, "vscode-ext", &key, &json!({ "pin": false })).unwrap();
    let state = read_json(&fx.env.state_path).unwrap();
    assert_eq!(state["sessions"][&key]["pinned"], false);
    assert!(state["sessions"][&key].get("pinnedAt").is_none());
}

#[test]
fn soft_delete_and_restore_catalog_roundtrip() {
    let fx = Fixture::new("soft-catalog");
    let key = fx.key(fx.conv_a);
    let r = delete_ext(&fx.env, "vscode-ext", std::slice::from_ref(&key), false).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!(r["changed"], 1);
    assert!(r["failed"].as_array().unwrap().is_empty());
    let row = fx.row(fx.conv_a).unwrap();
    assert!(row.deleted_at.is_some());
    assert_eq!(row.revision, 11);
    assert!(fx.session(fx.conv_a)["deletedAt"].is_i64());

    // 重复软删不报错也不重复改版本
    let r = delete_ext(&fx.env, "vscode-ext", std::slice::from_ref(&key), false).unwrap();
    assert_eq!(r["changed"], 0);
    assert_eq!(fx.head(), 11);

    // 回收站中的会话不能重命名 / 置顶
    assert_eq!(update_ext(&fx.env, "vscode-ext", &key, &json!({ "title": "x" })).unwrap_err(), "这条会话已在回收站中，请先恢复后再重命名");
    assert_eq!(update_ext(&fx.env, "vscode-ext", &key, &json!({ "pin": true })).unwrap_err(), "这条会话已在回收站中，请先恢复后再置顶");

    let r = restore_ext(&fx.env, "vscode-ext", std::slice::from_ref(&key)).unwrap();
    assert_eq!(r["changed"], 1);
    assert!(fx.row(fx.conv_a).unwrap().deleted_at.is_none());
    let r = restore_ext(&fx.env, "vscode-ext", &[key]).unwrap();
    assert_eq!(r["changed"], 0);
    assert!(fx.session(fx.conv_a)["deletedAt"].is_null());
}

#[test]
fn soft_delete_and_restore_legacy_index_only_roundtrip() {
    let fx = Fixture::new("soft-index");
    let key = fx.seed_index_only("wsindex", "convindex01");
    let idx_path = fx.seg_dir().join(fx.ns).join("history").join("wsindex").join("index.json");
    let r = delete_ext(&fx.env, "vscode-ext", std::slice::from_ref(&key), false).unwrap();
    assert_eq!(r["changed"], 1);
    // 历史索引条目被摘除、current 清空；原始条目暂存到本地状态
    let idx = read_json(&idx_path).unwrap();
    assert!(idx["conversations"].as_array().unwrap().is_empty(), "{idx}");
    assert_eq!(idx["current"], "");
    let state = read_json(&fx.env.state_path).unwrap();
    assert_eq!(state["sessions"][&key]["stash"]["id"], "convindex01");
    assert!(state["sessions"][&key]["deletedAt"].is_i64());
    // 列表仍能从本地暂存看到回收站里的旧版会话
    let listed = fx.session("convindex01");
    assert!(listed["deletedAt"].is_i64());
    assert_eq!(listed["dbBacked"], false);

    assert!(update_ext(&fx.env, "vscode-ext", &key, &json!({ "title": "x" })).is_err());

    let r = restore_ext(&fx.env, "vscode-ext", std::slice::from_ref(&key)).unwrap();
    assert_eq!(r["changed"], 1);
    let idx = read_json(&idx_path).unwrap();
    assert_eq!(idx["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(idx["conversations"][0]["id"], "convindex01");
    assert_eq!(idx["current"], "convindex01");
    let state = read_json(&fx.env.state_path).unwrap();
    assert!(state["sessions"][&key].get("deletedAt").is_none());
    assert!(state["sessions"][&key].get("stash").is_none());
    let r = restore_ext(&fx.env, "vscode-ext", &[key]).unwrap();
    assert_eq!(r["changed"], 0);
}

#[test]
fn soft_delete_reports_bad_key_without_aborting_batch() {
    let fx = Fixture::new("soft-batch");
    let good = parse_ext_key("vscode-ext", &fx.key(fx.conv_a)).unwrap();
    let bad = ExtKey { uid: "uid-missing".into(), ns: fx.ns.into(), ws: fx.ws.into(), conv_id: "missing001".into() };
    let r = super::ext_ops::soft_delete_ext(&fx.env, "vscode-ext", &[good, bad]).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(r["failed"].as_array().unwrap().len(), 1, "{r}");
    assert!(fx.row(fx.conv_a).unwrap().deleted_at.is_some());
    assert_eq!(delete_ext(&fx.env, "vscode-ext", &[], false).unwrap_err(), "没有选中会话");
}

#[test]
fn hard_delete_purges_rows_files_index_and_v51_jsonl_with_backup() {
    let fx = Fixture::new("hard");
    let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
    write_v51_jsonl(&jsonl, fx.conv_a, "e:/project/demo", "你好", "回复");
    let key = fx.key(fx.conv_a);
    let r = delete_ext(&fx.env, "vscode-ext", std::slice::from_ref(&key), true).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(r["filesRemoved"], 2, "{r}");
    let backup = r["backup"].as_str().unwrap().to_string();
    assert!(Path::new(&backup).is_file(), "应先生成数据库备份");
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    let backup_dir = Path::new(&backup).parent().unwrap();
    assert!(backup_dir.join("cli").join(format!("{}.jsonl", fx.conv_a)).is_file());
    assert!(backup_dir.join(format!("index-{}-{}.json", fx.ws, fx.conv_a)).is_file());

    // 数据库记录与关联表已清理
    assert!(fx.row(fx.conv_a).is_none());
    let conn = Connection::open(fx.db_path()).unwrap();
    let sources: i64 = conn.query_row(
        "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1",
        [fx.conv_a], |r| r.get(0),
    ).unwrap();
    assert_eq!(sources, 0);

    // 历史目录、5.1 正文与索引条目已删除，current 顺延
    assert!(!fx.ws_dir().join(fx.conv_a).exists());
    assert!(!jsonl.exists());
    let idx = read_json(&fx.ws_dir().join("index.json")).unwrap();
    let convs = idx["conversations"].as_array().unwrap();
    assert_eq!(convs.len(), 1);
    assert_eq!(convs[0]["id"], fx.conv_legacy);
    assert_eq!(idx["current"], fx.conv_legacy);
    assert!(!fx.list()["sessions"].as_array().unwrap().iter().any(|s| s["convId"] == fx.conv_a));

    // 彻底删除完全不存在（连 db 都没有）的会话 → 明确报错
    let missing = parse_ext_key(
        "vscode-ext",
        &format!("vscode-ext|uid-missing|{}|{}|missing001", fx.ns, fx.ws),
    ).unwrap();
    let err = super::ext_ops::hard_delete_ext(&fx.env, "vscode-ext", &[missing], &fx.backup).unwrap_err();
    assert_eq!(err, "会话不存在：扩展历史目录中没有找到这条会话");
}

#[test]
fn backup_disabled_skips_hard_delete_and_migrate_backups() {
    let fx = Fixture::new("no-backup");
    let mut env = fx.env.clone();
    env.backup_enabled = false;
    let jsonl = ext_jsonl_path(&env.cli_projects, "e:/project/demo", fx.conv_a);
    write_v51_jsonl(&jsonl, fx.conv_a, "e:/project/demo", "你好", "回复");

    let key = fx.key(fx.conv_a);
    let r = delete_ext(&env, "vscode-ext", std::slice::from_ref(&key), true).unwrap();
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(r["backup"], Value::Null, "{r}");
    assert!(!fx.backup.exists(), "关闭备份后不应创建备份目录");
    assert!(!jsonl.exists());
    assert!(fx.row(fx.conv_a).is_none());

    // 迁移同样跳过备份，但照常搬目录与改库（conv_a 已删，这里迁移只在旧索引里的 conv_legacy）
    let new_hash = ext_workspace_hash("e:/project/new");
    let r = migrate_ext(&env, "vscode-ext", &fx.key(fx.conv_legacy), "e:/project/new").unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(r["backup"], Value::Null, "{r}");
    assert!(!fx.backup.exists(), "关闭备份后不应创建备份目录");
    assert!(fx.row(fx.conv_legacy).is_none(), "仅索引会话迁移不补 db 行");
    assert!(r["warnings"].as_array().unwrap().iter()
        .any(|w| w.as_str().unwrap_or("").contains("只存在于历史索引")), "{r}");
    let new_dir = fx.seg_dir().join(fx.ns).join("history").join(&new_hash).join(fx.conv_legacy);
    assert!(new_dir.is_dir(), "正文目录应搬到新工作区");
}

#[test]
fn migrate_ext_moves_dir_db_columns_and_v51_jsonl() {
    let fx = Fixture::new("migrate");
    let old_jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
    write_v51_jsonl(&old_jsonl, fx.conv_a, "e:/project/demo", "你好", "回复");
    let new_ws = "e:/project/new";
    let new_hash = ext_workspace_hash(new_ws);
    let r = migrate_ext(&fx.env, "vscode-ext", &fx.key(fx.conv_a), new_ws).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(r["source"], "vscode-ext");
    assert_eq!(r["sessionId"], fx.key(fx.conv_a));
    assert_eq!(r["from"], "e:/project/demo");
    assert_eq!(r["to"], new_ws);
    let backup = r["backup"].as_str().expect("应返回备份目录");
    assert!(Path::new(backup).is_dir());
    assert!(Path::new(backup).join("codebuddy-uid-test.db").is_file());
    assert!(Path::new(backup).join("conv").join(fx.conv_a).is_dir());
    assert!(Path::new(backup).join("cli").join(format!("{}.jsonl", fx.conv_a)).is_file());

    // 历史目录 / 索引搬到新哈希目录
    let new_dir = fx.seg_dir().join(fx.ns).join("history").join(&new_hash).join(fx.conv_a);
    assert!(new_dir.is_dir(), "应搬到新工作区哈希目录: {}", new_dir.display());
    assert!(!fx.ws_dir().join(fx.conv_a).exists());
    let old_idx = read_json(&fx.ws_dir().join("index.json")).unwrap();
    assert_eq!(old_idx["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(old_idx["current"], fx.conv_legacy);
    let new_idx = read_json(&fx.seg_dir().join(fx.ns).join("history").join(&new_hash).join("index.json")).unwrap();
    assert_eq!(new_idx["conversations"][0]["id"], fx.conv_a);
    assert_eq!(new_idx["current"], fx.conv_a);

    // 数据库工作区列改写并递增 revision
    let row = fx.row(fx.conv_a).unwrap();
    assert_eq!(row.workspace.as_deref(), Some(new_ws));
    assert_eq!(row.revision, 11);
    assert_eq!(fx.head(), 11);

    // 消息里的 Workspace Folder 提示同步改写
    let msg = std::fs::read_to_string(new_dir.join("messages").join("m1.json")).unwrap();
    assert!(msg.contains("Workspace Folder: e:/project/new"), "{msg}");
    assert!(!msg.contains("Workspace Folder: e:/project/demo"), "{msg}");

    // 5.1 正文搬到新项目目录并逐行改写 cwd
    let new_jsonl = ext_jsonl_path(&fx.env.cli_projects, new_ws, fx.conv_a);
    assert!(new_jsonl.is_file(), "5.1 正文应随工作区迁移: {r}");
    assert!(!old_jsonl.exists());
    let body = std::fs::read_to_string(&new_jsonl).unwrap();
    assert!(body.contains(new_ws), "{body}");
    assert!(!body.contains("e:/project/demo"), "{body}");

    // 前端重新列表后会拿到新哈希的会话键；再用它迁移同一工作区 → 幂等无改动
    let new_key = format!("vscode-ext|{}|{}|{}|{}", fx.uid, fx.ns, new_hash, fx.conv_a);
    let again = migrate_ext(&fx.env, "vscode-ext", &new_key, new_ws).unwrap();
    assert_eq!(again["changed"], false, "{again}");
    assert_eq!(again["backup"], Value::Null, "{again}");
    assert_eq!(again["steps"][0], "工作目录未变化，无需迁移");
    assert_eq!(fx.head(), 11);
}

#[test]
fn migrate_ext_rejects_conflicting_jsonl_before_moving_legacy_dir() {
    let fx = Fixture::new("migrate-conflict");
    let owned = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
    let target = ext_jsonl_path(&fx.env.cli_projects, "e:/project/new", fx.conv_a);
    write_v51_jsonl(&owned, fx.conv_a, "e:/project/demo", "本会话", "回复");
    write_v51_jsonl(&target, fx.conv_a, "e:/project/new", "已存在", "回复");
    let before_index = read_json(&fx.ws_dir().join("index.json")).unwrap();

    let err = migrate_ext(&fx.env, "vscode-ext", &fx.key(fx.conv_a), "e:/project/new").unwrap_err();
    assert!(err.contains("已存在同名 5.1 会话文件"), "{err}");
    assert_eq!(read_json(&fx.ws_dir().join("index.json")).unwrap(), before_index);
    assert!(fx.ws_dir().join(fx.conv_a).is_dir(), "预检失败不得搬旧目录");
    assert_eq!(fx.row(fx.conv_a).unwrap().workspace.as_deref(), Some("e:/project/demo"));
    assert_eq!(fx.head(), 10);
    assert!(!fx.backup.exists(), "预检失败不得创建备份目录");
}

#[test]
fn migrate_ext_index_only_session_succeeds_without_db_row() {
    let fx = Fixture::new("migrate-index-only");
    let key = fx.seed_index_only_with_hint("wsindex", "convindex01");
    let r = migrate_ext(&fx.env, "vscode-ext", &key, "e:/project/new").unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["changed"], true, "{r}");
    assert!(r["warnings"].as_array().unwrap().iter()
        .any(|w| w.as_str().unwrap_or("").contains("只存在于历史索引")), "{r}");
    assert!(r["steps"].as_array().unwrap().iter()
        .any(|s| s.as_str().unwrap_or("").contains("数据库无对应行")), "{r}");
    assert!(fx.row("convindex01").is_none(), "迁移不应给仅索引会话补 db 行");
    let new_dir = fx.seg_dir().join(fx.ns).join("history")
        .join(ext_workspace_hash("e:/project/new")).join("convindex01");
    assert!(new_dir.is_dir(), "旧索引会话正文应搬到新工作区目录");
}

#[test]
fn update_ext_materializes_cbc_row_when_jsonl_exists() {
    let fx = Fixture::new("materialize");
    assert!(fx.row(fx.conv_legacy).is_none());
    let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_legacy);
    write_v51_jsonl(&jsonl, fx.conv_legacy, "e:/project/demo", "你好", "回复");

    let r = update_ext(
        &fx.env, "vscode-ext", &fx.key(fx.conv_legacy),
        &json!({ "title": "改名了", "pin": true }),
    ).unwrap();
    assert_eq!(r["storage"], "catalog", "{r}");
    assert_eq!(r["revision"], 13, "补建记录 +1、改名 +1、置顶 +1（head 从 10 起）");
    let row = fx.row(fx.conv_legacy).unwrap();
    assert_eq!(row.custom_title.as_deref(), Some("改名了"));
    assert!(row.pinned);
    assert_eq!(row.runtime_provider, "cbc");
    assert_eq!(row.workspace.as_deref(), Some("e:/project/demo"));
    let src_count: i64 = Connection::open(fx.db_path()).unwrap().query_row(
        "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1 \
         AND provider = 'cbc' AND runtime_session_id = ?1",
        params![fx.conv_legacy], |r| r.get(0),
    ).unwrap();
    assert_eq!(src_count, 1, "5.1 正文补建行必须登记 cbc runtime source");
    assert_eq!(fx.session(fx.conv_legacy)["title"], "改名了");
}
