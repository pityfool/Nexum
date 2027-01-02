use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::{engine::general_purpose, Engine as _};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::infrastructure::fs_store::copy_path;

use super::index::*;
use super::jsonl::*;
use super::legacy::*;
use super::migrate::*;
use super::paths::*;
use super::workspace::*;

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
        "nexum-codebuddy-{tag}-{}-{}-{n}",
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
        "id": id,
        "createdAt": created,
        "role": role,
        "extra": serde_json::to_string(extra).unwrap(),
        "message": serde_json::to_string(&inner).unwrap(),
    });
    std::fs::write(
        msg_dir.join(format!("{id}.json")),
        serde_json::to_string(&outer).unwrap(),
    )
    .unwrap();
}

fn write_v51_jsonl(path: &Path, conv_id: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let line = json!({
        "type": "session-meta",
        "id": format!("{conv_id}-session-meta"),
        "sessionId": conv_id,
        "timestamp": 1796135160155i64,
        "cwd": "e:/project/demo",
    });
    std::fs::write(path, format!("{}\n", serde_json::to_string(&line).unwrap())).unwrap();
}

struct Fixture {
    _tmp: TempRoot,
    root: PathBuf,
    backup: PathBuf,
    env: V51Env,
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
        let env = V51Env::new(
            root.clone(),
            base.join("cli-projects"),
            base.join("state.json"),
            backup.clone(),
            true,
        );
        let fx = Self {
            _tmp: tmp,
            root,
            backup,
            env,
            uid: "uid-test",
            ns: "ns-test",
            ws: "wshash",
            conv_a: "conva0001",
            conv_legacy: "convlegacy01",
        };
        fx.seed();
        fx
    }

    fn seg_dir(&self) -> PathBuf {
        self.root.join(self.uid).join("VSCode")
    }

    fn db_path(&self) -> PathBuf {
        self.seg_dir().join("codebuddy.db")
    }

    fn ws_dir(&self) -> PathBuf {
        self.seg_dir().join(self.ns).join("history").join(self.ws)
    }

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
                &msg_dir,
                "m1",
                "2026-12-01T14:26:31.069Z",
                "user",
                json!([{ "type": "text", "text": msg_text }]),
                &json!({ "isHelperMessage": false }),
            );
            let conv_index = json!({
                "messages": [{ "id": "m1", "role": "user", "isComplete": true, "type": "text" }],
                "requests": [],
            });
            std::fs::write(
                conv_dir.join("index.json"),
                serde_json::to_string(&conv_index).unwrap(),
            )
            .unwrap();
        }
        let ws_index = json!({
            "conversations": [
                {
                    "chatMode": "craft",
                    "createdAt": "2026-12-01T14:26:00.155Z",
                    "id": self.conv_a,
                    "lastMessageAt": "2026-12-01T15:06:44.428Z",
                    "name": "原始标题",
                    "selectedModelId": "default-model",
                    "selectionRevision": 1,
                    "type": "craft",
                },
                {
                    "chatMode": "craft",
                    "createdAt": "2026-12-02T10:00:00.000Z",
                    "id": self.conv_legacy,
                    "lastMessageAt": "2026-12-02T11:00:00.000Z",
                    "name": "旧会话",
                    "type": "craft",
                }
            ],
            "current": self.conv_a,
        });
        std::fs::write(
            ws_dir.join("index.json"),
            serde_json::to_string(&ws_index).unwrap(),
        )
        .unwrap();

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
                discovery_empty INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE conversation_runtime_sources (
                user_id TEXT NOT NULL, authority TEXT NOT NULL, provider TEXT NOT NULL,
                runtime_session_id TEXT NOT NULL, conversation_id TEXT NOT NULL,
                registered_at INTEGER NOT NULL,
                PRIMARY KEY (user_id, authority, provider, runtime_session_id)
            );
            CREATE TABLE catalog_applied_events (
                user_id TEXT NOT NULL, conversation_id TEXT NOT NULL, event_id TEXT NOT NULL,
                event_type TEXT NOT NULL, applied_at INTEGER NOT NULL,
                PRIMARY KEY (user_id, conversation_id, event_id)
            );
            CREATE TABLE catalog_metadata (
                singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                epoch TEXT NOT NULL, head_revision INTEGER NOT NULL CHECK (head_revision >= 0),
                schema_version INTEGER NOT NULL CHECK (schema_version >= 1)
            );
            INSERT INTO catalog_metadata (singleton, epoch, head_revision, schema_version)
                VALUES (1, 'epoch-1', 10, 1);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
             workspace_display_name, type, title, created_at, last_message_at, status, revision, \
             updated_by, runtime_provider, runtime_session_id, discovery_empty) \
             VALUES (?1, ?2, 'e:/project/demo', 'uri-v1:file:///E%3A/project/demo', \
             'file:///E%3A/project/demo', 'demo', 'craft', '原始标题', 1796135160155, \
             1796137604428, 'Completed', 2, 'ide', 'cbc', 'runtime-1', 0)",
            params![self.conv_a, self.uid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_runtime_sources (user_id, authority, provider, \
             runtime_session_id, conversation_id, registered_at) \
             VALUES (?1, '', 'cbc', 'runtime-1', ?2, 1)",
            params![self.uid, self.conv_a],
        )
        .unwrap();
    }

    fn row(&self, conv: &str) -> Option<ExtDbMeta> {
        let conn = Connection::open(self.db_path()).unwrap();
        fetch_ext_row(&conn, self.uid, conv).unwrap()
    }
}

