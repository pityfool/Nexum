//! WorkBuddy 自定义模型（上游中转站接入）管理。
//!
//! 数据文件：`~/.workbuddy/models.json`（国内版）/ `~/.workbuddy-ai/models.json`（国际版），
//! 与 WorkBuddy 客户端「设置 → 模型 → 自定义模型」读写同一份文件。每条记录描述一个模型端点：
//! `id / name / vendor / url / apiKey / useCustomProtocol / api / supportsToolCall / supportsImages /
//! supportsReasoning / onlyReasoning / reasoning / maxInputTokens / maxOutputTokens / temperature`。
//!
//! 约定：
//! - 读-改-写保持原文件形态（顶层数组，或 `{ models: [...] }` 包装）与每条记录里未识别的字段
//!   （本地模型 `local: true` 的 `modelPath` / `mmProjPath` 等原样保留），绝不整文件重写丢字段；
//! - 写前按 `settings::backup_enabled()` 决定是否备份到 `~/.nexum/backups/workbuddy-models/<variant>/<时间>/`；
//! - 列表只返回脱敏后的 API Key（`hasApiKey` + `apiKeyMasked`），明文只在写回与上游请求时使用；
//! - 接口地址与 WorkBuddy 客户端同口径：未开启 `useCustomProtocol` 时自动补全 `/chat/completions`。

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::platforms::workbuddy::accounts;
use crate::fsutil;
use crate::infrastructure::net;
use crate::platforms::workbuddy::paths::Variant;
use crate::application::settings;

/// WorkBuddy 的 OpenAI Responses API 协议标识（来自客户端 `api` 字段取值）。
const API_RESPONSES: &str = "openai-responses";

pub fn models_file(variant: Variant) -> PathBuf {
    variant.data_root().join("models.json")
}

fn backup_root(variant: Variant) -> PathBuf {
    accounts::store_dir()
        .join("backups")
        .join("workbuddy-models")
        .join(variant.as_str())
}

/// 模型配置的目标产品：WorkBuddy 国内 / 国际版，或 VS Code CodeBuddy 插件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelTarget {
    Workbuddy(Variant),
    VscodeCodeBuddy,
}

impl ModelTarget {
    /// 同时接受旧命令的档位值（`cn` / `ai`）与统一命令的目标值。
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "cn" | "workbuddy-cn" => Ok(Self::Workbuddy(Variant::Cn)),
            "ai" | "workbuddy-ai" => Ok(Self::Workbuddy(Variant::Ai)),
            "vscode-codebuddy" => Ok(Self::VscodeCodeBuddy),
            _ => Err("不支持的模型配置目标".into()),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Workbuddy(Variant::Cn) => "cn",
            Self::Workbuddy(Variant::Ai) => "ai",
            Self::VscodeCodeBuddy => "vscode-codebuddy",
        }
    }

    pub fn path(self) -> PathBuf {
        match self {
            Self::Workbuddy(variant) => models_file(variant),
            Self::VscodeCodeBuddy => vscode_models_file(),
        }
    }

    pub fn backup_root(self) -> PathBuf {
        match self {
            Self::Workbuddy(variant) => backup_root(variant),
            Self::VscodeCodeBuddy => accounts::store_dir()
                .join("backups")
                .join("vscode-codebuddy-models"),
        }
    }
}

/// 与插件 `customModelsUserConfigPath` 同口径：
/// `WORKBUDDY_CONFIG_DIR` 优先于 `CODEBUDDY_CONFIG_DIR`，均未设置时使用 `~/.codebuddy`。
fn resolve_vscode_models_file(
    home: &Path,
    workbuddy_dir: Option<&str>,
    codebuddy_dir: Option<&str>,
) -> PathBuf {
    if let Some(dir) = workbuddy_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(dir).join("models.json");
    }
    if let Some(dir) = codebuddy_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(dir).join("models.json");
    }
    home.join(".codebuddy").join("models.json")
}

fn vscode_models_file() -> PathBuf {
    let workbuddy_dir = std::env::var("WORKBUDDY_CONFIG_DIR").ok();
    let codebuddy_dir = std::env::var("CODEBUDDY_CONFIG_DIR").ok();
    resolve_vscode_models_file(
        &crate::platforms::workbuddy::paths::home_dir(),
        workbuddy_dir.as_deref(),
        codebuddy_dir.as_deref(),
    )
}

// ---------------------------------------------------------------------------
// models.json 文档读写（保留形态与未知字段）
// ---------------------------------------------------------------------------

struct Doc {
    root: Value,
    wrapped: bool,
}

impl Doc {
    fn read(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                if text.trim().is_empty() {
                    return Ok(Doc {
                        root: json!([]),
                        wrapped: false,
                    });
                }
                let root: Value =
                    serde_json::from_str(&text).map_err(|e| format!("models.json 解析失败：{e}"))?;
                match &root {
                    Value::Array(_) => Ok(Doc {
                        root,
                        wrapped: false,
                    }),
                    Value::Object(map) if map.get("models").is_some_and(Value::is_array) => Ok(Doc {
                        root,
                        wrapped: true,
                    }),
                    _ => Err("models.json 结构无法识别（应为模型数组或含 models 数组的对象）".into()),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Doc {
                root: json!([]),
                wrapped: false,
            }),
            Err(e) => Err(format!("读取 models.json 失败：{e}")),
        }
    }

    fn entries(&self) -> &Vec<Value> {
        if self.wrapped {
            self.root["models"].as_array().expect("checked in read")
        } else {
            self.root.as_array().expect("checked in read")
        }
    }

    fn entries_mut(&mut self) -> &mut Vec<Value> {
        if self.wrapped {
            self.root["models"].as_array_mut().expect("checked in read")
        } else {
            self.root.as_array_mut().expect("checked in read")
        }
    }

    fn write(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
        }
        let mut text = serde_json::to_string_pretty(&self.root).map_err(|e| e.to_string())?;
        text.push('\n');
        fsutil::durable_write_str(path, &text).map_err(|e| format!("写入 models.json 失败：{e}"))
    }
}

