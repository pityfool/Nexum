//! 旧版扩展历史会话到插件 5.1 JSONL 正文的同构转换。

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use serde_json::{json, Value};

use super::legacy::{clean_ext_user_text, read_json};
use super::now_ms;
use super::paths::fs_path_norm;

/// 解析旧消息时间戳（毫秒整数、毫秒字符串或 RFC3339/ISO8601 字符串）。
pub(crate) fn ext_ts_ms(v: &Value, fallback: i64) -> i64 {
    if let Some(n) = v.as_i64() {
        return if n > 0 { n } else { fallback };
    }
    if let Some(n) = v.as_u64() {
        let n = n.min(i64::MAX as u64) as i64;
        return if n > 0 { n } else { fallback };
    }
    if let Some(s) = v.as_str() {
        if let Ok(n) = s.parse::<i64>() {
            return if n > 0 { n } else { fallback };
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            let ms = dt.timestamp_millis();
            return if ms > 0 { ms } else { fallback };
        }
    }
    fallback
}

fn ext_json_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// 提取工具结果的可读文本，供 `output` 与 `providerData.toolResult` 使用。
pub(crate) fn ext_tool_output_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => {
            if let Some(s) = ext_json_str(v, "text").or_else(|| ext_json_str(v, "content")) {
                return s.to_string();
            }
            serde_json::to_string(v).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// 对齐插件 5.1 的 `createHistoryProviderData(extra)`：只输出 5.1 认识的字段，
/// 不把旧版 extra（含庞大的 toolStatus 等）原样塞进 providerData。
pub(crate) fn ext_history_provider_data(extra: &Value, message_id: Option<&str>) -> Value {
    let mut pd = serde_json::Map::new();
    pd.insert("agent".into(), json!("codebuddy-ide-4.x"));
    if let Some(rid) = ext_json_str(extra, "requestId") {
        pd.insert("conversationRequestId".into(), json!(rid));
        pd.insert("rootRequestId".into(), json!(rid));
    }
    if let Some(m) = ext_json_str(extra, "modelId") {
        pd.insert("model".into(), json!(m));
        pd.insert("requestModelId".into(), json!(m));
    }
    if let Some(mn) = ext_json_str(extra, "modelName") {
        pd.insert("requestModelName".into(), json!(mn));
    }
    if let Some(tid) = ext_json_str(extra, "traceId") {
        pd.insert("traceId".into(), json!(tid));
    }
    let usage = extra.get("usage").filter(|v| v.is_object());
    let mid = message_id
        .or_else(|| ext_json_str(extra, "messageId"))
        .or_else(|| usage.and_then(|u| ext_json_str(u, "messageId")));
    if let Some(mid) = mid {
        pd.insert("messageId".into(), json!(mid));
    }
    let stats = usage
        .and_then(|u| u.get("stats"))
        .or_else(|| extra.get("statsSnapshot"));
    if let Some(st) = stats.filter(|v| v.is_object()) {
        let mut raw = serde_json::Map::new();
        for (src, dst) in [
            ("inputTokens", "prompt_tokens"),
            ("outputTokens", "completion_tokens"),
            ("cachedInputTokens", "prompt_cache_hit_tokens"),
            ("cacheWriteTokens", "prompt_cache_write_tokens"),
            ("cacheMissTokens", "prompt_cache_miss_tokens"),
            ("thinkingTokens", "completion_thinking_tokens"),
            ("credit", "credit"),
        ] {
            if let Some(v) = st.get(src) {
                raw.insert(dst.into(), v.clone());
            }
        }
        if let (Some(i), Some(o)) = (
            st.get("inputTokens").and_then(Value::as_i64),
            st.get("outputTokens").and_then(Value::as_i64),
        ) {
            raw.insert("total_tokens".into(), json!(i + o));
        }
        if !raw.is_empty() {
            pd.insert("rawUsage".into(), Value::Object(raw));
        }
    }
    for key in [
        "agentMessageCount",
        "lastStepInputTokens",
        "lastStepOutputTokens",
        "lastStepCachedInputTokens",
    ] {
        if let Some(v) = extra.get(key) {
            pd.insert(key.into(), v.clone());
        }
    }
    Value::Object(pd)
}

type ExtTurn = (String, String, i64); // requestId, lastRecordId, lastTimestamp

#[allow(clippy::too_many_arguments)]
fn push_ext_jsonl_row(
    out: &mut Vec<String>,
    prev_id: &mut Option<String>,
    turn: &mut Option<ExtTurn>,
    last_ts: &mut i64,
    conv_id: &str,
    cwd: &str,
    mut row: Value,
    ts: i64,
) -> Result<String, String> {
    // 旧版消息偶有毫秒级时间倒挂；强制单调以免插件按 timestamp 排序后打乱轮次
    let ts = ts.max(*last_ts);
    *last_ts = ts;
    let id = row
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(prev) = prev_id.clone() {
        row["parentId"] = json!(prev);
    } else if let Some(obj) = row.as_object_mut() {
        obj.remove("parentId");
    }
    row["sessionId"] = json!(conv_id);
    row["cwd"] = json!(cwd);
    row["timestamp"] = json!(ts);
    let line = serde_json::to_string(&row).map_err(|e| format!("序列化 jsonl 行失败：{e}"))?;
    out.push(line);
    *prev_id = Some(id.clone());
    if let Some(t) = turn.as_mut() {
        t.1 = id.clone();
        t.2 = ts;
    }
    Ok(id)
}

fn close_ext_jsonl_turn(
    out: &mut Vec<String>,
    prev_id: &mut Option<String>,
    turn: &mut Option<ExtTurn>,
    conv_id: &str,
    cwd: &str,
) -> Result<(), String> {
    let Some((rid, last_id, ts)) = turn.take() else {
        return Ok(());
    };
    let line = serde_json::to_string(&json!({
        "type": "acp-terminal-state",
        "id": format!("{rid}:acp-terminal-state"),
        "parentId": last_id,
        "timestamp": ts,
        "requestId": rid,
        "rootRequestId": rid,
        "stopReason": "end_turn",
        "providerData": { "skipRun": true, "acpTerminalState": true },
        "sessionId": conv_id,
        "cwd": cwd,
    }))
    .map_err(|e| format!("序列化 turn 结束标记失败：{e}"))?;
    out.push(line);
    *prev_id = Some(format!("{rid}:acp-terminal-state"));
    Ok(())
}

/// 把旧版扩展历史会话（`history/<ws>/<convId>/messages/*.json` + `index.json`）
/// 转换为插件 5.1 的 jsonl 正文（`~/.codebuddy/projects/<cwd编码>/<convId>.jsonl`）。
///
/// 字段结构严格对齐插件 5.1 自带的 `createHistoryProviderData` /
/// `createMessageRecord` / `createReasoningRecord` / `createFunctionCallRecord` /
/// `createFunctionCallResultRecord` / `createAcpTerminalStateRecord`。
/// 返回写入的 `message` 行数（用户与助手文本行，不含推理与工具记录）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn convert_ext_conv_to_jsonl(
    conv_dir: &Path,
    conv_id: &str,
    workspace: &str,
    title: &str,
    created_at: i64,
    target: &Path,
) -> Result<usize, String> {
    let index = read_json(&conv_dir.join("index.json"))
        .ok_or_else(|| "旧会话缺少 index.json，无法转换正文".to_string())?;
    let entries = index
        .get("messages")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let cwd = fs_path_norm(workspace).replace('\\', "/");
    let fallback_created = if created_at > 0 { created_at } else { now_ms() };
    // 会话元信息/标题的时间戳取最早一条消息的时间，避免与正文时间倒挂
    let created = entries
        .iter()
        .filter_map(|e| e.get("id").and_then(Value::as_str))
        .filter_map(|mid| read_json(&conv_dir.join("messages").join(format!("{mid}.json"))))
        .map(|o| ext_ts_ms(&o["createdAt"], 0))
        .filter(|t| *t > 0)
        .min()
        .unwrap_or(fallback_created);
    let mut out: Vec<String> = Vec::new();
    let mut prev_id: Option<String> = None;
    let mut turn: Option<ExtTurn> = None;
    let mut last_ts = created;
    out.push(
        serde_json::to_string(&json!({
            "type": "session-meta",
            "id": format!("{conv_id}-session-meta"),
            "sessionId": conv_id,
            "timestamp": created,
            "meta": {
                "codebuddy.ai/hostKind": "codebuddy-ide-4.x",
                "codebuddy.ai/converterVersion": "ide-main-craft-jsonl/34",
            },
            "cwd": cwd,
        }))
        .map_err(|e| format!("序列化会话元信息失败：{e}"))?,
    );
    if !title.trim().is_empty() {
        out.push(
            serde_json::to_string(&json!({
                "type": "ai-title",
                "id": format!("{conv_id}-ai-title"),
                "timestamp": created,
                "title": title.trim(),
                "aiTitle": title.trim(),
                "sessionId": conv_id,
                "cwd": cwd,
            }))
            .map_err(|e| format!("序列化会话标题失败：{e}"))?,
        );
    }
    let text_of = |c: &Value| -> String {
        match c {
            Value::String(s) => s.clone(),
            Value::Array(arr) => arr
                .iter()
                .filter_map(|b| b.get("text").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join("\n\n"),
            _ => String::new(),
        }
    };
    let mut message_rows = 0usize;
    for entry in &entries {
        let Some(mid) = entry
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(outer) = read_json(&conv_dir.join("messages").join(format!("{mid}.json"))) else {
            continue;
        };
        let extra = match outer.get("extra") {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        if extra
            .get("isHelperMessage")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        let inner = match outer.get("message") {
            Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
                Ok(v) => v,
                Err(_) => continue,
            },
            Some(v @ Value::Object(_)) => v.clone(),
            _ => continue,
        };
        let role = inner
            .get("role")
            .and_then(|v| v.as_str())
            .or_else(|| outer.get("role").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        let ts = ext_ts_ms(&outer["createdAt"], fallback_created);
        let content = inner.get("content").cloned().unwrap_or(Value::Null);
        match role.as_str() {
            "user" => {
                close_ext_jsonl_turn(&mut out, &mut prev_id, &mut turn, conv_id, &cwd)?;
                let raw = text_of(&content);
                let cleaned = clean_ext_user_text(&raw);
                let mut blocks: Vec<Value> = Vec::new();
                if !cleaned.is_empty() {
                    blocks.push(json!({ "type": "input_text", "text": cleaned }));
                }
                if let Value::Array(arr) = &content {
                    for b in arr {
                        let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        if ty.contains("image") {
                            // 保留原始图片引用（codebuddy-asset://...），只把类型名对齐 5.1 的 input_image
                            let mut img = b.clone();
                            img["type"] = json!("input_image");
                            blocks.push(img);
                        }
                    }
                }
                if blocks.is_empty() {
                    continue;
                }
                let id = push_ext_jsonl_row(
                    &mut out,
                    &mut prev_id,
                    &mut turn,
                    &mut last_ts,
                    conv_id,
                    &cwd,
                    json!({
                        "id": mid,
                        "type": "message",
                        "role": "user",
                        "content": blocks,
                        "providerData": ext_history_provider_data(&extra, None),
                    }),
                    ts,
                )?;
                let rid = ext_json_str(&extra, "requestId").unwrap_or(mid).to_string();
                turn = Some((rid, id, ts));
                message_rows += 1;
            }
            "assistant" => {
                let mut text_blocks: Vec<Value> = Vec::new();
                let mut calls: Vec<Value> = Vec::new();
                let mut reasonings: Vec<String> = Vec::new();
                let mut tool_results: Vec<Value> = Vec::new();
                match &content {
                    Value::String(s) => {
                        if !s.trim().is_empty() {
                            text_blocks.push(json!({ "type": "output_text", "text": s.trim() }));
                        }
                    }
                    Value::Array(arr) => {
                        for b in arr {
                            let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                            match ty {
                                "reasoning" => {
                                    if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                                        if !t.trim().is_empty() {
                                            reasonings.push(t.to_string());
                                        }
                                    }
                                }
                                "tool-call" => calls.push(b.clone()),
                                "tool-result" => tool_results.push(b.clone()),
                                _ => {
                                    if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                                        if !t.trim().is_empty() {
                                            text_blocks.push(json!({
                                                "type": "output_text",
                                                "text": t
                                            }));
                                        }
                                    } else if ty.contains("image") {
                                        let mut img = b.clone();
                                        img["type"] = json!("input_image");
                                        text_blocks.push(img);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if !text_blocks.is_empty() {
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": mid,
                            "type": "message",
                            "role": "assistant",
                            "content": text_blocks,
                            "providerData": ext_history_provider_data(&extra, Some(mid)),
                            "status": "completed",
                        }),
                        ts,
                    )?;
                    message_rows += 1;
                }
                for (i, r) in reasonings.iter().enumerate() {
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": format!("{mid}:reasoning:{i}"),
                            "type": "reasoning",
                            "rawContent": [{ "type": "reasoning_text", "text": r }],
                            "content": [],
                            "providerData": ext_history_provider_data(&extra, None),
                        }),
                        ts,
                    )?;
                }
                for (i, c) in calls.iter().enumerate() {
                    let args = match c.get("args") {
                        Some(Value::String(s)) => s.clone(),
                        Some(v) => serde_json::to_string(v).unwrap_or_else(|_| "{}".to_string()),
                        None => "{}".to_string(),
                    };
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": format!("{mid}:call:{i}"),
                            "type": "function_call",
                            "callId": c.get("toolCallId").and_then(|v| v.as_str()).unwrap_or(""),
                            "name": c.get("toolName").and_then(|v| v.as_str()).unwrap_or(""),
                            "arguments": args,
                            "providerData": ext_history_provider_data(&extra, None),
                        }),
                        ts,
                    )?;
                }
                for (i, r) in tool_results.iter().enumerate() {
                    let text = ext_tool_output_text(&r["result"]);
                    let mut pd = ext_history_provider_data(&extra, None);
                    pd["toolResult"] = json!({ "content": text });
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": format!("{mid}:result:{i}"),
                            "type": "function_call_result",
                            "name": r.get("toolName").and_then(|v| v.as_str()).unwrap_or(""),
                            "callId": r.get("toolCallId").and_then(|v| v.as_str()).unwrap_or(""),
                            "status": "completed",
                            "output": { "type": "text", "text": text },
                            "providerData": pd,
                        }),
                        ts,
                    )?;
                }
            }
            "tool" => {
                let mut results: Vec<Value> = Vec::new();
                if let Value::Array(arr) = &content {
                    for b in arr {
                        if b.get("type").and_then(|v| v.as_str()) == Some("tool-result") {
                            results.push(b.clone());
                        }
                    }
                }
                if results.is_empty() {
                    let raw = text_of(&content);
                    if !raw.trim().is_empty() {
                        results.push(json!({
                            "toolCallId": "",
                            "toolName": "",
                            "result": raw.trim()
                        }));
                    }
                }
                for (i, r) in results.iter().enumerate() {
                    let text = ext_tool_output_text(&r["result"]);
                    let mut pd = ext_history_provider_data(&extra, None);
                    pd["toolResult"] = json!({ "content": text });
                    push_ext_jsonl_row(
                        &mut out,
                        &mut prev_id,
                        &mut turn,
                        &mut last_ts,
                        conv_id,
                        &cwd,
                        json!({
                            "id": if results.len() == 1 {
                                mid.to_string()
                            } else {
                                format!("{mid}:result:{i}")
                            },
                            "type": "function_call_result",
                            "name": r.get("toolName").and_then(|v| v.as_str()).unwrap_or(""),
                            "callId": r.get("toolCallId").and_then(|v| v.as_str()).unwrap_or(""),
                            "status": "completed",
                            "output": { "type": "text", "text": text },
                            "providerData": pd,
                        }),
                        ts,
                    )?;
                }
            }
            _ => {}
        }
    }
    close_ext_jsonl_turn(&mut out, &mut prev_id, &mut turn, conv_id, &cwd)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目标项目目录失败：{e}"))?;
    }
    let tmp = target.with_extension("jsonl.nexum-tmp");
    {
        let f = File::create(&tmp).map_err(|e| format!("创建 jsonl 失败：{e}"))?;
        let mut w = BufWriter::new(f);
        for line in &out {
            w.write_all(line.as_bytes())
                .and_then(|_| w.write_all(b"\n"))
                .map_err(|e| format!("写入 jsonl 失败：{e}"))?;
        }
        w.flush().map_err(|e| format!("刷新 jsonl 失败：{e}"))?;
    }
    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("保存 jsonl 失败：{e}")
    })?;
    Ok(message_rows)
}
