//! 平台无关的会话正文解析、清洗与分页。

use std::io::BufRead;

use serde_json::{json, Value};

/// 正文分页默认每页条数（首屏取最新一页）。
pub(crate) const TRANSCRIPT_PAGE_SIZE: usize = 60;
/// 单页最多返回条数（防止一次请求过大）。
pub(crate) const TRANSCRIPT_MAX_PAGE_SIZE: usize = 200;

/// 按「最新优先分页」切分正文：`before` 为截止位置（不含，缺省为末尾），
/// 返回 `(本页消息（时间正序、带 seq）, 消息总数, 是否还有更早消息, 下一页游标)`。
pub(crate) fn paginate_transcript(
    all: Vec<Value>,
    before: Option<usize>,
    limit: Option<usize>,
) -> (Vec<Value>, usize, bool, Option<usize>) {
    let total = all.len();
    let limit = limit
        .unwrap_or(TRANSCRIPT_PAGE_SIZE)
        .clamp(1, TRANSCRIPT_MAX_PAGE_SIZE);
    let end = before.map(|b| b.min(total)).unwrap_or(total);
    let start = end.saturating_sub(limit);
    let page: Vec<Value> = all
        .into_iter()
        .enumerate()
        .skip(start)
        .take(end.saturating_sub(start))
        .map(|(i, mut msg)| {
            if let Some(obj) = msg.as_object_mut() {
                obj.insert("seq".to_string(), json!(i));
            }
            msg
        })
        .collect();
    let has_more = start > 0;
    let next_cursor = has_more.then_some(start);
    (page, total, has_more, next_cursor)
}

/// 用户提问索引：从全量消息里截取所有 `role == "user"` 的提问（seq 为在全文中的顺序号）。
pub(crate) fn question_index(all: &[Value]) -> Vec<Value> {
    all.iter()
        .enumerate()
        .filter_map(|(i, msg)| {
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
            if role != "user" {
                return None;
            }
            let text = msg.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() {
                return None;
            }
            let ts = msg.get("timestamp").and_then(Value::as_i64).filter(|t| *t > 0);
            Some(json!({
                "seq": i,
                "summary": question_summary(text),
                "text": text,
                "timestamp": ts,
            }))
        })
        .collect()
}

/// 生成提问摘要：压缩空白，超长截断到约 60 个字符（按字符而非字节，避免截断多字节）。
pub(crate) fn question_summary(text: &str) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    const MAX: usize = 60;
    if single.chars().count() <= MAX {
        return single;
    }
    let mut out: String = single.chars().take(MAX).collect();
    out.push('…');
    out
}

/// 去掉成对标签块（如 `<system-reminder ...>...</system-reminder>`）及其中的内容。
pub(crate) fn strip_blocks(text: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(open) {
        out.push_str(&rest[..i]);
        let after = &rest[i + open.len()..];
        match after.find(close) {
            Some(j) => rest = &after[j + close.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 清洗用户消息：去掉客户端注入的上下文块，优先取 `<user_query>` 里的真实提问。
pub(crate) fn clean_user_text(raw: &str) -> String {
    let s = strip_blocks(raw, "<system-reminder", "</system-reminder>");
    let s = strip_blocks(&s, "<user-prompt-submit-hook", "</user-prompt-submit-hook>");
    let mut queries: Vec<String> = Vec::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find("<user_query>") {
        let after = &rest[i + "<user_query>".len()..];
        match after.find("</user_query>") {
            Some(j) => {
                let q = after[..j].trim();
                if !q.is_empty() {
                    queries.push(q.to_string());
                }
                rest = &after[j + "</user_query>".len()..];
            }
            None => break,
        }
    }
    if !queries.is_empty() {
        return queries.join("\n\n");
    }
    s.trim().to_string()
}

/// 取出一条消息的文本：兼容 `content` 为字符串或内容块数组。
pub(crate) fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts: Vec<String> = Vec::new();
            for b in items {
                if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                    if !t.trim().is_empty() {
                        parts.push(t.to_string());
                    }
                    continue;
                }
                let ty = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if ty.starts_with("image") {
                    parts.push("[图片]".to_string());
                }
            }
            parts.join("\n\n")
        }
        _ => String::new(),
    }
}

/// 解析 jsonl 正文，返回按时间顺序排列的全部有效消息（不截断条数，也不截断单条内容）。
pub(crate) fn parse_transcript<R: BufRead>(mut reader: R) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if obj.get("type").and_then(|v| v.as_str()) != Some("message") {
            continue;
        }
        let Some(role) = obj.get("role").and_then(|v| v.as_str()) else {
            continue;
        };
        let raw = obj.get("content").map(content_text).unwrap_or_default();
        let text = if role == "user" {
            clean_user_text(&raw)
        } else {
            raw.trim().to_string()
        };
        if text.is_empty() {
            continue;
        }
        let ts = obj
            .get("timestamp")
            .and_then(|v| v.as_i64())
            .filter(|t| *t > 0);
        messages.push(json!({ "role": role, "text": text, "timestamp": ts }));
    }
    messages
}