fn entry_id(v: &Value) -> Option<&str> {
    v.get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// 地址 / 脱敏等纯函数
// ---------------------------------------------------------------------------

/// 与 WorkBuddy `normalizeChatCompletionsUrl` 同口径：去掉尾部 `/chat/completions` 再补一个，
/// 保留 `?query` / `#hash`。
pub fn normalize_chat_url(raw: &str) -> String {
    let trimmed = raw.trim();
    let (base_raw, suffix) = match trimmed.find(['?', '#']) {
        Some(i) => (&trimmed[..i], &trimmed[i..]),
        None => (trimmed, ""),
    };
    let mut base = base_raw.trim_end_matches('/').to_string();
    while let Some(stripped) = base.strip_suffix("/chat/completions") {
        base = stripped.trim_end_matches('/').to_string();
    }
    format!("{base}/chat/completions{suffix}")
}

/// 实际请求地址：开启 `useCustomProtocol` 时原样使用，否则按 WorkBuddy 规则归一。
pub fn resolve_chat_url(url: &str, use_custom_protocol: bool) -> String {
    if use_custom_protocol {
        url.trim().to_string()
    } else {
        normalize_chat_url(url)
    }
}

fn validate_url(raw: &str) -> Result<(), String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("接口地址不能为空".into());
    }
    if t.chars().any(|c| c.is_whitespace()) {
        return Err("接口地址不能包含空白字符".into());
    }
    let Some(rest) = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
    else {
        return Err("接口地址仅支持 HTTP 或 HTTPS".into());
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return Err("接口地址缺少主机名".into());
    }
    Ok(())
}

/// 从模型接口地址（base URL 或完整 chat / responses 地址）推导上游模型列表地址 `…/models`。
pub fn models_url_for(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    validate_url(trimmed)?;
    let base_raw = match trimmed.find(['?', '#']) {
        Some(i) => &trimmed[..i],
        None => trimmed,
    };
    let mut base = base_raw.trim_end_matches('/').to_string();
    loop {
        if let Some(s) = base.strip_suffix("/chat/completions") {
            base = s.trim_end_matches('/').to_string();
            continue;
        }
        if let Some(s) = base.strip_suffix("/responses") {
            base = s.trim_end_matches('/').to_string();
            continue;
        }
        break;
    }
    if base.ends_with("/models") {
        Ok(base)
    } else {
        Ok(format!("{base}/models"))
    }
}

fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.trim().chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 7 {
        return "•".repeat(chars.len());
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

fn truncate_text(s: &str, max: usize) -> String {
    let total = s.chars().count();
    let head: String = s.chars().take(max).collect();
    if total > max {
        format!("{head}…")
    } else {
        head
    }
}

// ---------------------------------------------------------------------------
// 列表 / 变更
// ---------------------------------------------------------------------------

fn payload_model(v: &Value) -> Option<Value> {
    let id = entry_id(v)?;
    let url = v.get("url").and_then(Value::as_str).unwrap_or("");
    let use_custom = v
        .get("useCustomProtocol")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let key = v.get("apiKey").and_then(Value::as_str).unwrap_or("").trim();
    let api = v.get("api").and_then(Value::as_str).unwrap_or("");
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(id);
    Some(json!({
        "id": id,
        "name": name,
        "vendor": v.get("vendor").and_then(Value::as_str).unwrap_or("Custom"),
        "url": url,
        "resolvedUrl": if url.is_empty() { String::new() } else { resolve_chat_url(url, use_custom) },
        "api": api,
        "useCustomProtocol": use_custom,
        "hasApiKey": !key.is_empty(),
        "apiKeyMasked": mask_key(key),
        "supportsToolCall": v.get("supportsToolCall").and_then(Value::as_bool).unwrap_or(false),
        "supportsImages": v.get("supportsImages").and_then(Value::as_bool).unwrap_or(false),
        "supportsReasoning": v.get("supportsReasoning").and_then(Value::as_bool).unwrap_or(false),
        "onlyReasoning": v.get("onlyReasoning").and_then(Value::as_bool).unwrap_or(false),
        "maxInputTokens": v.get("maxInputTokens").cloned().unwrap_or(Value::Null),
        "maxOutputTokens": v.get("maxOutputTokens").cloned().unwrap_or(Value::Null),
        "temperature": v.get("temperature").cloned().unwrap_or(Value::Null),
        "reasoning": v.get("reasoning").cloned().unwrap_or(Value::Null),
        "local": v.get("local").and_then(Value::as_bool).unwrap_or(false),
    }))
}

fn payload_for(target: ModelTarget, path: &Path, doc: &Doc) -> Value {
    let models: Vec<Value> = doc.entries().iter().filter_map(payload_model).collect();
    let local_count = models
        .iter()
        .filter(|m| m.get("local").and_then(Value::as_bool) == Some(true))
        .count();
    json!({
        "variant": target.key(),
        "file": path.display().to_string(),
        "exists": path.is_file(),
        "count": models.len(),
        "customCount": models.len() - local_count,
        "localCount": local_count,
        "shape": if doc.wrapped { "wrapped" } else { "array" },
        "models": models,
    })
}

/// 列出某个目标的自定义模型（API Key 脱敏）。
pub fn list(target_str: &str) -> Result<Value, String> {
    let target = ModelTarget::parse(target_str)?;
    let path = target.path();
    let doc = Doc::read(&path)?;
    Ok(payload_for(target, &path, &doc))
}

pub(crate) fn backup_file(path: &Path, backup_root: &Path) -> Result<Option<PathBuf>, String> {
    if !path.is_file() || !settings::backup_enabled() {
        return Ok(None);
    }
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut dir = backup_root.join(&ts);
    let mut n = 1;
    while dir.exists() {
        dir = backup_root.join(format!("{ts}-{n}"));
        n += 1;
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    std::fs::copy(path, dir.join("models.json")).map_err(|e| format!("备份 models.json 失败：{e}"))?;
    Ok(Some(dir))
}

/// 校验并归一前端提交的模型配置；`existing` 用于保留未知字段与未提交的 API Key。
fn sanitize_patch(
    patch: &Value,
    existing: Option<&Map<String, Value>>,
) -> Result<Map<String, Value>, String> {
    let obj = patch
        .as_object()
        .ok_or_else(|| "模型配置格式错误".to_string())?;
    let mut out: Map<String, Value> = existing.cloned().unwrap_or_default();

    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if id.is_empty() {
        return Err("模型 ID 不能为空".into());
    }
    if id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("模型 ID 不能包含空白或换行".into());
    }

    if let Some(name) = obj.get("name").and_then(Value::as_str) {
        let n = name.trim();
        if n.is_empty() {
            out.remove("name");
        } else {
            out.insert("name".into(), json!(n));
        }
    }

    if let Some(vendor) = obj.get("vendor").and_then(Value::as_str) {
        let v = vendor.trim();
        out.insert(
            "vendor".into(),
            json!(if v.is_empty() { "Custom" } else { v }),
        );
    } else if !out.contains_key("vendor") {
        out.insert("vendor".into(), json!("Custom"));
    }

    let url = obj
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    validate_url(url)?;
    out.insert("url".into(), json!(url));

    // API Key：键存在 → 写入或清空（空串 / null）；键不存在 → 保留原值
    if let Some(v) = obj.get("apiKey") {
        let key = match v {
            Value::Null => "",
            Value::String(s) => s.trim(),
            _ => return Err("API Key 应为字符串".into()),
        };
        if key.is_empty() {
            out.remove("apiKey");
        } else {
            out.insert("apiKey".into(), json!(key));
        }
    }

    if let Some(v) = obj.get("api") {
        let api = match v {
            Value::Null => "",
            Value::String(s) => s.trim(),
            _ => return Err("API 协议字段应为字符串".into()),
        };
        match api {
            "" => {
                out.remove("api");
            }
            API_RESPONSES => {
                out.insert("api".into(), json!(API_RESPONSES));
            }
            other => {
                return Err(format!(
                    "不支持的 API 协议：{other}（可选 Chat Completions 或 {API_RESPONSES}）"
                ))
            }
        }
    }

    for key in [
        "supportsToolCall",
        "supportsImages",
        "supportsReasoning",
        "useCustomProtocol",
    ] {
        let current = out.get(key).and_then(Value::as_bool).unwrap_or(false);
        let next = match obj.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Null) | None => current,
            Some(_) => return Err(format!("字段 {key} 应为布尔值")),
        };
        out.insert(key.into(), json!(next));
    }

    let reasoning_on = out
        .get("supportsReasoning")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let only = obj
        .get("onlyReasoning")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if reasoning_on && only {
        out.insert("onlyReasoning".into(), json!(true));
    } else {
        out.remove("onlyReasoning");
    }

    if reasoning_on {
        if let Some(v) = obj.get("reasoning") {
            if v.is_object() {
                let src = v.as_object().expect("checked is_object");
                let mut r = Map::new();
                if let Some(effort) = src
                    .get("defaultEffort")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    r.insert("defaultEffort".into(), json!(effort));
                }
                if let Some(arr) = src.get("supportedEfforts").and_then(Value::as_array) {
                    let effs: Vec<Value> = arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| json!(s))
                        .collect();
                    if !effs.is_empty() {
                        r.insert("supportedEfforts".into(), Value::Array(effs));
                    }
                }
                if src.get("canDisableThinking").and_then(Value::as_bool) == Some(false) {
                    r.insert("canDisableThinking".into(), json!(false));
                }
                // 保留未识别的 reasoning 子字段
                for (k, val) in src {
                    if !matches!(
                        k.as_str(),
                        "defaultEffort" | "supportedEfforts" | "canDisableThinking"
                    ) {
                        r.entry(k.clone()).or_insert_with(|| val.clone());
                    }
                }
                if r.is_empty() {
                    out.remove("reasoning");
                } else {
                    out.insert("reasoning".into(), Value::Object(r));
                }
            } else if v.is_null() {
                out.remove("reasoning");
            } else {
                return Err("推理配置应为对象".into());
            }
        }
    } else {
        out.remove("onlyReasoning");
        out.remove("reasoning");
    }

    for key in ["maxInputTokens", "maxOutputTokens"] {
        if let Some(v) = obj.get(key) {
            match v {
                Value::Null => {
                    out.remove(key);
                }
                Value::Number(num) => {
                    let Some(n) = num.as_u64().filter(|n| *n > 0) else {
                        return Err(format!("{key} 应为正整数"));
                    };
                    out.insert(key.into(), json!(n));
                }
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        out.remove(key);
                    } else {
                        let n: u64 = t.parse().map_err(|_| format!("{key} 应为正整数"))?;
                        if n == 0 {
                            return Err(format!("{key} 应为正整数"));
                        }
                        out.insert(key.into(), json!(n));
                    }
                }
                _ => return Err(format!("{key} 应为正整数")),
            }
        }
    }

    if let Some(v) = obj.get("temperature") {
        let parsed: Option<f64> = match v {
            Value::Null => None,
            Value::Number(num) => Some(num.as_f64().unwrap_or(f64::NAN)),
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.parse::<f64>().unwrap_or(f64::NAN))
                }
            }
            _ => return Err("temperature 应为数字".into()),
        };
        match parsed {
            None => {
                out.remove("temperature");
            }
            Some(f) => {
                if !f.is_finite() || !(0.0..=2.0).contains(&f) {
                    return Err("temperature 应在 0 到 2 之间".into());
                }
                out.insert("temperature".into(), json!(f));
            }
        }
    }

    out.insert("id".into(), json!(id));
    // 名称缺省回退为模型 ID（与 WorkBuddy 写入习惯一致）
    let has_name = out
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !has_name {
        out.insert("name".into(), json!(id));
    }
    Ok(out)
}