#[test]
fn paths_and_workspace_identity_match_plugin_conventions() {
    assert_eq!(fs_path_norm("E:/project//demo/"), "e:\\project\\demo");
    assert_eq!(
        cli_project_dir_name("E:\\project\\qinglong\\MyTask\\chinaMobile"),
        "e-project-qinglong-MyTask-chinaMobile"
    );
    assert_eq!(
        ext_workspace_hash("E:/project/demo"),
        ext_workspace_hash("e:\\project\\demo\\")
    );
    let encoded = general_purpose::STANDARD.encode("e:/project/blender-3Dpy");
    assert_eq!(
        decode_ns_workspace(&encoded).as_deref(),
        Some("e:/project/blender-3Dpy")
    );
    assert!(decode_ns_workspace("ad6457ac-9192-442e-b626-73bf1ca0079d").is_none());
    let (key, uri, auth, display) = workspace_identity("e:/project/KiCad-PCBpy").unwrap();
    assert_eq!(key, "uri-v1:file:///E%3A/project/KiCad-PCBpy");
    assert_eq!(uri, "file:///E%3A/project/KiCad-PCBpy");
    assert!(auth.is_none());
    assert_eq!(display, "KiCad-PCBpy");
}

#[test]
fn legacy_readers_extract_clean_transcript_and_context() {
    let fx = Fixture::new("legacy-readers");
    let conv_dir = fx.ws_dir().join(fx.conv_a);
    let msg_dir = conv_dir.join("messages");
    let msgs = read_legacy_transcript(&conv_dir);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["role"], "user");
    assert_eq!(msgs[0]["text"], format!("你好 {}", fx.conv_a));
    assert!(msgs[0]["timestamp"].as_i64().unwrap() > 0);

    let (_count, first_id) = read_conv_index(&conv_dir);
    assert_eq!(first_id.as_deref(), Some("m1"));
    let msg = read_ext_message(&conv_dir, "m1").unwrap();
    assert!(!msg.helper);
    assert_eq!(
        extract_workspace_hint(&msg.text).as_deref(),
        Some("e:/project/demo")
    );

    let meta = load_ext_db_meta(&fx.db_path());
    assert_eq!(meta[fx.conv_a].title.as_deref(), Some("原始标题"));
    let key = parse_ext_key("vscode-ext", &fx.key(fx.conv_a)).unwrap();
    let ctx = inspect_ext_conv(&fx.root, "vscode-ext", &key).unwrap();
    assert_eq!(ctx.name, "原始标题");
    assert_eq!(ctx.workspace.as_deref(), Some("e:/project/demo"));
    assert!(ctx.conv_dir_exists);

    let mut helper = msg_dir.join("helper.json");
    write_msg(
        &msg_dir,
        "helper",
        "2026-12-01T14:26:32.000Z",
        "assistant",
        json!("ignored"),
        &json!({ "isHelperMessage": true }),
    );
    assert!(helper.is_file());
    helper.clear();
}

