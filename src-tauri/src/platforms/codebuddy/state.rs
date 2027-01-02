//! 迁移期间使用的本地状态文件（`tool-sessions-state.json`）读写。

use std::path::Path;

use serde_json::{json, Value};

use super::index::write_json_atomic;
use super::legacy::read_json;

fn empty_local_state() -> Value {
    json!({ "version": 1, "sessions": {}, "cliTrash": {} })
}

pub(crate) fn load_local_state(path: &Path) -> Value {
    let mut state = read_json(path)
        .filter(|v| v.is_object())
        .unwrap_or_else(empty_local_state);
    if let Some(obj) = state.as_object_mut() {
        obj.entry("version".to_string()).or_insert(json!(1));
        for key in ["sessions", "cliTrash"] {
            if !obj.get(key).map(Value::is_object).unwrap_or(false) {
                obj.insert(key.to_string(), json!({}));
            }
        }
    }
    state
}

pub(crate) fn save_local_state(path: &Path, state: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建本地会话状态目录失败：{e}"))?;
    }
    write_json_atomic(path, state)
}

pub(crate) fn state_get<'a>(state: &'a Value, section: &str, key: &str) -> Option<&'a Value> {
    state.get(section).and_then(|m| m.get(key))
}

pub(crate) fn state_remove(state: &mut Value, section: &str, key: &str) -> bool {
    state
        .get_mut(section)
        .and_then(|v| v.as_object_mut())
        .map(|m| m.remove(key).is_some())
        .unwrap_or(false)
}