/// 写入 / 更新一条模型记录（`previous_id` 存在表示编辑并允许改 id）。
fn save_inner(
    path: &Path,
    backup_root: &Path,
    patch: &Value,
    previous_id: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let mut doc = Doc::read(path)?;
    let new_id = patch
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if new_id.is_empty() {
        return Err("模型 ID 不能为空".into());
    }
    let target_id = previous_id.map(str::trim).filter(|s| !s.is_empty());

    let (idx, existing) = {
        let entries = doc.entries();
        if let Some(pid) = target_id {
            let i = entries
                .iter()
                .position(|e| entry_id(e) == Some(pid))
                .ok_or_else(|| format!("未找到要修改的模型「{pid}」"))?;
            if new_id != pid
                && entries
                    .iter()
                    .enumerate()
                    .any(|(j, e)| j != i && entry_id(e) == Some(new_id))
            {
                return Err(format!("模型 ID「{new_id}」已存在"));
            }
            (i, entries[i].as_object())
        } else {
            match entries
                .iter()
                .position(|e| entry_id(e) == Some(new_id))
            {
                Some(i) => (i, entries[i].as_object()),
                None => (usize::MAX, None),
            }
        }
    };

    let mut merged = sanitize_patch(patch, existing)?;
    merged.insert("id".into(), json!(new_id));
    let backup = backup_file(path, backup_root)?;
    if idx == usize::MAX {
        doc.entries_mut().push(Value::Object(merged));
    } else {
        doc.entries_mut()[idx] = Value::Object(merged);
    }
    doc.write(path)?;
    Ok(backup)
}

fn delete_inner(path: &Path, backup_root: &Path, id: &str) -> Result<Option<PathBuf>, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("模型 ID 不能为空".into());
    }
    let mut doc = Doc::read(path)?;
    let idx = doc
        .entries()
        .iter()
        .position(|e| entry_id(e) == Some(id))
        .ok_or_else(|| format!("未找到模型「{id}」"))?;
    let backup = backup_file(path, backup_root)?;
    doc.entries_mut().remove(idx);
    doc.write(path)?;
    Ok(backup)
}

/// 批量删除：校验全部目标存在后，只备份 / 写入一次，避免逐条删除留下半成品。
fn batch_delete_inner(
    path: &Path,
    backup_root: &Path,
    ids: &[String],
) -> Result<(usize, Option<PathBuf>), String> {
    let mut doc = Doc::read(path)?;
    let ids: std::collections::HashSet<&str> = ids
        .iter()
        .map(|id| id.trim())
        .filter(|id| !id.is_empty())
        .collect();
    if ids.is_empty() {
        return Err("请先选择要删除的模型".into());
    }
    let existing: std::collections::HashSet<&str> = doc
        .entries()
        .iter()
        .filter_map(entry_id)
        .collect();
    if ids.iter().any(|id| !existing.contains(id)) {
        return Err("部分模型已不存在，请刷新后重试".into());
    }
    let deleted = ids.len();
    let backup = backup_file(path, backup_root)?;
    doc.entries_mut().retain(|entry| {
        entry_id(entry).is_some_and(|id| !ids.contains(id))
    });
    doc.write(path)?;
    Ok((deleted, backup))
}

fn find_api_key(doc: &Doc, model_id: &str) -> Option<String> {
    doc.entries()
        .iter()
        .find(|e| entry_id(e) == Some(model_id.trim()))
        .and_then(|e| e.get("apiKey"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn batch_add_inner(
    path: &Path,
    backup_root: &Path,
    entries: &[Value],
    template: &Value,
    api_key_from: Option<&str>,
) -> Result<(usize, usize, Option<PathBuf>), String> {
    let mut doc = Doc::read(path)?;
    let tpl = template
        .as_object()
        .ok_or_else(|| "批量添加的公共配置格式错误".to_string())?;

    let mut patch_base = tpl.clone();
    patch_base.remove("id");
    patch_base.remove("name");
    // 复用已有模型的 API Key（模板里显式给出 apiKey 时以模板为准）
    let has_explicit_key = patch_base
        .get("apiKey")
        .and_then(Value::as_str)
        .is_some_and(|k| !k.trim().is_empty());
    if !has_explicit_key {
        if let Some(from) = api_key_from.map(str::trim).filter(|s| !s.is_empty()) {
            let key = find_api_key(&doc, from)
                .ok_or_else(|| format!("模型「{from}」没有保存 API Key，无法复用"))?;
            patch_base.insert("apiKey".into(), json!(key));
        }
    }
    validate_url(
        patch_base
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or(""),
    )?;

    let mut existing_ids: std::collections::HashSet<String> = doc
        .entries()
        .iter()
        .filter_map(|e| entry_id(e).map(str::to_string))
        .collect();

    let mut pending: Vec<Value> = Vec::new();
    let mut skipped = 0usize;
    for raw in entries {
        let (id, name) = match raw {
            Value::String(s) => (s.trim().to_string(), String::new()),
            Value::Object(o) => (
                o.get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string(),
                o.get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string(),
            ),
            _ => (String::new(), String::new()),
        };
        if id.is_empty() || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
            skipped += 1;
            continue;
        }
        if existing_ids.contains(&id) {
            skipped += 1;
            continue;
        }
        let mut patch = patch_base.clone();
        patch.insert("id".into(), json!(id));
        if !name.is_empty() {
            patch.insert("name".into(), json!(name));
        }
        match sanitize_patch(&Value::Object(patch), None) {
            Ok(mut merged) => {
                merged.insert("id".into(), json!(id));
                existing_ids.insert(id);
                pending.push(Value::Object(merged));
            }
            Err(_) => skipped += 1,
        }
    }

    if pending.is_empty() {
        return Ok((0, skipped, None));
    }
    let backup = backup_file(path, backup_root)?;
    let added = pending.len();
    doc.entries_mut().extend(pending);
    doc.write(path)?;
    Ok((added, skipped, backup))
}

fn mutation_result(
    target: ModelTarget,
    path: &Path,
    message: String,
    backup: Option<PathBuf>,
) -> Result<Value, String> {
    let doc = Doc::read(path)?;
    Ok(json!({
        "message": message,
        "backup": backup.map(|p| p.to_string_lossy().to_string()),
        "payload": payload_for(target, path, &doc),
    }))
}

/// 新增 / 更新一条模型配置。
pub fn save(
    target_str: &str,
    model: Value,
    previous_id: Option<String>,
) -> Result<Value, String> {
    let target = ModelTarget::parse(target_str)?;
    let path = target.path();
    let backup = save_inner(&path, &target.backup_root(), &model, previous_id.as_deref())?;
    let id = model
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    mutation_result(target, &path, format!("已保存模型「{id}」"), backup)
}

/// 删除一条模型配置。
pub fn delete(target_str: &str, id: &str) -> Result<Value, String> {
    let target = ModelTarget::parse(target_str)?;
    let path = target.path();
    let backup = delete_inner(&path, &target.backup_root(), id)?;
    mutation_result(
        target,
        &path,
        format!("已删除模型「{}」", id.trim()),
        backup,
    )
}

/// 批量删除模型配置。
pub fn batch_delete(target_str: &str, ids: Vec<String>) -> Result<Value, String> {
    let target = ModelTarget::parse(target_str)?;
    let path = target.path();
    let (deleted, backup) = batch_delete_inner(&path, &target.backup_root(), &ids)?;
    mutation_result(
        target,
        &path,
        format!("已删除 {deleted} 个模型"),
        backup,
    )
}

/// 批量添加模型（从上游拉取的模型列表里勾选的条目），跳过已存在 / 非法条目。
pub fn batch_add(
    target_str: &str,
    entries: Vec<Value>,
    template: Value,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    let target = ModelTarget::parse(target_str)?;
    let path = target.path();
    let (added, skipped, backup) = batch_add_inner(
        &path,
        &target.backup_root(),
        &entries,
        &template,
        api_key_from.as_deref(),
    )?;
    let doc = Doc::read(&path)?;
    let message = if added == 0 {
        format!("没有新增模型（跳过 {skipped} 个已存在或无效条目）")
    } else if skipped > 0 {
        format!("已添加 {added} 个模型，跳过 {skipped} 个已存在或无效条目")
    } else {
        format!("已添加 {added} 个模型")
    };
    Ok(json!({
        "message": message,
        "added": added,
        "skipped": skipped,
        "backup": backup.map(|p| p.to_string_lossy().to_string()),
        "payload": payload_for(target, &path, &doc),
    }))
}

// ---------------------------------------------------------------------------
// 上游探测：拉取模型列表 / 测试连通
// ---------------------------------------------------------------------------

fn resolve_api_key(
    target: ModelTarget,
    explicit: Option<&str>,
    from_model: Option<&str>,
) -> Result<Option<String>, String> {
    if let Some(k) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(Some(k.to_string()));
    }
    if let Some(id) = from_model.map(str::trim).filter(|s| !s.is_empty()) {
        let doc = Doc::read(&target.path())?;
        let key = find_api_key(&doc, id)
            .ok_or_else(|| format!("模型「{id}」没有保存 API Key，无法复用"))?;
        return Ok(Some(key));
    }
    Ok(None)
}

fn extract_error_message(v: &Value) -> Option<String> {
    if let Some(e) = v.get("error") {
        if let Some(s) = e.as_str() {
            if !s.trim().is_empty() {
                return Some(s.trim().to_string());
            }
        }
        for key in ["message", "msg", "detail", "errorMessage"] {
            if let Some(s) = e.get(key).and_then(Value::as_str) {
                if !s.trim().is_empty() {
                    return Some(s.trim().to_string());
                }
            }
        }
    }
    for key in [
        "message",
        "msg",
        "detail",
        "errorMessage",
        "error_description",
        "error_msg",
    ] {
        if let Some(s) = v.get(key).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return Some(s.trim().to_string());
            }
        }
    }
    None
}