#[test]
fn resolve_ext_jsonl_is_scoped_to_expected_workspace() {
    let tmp = temp_root("resolve");
    let projects = tmp.0.join("projects");
    let cid = "samecid";
    let owned = ext_jsonl_path(&projects, "e:/project/demo", cid);
    let alien = ext_jsonl_path(&projects, "e:/project/other", cid);
    write_v51_jsonl(&owned, cid);
    write_v51_jsonl(&alien, cid);
    let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(30);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&alien)
        .unwrap()
        .set_modified(newer)
        .unwrap();

    assert_eq!(
        resolve_ext_jsonl(&projects, Some("e:/project/demo"), cid).as_deref(),
        Some(owned.as_path())
    );
    assert!(resolve_ext_jsonl(&projects, Some("e:/project/missing"), cid).is_none());
    assert!(resolve_ext_jsonl(&projects, None, cid).is_none());
}

#[test]
fn convert_ext_conv_to_jsonl_matches_v51_plugin_record_shape() {
    let tmp = temp_root("shape");
    let conv_dir = tmp.0.join("conv");
    let msg_dir = conv_dir.join("messages");
    std::fs::create_dir_all(&msg_dir).unwrap();
    let cid = "cidshape000000000000000000000001";
    let extra = json!({
        "requestId": "req-shape-1",
        "modelId": "custom-local:demo",
        "modelName": "Demo",
        "traceId": "trace-shape-1",
        "isHelperMessage": false,
        "statsSnapshot": {
            "inputTokens": 100,
            "outputTokens": 20,
            "thinkingTokens": 5
        }
    });
    write_msg(
        &msg_dir,
        "u1",
        "2026-12-17T04:05:37.811Z",
        "user",
        json!([{"type": "text", "text": "帮我看下日志"}]),
        &extra,
    );
    write_msg(
        &msg_dir,
        "a1",
        "2026-12-17T04:06:00.000Z",
        "assistant",
        json!([
            {"type": "reasoning", "text": "先定位"},
            {"type": "tool-call", "toolCallId": "call-1", "toolName": "read_file", "args": {"path": "a.log"}}
        ]),
        &extra,
    );
    write_msg(
        &msg_dir,
        "t1",
        "2026-12-17T04:06:01.000Z",
        "tool",
        json!([{"type": "tool-result", "toolCallId": "call-1", "toolName": "read_file", "result": "line1"}]),
        &extra,
    );
    write_msg(
        &msg_dir,
        "a2",
        "2026-12-17T04:07:00.000Z",
        "assistant",
        json!([{"type": "text", "text": "日志里没有 UA"}]),
        &extra,
    );
    std::fs::write(
        conv_dir.join("index.json"),
        json!({
            "messages": [
                {"id": "u1", "role": "user", "isComplete": true, "type": "text"},
                {"id": "a1", "role": "assistant", "isComplete": false, "type": "text"},
                {"id": "t1", "role": "tool", "isComplete": true, "type": "text"},
                {"id": "a2", "role": "assistant", "isComplete": false, "type": "text"}
            ]
        })
        .to_string(),
    )
    .unwrap();

    let target = tmp
        .0
        .join("projects")
        .join("e-project-demo")
        .join(format!("{cid}.jsonl"));
    let n = convert_ext_conv_to_jsonl(&conv_dir, cid, "E:/project/demo", "测试会话", 0, &target)
        .unwrap();
    assert_eq!(n, 2);
    let rows: Vec<Value> = std::fs::read_to_string(&target)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect();

    let user = rows
        .iter()
        .find(|r| r["type"] == "message" && r["role"] == "user")
        .unwrap();
    assert_eq!(
        user["timestamp"],
        chrono::DateTime::parse_from_rfc3339("2026-12-17T04:05:37.811Z")
            .unwrap()
            .timestamp_millis()
    );
    assert_eq!(user["cwd"], "e:/project/demo");
    assert!(user.get("parentId").is_none());
    assert!(rows
        .windows(2)
        .all(|w| w[0]["timestamp"].as_i64() <= w[1]["timestamp"].as_i64()));

    assert_eq!(user["providerData"]["agent"], "codebuddy-ide-4.x");
    assert_eq!(user["providerData"]["conversationRequestId"], "req-shape-1");
    assert_eq!(user["providerData"]["rootRequestId"], "req-shape-1");
    assert_eq!(user["providerData"]["requestModelName"], "Demo");
    assert!(user["providerData"].get("isHelperMessage").is_none());

    let assistant = rows
        .iter()
        .find(|r| r["type"] == "message" && r["role"] == "assistant")
        .unwrap();
    assert_eq!(assistant["status"], "completed");
    assert_eq!(assistant["providerData"]["messageId"], "a2");
    assert_eq!(assistant["providerData"]["rawUsage"]["total_tokens"], 120);
    assert_eq!(assistant["content"][0]["type"], "output_text");

    let reasoning = rows.iter().find(|r| r["type"] == "reasoning").unwrap();
    assert_eq!(reasoning["rawContent"][0]["text"], "先定位");
    let call = rows.iter().find(|r| r["type"] == "function_call").unwrap();
    assert_eq!(call["callId"], "call-1");
    let result = rows
        .iter()
        .find(|r| r["type"] == "function_call_result")
        .unwrap();
    assert_eq!(result["output"]["text"], "line1");
    assert_eq!(result["providerData"]["toolResult"]["content"], "line1");

    for w in rows.windows(2) {
        if w[1].get("parentId").is_some() {
            assert_eq!(w[1]["parentId"], w[0]["id"], "parentId 应逐行链接");
        }
    }
    let first_user_idx = rows
        .iter()
        .position(|r| r["type"] == "message" && r["role"] == "user")
        .unwrap();
    assert!(rows
        .iter()
        .skip(first_user_idx + 1)
        .all(|r| r.get("parentId").is_some()));
    let terminal = rows
        .iter()
        .find(|r| r["type"] == "acp-terminal-state")
        .expect("请求结束应写 acp-terminal-state");
    assert_eq!(terminal["providerData"]["skipRun"], true);
    assert_eq!(terminal["stopReason"], "end_turn");
}

