//! Antigravity（`~/.gemini/antigravity*/brain/<sid>/.system_generated/logs/transcript_full.jsonl`）。
//!
//! 多个候选根目录按顺序扫描、按 sid 去重；只有第一个根目录的会话给出 `agy --conversation=<sid>`
//! 恢复命令。会话记录不保存工作目录，工作目录改写保持原有的明确报错。

use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

use super::core::*;
use crate::domain::transcript::clean_user_text;

fn clean_user_title(raw: &str) -> Option<String> {
    let cleaned = clean_user_text(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || is_ignored_user_text(trimmed) {
        None
    } else {
        Some(truncate_title(trimmed))
    }
}

fn agy_user_request(content: &str) -> &str {
    if let Some((_, rest)) = content.split_once("<USER_REQUEST>") {
        if let Some((inner, _)) = rest.split_once("</USER_REQUEST>") {
            return inner.trim();
        }
    }
    content.trim()
}

fn agy_timestamp(value: &Value) -> i64 {
    value.get("created_at").and_then(ts_ms).unwrap_or(0)
}

/// 扫描 `env.agy_roots` 下的全部 brain 目录，按 sid 去重后读取 transcript 取首条用户输入与时间。
pub(crate) fn scan(env: &AgentEnv, out: &mut Vec<Scanned>) {
    let mut seen: HashSet<String> = HashSet::new();
    for (idx, root) in env.agy_roots.iter().enumerate() {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(sid) = dir
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|id| {
                    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                })
                .map(str::to_string)
            else {
                continue;
            };
            let transcript = dir
                .join(".system_generated")
                .join("logs")
                .join("transcript_full.jsonl");
            if !transcript.is_file() || !seen.insert(sid.clone()) {
                continue;
            }
            let mut first_user: Option<String> = None;
            let mut created = 0i64;
            let mut last = 0i64;
            if let Ok(text) = read_text(&transcript) {
                for line in text.lines() {
                    let Ok(v) = serde_json::from_str::<Value>(line) else {
                        continue;
                    };
                    let ts = agy_timestamp(&v);
                    if ts > 0 {
                        if created == 0 {
                            created = ts;
                        }
                        last = last.max(ts);
                    }
                    if first_user.is_none()
                        && v.get("type").and_then(Value::as_str) == Some("USER_INPUT")
                    {
                        let content = v.get("content").and_then(Value::as_str).unwrap_or("");
                        let req = agy_user_request(content);
                        if !req.is_empty() && !is_ignored_user_text(&clean_user_text(req)) {
                            first_user = Some(req.to_string());
                        }
                    }
                }
            }
            let raw_title = first_user
                .as_deref()
                .and_then(clean_user_title)
                .unwrap_or_else(|| sid.clone());
            let resume = if idx == 0 {
                Some(format!("agy --conversation={sid}"))
            } else {
                None
            };
            out.push(Scanned {
                tool: "agy",
                sid,
                raw_title,
                project_dir: None,
                created_at: created,
                last_active_at: last.max(created),
                resume_command: resume,
                read_path: transcript.clone(),
                move_paths: vec![transcript],
            });
        }
    }
}

/// 读取 Antigravity 正文：只取 `USER_INPUT` 与 `PLANNER_RESPONSE`。
pub(crate) fn load_messages(path: &Path) -> Result<Vec<Value>, String> {
    let text = read_text(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let ts = agy_timestamp(&v);
        match v.get("type").and_then(Value::as_str) {
            Some("USER_INPUT") => {
                let content = v.get("content").and_then(Value::as_str).unwrap_or("");
                push_dialog(&mut out, "user", agy_user_request(content), ts);
            }
            // 只有 PLANNER_RESPONSE 是模型回复；其他 MODEL 步骤（读文件、搜索、跑命令等）
            // 属于工具执行过程，不混进对话正文。真实数据里部分回复只有 thinking 没有
            // content，因此 content 为空时回退到 thinking，并把工具调用折成一行标记。
            Some("PLANNER_RESPONSE") => {
                let mut parts: Vec<String> = Vec::new();
                let text = v
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        v.get("thinking")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    });
                if let Some(t) = text {
                    parts.push(t.to_string());
                }
                if let Some(calls) = v.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                        parts.push(format!("[工具调用] {name}"));
                    }
                }
                push_dialog(&mut out, "assistant", &parts.join("\n\n"), ts);
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Antigravity 没有原生标题字段，返回 `Ok(None)` 由引擎写本地覆盖层。
pub(crate) fn apply_title(
    _s: &Scanned,
    _title: Option<&str>,
) -> Result<Option<Vec<String>>, String> {
    Ok(None)
}

/// Antigravity 会话记录不保存工作目录，保持原有报错文案。
pub(crate) fn apply_workspace(_s: &Scanned, _new_dir: &str) -> Result<Vec<String>, String> {
    Err("Antigravity 的会话记录不保存工作目录，无法修改所属空间".to_string())
}