fn http_error_text(status: u16, body: &str) -> String {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| extract_error_message(&v))
        .or_else(|| {
            let t = body.trim();
            if t.is_empty() {
                None
            } else {
                Some(truncate_text(t, 200))
            }
        });
    match msg {
        Some(m) => format!("上游返回 HTTP {status}：{m}"),
        None => format!("上游返回 HTTP {status}"),
    }
}

/// 解析常见模型列表响应：`{data:[{id}]}` / `{models:[...]}` / 顶层数组，兼容字符串条目。
fn extract_models(value: &Value) -> Vec<Value> {
    let arr = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.get("models").and_then(Value::as_array))
        .or_else(|| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in arr {
        let (id, owned) = match &item {
            Value::String(s) => (s.trim().to_string(), None),
            Value::Object(o) => {
                let id = o
                    .get("id")
                    .or_else(|| o.get("model"))
                    .or_else(|| o.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let owned = o
                    .get("owned_by")
                    .or_else(|| o.get("ownedBy"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                (id, owned)
            }
            _ => (String::new(), None),
        };
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let mut obj = Map::new();
        obj.insert("id".into(), json!(id));
        if let Some(o) = owned.filter(|o| !o.trim().is_empty()) {
            obj.insert("ownedBy".into(), json!(o));
        }
        out.push(Value::Object(obj));
    }
    out
}

fn extract_reply(v: &Value) -> String {
    let choice = v.get("choices").and_then(|c| c.get(0));
    let content = choice
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .or_else(|| choice.and_then(|c| c.get("text")))
        .or_else(|| v.get("output_text"));
    let text = match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| {
                p.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| p.as_str())
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    truncate_text(text.trim(), 120)
}

/// 从上游中转站拉取可用模型列表（`GET <base>/models`）。
pub async fn fetch_upstream(
    target_str: &str,
    url: &str,
    api_key: Option<String>,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    let target = ModelTarget::parse(target_str)?;
    let models_url = models_url_for(url)?;
    let key = resolve_api_key(target, api_key.as_deref(), api_key_from.as_deref())?;
    let client = net::client(settings::proxy().as_deref())?;

    let mut req = client
        .get(&models_url)
        .header("Accept", "application/json");
    if let Some(k) = &key {
        req = req.bearer_auth(k);
    }
    let started = std::time::Instant::now();
    let resp = req.send().await.map_err(|e| format!("请求上游失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(http_error_text(status.as_u16(), &text));
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| {
        format!(
            "上游返回的不是 JSON：{}",
            truncate_text(text.trim(), 160)
        )
    })?;
    let models = extract_models(&value);
    Ok(json!({
        "modelsUrl": models_url,
        "latencyMs": started.elapsed().as_millis() as u64,
        "count": models.len(),
        "models": models,
    }))
}

/// 测试模型连通性：Chat Completions 发一条极短对话；Responses 协议改为探测模型列表接口。
pub async fn test_model(
    target_str: &str,
    url: &str,
    model_id: &str,
    use_custom_protocol: bool,
    api: &str,
    api_key: Option<String>,
    api_key_from: Option<String>,
) -> Result<Value, String> {
    let target = ModelTarget::parse(target_str)?;
    validate_url(url)?;
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return Err("模型 ID 不能为空".into());
    }
    let key = resolve_api_key(target, api_key.as_deref(), api_key_from.as_deref())?;
    let client = net::client(settings::proxy().as_deref())?;
    let started = std::time::Instant::now();

    if api.trim() == API_RESPONSES {
        let models_url = models_url_for(url)?;
        let mut req = client
            .get(&models_url)
            .header("Accept", "application/json");
        if let Some(k) = &key {
            req = req.bearer_auth(k);
        }
        let resp = req.send().await.map_err(|e| format!("请求上游失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(http_error_text(status.as_u16(), &text));
        }
        return Ok(json!({
            "ok": true,
            "mode": "responses-probe",
            "endpoint": models_url,
            "model": model_id,
            "status": status.as_u16(),
            "latencyMs": started.elapsed().as_millis() as u64,
            "reply": "",
            "note": "已校验接口地址与密钥可用（Responses 协议未发起对话请求）",
        }));
    }

    let endpoint = resolve_chat_url(url, use_custom_protocol);
    let body = json!({
        "model": model_id,
        "messages": [{ "role": "user", "content": "ping" }],
        "max_tokens": 8,
        "stream": false,
    });
    let mut req = client
        .post(&endpoint)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .json(&body);
    if let Some(k) = &key {
        req = req.bearer_auth(k);
    }
    let resp = req.send().await.map_err(|e| format!("请求上游失败：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(http_error_text(status.as_u16(), &text));
    }
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
        let msg =
            extract_error_message(&json!({ "error": err })).unwrap_or_else(|| err.to_string());
        return Err(format!("上游返回错误：{msg}"));
    }
    Ok(json!({
        "ok": true,
        "mode": "chat",
        "endpoint": endpoint,
        "model": model_id,
        "status": status.as_u16(),
        "latencyMs": started.elapsed().as_millis() as u64,
        "reply": extract_reply(&value),
        "note": if value.is_null() { "上游返回了非 JSON 响应" } else { "" },
    }))
}

// ---------------------------------------------------------------------------
// 单测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nexum-wb-models-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn model_target_parses_workbuddy_and_vscode_codebuddy() {
        assert_eq!(ModelTarget::parse("cn").unwrap(), ModelTarget::Workbuddy(Variant::Cn));
        assert_eq!(ModelTarget::parse("ai").unwrap(), ModelTarget::Workbuddy(Variant::Ai));
        assert_eq!(ModelTarget::parse("workbuddy-cn").unwrap(), ModelTarget::Workbuddy(Variant::Cn));
        assert_eq!(ModelTarget::parse("workbuddy-ai").unwrap(), ModelTarget::Workbuddy(Variant::Ai));
        assert_eq!(ModelTarget::parse("vscode-codebuddy").unwrap(), ModelTarget::VscodeCodeBuddy);
        assert!(ModelTarget::parse("unknown").is_err());
        assert_eq!(ModelTarget::VscodeCodeBuddy.key(), "vscode-codebuddy");
    }

    #[test]
    fn vscode_models_path_matches_plugin_override_priority() {
        let home = PathBuf::from("C:/Users/tester");
        assert_eq!(
            resolve_vscode_models_file(&home, None, None),
            home.join(".codebuddy").join("models.json")
        );
        assert_eq!(
            resolve_vscode_models_file(&home, Some("  "), Some("D:/codebuddy-config")),
            PathBuf::from("D:/codebuddy-config").join("models.json")
        );
        // 与插件一致：两个环境变量都存在时 WORKBUDDY_CONFIG_DIR 优先。
        assert_eq!(
            resolve_vscode_models_file(&home, Some("C:/wb-config"), Some("D:/cb-config")),
            PathBuf::from("C:/wb-config").join("models.json")
        );
    }

    #[test]
    fn normalize_and_models_url_match_workbuddy() {
        assert_eq!(
            normalize_chat_url("https://relay.example/v1"),
            "https://relay.example/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_url("https://relay.example/v1/chat/completions"),
            "https://relay.example/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_url("https://relay.example/v1/chat/completions/chat/completions/"),
            "https://relay.example/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_url("https://relay.example/v1?x=1"),
            "https://relay.example/v1/chat/completions?x=1"
        );
        assert_eq!(
            resolve_chat_url("https://relay.example/custom/endpoint", true),
            "https://relay.example/custom/endpoint"
        );
        assert_eq!(
            models_url_for("https://relay.example/v1/chat/completions").unwrap(),
            "https://relay.example/v1/models"
        );
        assert_eq!(
            models_url_for("https://relay.example/v1").unwrap(),
            "https://relay.example/v1/models"
        );
        assert_eq!(
            models_url_for("https://relay.example/v1/responses").unwrap(),
            "https://relay.example/v1/models"
        );
        assert_eq!(
            models_url_for("https://relay.example/v1/models").unwrap(),
            "https://relay.example/v1/models"
        );
        assert!(models_url_for("ftp://relay.example/v1").is_err());
    }

    #[test]
    fn list_masks_keys_and_reads_both_shapes() {
        let dir = temp_dir("list");
        let path = dir.join("models.json");
        std::fs::write(
            &path,
            r#"[
              {"id":"m1","name":"模型一","vendor":"Custom","url":"https://relay.example/v1","apiKey":"sk-1234567890abcd","supportsToolCall":true,"supportsImages":false,"supportsReasoning":false,"useCustomProtocol":false,"modelPath":"C:/local.gguf","local":true},
              {"id":"m2","url":"https://relay.example/v1/chat/completions?x=1","apiKey":"short","supportsToolCall":false}
            ]"#,
        )
        .unwrap();
        let doc = Doc::read(&path).unwrap();
        let payload = payload_for(ModelTarget::Workbuddy(Variant::Cn), &path, &doc);
        assert_eq!(payload["count"], 2);
        assert_eq!(payload["localCount"], 1);
        assert_eq!(payload["customCount"], 1);
        assert_eq!(payload["shape"], "array");
        let m1 = &payload["models"][0];
        assert_eq!(m1["apiKeyMasked"], "sk-…abcd");
        assert_eq!(m1["hasApiKey"], true);
        assert_eq!(m1["name"], "模型一");
        assert_eq!(m1["local"], true);
        assert!(m1.get("apiKey").is_none(), "列表不得返回明文 apiKey");
        let m2 = &payload["models"][1];
        assert_eq!(m2["name"], "m2", "缺省名称回退为 id");
        assert_eq!(m2["apiKeyMasked"], "•••••");
        assert_eq!(m2["resolvedUrl"], "https://relay.example/v1/chat/completions?x=1");

        // 包装形态：保留其它字段
        let wrapped = dir.join("wrapped.json");
        std::fs::write(
            &wrapped,
            r#"{"version":2,"models":[{"id":"w1","url":"https://relay.example/v1"}]}"#,
        )
        .unwrap();
        let doc = Doc::read(&wrapped).unwrap();
        assert!(doc.wrapped);
        let payload = payload_for(ModelTarget::Workbuddy(Variant::Ai), &wrapped, &doc);
        assert_eq!(payload["shape"], "wrapped");
        assert_eq!(payload["count"], 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_preserves_unknown_fields_and_keeps_api_key_when_absent() {
        let dir = temp_dir("save");
        let path = dir.join("models.json");
        let broot = dir.join("backups");
        std::fs::write(
            &path,
            r#"[{"id":"m1","url":"https://relay.example/v1","apiKey":"sk-original","extra":42}]"#,
        )
        .unwrap();
        {
            let _g = settings::backup_override(false);
            // 编辑：不带 apiKey 键 → 保留原 Key；保留未知字段 extra
            save_inner(
                &path,
                &broot,
                &json!({
                    "id": "m1",
                    "name": "改名后",
                    "vendor": "",
                    "url": "https://relay.example/v1",
                    "supportsToolCall": true,
                    "supportsImages": false,
                    "supportsReasoning": false,
                    "useCustomProtocol": false
                }),
                Some("m1"),
            )
            .unwrap();
        }
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let m = &raw[0];
        assert_eq!(m["name"], "改名后");
        assert_eq!(m["vendor"], "Custom");
        assert_eq!(m["apiKey"], "sk-original");
        assert_eq!(m["extra"], 42);
        assert_eq!(m["supportsToolCall"], true);

        // 显式空串 → 清空 API Key
        {
            let _g = settings::backup_override(false);
            save_inner(
                &path,
                &broot,
                &json!({ "id": "m1", "url": "https://relay.example/v1", "apiKey": "" }),
                Some("m1"),
            )
            .unwrap();
        }
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(raw[0].get("apiKey").is_none());

        // 改 id：previousId → 新 id 成功；与已有 id 冲突报错
        {
            let _g = settings::backup_override(false);
            save_inner(
                &path,
                &broot,
                &json!({ "id": "m2", "url": "https://relay.example/v1" }),
                None,
            )
            .unwrap();
            let err = save_inner(
                &path,
                &broot,
                &json!({ "id": "m2", "url": "https://relay.example/v1" }),
                Some("m1"),
            )
            .unwrap_err();
            assert!(err.contains("已存在"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_validates_input_and_reasoning_fields() {
        let dir = temp_dir("validate");
        let path = dir.join("models.json");
        let broot = dir.join("backups");
        let _g = settings::backup_override(false);
        assert!(save_inner(&path, &broot, &json!({"id": " ", "url": "https://a/v1"}), None).is_err());
        assert!(save_inner(&path, &broot, &json!({"id": "a b", "url": "https://a/v1"}), None).is_err());
        assert!(save_inner(&path, &broot, &json!({"id": "m", "url": "ftp://a/v1"}), None).is_err());
        assert!(save_inner(&path, &broot, &json!({"id": "m", "url": "https://a/v1", "api": "bad"}), None).is_err());
        assert!(save_inner(
            &path,
            &broot,
            &json!({"id": "m", "url": "https://a/v1", "maxInputTokens": 0}),
            None
        )
        .is_err());
        assert!(save_inner(
            &path,
            &broot,
            &json!({"id": "m", "url": "https://a/v1", "temperature": 3.5}),
            None
        )
        .is_err());

        save_inner(
            &path,
            &broot,
            &json!({
                "id": "m",
                "url": "https://a/v1",
                "supportsReasoning": true,
                "onlyReasoning": true,
                "reasoning": {
                    "defaultEffort": "medium",
                    "supportedEfforts": ["low", "high", ""],
                    "canDisableThinking": false
                },
                "maxInputTokens": 128000,
                "maxOutputTokens": "8192",
                "temperature": 0.7,
                "api": "openai-responses"
            }),
            None,
        )
        .unwrap();
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let m = &raw[0];
        assert_eq!(m["onlyReasoning"], true);
        assert_eq!(m["reasoning"]["defaultEffort"], "medium");
        assert_eq!(m["reasoning"]["supportedEfforts"], json!(["low", "high"]));
        assert_eq!(m["reasoning"]["canDisableThinking"], false);
        assert_eq!(m["maxInputTokens"], 128000);
        assert_eq!(m["maxOutputTokens"], 8192);
        assert_eq!(m["api"], "openai-responses");
        assert!((m["temperature"].as_f64().unwrap() - 0.7).abs() < 1e-9);

        // 关闭推理后清掉 onlyReasoning / reasoning，数字字段传 null 时移除
        save_inner(
            &path,
            &broot,
            &json!({
                "id": "m",
                "url": "https://a/v1",
                "supportsReasoning": false,
                "maxInputTokens": null,
                "temperature": ""
            }),
            Some("m"),
        )
        .unwrap();
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(raw[0].get("reasoning").is_none());
        assert!(raw[0].get("onlyReasoning").is_none());
        assert!(raw[0].get("maxInputTokens").is_none());
        assert!(raw[0].get("temperature").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_delete_is_atomic_and_backs_up_once() {
        let dir = temp_dir("batch-delete");
        let path = dir.join("models.json");
        let broot = dir.join("backups");
        std::fs::write(
            &path,
            r#"[{"id":"a","url":"https://a/v1"},{"id":"b","url":"https://b/v1"},{"id":"c","url":"https://c/v1"}]"#,
        )
        .unwrap();
        let _g = settings::backup_override(true);
        let (deleted, backup) = batch_delete_inner(
            &path,
            &broot,
            &["a".into(), "c".into(), "a".into()],
        )
        .unwrap();
        assert_eq!(deleted, 2);
        assert!(backup.is_some());
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw.as_array().unwrap().len(), 1);
        assert_eq!(raw[0]["id"], "b");
        assert!(batch_delete_inner(&path, &broot, &["a".into(), "b".into()]).is_err());
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw.as_array().unwrap().len(), 1, "失败时不得写入半成品");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_and_backup_respect_auto_backup_switch() {
        let dir = temp_dir("delete");
        let path = dir.join("models.json");
        let broot = dir.join("backups");
        std::fs::write(
            &path,
            r#"[{"id":"a","url":"https://a/v1"},{"id":"b","url":"https://b/v1"}]"#,
        )
        .unwrap();

        // 关闭自动备份：不创建备份目录
        {
            let _g = settings::backup_override(false);
            let backup = delete_inner(&path, &broot, "a").unwrap();
            assert!(backup.is_none());
            assert!(!broot.exists(), "关闭开关后不得创建备份目录");
        }
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw.as_array().unwrap().len(), 1);
        assert_eq!(raw[0]["id"], "b");

        // 开启自动备份：写前备份原文件
        {
            let _g = settings::backup_override(true);
            let backup = delete_inner(&path, &broot, "b").unwrap();
            let bdir = backup.expect("应生成备份目录");
            assert!(bdir.join("models.json").is_file());
            let saved: Value =
                serde_json::from_str(&std::fs::read_to_string(bdir.join("models.json")).unwrap())
                    .unwrap();
            assert_eq!(saved.as_array().unwrap().len(), 1);
            assert_eq!(saved[0]["id"], "b");
        }
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw.as_array().unwrap().len(), 0);
        assert!(delete_inner(&path, &broot, "b").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch_add_skips_existing_and_reuses_key() {
        let dir = temp_dir("batch");
        let path = dir.join("models.json");
        let broot = dir.join("backups");
        std::fs::write(
            &path,
            r#"[{"id":"old","url":"https://relay.example/v1","apiKey":"sk-shared-key"}]"#,
        )
        .unwrap();
        let (added, skipped, backup) = {
            let _g = settings::backup_override(true);
            batch_add_inner(
                &path,
                &broot,
                &[
                    json!({"id": "old"}),
                    json!({"id": "new-a", "name": "新 A"}),
                    json!({"id": "new-b"}),
                    json!({"id": "bad id"}),
                    json!({"id": "new-a"}),
                ],
                &json!({
                    "url": "https://relay.example/v1",
                    "vendor": "Custom",
                    "supportsToolCall": true,
                    "supportsImages": false,
                    "supportsReasoning": false,
                    "useCustomProtocol": false
                }),
                Some("old"),
            )
            .unwrap()
        };
        assert_eq!(added, 2);
        assert_eq!(skipped, 3);
        assert!(backup.is_some());
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let arr = raw.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        let a = arr.iter().find(|m| m["id"] == "new-a").unwrap();
        assert_eq!(a["name"], "新 A");
        assert_eq!(a["apiKey"], "sk-shared-key");
        assert_eq!(a["supportsToolCall"], true);
        let b = arr.iter().find(|m| m["id"] == "new-b").unwrap();
        assert_eq!(b["name"], "new-b");
        assert_eq!(b["apiKey"], "sk-shared-key");

        // 复用不存在的模型的 Key → 报错
        let err = batch_add_inner(
            &path,
            &broot,
            &[json!({"id": "x"})],
            &json!({"url": "https://relay.example/v1"}),
            Some("missing"),
        )
        .unwrap_err();
        assert!(err.contains("没有保存 API Key"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrapped_shape_is_preserved_on_write() {
        let dir = temp_dir("wrap");
        let path = dir.join("models.json");
        let broot = dir.join("backups");
        std::fs::write(
            &path,
            r#"{"version":7,"models":[{"id":"w","url":"https://relay.example/v1"}]}"#,
        )
        .unwrap();
        let _g = settings::backup_override(false);
        save_inner(
            &path,
            &broot,
            &json!({"id": "w2", "url": "https://relay.example/v1"}),
            None,
        )
        .unwrap();
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["version"], 7);
        assert_eq!(raw["models"].as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_models_handles_common_shapes() {
        let a = extract_models(&json!({
            "object": "list",
            "data": [
                {"id": "gpt-4o", "owned_by": "openai"},
                {"id": "gpt-4o"},
                {"id": " deepseek-v4 "},
                "plain-model"
            ]
        }));
        let ids: Vec<&str> = a.iter().filter_map(|m| m["id"].as_str()).collect();
        assert_eq!(ids, vec!["gpt-4o", "deepseek-v4", "plain-model"]);
        assert_eq!(a[0]["ownedBy"], "openai");
        let b = extract_models(&json!({"models": [{"model": "m-x"}]}));
        assert_eq!(b[0]["id"], "m-x");
        let c = extract_models(&json!(["x", "y", "x"]));
        assert_eq!(c.len(), 2);
        assert!(extract_models(&json!({"error": "nope"})).is_empty());
    }

    #[test]
    fn reply_and_error_extraction() {
        assert_eq!(
            extract_reply(&json!({"choices": [{"message": {"content": " pong "}}]})),
            "pong"
        );
        assert_eq!(
            extract_reply(&json!({"choices": [{"text": "legacy"}]})),
            "legacy"
        );
        assert_eq!(
            extract_reply(&json!({"choices": [{"message": {"content": [{"type": "text", "text": "a"}, {"text": "b"}]}}]})),
            "ab"
        );
        assert_eq!(
            extract_error_message(&json!({"error": {"message": "bad key"}})),
            Some("bad key".into())
        );
        assert_eq!(
            extract_error_message(&json!({"error": "boom"})),
            Some("boom".into())
        );
        assert!(http_error_text(401, r#"{"error":{"message":"invalid api key"}}"#).contains("401"));
        assert!(http_error_text(401, r#"{"error":{"message":"invalid api key"}}"#).contains("invalid api key"));
        assert!(http_error_text(502, "<html>bad gateway</html>").contains("HTTP 502"));
        assert!(http_error_text(500, "").contains("HTTP 500"));
    }
}