#[test]
fn migrate_to_v51_converts_legacy_sessions_and_is_idempotent() {
    let fx = Fixture::new("v51-migrate");
    let r = migrate_to_v51(&fx.env, "vscode-ext").unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["migrated"], 2, "{r}");
    assert_eq!(r["jsonlWritten"], 2, "{r}");
    assert_eq!(r["rowsInserted"], 1, "{r}");
    assert_eq!(r["legacyCleaned"], 2, "{r}");
    assert!(r["failed"].as_array().unwrap().is_empty());

    let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_legacy);
    assert!(jsonl.is_file());
    let body = std::fs::read_to_string(&jsonl).unwrap();
    assert!(body.contains("\"type\":\"session-meta\""), "{body}");
    assert!(body.contains("\"sessionId\":\"convlegacy01\""), "{body}");
    assert!(body.contains("你好 convlegacy01"), "{body}");
    assert!(!body.contains("<user_info>"), "用户提示块应被清洗: {body}");

    let row = fx.row(fx.conv_legacy).expect("旧会话应补进 codebuddy.db");
    assert_eq!(row.workspace.as_deref(), Some("e:/project/demo"));
    assert_eq!(row.title.as_deref(), Some("旧会话"));
    assert_eq!(row.runtime_provider, EXT_V51_JSONL_RUNTIME_PROVIDER);
    assert_eq!(r["runtimeRepaired"], 0, "{r}");
    let src_count: i64 = Connection::open(fx.db_path())
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1 \
             AND provider = ?2 AND runtime_session_id = ?1",
            params![fx.conv_legacy, EXT_V51_JSONL_RUNTIME_PROVIDER],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(src_count, 1, "应登记 5.1 runtime source");

    assert!(!fx.ws_dir().join(fx.conv_legacy).exists());
    assert!(!fx.ws_dir().join(fx.conv_a).exists());
    assert!(!fx.ws_dir().join("index.json").exists());
    assert!(!fx.ws_dir().exists());
    let backups = std::fs::read_dir(&fx.env.backup_root).unwrap().count();
    assert!(backups >= 1, "迁移前应创建备份目录");

    let again = migrate_to_v51(&fx.env, "vscode-ext").unwrap();
    assert_eq!(again["migrated"], 0, "{again}");
    assert_eq!(again["jsonlWritten"], 0, "{again}");
    assert_eq!(again["rowsInserted"], 0, "{again}");
}

