//! 会话用例网关：集中处理 Agent / 工具引擎路由，供空间级联和去重复用。
//! 领域层与端口层不感知具体引擎，旧引擎细节留在这一处适配边界。

use serde_json::Value;

use crate::platforms::agents::core::AgentEnv;
use crate::platforms::registry;

pub(crate) fn is_agent_platform(platform: &str) -> bool {
    registry::is_agent_tool_platform(platform)
}

fn source_of(platform: &str) -> String {
    registry::session_source_of(platform)
}

fn changed_and_failed(payload: &Value) -> (usize, Vec<String>) {
    let changed = payload.get("changed").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mut failed: Vec<String> = payload
        .get("failed")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    if let Some(warnings) = payload.get("warnings").and_then(Value::as_array) {
        failed.extend(warnings.iter().filter_map(Value::as_str).map(String::from));
    }
    (changed, failed)
}

pub(crate) fn list_platform(platform: &str) -> Result<Value, String> {
    if is_agent_platform(platform) {
        crate::application::sessions::agent_service::list_for(Some(platform))
    } else {
        crate::platforms::codebuddy::session_service::list(&source_of(platform))
    }
}

pub(crate) fn delete(platform: &str, ids: &[String], hard: bool) -> Result<Value, String> {
    if is_agent_platform(platform) {
        crate::application::sessions::agent_service::delete(ids, hard)
    } else {
        crate::platforms::codebuddy::session_service::delete(&source_of(platform), ids, hard)
    }
}

pub(crate) fn restore(platform: &str, ids: &[String]) -> Result<Value, String> {
    if is_agent_platform(platform) {
        crate::application::sessions::agent_service::restore(ids)
    } else {
        crate::platforms::codebuddy::session_service::restore(&source_of(platform), ids)
    }
}

pub(crate) fn delete_batch(platform: &str, ids: &[String], hard: bool) -> (usize, Vec<String>) {
    if ids.is_empty() {
        return (0, Vec::new());
    }
    let bulk = delete(platform, ids, hard);
    match bulk {
        Ok(v) => changed_and_failed(&v),
        Err(e) if is_agent_platform(platform) => (0, vec![e]),
        Err(_) => {
            let mut total = 0usize;
            let mut failed = Vec::new();
            for id in ids {
                match delete(platform, std::slice::from_ref(id), hard) {
                    Ok(v) => {
                        let (changed, mut issues) = changed_and_failed(&v);
                        total += changed;
                        failed.append(&mut issues);
                    }
                    Err(e) => failed.push(format!("{id}：{e}")),
                }
            }
            (total, failed)
        }
    }
}

pub(crate) fn restore_batch(platform: &str, ids: &[String]) -> (usize, Vec<String>) {
    if ids.is_empty() {
        return (0, Vec::new());
    }
    match restore(platform, ids) {
        Ok(v) => changed_and_failed(&v),
        Err(e) if is_agent_platform(platform) => (0, vec![e]),
        Err(_) => {
            let mut total = 0usize;
            let mut failed = Vec::new();
            for id in ids {
                match restore(platform, std::slice::from_ref(id)) {
                    Ok(v) => {
                        let (changed, _) = changed_and_failed(&v);
                        total += changed;
                    }
                    Err(e) => failed.push(format!("{id}：{e}")),
                }
            }
            (total, failed)
        }
    }
}

pub(crate) fn migrate_workspace(
    platform: &str,
    session_id: &str,
    workspace: &str,
) -> Result<Value, String> {
    if is_agent_platform(platform) {
        crate::application::sessions::agent_service::set_workspace(platform, session_id, workspace)
    } else {
        crate::platforms::codebuddy::session_service::migrate_workspace(&source_of(platform), session_id, workspace)
    }
}

pub(crate) fn agent_list(tool: Option<&str>) -> Result<Value, String> {
    crate::application::sessions::agent_service::list_for(tool)
}

pub(crate) fn agent_transcript(
    session_id: &str,
    before: Option<usize>,
) -> Result<Value, String> {
    let (tool, sid) = session_id.split_once('|').unwrap_or(("", session_id));
    crate::application::sessions::agent_service::transcript(tool, sid, before, None)
}

pub(crate) fn agent_delete(ids: &[String]) -> Result<Value, String> {
    crate::application::sessions::agent_service::delete(ids, false)
}

pub(crate) fn tool_list(source: &str) -> Result<Value, String> {
    crate::platforms::codebuddy::session_service::list(source)
}

pub(crate) fn tool_transcript(
    source: &str,
    session_id: &str,
    before: Option<usize>,
) -> Result<Value, String> {
    crate::platforms::codebuddy::session_service::transcript(source, session_id, before, None)
}

pub(crate) fn tool_delete(source: &str, ids: &[String]) -> Result<Value, String> {
    crate::platforms::codebuddy::session_service::delete(source, ids, false)
}

pub(crate) fn list_source_with_env(env: &AgentEnv, source: &str) -> Result<Value, String> {
    if is_agent_platform(source) {
        Ok(crate::application::sessions::agent_service::list_scoped_with_env(env, Some(source)))
    } else {
        crate::platforms::codebuddy::session_service::list(&source_of(source))
    }
}

pub(crate) fn transcript_with_env(
    env: &AgentEnv,
    source: &str,
    session_id: &str,
    before: Option<usize>,
    limit: Option<usize>,
) -> Result<Value, String> {
    if is_agent_platform(source) {
        crate::application::sessions::agent_service::transcript_with_env(env, source, session_id, before, limit)
    } else {
        crate::platforms::codebuddy::session_service::transcript(&source_of(source), session_id, before, limit)
    }
}

pub(crate) fn delete_with_env(
    env: &AgentEnv,
    source: &str,
    ids: &[String],
    hard: bool,
) -> Result<Value, String> {
    if is_agent_platform(source) {
        let prefix = format!("{source}|");
        let keys: Vec<String> = ids
            .iter()
            .map(|id| {
                if id.starts_with(&prefix) {
                    id.clone()
                } else {
                    format!("{prefix}{id}")
                }
            })
            .collect();
        crate::application::sessions::agent_service::delete_with_env(env, &keys, hard)
    } else {
        crate::platforms::codebuddy::session_service::delete(&source_of(source), ids, hard)
    }
}

pub(crate) fn update_with_env(
    env: &AgentEnv,
    source: &str,
    session_id: &str,
    patch: &Value,
) -> Result<Value, String> {
    if is_agent_platform(source) {
        crate::application::sessions::agent_service::update_with_env(env, source, session_id, patch)
    } else {
        crate::platforms::codebuddy::session_service::update(&source_of(source), session_id, patch)
    }
}
