//! 通用会话去重（工具平台 / AI Agent 平台共用）。
//!
//! 与 WorkBuddy 的 `dedup::content_plan` 口径一致：按「会话正文消息序列」计算指纹，
//! 相同指纹即同一段对话的多份副本；每组只保留最近活跃的一份，其余通过各平台既有的
//! 软删链路移入回收站（可恢复、执行前各自备份），绝不改动会话正文内容。
//!
//! 各平台存储格式差异全部由既有 `transcript` / `delete` 适配器吸收：本模块只依赖
//! 统一的 `{ messages: [{ role, text }] }` 正文结构与复合会话 id，不给新平台重复写解析器。

use std::collections::HashMap;

use serde_json::{json, Value};

/// 去重候选成员（由各平台列表视图解析注入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupMember {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub activity_at: i64,
    pub created_at: i64,
    pub has_content: bool,
}

impl DedupMember {
    /// 排序用活跃时间：优先最近消息 / 活跃时间，缺失时回退创建时间。
    fn sort_activity(&self) -> i64 {
        if self.activity_at > 0 {
            self.activity_at
        } else {
            self.created_at
        }
    }
}

/// 一组重复会话：`keep` 为保留项，`hide` 为将被移入回收站的副本。
#[derive(Debug, Clone)]
pub struct DedupGroup {
    /// `"content"`（正文指纹一致）或 `"title"`（缺正文时标题 + 目录一致）。
    pub reason: &'static str,
    pub title: String,
    pub cwd: String,
    pub keep: DedupMember,
    pub hide: Vec<DedupMember>,
}

#[derive(Debug, Clone, Default)]
pub struct DedupPlan {
    pub scanned: usize,
    pub with_content: usize,
    pub missing_content: usize,
    pub groups: Vec<DedupGroup>,
}

impl DedupPlan {
    pub fn hidden(&self) -> usize {
        self.groups.iter().map(|g| g.hide.len()).sum()
    }

    pub fn hide_ids(&self) -> Vec<String> {
        self.groups
            .iter()
            .flat_map(|g| g.hide.iter().map(|m| m.id.clone()))
            .collect()
    }
}

fn fnv_update(h1: &mut u64, h2: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h1 ^= b as u64;
        *h1 = h1.wrapping_mul(0x1000_0000_01b3);
        *h2 ^= b as u64;
        *h2 = h2.wrapping_mul(0x1000_0000_01b9);
    }
}

/// 按 `(role, text)` 消息序列计算正文指纹：忽略消息 id、时间戳、会话 id 与元数据，
/// 只关心用户与助手实际对话内容。空文本消息（纯工具调用等）不参与。
pub fn messages_signature(messages: &[(String, String)]) -> Option<String> {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mut effective = 0usize;
    for (role, text) in messages {
        if text.trim().is_empty() {
            continue;
        }
        effective += 1;
        fnv_update(&mut h1, &mut h2, role.trim().as_bytes());
        fnv_update(&mut h1, &mut h2, b"\0");
        fnv_update(&mut h1, &mut h2, text.as_bytes());
        fnv_update(&mut h1, &mut h2, b"\x1e");
    }
    (effective > 0).then(|| format!("{h1:016x}{h2:016x}"))
}

/// 从统一正文分页里按游标取全量消息（最新优先分页，取完后反转成时间正序）。
/// `fetch(before)` 的 `before` 为截止 seq（不含），与 `tool_sessions::transcript` /
/// `agent_sessions::transcript` 一致。
pub fn collect_messages(
    mut fetch: impl FnMut(Option<usize>) -> Result<Value, String>,
) -> Option<Vec<(String, String)>> {
    let mut pages: Vec<Vec<(String, String)>> = Vec::new();
    let mut before: Option<usize> = None;
    let mut total = 0usize;
    // 最多 200 页 × 200 条 = 4 万条消息，防止异常数据导致死循环。
    for _ in 0..200 {
        let page = fetch(before).ok()?;
        if page.get("found").and_then(Value::as_bool) == Some(false) {
            return None;
        }
        let arr = page.get("messages").and_then(Value::as_array)?;
        let mut one: Vec<(String, String)> = Vec::with_capacity(arr.len());
        for msg in arr {
            let role = msg.get("role").and_then(Value::as_str).unwrap_or("").to_string();
            let text = msg.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            one.push((role, text));
        }
        total += one.len();
        pages.push(one);
        if !page.get("hasMore").and_then(Value::as_bool).unwrap_or(false) {
            break;
        }
        let Some(next) = page.get("nextCursor").and_then(Value::as_u64) else {
            break;
        };
        before = Some(next as usize);
    }
    if total == 0 {
        return None;
    }
    pages.reverse();
    Some(pages.into_iter().flatten().collect())
}