#[test]
fn migrate_to_v51_cleans_orphan_index_entry_without_workspace_or_body() {
    let fx = Fixture::new("v51-orphan");
    let seg = fx.seg_dir();
    let ws_dir = seg.join("ns-orphan").join("history").join("wshash");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let idx = json!({
        "conversations": [{
            "createdAt": "2026-12-01T14:26:00.155Z",
            "id": "orphan0001",
            "lastMessageAt": "2026-12-01T14:26:00.155Z",
            "name": "空壳会话",
            "type": "craft"
        }],
        "current": "orphan0001"
    });
    std::fs::write(
        ws_dir.join("index.json"),
        serde_json::to_string(&idx).unwrap(),
    )
    .unwrap();

    let r = migrate_to_v51(&fx.env, "vscode-ext").unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["migrated"], 2, "{r}");
    assert_eq!(r["cleanedOnly"], 1, "{r}");
    assert!(r["skipped"].as_array().unwrap().is_empty(), "{r}");
    assert!(!ws_dir.join("index.json").exists());
    assert!(!ws_dir.exists());
    assert!(fx.row("orphan0001").is_none());
}

#[test]
fn migrate_to_v51_inserts_rows_for_same_cid_across_uids() {
    let fx = Fixture::new("v51-multi-uid");
    let uid2 = "uid-second";
    let seg2 = fx.root.join(uid2).join("VSCode");
    std::fs::create_dir_all(&seg2).unwrap();
    copy_path(&fx.db_path(), &seg2.join("codebuddy.db")).unwrap();
    {
        let conn = Connection::open(seg2.join("codebuddy.db")).unwrap();
        conn.execute_batch(
            "DELETE FROM conversations; DELETE FROM conversation_runtime_sources; \
             DELETE FROM catalog_applied_events;",
        )
        .unwrap();
    }
    let ws2 = seg2.join(fx.ns).join("history").join(fx.ws);
    std::fs::create_dir_all(&ws2).unwrap();
    copy_path(&fx.ws_dir().join(fx.conv_legacy), &ws2.join(fx.conv_legacy)).unwrap();
    std::fs::write(
        ws2.join("index.json"),
        json!({
            "conversations": [{
                "id": fx.conv_legacy,
                "name": "旧会话",
                "createdAt": "2026-12-02T10:00:00.000Z",
                "lastMessageAt": "2026-12-02T11:00:00.000Z",
                "type": "craft"
            }],
            "current": fx.conv_legacy,
        })
        .to_string(),
    )
    .unwrap();

    let r = migrate_to_v51(&fx.env, "vscode-ext").unwrap();
    assert!(r["failed"].as_array().unwrap().is_empty(), "{r}");
    for db in [fx.db_path(), seg2.join("codebuddy.db")] {
        let conn = Connection::open(db).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM conversations WHERE id = ?1",
                [fx.conv_legacy],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "每个 uid 都应补入同 cid 的 db 行");
    }
    assert!(ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_legacy).is_file());
}