fn norm_title(raw: &str) -> String {
    raw.trim().to_lowercase()
}

fn norm_cwd(raw: &str) -> String {
    raw.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn usable_fallback_title(norm: &str) -> bool {
    let t = norm.trim();
    t.chars().count() >= 4 && t != "未命名会话" && t != "untitled"
}

pub fn cwd_label(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if last.is_empty() {
        trimmed.to_string()
    } else {
        last.to_string()
    }
}

/// 纯内存计算重复组：`sigs[i]` 是 `members[i]` 的正文指纹，没有正文则为 `None`。
///
/// - 无正文且无标题的空占位（项目预热等）不参与去重；
/// - 有正文的按正文指纹分桶；缺正文的只在「标题与目录都一致且标题可用」时保守归组，
///   绝不会把缺正文的会话误并入有正文的组；
/// - 每组保留最近活跃的一份，平手按 id 字典序稳定。
pub fn plan_with(members: Vec<DedupMember>, sigs: Vec<Option<String>>) -> DedupPlan {
    let mut kept: Vec<DedupMember> = Vec::with_capacity(members.len());
    let mut kept_sigs: Vec<Option<String>> = Vec::with_capacity(sigs.len());
    for (m, sig) in members.into_iter().zip(sigs.into_iter()) {
        if sig.is_none() && m.title.trim().is_empty() {
            continue;
        }
        let mut m = m;
        m.has_content = sig.is_some();
        kept.push(m);
        kept_sigs.push(sig);
    }
    let scanned = kept.len();
    let mut plan = DedupPlan {
        scanned,
        with_content: kept_sigs.iter().filter(|s| s.is_some()).count(),
        ..Default::default()
    };
    plan.missing_content = scanned - plan.with_content;
    if scanned < 2 {
        return plan;
    }

    let mut buckets: HashMap<String, Vec<usize>> = HashMap::new();
    let mut fallback: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, sig) in kept_sigs.iter().enumerate() {
        if let Some(sig) = sig {
            buckets.entry(sig.clone()).or_default().push(i);
        } else {
            let title = norm_title(&kept[i].title);
            if usable_fallback_title(&title) {
                fallback
                    .entry((title, norm_cwd(&kept[i].cwd)))
                    .or_default()
                    .push(i);
            }
        }
    }
    let mut all_buckets: Vec<(Vec<usize>, &'static str)> = buckets
        .into_values()
        .map(|v| (v, "content"))
        .collect();
    for v in fallback.into_values() {
        if v.len() >= 2 {
            all_buckets.push((v, "title"));
        }
    }

    for (idxs, reason) in all_buckets {
        if idxs.len() < 2 {
            continue;
        }
        let mut sorted = idxs;
        sorted.sort_by(|&a, &b| {
            kept[b]
                .sort_activity()
                .cmp(&kept[a].sort_activity())
                .then_with(|| kept[a].id.cmp(&kept[b].id))
        });
        let keep = kept[sorted[0]].clone();
        let hide = sorted[1..].iter().map(|&i| kept[i].clone()).collect::<Vec<_>>();
        plan.groups.push(DedupGroup {
            reason,
            title: if keep.title.trim().is_empty() {
                "未命名会话".to_string()
            } else {
                keep.title.trim().to_string()
            },
            cwd: keep.cwd.clone(),
            keep,
            hide,
        });
    }
    plan.groups.sort_by(|a, b| {
        b.keep
            .sort_activity()
            .cmp(&a.keep.sort_activity())
            .then_with(|| a.keep.id.cmp(&b.keep.id))
    });
    plan
}

fn member_json(m: &DedupMember) -> Value {
    json!({
        "id": m.id,
        "title": m.title,
        "updatedAt": m.created_at,
        "lastActivityAt": if m.activity_at > 0 { Some(m.activity_at) } else { None },
        "createdAt": m.created_at,
        "hasContent": m.has_content,
    })
}

/// 序列化为前端 `SessionDedupPreview`（与 WorkBuddy `DedupPreview` 主体同构）。
pub fn payload(plan: &DedupPlan) -> Value {
    let items: Vec<Value> = plan
        .groups
        .iter()
        .map(|g| {
            json!({
                "reason": g.reason,
                "title": g.title,
                "cwdLabel": cwd_label(&g.cwd),
                "count": g.hide.len() + 1,
                "keep": member_json(&g.keep),
                "hide": g.hide.iter().map(member_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "scanned": plan.scanned,
        "withContent": plan.with_content,
        "missingContent": plan.missing_content,
        "groups": plan.groups.len(),
        "duplicates": plan.hidden(),
        "items": items,
    })
}

fn json_i64(v: Option<&Value>) -> i64 {
    v.and_then(Value::as_i64)
        .or_else(|| v.and_then(Value::as_u64).map(|n| n as i64))
        .unwrap_or(0)
}

fn tool_members(list: &Value, uid: Option<&str>) -> Vec<DedupMember> {
    let Some(arr) = list.get("sessions").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter(|s| json_i64(s.get("deletedAt")) == 0)
        .filter(|s| {
            uid.filter(|u| !u.is_empty())
                .map(|u| s.get("uid").and_then(Value::as_str) == Some(u))
                .unwrap_or(true)
        })
        .filter_map(|s| {
            Some(DedupMember {
                id: s.get("id")?.as_str()?.to_string(),
                title: s
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| s.get("rawTitle").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string(),
                cwd: s.get("workspace").and_then(Value::as_str).unwrap_or("").to_string(),
                activity_at: json_i64(s.get("lastMessageAt")),
                created_at: json_i64(s.get("createdAt")),
                has_content: false,
            })
        })
        .collect()
}

fn agent_members(list: &Value) -> Vec<DedupMember> {
    let Some(arr) = list.get("sessions").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter(|s| json_i64(s.get("deletedAt")) == 0)
        .filter_map(|s| {
            Some(DedupMember {
                id: s.get("id")?.as_str()?.to_string(),
                title: s
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| s.get("rawTitle").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string(),
                cwd: s.get("projectDir").and_then(Value::as_str).unwrap_or("").to_string(),
                activity_at: json_i64(s.get("lastActiveAt")),
                created_at: json_i64(s.get("createdAt")),
                has_content: false,
            })
        })
        .collect()
}

fn build_plan(
    members: Vec<DedupMember>,
    transcript: impl Fn(&str, Option<usize>) -> Result<Value, String>,
) -> DedupPlan {
    let sigs = members
        .iter()
        .map(|m| {
            let messages = collect_messages(|before| transcript(&m.id, before))?;
            messages_signature(&messages)
        })
        .collect();
    plan_with(members, sigs)
}

fn run_plan(
    plan: &DedupPlan,
    mut delete: impl FnMut(&[String]) -> Result<Value, String>,
) -> Result<Value, String> {
    let ids = plan.hide_ids();
    if ids.is_empty() {
        return Ok(json!({
            "ok": true,
            "scanned": plan.scanned,
            "groups": 0,
            "hidden": 0,
            "failed": [],
            "backup": Value::Null,
        }));
    }
    let mut hidden = 0usize;
    let mut failed: Vec<String> = Vec::new();
    let mut backup: Option<String> = None;
    for chunk in ids.chunks(100) {
        let r = delete(chunk)?;
        hidden += r.get("changed").and_then(Value::as_u64).unwrap_or(0) as usize;
        for field in ["failed", "warnings"] {
            if let Some(arr) = r.get(field).and_then(Value::as_array) {
                failed.extend(arr.iter().filter_map(|v| v.as_str().map(str::to_string)));
            }
        }
        if backup.is_none() {
            backup = r.get("backup").and_then(Value::as_str).map(str::to_string);
        }
    }
    Ok(json!({
        "ok": failed.is_empty(),
        "scanned": plan.scanned,
        "groups": plan.groups.len(),
        "hidden": hidden,
        "failed": failed,
        "backup": backup,
    }))
}

// ---------------------------------------------------------------------------
// 公开入口：工具平台 / Agent 平台
// ---------------------------------------------------------------------------

pub fn tool_preview(source: &str, uid: Option<&str>) -> Result<Value, String> {
    let list = crate::tool_sessions::list(source)?;
    let members = tool_members(&list, uid);
    let src = source.to_string();
    let plan = build_plan(members, |id, before| {
        crate::tool_sessions::transcript(&src, id, before, None)
    });
    Ok(payload(&plan))
}

pub fn tool_run(source: &str, uid: Option<&str>) -> Result<Value, String> {
    let list = crate::tool_sessions::list(source)?;
    let members = tool_members(&list, uid);
    let src = source.to_string();
    let plan = build_plan(members, |id, before| {
        crate::tool_sessions::transcript(&src, id, before, None)
    });
    run_plan(&plan, |ids| crate::tool_sessions::delete(&src, ids, false))
}

pub fn agent_preview(tool: Option<&str>) -> Result<Value, String> {
    let list = crate::agent_sessions::list_for(tool)?;
    let members = agent_members(&list);
    let plan = build_plan(members, |id, before| {
        // agent 会话 id 为 `tool|sid`，自带的 tool 前缀比外部筛选更准确
        // （`agent_preview(None)` 跨工具预览时也能正确路由到各自解析器）。
        let (tool_name, sid) = id.split_once('|').unwrap_or(("", id));
        crate::agent_sessions::transcript(tool_name, sid, before, None)
    });
    Ok(payload(&plan))
}

pub fn agent_run(tool: Option<&str>) -> Result<Value, String> {
    let list = crate::agent_sessions::list_for(tool)?;
    let members = agent_members(&list);
    let plan = build_plan(members, |id, before| {
        // agent 会话 id 为 `tool|sid`，自带的 tool 前缀比外部筛选更准确
        // （`agent_preview(None)` 跨工具预览时也能正确路由到各自解析器）。
        let (tool_name, sid) = id.split_once('|').unwrap_or(("", id));
        crate::agent_sessions::transcript(tool_name, sid, before, None)
    });
    run_plan(&plan, |ids| crate::agent_sessions::delete(ids, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, title: &str, cwd: &str, activity: i64) -> DedupMember {
        DedupMember {
            id: id.to_string(),
            title: title.to_string(),
            cwd: cwd.to_string(),
            activity_at: activity,
            created_at: activity.saturating_sub(1000),
            has_content: false,
        }
    }

    fn msg(role: &str, text: &str) -> (String, String) {
        (role.to_string(), text.to_string())
    }

    #[test]
    fn signature_depends_only_on_role_and_text_sequence() {
        let a = messages_signature(&[msg("user", "你好"), msg("assistant", "世界")]);
        let b = messages_signature(&[msg("user", "你好"), msg("assistant", "世界")]);
        let c = messages_signature(&[msg("assistant", "世界"), msg("user", "你好")]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        // 纯工具调用 / 空正文不算有内容。
        assert_eq!(messages_signature(&[msg("assistant", ""), msg("tool", "   ")]), None);
        // 忽略空文本消息后正文一致。
        let d = messages_signature(&[msg("user", "你好"), msg("tool", ""), msg("assistant", "世界")]);
        assert_eq!(a, d);
    }

    #[test]
    fn plan_groups_identical_content_and_keeps_latest() {
        let members = vec![
            m("a|1", "旧标题", "/w/p", 100),
            m("a|2", "新标题", "/w/p", 300),
            m("a|3", "不同对话", "/w/p", 400),
        ];
        let sig = messages_signature(&[msg("user", "帮我看一下")]);
        let other = messages_signature(&[msg("user", "另一个问题")]);
        let plan = plan_with(members, vec![sig.clone(), sig, other]);
        assert_eq!(plan.scanned, 3);
        assert_eq!(plan.with_content, 3);
        assert_eq!(plan.groups.len(), 1);
        assert_eq!(plan.groups[0].reason, "content");
        assert_eq!(plan.groups[0].keep.id, "a|2");
        assert_eq!(plan.hide_ids(), vec!["a|1"]);
        assert_eq!(payload(&plan)["duplicates"], 1);
    }

    #[test]
    fn plan_falls_back_to_title_and_cwd_only_when_content_missing() {
        let members = vec![
            m("a|1", "同样的标题", "E:/Project/X", 100),
            m("a|2", "同样的标题", "e:\\project\\x\\", 200),
            m("a|3", "同样的标题", "/w/other", 300),
            m("a|4", "", "/w/empty", 400),
        ];
        let plan = plan_with(members, vec![None, None, None, None]);
        assert_eq!(plan.with_content, 0);
        assert_eq!(plan.missing_content, 3, "空占位在扫描前已排除");
        assert_eq!(plan.groups.len(), 1);
        assert_eq!(plan.groups[0].reason, "title");
        assert_eq!(plan.groups[0].keep.id, "a|2");
        assert_eq!(plan.hide_ids(), vec!["a|1"]);
        assert_eq!(plan.scanned, 3, "无正文且无标题的空占位不参与去重");
    }

    #[test]
    fn plan_never_merges_missing_content_with_content() {
        let members = vec![m("a|1", "同名会话", "/w/p", 100), m("a|2", "同名会话", "/w/p", 200)];
        let sig = messages_signature(&[msg("user", "第一段对话")]);
        let plan = plan_with(members, vec![sig, None]);
        assert_eq!(plan.groups.len(), 0);
    }

    #[test]
    fn collect_messages_follows_pages_in_order() {
        let pages = vec![
            json!({ "found": true, "hasMore": true, "nextCursor": 2, "messages": [
                { "role": "user", "text": "第三句" }, { "role": "assistant", "text": "回答三" }
            ]}),
            json!({ "found": true, "hasMore": false, "nextCursor": null, "messages": [
                { "role": "user", "text": "第一句" }, { "role": "assistant", "text": "回答一" },
                { "role": "user", "text": "第二句" }
            ]}),
        ];
        let mut i = 0;
        let all = collect_messages(|_| {
            let p = pages[i].clone();
            i += 1;
            Ok(p)
        })
        .unwrap();
        assert_eq!(all[0], msg("user", "第一句"));
        assert_eq!(all.last().unwrap(), &msg("assistant", "回答三"));
        assert!(messages_signature(&all).is_some());
        assert_eq!(collect_messages(|_| Ok(json!({ "found": false, "messages": [] }))), None);
    }

    #[test]
    fn members_ignore_deleted_and_respect_uid_filter() {
        let list = json!({
            "sessions": [
                { "id": "vscode-ext|u1|ns|ws|s1", "uid": "u1", "title": "会话一", "rawTitle": "默认一",
                  "workspace": "E:/Project/X", "lastMessageAt": 200, "createdAt": 100, "deletedAt": null },
                { "id": "vscode-ext|u2|ns|ws|s2", "uid": "u2", "title": "", "rawTitle": "默认二",
                  "workspace": "e:\\project\\x\\", "lastMessageAt": 300, "createdAt": 150, "deletedAt": null },
                { "id": "vscode-ext|u1|ns|ws|s3", "uid": "u1", "title": "已删除",
                  "workspace": "E:/Project/X", "lastMessageAt": 400, "createdAt": 160, "deletedAt": 999 }
            ]
        });
        let all = tool_members(&list, None);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].title, "会话一");
        assert_eq!(all[1].title, "默认二");
        assert_eq!(all[1].cwd, "e:\\project\\x\\");
        let only_u1 = tool_members(&list, Some("u1"));
        assert_eq!(only_u1.len(), 1);
        assert_eq!(only_u1[0].id, "vscode-ext|u1|ns|ws|s1");

        let agents = agent_members(&json!({
            "sessions": [
                { "id": "claude-code|abc", "title": "标题", "projectDir": "/w/p",
                  "lastActiveAt": 500, "createdAt": 100, "deletedAt": null },
                { "id": "claude-code|old", "title": "回收站", "projectDir": "/w/p",
                  "lastActiveAt": 600, "createdAt": 100, "deletedAt": 123 }
            ]
        }));
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].id, "claude-code|abc");
        assert_eq!(agents[0].activity_at, 500);
    }

    #[test]
    fn run_plan_collects_hidden_failed_and_backup() {
        let members = vec![m("a|1", "重复", "/w/p", 100), m("a|2", "重复", "/w/p", 200)];
        let sig = messages_signature(&[msg("user", "同一段对话")]);
        let plan = plan_with(members, vec![sig.clone(), sig]);
        let mut calls: Vec<Vec<String>> = Vec::new();
        let out = run_plan(&plan, |ids| {
            calls.push(ids.to_vec());
            Ok(json!({ "changed": 1, "failed": ["a|1：被占用"], "backup": "bak.json" }))
        })
        .unwrap();
        assert_eq!(calls, vec![vec!["a|1".to_string()]]);
        assert_eq!(out["hidden"], 1);
        assert_eq!(out["groups"], 1);
        assert_eq!(out["failed"][0], "a|1：被占用");
        assert_eq!(out["backup"], "bak.json");

        let empty = plan_with(Vec::new(), Vec::new());
        let out = run_plan(&empty, |_| panic!("空计划不应调用删除")).unwrap();
        assert_eq!(out["hidden"], 0);
        assert_eq!(out["groups"], 0);
    }
}