#[test]
fn migrate_to_v51_respects_disabled_backup_flag() {
    let mut fx = Fixture::new("v51-no-backup");
    fx.env.backup_enabled = false;
    let r = migrate_to_v51(&fx.env, "vscode-ext").unwrap();
    assert!(r["failed"].as_array().unwrap().is_empty(), "{r}");
    assert!(r["migrated"].as_u64().unwrap_or(0) > 0, "{r}");
    assert!(r["backup"].is_null(), "{r}");
    assert!(!fx.env.backup_root.exists());
    assert!(ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_legacy).is_file());
}

#[test]
fn repair_v51_runtime_links_only_for_valid_owned_jsonl() {
    let fx = Fixture::new("v51-repair");
    {
        let conn = Connection::open(fx.db_path()).unwrap();
        conn.execute(
            "UPDATE conversations SET runtime_provider = 'codebuddy-ide-4'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, user_id, workspace, workspace_key, workspace_uri, \
             workspace_display_name, type, title, created_at, last_message_at, status, revision, \
             updated_by, runtime_provider, runtime_session_id, discovery_empty) \
             VALUES (?1, ?2, 'e:/project/demo', 'uri-v1:file:///E%3A/project/demo', \
             'file:///E%3A/project/demo', 'demo', 'craft', '旧会话', 1796135160155, \
             1796137604428, 'Pending', 4, 'ide-main-history-import', 'codebuddy-ide-4', ?1, 0)",
            params![fx.conv_legacy, fx.uid],
        )
        .unwrap();
        conn.execute("DELETE FROM conversation_runtime_sources", [])
            .unwrap();
    }
    let jsonl = ext_jsonl_path(&fx.env.cli_projects, "e:/project/demo", fx.conv_a);
    std::fs::create_dir_all(jsonl.parent().unwrap()).unwrap();
    std::fs::write(&jsonl, "").unwrap();
    assert_eq!(repair_v51_runtime_links(&fx.env, "vscode-ext", None), 0);

    write_v51_jsonl(&jsonl, fx.conv_a);
    assert_eq!(repair_v51_runtime_links(&fx.env, "vscode-ext", None), 1);
    assert_eq!(
        fx.row(fx.conv_a).unwrap().runtime_provider,
        EXT_V51_JSONL_RUNTIME_PROVIDER
    );
    assert_eq!(
        fx.row(fx.conv_legacy).unwrap().runtime_provider,
        EXT_IDE_MAIN_RUNTIME_PROVIDER
    );
    let updated_by: String = Connection::open(fx.db_path())
        .unwrap()
        .query_row(
            "SELECT updated_by FROM conversations WHERE id = ?1",
            [fx.conv_a],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(updated_by, "ide", "自愈不应覆盖插件的 updated_by");
    let src_count: i64 = Connection::open(fx.db_path())
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM conversation_runtime_sources WHERE conversation_id = ?1 \
             AND provider = ?2 AND runtime_session_id = ?1",
            params![fx.conv_a, EXT_V51_JSONL_RUNTIME_PROVIDER],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(src_count, 1);
}

#[test]
fn cleanup_empty_history_ws_keeps_unindexed_body_and_aborts_on_backup_failure() {
    let tmp = temp_root("cleanup");
    let ws = tmp.0.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("index.json"),
        r#"{"conversations":[],"current":""}"#,
    )
    .unwrap();
    let orphan = ws.join("orphan-conv");
    std::fs::create_dir_all(orphan.join("messages")).unwrap();
    let backup = tmp.0.join("backup");
    assert!(!cleanup_empty_history_ws(&ws, Some(&backup)));
    assert!(ws.join("index.json").is_file());
    assert!(orphan.is_dir());

    std::fs::remove_dir_all(&orphan).unwrap();
    assert!(cleanup_empty_history_ws(&ws, Some(&backup)));
    assert!(!ws.exists());

    let ws2 = tmp.0.join("ws2");
    std::fs::create_dir_all(&ws2).unwrap();
    std::fs::write(ws2.join("index.json"), r#"{"conversations":[]}"#).unwrap();
    std::fs::write(ws2.join(".index_bak.json"), r#"{"conversations":[]}"#).unwrap();
    let backup_file = tmp.0.join("backup-is-a-file");
    std::fs::write(&backup_file, "x").unwrap();
    assert!(!cleanup_empty_history_ws(&ws2, Some(&backup_file)));
    assert!(ws2.join("index.json").is_file());
    assert!(ws2.join(".index_bak.json").is_file());
}

#[test]
fn move_ext_dir_moves_single_conversation_and_preserves_other_index_entries() {
    let tmp = temp_root("index-move");
    let old_ws = tmp.0.join("old");
    let new_ws = tmp.0.join("new");
    std::fs::create_dir_all(old_ws.join("conv-a").join("messages")).unwrap();
    std::fs::create_dir_all(old_ws.join("conv-b").join("messages")).unwrap();
    std::fs::create_dir_all(new_ws.join("conv-c").join("messages")).unwrap();
    write_json_atomic(
        &old_ws.join("index.json"),
        &json!({
            "conversations": [
                {"id": "conv-a", "name": "A"},
                {"id": "conv-b", "name": "B"}
            ],
            "current": "conv-a"
        }),
    )
    .unwrap();
    write_json_atomic(
        &new_ws.join("index.json"),
        &json!({
            "conversations": [{"id": "conv-c", "name": "C"}],
            "current": "conv-c"
        }),
    )
    .unwrap();

    let (moved, changed) = move_ext_dir(&old_ws, &new_ws, "conv-a", "newhash").unwrap();
    assert!(moved);
    assert!(changed);
    assert!(!old_ws.join("conv-a").exists());
    assert!(new_ws.join("conv-a").is_dir());
    assert!(old_ws.join("conv-b").is_dir());
    let old_idx = read_json(&old_ws.join("index.json")).unwrap();
    assert_eq!(old_idx["conversations"].as_array().unwrap().len(), 1);
    assert_eq!(old_idx["conversations"][0]["id"], "conv-b");
    assert_eq!(old_idx["current"], "conv-b");
    let new_idx = read_json(&new_ws.join("index.json")).unwrap();
    let ids: HashSet<&str> = new_idx["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert!(ids.contains("conv-a"));
    assert!(ids.contains("conv-c"));
    assert_eq!(new_idx["current"], "conv-c");

    let (moved_again, changed_again) = move_ext_dir(&old_ws, &new_ws, "conv-a", "newhash").unwrap();
    assert!(!moved_again);
    assert!(!changed_again);
}

#[test]
fn workspace_hint_rewrite_handles_double_encoded_message() {
    let inner = json!({
        "role": "user",
        "content": [{
            "type": "text",
            "text": "<user_info>\nWorkspace Folder: E:\\old\\proj\n</user_info>\n\n<user_query>\nhi\n</user_query>"
        }]
    });
    let mut value = json!({ "message": serde_json::to_string(&inner).unwrap() });
    let from = fs_path_norm("E:\\old\\proj");
    assert!(rewrite_workspace_hint_in_json(
        &mut value,
        Some(&from),
        "e:/new/proj"
    ));
    let text = value.to_string();
    assert!(text.contains("e:/new/proj"), "{text}");
    assert!(!text.contains("E:\\\\old\\\\proj"), "{text}");
    assert!(text.contains("hi"), "{text}");
}
