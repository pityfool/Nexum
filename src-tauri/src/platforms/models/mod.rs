//! 全平台原生模型配置管理。
//!
//! 与 `workbuddy_models.rs`（WorkBuddy / CodeBuddy 家族专用）互补：
//! 这里按平台读取并写回各 CLI/Agent 自己的原生配置文件（JSON / JSON5 子集 / TOML / YAML / .env），
//! 保留未知字段，写前统一按 `settings::backup_enabled()` 备份，列表只返回脱敏密钥。

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::platforms::workbuddy::accounts;
use crate::fsutil;
use crate::platforms::workbuddy::paths::home_dir;
use crate::application::settings;

// ---------------------------------------------------------------------------
// 原生文件格式编解码（统一转成 serde_json::Value 树处理）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Jsonc,
    Toml,
    Yaml,
}

pub(crate) fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(c);
            continue;
        }
        if c == '/' {
            match chars.peek() {
                Some('/') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if n == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                    continue;
                }
                Some('*') => {
                    chars.next();
                    let mut prev = '\0';
                    for n in chars.by_ref() {
                        if prev == '*' && n == '/' {
                            break;
                        }
                        if n == '\n' {
                            out.push('\n');
                        }
                        prev = n;
                    }
                    continue;
                }
                _ => {}
            }
        }
        out.push(c);
    }
    // 去掉对象 / 数组结束前的尾逗号
    let mut cleaned = String::with_capacity(out.len());
    for (i, c) in out.char_indices() {
        if c == ',' {
            let rest = out[i + 1..].trim_start();
            if rest.starts_with('}') || rest.starts_with(']') {
                continue;
            }
        }
        cleaned.push(c);
    }
    cleaned
}

fn read_tree(path: &Path, format: Format) -> Result<Value, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(format!("读取配置文件失败：{e}")),
    };
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    match format {
        Format::Json | Format::Jsonc => {
            let cleaned = if format == Format::Jsonc {
                strip_jsonc(&text)
            } else {
                text
            };
            serde_json::from_str(&cleaned).map_err(|e| format!("配置文件解析失败：{e}"))
        }
        Format::Toml => {
            let v: toml::Value = toml::from_str(&text).map_err(|e| format!("TOML 解析失败：{e}"))?;
            serde_json::to_value(v).map_err(|e| format!("TOML 转换失败：{e}"))
        }
        Format::Yaml => {
            serde_yaml::from_str(&text).map_err(|e| format!("YAML 解析失败：{e}"))
        }
    }
}

fn write_tree(path: &Path, format: Format, root: &Value) -> Result<(), String> {
    let text = match format {
        Format::Json => {
            let mut s = serde_json::to_string_pretty(root).map_err(|e| e.to_string())?;
            s.push('\n');
            s
        }
        Format::Jsonc => {
            let mut s = serde_json::to_string_pretty(root).map_err(|e| e.to_string())?;
            s.push('\n');
            s
        }
        Format::Toml => {
            let v: toml::Value = toml::Value::try_from(root)
                .map_err(|e| format!("TOML 序列化失败：{e}"))?;
            toml::to_string_pretty(&v).map_err(|e| format!("TOML 序列化失败：{e}"))?
        }
        Format::Yaml => serde_yaml::to_string(root).map_err(|e| format!("YAML 序列化失败：{e}"))?,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
    }
    fsutil::durable_write_str(path, &text).map_err(|e| format!("写入配置文件失败：{e}"))
}

fn backup_root(platform: &str) -> PathBuf {
    accounts::store_dir().join("backups").join("platform-models").join(platform)
}

fn backup_once(path: &Path, platform: &str) -> Result<Option<PathBuf>, String> {
    let root = backup_root(platform);
    if !path.is_file() || !settings::backup_enabled() {
        return Ok(None);
    }
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut dir = root.join(&ts);
    let mut n = 1;
    while dir.exists() {
        dir = root.join(format!("{ts}-{n}"));
        n += 1;
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{e}"))?;
    let name = path.file_name().unwrap_or_else(|| "config".as_ref());
    std::fs::copy(path, dir.join(name)).map_err(|e| format!("备份配置文件失败：{e}"))?;
    Ok(Some(dir))
}

// ---------------------------------------------------------------------------
// 树操作工具
// ---------------------------------------------------------------------------

fn obj_mut(v: &mut Value) -> &mut Map<String, Value> {
    if !v.is_object() {
        *v = json!({});
    }
    v.as_object_mut().expect("checked")
}

fn ensure_path<'a>(root: &'a mut Value, path: &[&str]) -> &'a mut Value {
    let mut cur = root;
    for key in path {
        cur = obj_mut(cur).entry((*key).to_string()).or_insert_with(|| json!({}));
    }
    cur
}

fn get_str(v: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = v.get(*key).and_then(Value::as_str) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn first_str(v: &Value, paths: &[&[&str]]) -> Option<String> {
    for p in paths {
        let mut cur = v;
        let mut ok = true;
        for key in *p {
            match cur.get(*key) {
                Some(next) => cur = next,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            if let Some(s) = cur.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

fn remove_dotted(obj: &mut Map<String, Value>, dotted: &str) {
    let parts: Vec<&str> = dotted.split('.').collect();
    let mut cur = obj;
    for key in &parts[..parts.len() - 1] {
        let Some(next) = cur.get_mut(*key).and_then(Value::as_object_mut) else {
            return;
        };
        cur = next;
    }
    cur.remove(parts[parts.len() - 1]);
}

fn set_path(obj: &mut Map<String, Value>, dotted: &str, value: Value) {
    let parts: Vec<&str> = dotted.split('.').collect();
    if parts.len() == 1 {
        obj.insert(parts[0].to_string(), value);
        return;
    }
    let mut cur = obj.entry(parts[0].to_string()).or_insert_with(|| json!({}));
    for p in &parts[1..parts.len() - 1] {
        cur = obj_mut(cur).entry((*p).to_string()).or_insert_with(|| json!({}));
    }
    obj_mut(cur).insert(parts[parts.len() - 1].to_string(), value);
}

fn versioned_id(provider: &str, model: &str) -> String {
    if provider.is_empty() {
        model.to_string()
    } else {
        format!("{provider}/{model}")
    }
}

fn split_id(id: &str) -> (String, String) {
    match id.split_once('/') {
        Some((p, m)) => (p.to_string(), m.to_string()),
        None => (String::new(), id.to_string()),
    }
}

fn native_model(
    id: String,
    name: Option<String>,
    provider: String,
    url: String,
    api_key: Option<String>,
    protocol: String,
    raw: Value,
) -> Value {
    json!({
        "id": id,
        "name": name.unwrap_or_else(|| id.clone()),
        "provider": provider,
        "url": url,
        "hasApiKey": api_key.as_deref().is_some_and(|k| !k.trim().is_empty()),
        "apiKeyMasked": api_key.as_deref().map(mask_key).unwrap_or_default(),
        "protocol": protocol,
        "raw": raw,
    })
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

// ---------------------------------------------------------------------------
// 平台原生布局描述
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct ProviderLayout {
    /// 配置文件相对家目录的路径（或绝对路径）
    file: String,
    format: Format,
    /// provider 容器路径，例如 "providers" / "model_providers" / "model"
    providers_path: &'static [&'static str],
    /// provider 下的模型容器路径；空串表示 provider 自身即一个模型
    models_path: &'static str,
    /// 从 provider 提取名称 / 地址 / 密钥 / 协议的候选字段路径
    provider_id_keys: &'static [&'static str],
    provider_name_keys: &'static [&'static str],
    provider_url_paths: &'static [&'static [&'static str]],
    provider_key_paths: &'static [&'static [&'static str]],
    provider_protocol_keys: &'static [&'static str],
    /// 模型子对象的 id / name 字段
    model_id_keys: &'static [&'static str],
    model_name_keys: &'static [&'static str],
    /// 新建 provider 时写入的地址 / 密钥 / 协议字段
    write_url_field: &'static str,
    write_key_field: &'static str,
    write_protocol_field: &'static str,
    /// 模型子容器是 map（按 modelId 作键）还是数组
    models_as_map: bool,
    /// 单端点限制说明
    note: &'static str,
}

fn layout_for(platform: &str) -> Option<ProviderLayout> {
    const NO_ID: &[&str] = &[];
    const NO_PATHS: &[&[&str]] = &[];
    let l = match platform {
        "pi" => ProviderLayout {
            file: ".pi/agent/models.json".into(),
            format: Format::Json,
            providers_path: &["providers"],
            models_path: "models",
            provider_id_keys: &["id", "name"],
            provider_name_keys: &["name", "id"],
            provider_url_paths: &[&["baseUrl"], &["url"]],
            provider_key_paths: &[&["apiKey"]],
            provider_protocol_keys: &["api"],
            model_id_keys: &["id"],
            model_name_keys: &["name"],
            write_url_field: "baseUrl",
            write_key_field: "apiKey",
            write_protocol_field: "api",
            models_as_map: false,
            note: "写入 ~/.pi/agent/models.json 的 providers 配置",
        },
        "omp" => ProviderLayout {
            file: ".omp/agent/models.yml".into(),
            format: Format::Yaml,
            providers_path: &["providers"],
            models_path: "models",
            provider_id_keys: &["id", "name"],
            provider_name_keys: &["name", "id"],
            provider_url_paths: &[&["baseUrl"], &["base_url"], &["url"]],
            provider_key_paths: &[&["apiKey"], &["api_key"]],
            provider_protocol_keys: &["api", "protocol"],
            model_id_keys: &["id"],
            model_name_keys: &["name"],
            write_url_field: "baseUrl",
            write_key_field: "apiKey",
            write_protocol_field: "api",
            models_as_map: false,
            note: "写入 ~/.omp/agent/models.yml 的 providers 配置",
        },
        "opencode" => ProviderLayout {
            file: ".config/opencode/opencode.json".into(),
            format: Format::Jsonc,
            providers_path: &["provider"],
            models_path: "models",
            provider_id_keys: NO_ID,
            provider_name_keys: &["name"],
            provider_url_paths: &[&["options", "baseURL"], &["options", "baseUrl"]],
            provider_key_paths: &[&["options", "apiKey"]],
            provider_protocol_keys: &["options", "api"],
            model_id_keys: NO_ID,
            model_name_keys: &["name"],
            write_url_field: "options.baseURL",
            write_key_field: "options.apiKey",
            write_protocol_field: "options.api",
            models_as_map: true,
            note: "写入 ~/.config/opencode/opencode.json 的 provider 与 model 配置",
        },
        "openclaw" => ProviderLayout {
            file: ".openclaw/openclaw.json".into(),
            format: Format::Jsonc,
            providers_path: &["models", "providers"],
            models_path: "models",
            provider_id_keys: NO_ID,
            provider_name_keys: &["name"],
            provider_url_paths: &[&["baseUrl"]],
            provider_key_paths: &[&["apiKey"]],
            provider_protocol_keys: &["api"],
            model_id_keys: &["id"],
            model_name_keys: &["name"],
            write_url_field: "baseUrl",
            write_key_field: "apiKey",
            write_protocol_field: "api",
            models_as_map: false,
            note: "写入 ~/.openclaw/openclaw.json 的 models.providers 配置",
        },
        "hermes" => ProviderLayout {
            file: ".hermes/config.yaml".into(),
            format: Format::Yaml,
            providers_path: &["custom_providers"],
            models_path: "models",
            provider_id_keys: NO_ID,
            provider_name_keys: &["name"],
            provider_url_paths: &[&["base_url"], &["baseUrl"]],
            provider_key_paths: &[&["api_key"], &["apiKey"]],
            provider_protocol_keys: &["api_mode", "api"],
            model_id_keys: &["id"],
            model_name_keys: &["name"],
            write_url_field: "base_url",
            write_key_field: "api_key",
            write_protocol_field: "api_mode",
            models_as_map: false,
            note: "写入 ~/.hermes/config.yaml 的 custom_providers；密钥可写在 config.yaml 或在 .env 中引用",
        },
        "dsh" => ProviderLayout {
            file: ".dsh/settings.yaml".into(),
            format: Format::Yaml,
            providers_path: &["providers"],
            models_path: "models",
            provider_id_keys: NO_ID,
            provider_name_keys: &["name"],
            provider_url_paths: &[&["base_url"], &["baseUrl"]],
            provider_key_paths: &[&["api_key"], &["apiKey"]],
            provider_protocol_keys: &["api", "protocol"],
            model_id_keys: &["id"],
            model_name_keys: &["name"],
            write_url_field: "base_url",
            write_key_field: "api_key",
            write_protocol_field: "api",
            models_as_map: false,
            note: "写入 ~/.dsh/settings.yaml 的 providers；真实凭据仍保存在 ~/.dsh/.credentials.yaml",
        },
        "codex" => ProviderLayout {
            file: ".codex/config.toml".into(),
            format: Format::Toml,
            providers_path: &["model_providers"],
            models_path: "",
            provider_id_keys: NO_ID,
            provider_name_keys: &["name"],
            provider_url_paths: &[&["base_url"]],
            provider_key_paths: &[&["experimental_bearer_token"], &["env_key"]],
            provider_protocol_keys: &["wire_api"],
            model_id_keys: NO_ID,
            model_name_keys: &["name"],
            write_url_field: "base_url",
            write_key_field: "experimental_bearer_token",
            write_protocol_field: "wire_api",
            models_as_map: false,
            note: "写入 ~/.codex/config.toml 的 [model_providers.<ID>]；使用内置 provider 时需在 CLI 里选 --model",
        },
        "grokbuild" => ProviderLayout {
            file: ".grok/config.toml".into(),
            format: Format::Toml,
            providers_path: &["model"],
            models_path: "",
            provider_id_keys: &["model"],
            provider_name_keys: &["name"],
            provider_url_paths: &[&["base_url"]],
            provider_key_paths: &[&["env_key"]],
            provider_protocol_keys: &["api_backend"],
            model_id_keys: NO_ID,
            model_name_keys: &["name"],
            write_url_field: "base_url",
            write_key_field: "env_key",
            write_protocol_field: "api_backend",
            models_as_map: false,
            note: "写入 ~/.grok/config.toml 的 [model.<名称>]；密钥字段 env_key 指向环境变量名",
        },
        "mcode" => ProviderLayout {
            file: ".minimax/config.yaml".into(),
            format: Format::Yaml,
            providers_path: &["custom_provider"],
            models_path: "models",
            provider_id_keys: NO_ID,
            provider_name_keys: &["name"],
            provider_url_paths: &[&["options", "baseURL"], &["options", "baseUrl"]],
            provider_key_paths: &[&["options", "apiKey"]],
            provider_protocol_keys: &["api"],
            model_id_keys: NO_ID,
            model_name_keys: &["name"],
            write_url_field: "options.baseURL",
            write_key_field: "options.apiKey",
            write_protocol_field: "api",
            models_as_map: true,
            note: "写入 ~/.minimax/config.yaml 的 custom_provider（MiniMax 官方 BYOK 格式）",
        },
        "qoder-cli" => ProviderLayout {
            file: ".qoder/settings.json".into(),
            format: Format::Json,
            providers_path: &["modelConfigs", "aliases"],
            models_path: "",
            provider_id_keys: NO_ID,
            provider_name_keys: &["name"],
            provider_url_paths: NO_PATHS,
            provider_key_paths: NO_PATHS,
            provider_protocol_keys: NO_ID,
            model_id_keys: NO_ID,
            model_name_keys: &["name"],
            write_url_field: "",
            write_key_field: "",
            write_protocol_field: "",
            models_as_map: false,
            note: "Qoder 官方要求 BYOK 自定义模型走 /model 向导；此处仅管理 settings.json 里的模型别名",
        },
        _ => return None,
    };
    Some(l)
}

fn resolve_file(file: &str) -> PathBuf {
    let p = Path::new(file);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        home_dir().join(p)
    }
}

fn provider_container_map(root: &Value, l: &ProviderLayout) -> Vec<(String, Value)> {
    let mut cur = root;
    for key in l.providers_path {
        match cur.get(*key) {
            Some(v) => cur = v,
            None => return Vec::new(),
        }
    }
    match cur {
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| {
                let key = get_str(v, l.provider_id_keys)?;
                Some((key, v.clone()))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn list_nested(l: &ProviderLayout, root: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for (pkey, provider) in provider_container_map(root, l) {
        let url = first_str(&provider, l.provider_url_paths).unwrap_or_default();
        let key = first_str(&provider, l.provider_key_paths);
        let protocol = get_str(&provider, l.provider_protocol_keys).unwrap_or_default();
        let pname = get_str(&provider, l.provider_name_keys).unwrap_or_else(|| pkey.clone());
        if l.models_path.is_empty() {
            let id = get_str(&provider, l.model_id_keys).unwrap_or_else(|| pkey.clone());
            out.push(native_model(
                versioned_id(&pkey, &id),
                Some(get_str(&provider, l.model_name_keys).unwrap_or_else(|| pname.clone())),
                pkey.clone(),
                url,
                key,
                protocol,
                json!({ "providerId": pkey, "provider": provider }),
            ));
            continue;
        }
        let Some(children) = provider.get(l.models_path) else {
            continue;
        };
        match children {
            Value::Object(map) => {
                for (mid, m) in map {
                    let id = get_str(m, l.model_id_keys).unwrap_or_else(|| mid.clone());
                    let name = get_str(m, l.model_name_keys).unwrap_or_else(|| id.clone());
                    out.push(native_model(
                        versioned_id(&pkey, &id),
                        Some(name),
                        pkey.clone(),
                        url.clone(),
                        key.clone(),
                        protocol.clone(),
                        json!({ "providerId": pkey, "modelId": mid, "model": m, "provider": provider }),
                    ));
                }
            }
            Value::Array(arr) => {
                for m in arr {
                    let Some(mid) = get_str(m, l.model_id_keys) else {
                        continue;
                    };
                    let name = get_str(m, l.model_name_keys).unwrap_or_else(|| mid.clone());
                    out.push(native_model(
                        versioned_id(&pkey, &mid),
                        Some(name),
                        pkey.clone(),
                        url.clone(),
                        key.clone(),
                        protocol.clone(),
                        json!({ "providerId": pkey, "modelId": mid, "model": m, "provider": provider }),
                    ));
                }
            }
            _ => {}
        }
    }
    out
}

/// 通用保存：创建/更新 provider 与模型对象，保留未涉及字段。
fn save_nested(l: &ProviderLayout, root: &mut Value, model: &Value) -> Result<(), String> {
    let provider_in = model.get("provider").and_then(Value::as_str).unwrap_or("").trim();
    let full_id = model.get("id").and_then(Value::as_str).unwrap_or("").trim();
    let (from_provider, model_id) = split_id(full_id);
    let pkey = if !provider_in.is_empty() {
        provider_in.to_string()
    } else {
        from_provider
    };
    if pkey.is_empty() || model_id.is_empty() {
        return Err("提供方与模型 ID 均不能为空".into());
    }
    let url = model.get("url").and_then(Value::as_str).unwrap_or("").trim();
    let name = model.get("name").and_then(Value::as_str).unwrap_or("").trim();
    let protocol = model
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let key = model.get("apiKey").and_then(Value::as_str).map(str::trim);
    let clear_key = model.get("clearApiKey").and_then(Value::as_bool).unwrap_or(false);

    let providers = ensure_path(root, l.providers_path);
    let provider = if providers.is_array() {
        let arr = providers.as_array_mut().expect("checked");
        let idx = arr.iter().position(|p| get_str(p, l.provider_id_keys).as_deref() == Some(pkey.as_str()));
        if let Some(i) = idx {
            &mut arr[i]
        } else {
            arr.push(json!({}));
            arr.last_mut().expect("pushed")
        }
    } else {
        obj_mut(providers)
            .entry(pkey.clone())
            .or_insert_with(|| json!({}))
    };

    if !l.write_url_field.is_empty() && !url.is_empty() {
        set_path(obj_mut(provider), l.write_url_field, json!(url));
    }
    if !l.write_protocol_field.is_empty() && !protocol.is_empty() {
        set_path(obj_mut(provider), l.write_protocol_field, json!(protocol));
    }
    if !l.write_key_field.is_empty() {
        if clear_key {
            remove_dotted(obj_mut(provider), l.write_key_field);
        } else if let Some(k) = key.filter(|s| !s.is_empty()) {
            set_path(obj_mut(provider), l.write_key_field, json!(k));
        }
    }
    if l.models_path.is_empty() {
        if !l.model_id_keys.is_empty() {
            set_path(obj_mut(provider), l.model_id_keys[0], json!(model_id));
        }
        if !name.is_empty() && !l.model_name_keys.is_empty() {
            set_path(obj_mut(provider), l.model_name_keys[0], json!(name));
        }
        return Ok(());
    }

    let children = obj_mut(provider)
        .entry(l.models_path.to_string())
        .or_insert_with(|| if l.models_as_map { json!({}) } else { json!([]) });
    if l.models_as_map {
        let map = obj_mut(children);
        let entry = map.entry(model_id.clone()).or_insert_with(|| json!({}));
        if !name.is_empty() && !l.model_name_keys.is_empty() {
            obj_mut(entry).insert(l.model_name_keys[0].to_string(), json!(name));
        }
    } else {
        let arr = children.as_array_mut().ok_or_else(|| "模型列表结构异常".to_string())?;
        let idx = arr
            .iter()
            .position(|m| get_str(m, l.model_id_keys).as_deref() == Some(model_id.as_str()));
        let entry = if let Some(i) = idx {
            &mut arr[i]
        } else {
            arr.push(json!({}));
            arr.last_mut().expect("pushed")
        };
        if !l.model_id_keys.is_empty() {
            obj_mut(entry).insert(l.model_id_keys[0].to_string(), json!(model_id));
        }
        if !name.is_empty() && !l.model_name_keys.is_empty() {
            obj_mut(entry).insert(l.model_name_keys[0].to_string(), json!(name));
        }
    }
    Ok(())
}

fn delete_nested(l: &ProviderLayout, root: &mut Value, ids: &[String]) -> Result<(), String> {
    for full_id in ids {
        let (pkey, model_id) = split_id(full_id);
        if pkey.is_empty() {
            return Err("模型标识不完整，请刷新后重试".into());
        }
        let mut providers: Option<&mut Value> = Some(root);
        for key in l.providers_path {
            providers = providers.and_then(|v| v.get_mut(*key));
        }
        let Some(providers) = providers else {
            continue;
        };
        match providers {
            Value::Object(map) => {
                let Some(provider) = map.get_mut(&pkey) else {
                    continue;
                };
                if l.models_path.is_empty() {
                    map.remove(&pkey);
                    continue;
                }
                remove_child(provider, l, &model_id);
            }
            Value::Array(arr) => {
                let Some(idx) = arr
                    .iter()
                    .position(|p| get_str(p, l.provider_id_keys).as_deref() == Some(pkey.as_str()))
                else {
                    continue;
                };
                if l.models_path.is_empty() {
                    arr.remove(idx);
                    continue;
                }
                remove_child(&mut arr[idx], l, &model_id);
            }
            _ => {}
        }
    }
    Ok(())
}

fn remove_child(provider: &mut Value, l: &ProviderLayout, model_id: &str) {
    let Some(children) = provider.get_mut(l.models_path) else {
        return;
    };
    match children {
        Value::Object(map) => {
            map.remove(model_id);
        }
        Value::Array(arr) => {
            arr.retain(|m| get_str(m, l.model_id_keys).as_deref() != Some(model_id));
        }
        _ => return,
    }
    let empty = match provider.get(l.models_path) {
        Some(Value::Object(m)) => m.is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    };
    if empty {
        if let Some(obj) = provider.as_object_mut() {
            obj.remove(l.models_path);
        }
    }
}

// ---------------------------------------------------------------------------
// 特殊布局：Copilot providers.json / Kimi config.toml / 单端点 env 型
// ---------------------------------------------------------------------------

fn list_copilot(root: &Value) -> Vec<Value> {
    let providers = root.get("providers").and_then(Value::as_array).cloned().unwrap_or_default();
    let models = root.get("models").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for m in models {
        let Some(id) = get_str(&m, &["id"]) else {
            continue;
        };
        let pname = get_str(&m, &["provider"]).unwrap_or_default();
        let provider = providers
            .iter()
            .find(|p| get_str(p, &["name"]).as_deref() == Some(pname.as_str()))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let url = get_str(&provider, &["baseUrl"]).unwrap_or_default();
        let key = get_str(&provider, &["apiKey", "bearerToken"]);
        out.push(native_model(
            format!("{pname}/{id}"),
            get_str(&m, &["name"]),
            pname.clone(),
            url,
            key,
            get_str(&provider, &["type"]).unwrap_or_default(),
            json!({ "provider": provider, "model": m }),
        ));
    }
    out
}

fn save_copilot(root: &mut Value, model: &Value) -> Result<(), String> {
    let pname = model
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| split_id(model.get("id").and_then(Value::as_str).unwrap_or("")).0.into())
        .ok_or_else(|| "提供方不能为空".to_string())?;
    let id = split_id(model.get("id").and_then(Value::as_str).unwrap_or("")).1;
    if id.is_empty() {
        return Err("模型 ID 不能为空".into());
    }
    let providers = obj_mut(root)
        .entry("providers")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| "providers 结构异常".to_string())?;
    let pidx = providers
        .iter()
        .position(|p| get_str(p, &["name"]).as_deref() == Some(pname.as_str()));
    let provider = if let Some(i) = pidx {
        &mut providers[i]
    } else {
        providers.push(json!({ "name": pname }));
        providers.last_mut().expect("pushed")
    };
    if let Some(url) = model.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(provider).insert("baseUrl".into(), json!(url));
    }
    if model.get("clearApiKey").and_then(Value::as_bool) == Some(true) {
        obj_mut(provider).remove("apiKey");
        obj_mut(provider).remove("bearerToken");
    } else if let Some(key) = model.get("apiKey").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(provider).insert("apiKey".into(), json!(key));
    }
    if let Some(proto) = model.get("protocol").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(provider).insert("type".into(), json!(proto));
    }
    let models = obj_mut(root)
        .entry("models")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| "models 结构异常".to_string())?;
    let midx = models
        .iter()
        .position(|m| get_str(m, &["id", "provider"]).as_deref() == Some(id.as_str())
            && get_str(m, &["provider"]).as_deref() == Some(pname.as_str()));
    let entry = if let Some(i) = midx {
        &mut models[i]
    } else {
        models.push(json!({ "id": id, "provider": pname }));
        models.last_mut().expect("pushed")
    };
    if let Some(name) = model.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(entry).insert("name".into(), json!(name));
    }
    Ok(())
}

fn delete_copilot(root: &mut Value, ids: &[String]) {
    if let Some(models) = root.get_mut("models").and_then(Value::as_array_mut) {
        models.retain(|m| {
            let id = get_str(m, &["id"]).unwrap_or_default();
            let p = get_str(m, &["provider"]).unwrap_or_default();
            let full = versioned_id(&p, &id);
            !ids.contains(&full) && !ids.contains(&id)
        });
    }
    let used: Vec<String> = root
        .get("models")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|m| get_str(m, &["provider"])).collect())
        .unwrap_or_default();
    if let Some(providers) = root.get_mut("providers").and_then(Value::as_array_mut) {
        providers.retain(|p| used.contains(&get_str(p, &["name"]).unwrap_or_default()));
    }
}

fn list_kimi(root: &Value) -> Vec<Value> {
    let providers = root.get("providers").and_then(Value::as_object);
    let models = root.get("models").and_then(Value::as_object);
    let mut out = Vec::new();
    let Some(models) = models else {
        return out;
    };
    for (mid, m) in models {
        let pname = get_str(m, &["provider"]).unwrap_or_default();
        let p = providers.and_then(|map| map.get(&pname)).cloned().unwrap_or_else(|| json!({}));
        out.push(native_model(
            versioned_id(&pname, mid),
            get_str(m, &["name"]),
            pname.clone(),
            get_str(&p, &["base_url", "baseUrl"]).unwrap_or_default(),
            get_str(&p, &["api_key", "apiKey"]),
            get_str(&p, &["type"]).unwrap_or_default(),
            json!({ "provider": p, "model": m }),
        ));
    }
    out
}

fn save_kimi(root: &mut Value, model: &Value) -> Result<(), String> {
    let pname = model
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| split_id(model.get("id").and_then(Value::as_str).unwrap_or("")).0.into())
        .ok_or_else(|| "提供方不能为空".to_string())?;
    let mid = split_id(model.get("id").and_then(Value::as_str).unwrap_or("")).1;
    if mid.is_empty() {
        return Err("模型 ID 不能为空".into());
    }
    let provider = ensure_path(root, &["providers"])
        .as_object_mut()
        .expect("checked")
        .entry(pname.clone())
        .or_insert_with(|| json!({}));
    if let Some(url) = model.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(provider).insert("base_url".into(), json!(url));
    }
    if model.get("clearApiKey").and_then(Value::as_bool) == Some(true) {
        obj_mut(provider).remove("api_key");
    } else if let Some(key) = model.get("apiKey").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(provider).insert("api_key".into(), json!(key));
    }
    if let Some(proto) = model.get("protocol").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(provider).insert("type".into(), json!(proto));
    }
    let models = ensure_path(root, &["models"])
        .as_object_mut()
        .expect("checked");
    let entry = models.entry(mid.clone()).or_insert_with(|| json!({}));
    obj_mut(entry).insert("provider".into(), json!(pname));
    if let Some(name) = model.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(entry).insert("name".into(), json!(name));
    }
    Ok(())
}

fn delete_kimi(root: &mut Value, ids: &[String]) {
    let Some(models) = root.get_mut("models").and_then(Value::as_object_mut) else {
        return;
    };
    let mut removed_providers = Vec::new();
    models.retain(|mid, m| {
        let pname = get_str(m, &["provider"]).unwrap_or_default();
        let full = versioned_id(&pname, mid);
        let hit = ids.contains(&full) || ids.contains(mid);
        if hit {
            removed_providers.push((pname, mid.clone()));
        }
        !hit
    });
    let still_used: Vec<String> = models
        .values()
        .filter_map(|m| get_str(m, &["provider"]))
        .collect();
    if let Some(providers) = root.get_mut("providers").and_then(Value::as_object_mut) {
        for (pname, mid) in removed_providers {
            // 只有当该 provider 不再被任何模型引用时才移除
            if !still_used.contains(&pname) && providers.contains_key(&pname) {
                let _ = mid;
                providers.remove(&pname);
            }
        }
    }
}

/// ZCode 原生 provider_config.json：providerRules + personalModelIds + 模型规则。
fn zcode_provider_config_path() -> PathBuf {
    std::env::var("ZCODE_PERSONAL_PROVIDER_CONFIG_FILE")
        .ok()
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".zcode/v2/provider_config.json"))
}

fn list_zcode(root: &Value) -> Vec<Value> {
    let rules = root
        .pointer("/config/providerConfigRules/providerRules")
        .and_then(Value::as_array);
    let Some(rules) = rules else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rule in rules {
        let Some(pid) = get_str(rule, &["providerId"]) else {
            continue;
        };
        let base_url = first_str(rule, &[&["config", "api", "baseUrl"], &["config", "api", "baseURL"]])
            .unwrap_or_default();
        let key = first_str(rule, &[&["config", "access", "apiKey"], &["config", "access", "token"]]);
        let protocol = first_str(rule, &[&["config", "api", "apiType"], &["config", "api", "type"]])
            .unwrap_or_default();
        let ids: Vec<String> = rule
            .pointer("/config/personalModelIds")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        for mid in ids {
            out.push(native_model(
                versioned_id(&pid, &mid),
                None,
                pid.clone(),
                base_url.clone(),
                key.clone(),
                protocol.clone(),
                json!({ "providerId": pid, "modelId": mid, "rule": rule }),
            ));
        }
    }
    out
}

fn save_zcode(root: &mut Value, model: &Value) -> Result<(), String> {
    let pid = model
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| split_id(model.get("id").and_then(Value::as_str).unwrap_or("")).0.into())
        .ok_or_else(|| "提供方不能为空".to_string())?;
    let mid = split_id(model.get("id").and_then(Value::as_str).unwrap_or("")).1;
    if mid.is_empty() {
        return Err("模型 ID 不能为空".into());
    }
    let rules = ensure_path(root, &["config", "providerConfigRules", "providerRules"])
        .as_array_mut()
        .ok_or_else(|| "providerRules 结构异常".to_string())?;
    let idx = rules
        .iter()
        .position(|r| get_str(r, &["providerId"]).as_deref() == Some(pid.as_str()));
    let rule = if let Some(i) = idx {
        &mut rules[i]
    } else {
        rules.push(json!({ "providerId": pid, "config": { "personalModelIds": [] } }));
        rules.last_mut().expect("pushed")
    };
    if let Some(name) = model.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        obj_mut(rule).insert("providerName".into(), json!(name));
    }
    if let Some(url) = model.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        set_path(obj_mut(rule), "config.api.baseUrl", json!(url));
    }
    if model.get("clearApiKey").and_then(Value::as_bool) == Some(true) {
        remove_dotted(obj_mut(rule), "config.access.apiKey");
    } else if let Some(key) = model.get("apiKey").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        set_path(obj_mut(rule), "config.access.apiKey", json!(key));
    }
    if let Some(proto) = model.get("protocol").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        set_path(obj_mut(rule), "config.api.apiType", json!(proto));
    }
    let ids = obj_mut(ensure_path(rule, &["config"]))
        .entry("personalModelIds")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| "personalModelIds 结构异常".to_string())?;
    if !ids.iter().any(|v| v.as_str() == Some(mid.as_str())) {
        ids.push(json!(mid));
    }
    Ok(())
}

fn delete_zcode(root: &mut Value, ids: &[String]) {
    let targets: Vec<(String, String)> = ids.iter().map(|s| split_id(s)).collect();
    if let Some(rules) = root.pointer_mut("/config/providerConfigRules/providerRules").and_then(Value::as_array_mut) {
        for rule in rules.iter_mut() {
            let Some(pid) = get_str(rule, &["providerId"]) else {
                continue;
            };
            let remove_ids: Vec<&str> = targets
                .iter()
                .filter(|(p, _)| p == &pid)
                .map(|(_, m)| m.as_str())
                .collect();
            if let Some(arr) = rule.pointer_mut("/config/personalModelIds").and_then(Value::as_array_mut) {
                arr.retain(|v| !v.as_str().is_some_and(|s| remove_ids.contains(&s)));
            }
        }
        rules.retain(|r| {
            r.pointer("/config/personalModelIds")
                .and_then(Value::as_array)
                .is_none_or(|a| !a.is_empty())
        });
    }
    for path in [
        "/config/modelConfigRules/providerModelRules",
        "/config/modelConfigRules/manualProviderModelRules",
    ] {
        if let Some(arr) = root.pointer_mut(path).and_then(Value::as_array_mut) {
            arr.retain(|rule| {
                let pid = get_str(rule, &["providerId"]).unwrap_or_default();
                let mid = get_str(rule, &["modelId"]).unwrap_or_default();
                let full = versioned_id(&pid, &mid);
                !ids.contains(&full)
            });
        }
    }
}

/// 单端点环境型（Claude Code / Gemini CLI / Antigravity CLI）：
/// 这类平台原生只支持一个生效的上游端点，模型管理仅维护当前生效配置。
struct EnvLayout {
    config: PathBuf,
    env_file: Option<PathBuf>,
    format: Format,
    /// settings.json 中承载模型 ID 的路径
    model_path: &'static [&'static str],
    /// settings.json 中承载 Base URL 的路径
    url_path: &'static [&'static str],
    /// 密钥写入位置：settings_env_key 或 env_keys
    key_in_settings: Option<&'static str>,
    env_base_url: Option<&'static str>,
    env_api_key: Option<&'static str>,
    note: &'static str,
}

fn env_layout_for(platform: &str) -> Option<EnvLayout> {
    let l = match platform {
        "claude-code" => EnvLayout {
            config: home_dir().join(".claude/settings.json"),
            env_file: None,
            format: Format::Json,
            model_path: &["env", "ANTHROPIC_MODEL"],
            url_path: &["env", "ANTHROPIC_BASE_URL"],
            key_in_settings: Some("ANTHROPIC_AUTH_TOKEN"),
            env_base_url: None,
            env_api_key: None,
            note: "Claude Code 原生只支持单个生效端点：保存模型会更新 ~/.claude/settings.json 的 env 代理配置",
        },
        "gemini-cli" => EnvLayout {
            config: home_dir().join(".gemini/settings.json"),
            env_file: Some(home_dir().join(".gemini/.env")),
            format: Format::Json,
            model_path: &["model", "name"],
            url_path: &[],
            key_in_settings: None,
            env_base_url: Some("GOOGLE_GEMINI_BASE_URL"),
            env_api_key: Some("GEMINI_API_KEY"),
            note: "Gemini CLI 的自定义端点与密钥写入 ~/.gemini/.env，模型名写入 settings.json 的 model.name",
        },
        "agy" => EnvLayout {
            config: home_dir().join(".gemini/antigravity-cli/settings.json"),
            env_file: Some(home_dir().join(".gemini/.env")),
            format: Format::Json,
            model_path: &[],
            url_path: &[],
            key_in_settings: Some("modelProvider"),
            env_base_url: Some("GOOGLE_GEMINI_BASE_URL"),
            env_api_key: Some("GEMINI_API_KEY"),
            note: "Antigravity CLI 仅支持 Gemini API Key 直连，写入 settings.json 的 modelProvider 与 ~/.gemini/.env",
        },
        _ => return None,
    };
    Some(l)
}

fn read_env_file(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                return None;
            }
            let (k, v) = t.split_once('=')?;
            Some((k.trim().to_string(), v.trim().trim_matches('"').trim_matches('\'').to_string()))
        })
        .collect()
}

fn write_env_file(path: &Path, pairs: &[(String, String)]) -> Result<(), String> {
    let mut text = String::new();
    for (k, v) in pairs {
        text.push_str(&format!("{k}={v}\n"));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    fsutil::durable_write_str(path, &text).map_err(|e| format!("写入 .env 失败：{e}"))
}

fn env_value(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())
}

fn env_set(pairs: &mut Vec<(String, String)>, key: &str, value: Option<&str>) {
    pairs.retain(|(k, _)| k != key);
    if let Some(v) = value.map(str::trim).filter(|s| !s.is_empty()) {
        pairs.push((key.to_string(), v.to_string()));
    }
}

fn list_env(l: &EnvLayout) -> Result<Vec<Value>, String> {
    let root = read_tree(&l.config, l.format)?;
    let env_pairs = l.env_file.as_deref().map(read_env_file).unwrap_or_default();
    let model_id = l
        .model_path
        .iter()
        .try_fold(&root, |cur, key| cur.get(*key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "current".to_string());
    let name = if model_id == "current" {
        "当前生效端点".to_string()
    } else {
        model_id.clone()
    };
    let url = l
        .url_path
        .iter()
        .try_fold(&root, |cur, key| cur.get(*key))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| l.env_base_url.and_then(|k| env_value(&env_pairs, k)))
        .unwrap_or_default();
    let key = l
        .key_in_settings
        .and_then(|k| root.get("env").and_then(|e| e.get(k)))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| l.key_in_settings.and_then(|k| root.get(k)).and_then(Value::as_str).map(str::to_string))
        .or_else(|| l.env_api_key.and_then(|k| env_value(&env_pairs, k)));
    Ok(vec![native_model(
        model_id,
        Some(name),
        "当前生效端点".into(),
        url,
        key,
        String::new(),
        json!({ "config": root, "env": env_pairs }),
    )])
}

fn save_env(l: &EnvLayout, model: &Value) -> Result<(), String> {
    let id = model.get("id").and_then(Value::as_str).unwrap_or("").trim();
    if id.is_empty() {
        return Err("模型 ID 不能为空".into());
    }
    let url = model.get("url").and_then(Value::as_str).unwrap_or("").trim();
    if url.is_empty() {
        return Err("接口地址不能为空".into());
    }
    let mut root = read_tree(&l.config, l.format)?;
    set_config_path(&mut root, l.model_path, json!(id));
    set_config_path(&mut root, l.url_path, json!(url));
    let clear_key = model.get("clearApiKey").and_then(Value::as_bool) == Some(true);
    let key_value = model
        .get("apiKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let is_claude = l.config.file_name().and_then(|n| n.to_str()) == Some("settings.json")
        && l.config.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some(".claude");
    if let Some(k) = l.key_in_settings {
        if clear_key {
            if let Some(env) = root.get_mut("env").and_then(Value::as_object_mut) {
                env.remove(k);
            }
            obj_mut(&mut root).remove(k);
        } else if let Some(key) = key_value {
            if is_claude {
                set_path(obj_mut(&mut root), "env", json!({}));
                obj_mut(root.get_mut("env").expect("checked")).insert(k.to_string(), json!(key));
            } else {
                obj_mut(&mut root).insert(k.to_string(), json!(key));
            }
        }
    }
    write_tree(&l.config, l.format, &root)?;
    if let Some(env_path) = &l.env_file {
        let mut pairs = read_env_file(env_path);
        if let Some(k) = l.env_base_url {
            env_set(&mut pairs, k, Some(url));
        }
        if let Some(k) = l.env_api_key {
            if clear_key {
                env_set(&mut pairs, k, None);
            } else if let Some(key) = key_value {
                env_set(&mut pairs, k, Some(key));
            }
        }
        write_env_file(env_path, &pairs)?;
    }
    Ok(())
}

fn set_config_path(root: &mut Value, path: &[&str], value: Value) {
    if path.is_empty() {
        return;
    }
    let parent = ensure_path(root, &path[..path.len() - 1]);
    obj_mut(parent).insert(path[path.len() - 1].to_string(), value);
}

fn remove_config_path(root: &mut Value, path: &[&str]) {
    if path.is_empty() {
        return;
    }
    let mut cur = root;
    for key in &path[..path.len() - 1] {
        let Some(next) = cur.get_mut(*key) else {
            return;
        };
        cur = next;
    }
    if let Some(obj) = cur.as_object_mut() {
        obj.remove(path[path.len() - 1]);
    }
}

fn clear_env(l: &EnvLayout) -> Result<(), String> {
    let mut root = read_tree(&l.config, l.format)?;
    remove_config_path(&mut root, l.model_path);
    remove_config_path(&mut root, l.url_path);
    if let Some(k) = l.key_in_settings {
        if let Some(env) = root.get_mut("env").and_then(Value::as_object_mut) {
            env.remove(k);
        }
        obj_mut(&mut root).remove(k);
    }
    write_tree(&l.config, l.format, &root)?;
    if let Some(env_path) = &l.env_file {
        let mut pairs = read_env_file(env_path);
        if let Some(k) = l.env_base_url {
            env_set(&mut pairs, k, None);
        }
        if let Some(k) = l.env_api_key {
            env_set(&mut pairs, k, None);
        }
        write_env_file(env_path, &pairs)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 对外命令实现
// ---------------------------------------------------------------------------

/// 静态守卫：所有已适配平台都必须有原生模型配置实现。
pub fn supports(platform: &str) -> bool {
    codebuddy_family(platform).is_some()
        || platform == "copilot-cli"
        || platform == "kimi"
        || platform == "zcode"
        || env_layout_for(platform).is_some()
        || layout_for(platform).is_some()
}

fn codebuddy_family(platform: &str) -> Option<&'static str> {
    match platform {
        "workbuddy" => Some("vscode-codebuddy"),
        "codebuddy-ide" | "codebuddy-cli" | "vscode-codebuddy" => Some("vscode-codebuddy"),
        _ => None,
    }
}

/// 列出某平台原生模型配置（API Key 脱敏）。
pub fn list(platform: &str) -> Result<Value, String> {
    if !supports(platform) {
        return Err("该平台暂不支持原生模型配置编辑".into());
    }
    if let Some(target) = codebuddy_family(platform) {
        return crate::platforms::workbuddy::models::list(target);
    }
    if platform == "copilot-cli" {
        let path = resolve_file(".copilot/providers.json");
        let root = read_tree(&path, Format::Json)?;
        let models = list_copilot(&root);
        return Ok(json!({
            "platform": platform,
            "file": path.display().to_string(),
            "exists": path.is_file(),
            "format": "json",
            "singleEndpoint": false,
            "note": "写入 ~/.copilot/providers.json 的 providers 与 models",
            "count": models.len(),
            "models": models,
        }));
    }
    if platform == "kimi" {
        let path = resolve_file(".kimi-code/config.toml");
        let root = read_tree(&path, Format::Toml)?;
        let models = list_kimi(&root);
        return Ok(json!({
            "platform": platform,
            "file": path.display().to_string(),
            "exists": path.is_file(),
            "format": "toml",
            "singleEndpoint": false,
            "note": "写入 ~/.kimi-code/config.toml 的 [providers] 与 [models]",
            "count": models.len(),
            "models": models,
        }));
    }
    if platform == "zcode" {
        let path = zcode_provider_config_path();
        let root = read_tree(&path, Format::Json)?;
        let models = list_zcode(&root);
        return Ok(json!({
            "platform": platform,
            "file": path.display().to_string(),
            "exists": path.is_file(),
            "format": "json",
            "singleEndpoint": false,
            "note": "写入 ~/.zcode/v2/provider_config.json 的 providerRules 与 personalModelIds",
            "count": models.len(),
            "models": models,
        }));
    }
    if let Some(l) = env_layout_for(platform) {
        let models = list_env(&l)?;
        return Ok(json!({
            "platform": platform,
            "file": l.config.display().to_string(),
            "exists": l.config.is_file(),
            "format": "json",
            "singleEndpoint": true,
            "note": l.note,
            "count": models.len(),
            "models": models,
        }));
    }
    let l = layout_for(platform).ok_or_else(|| "该平台暂不支持原生模型配置编辑".to_string())?;
    let path = resolve_file(&l.file);
    let root = read_tree(&path, l.format)?;
    let models = list_nested(&l, &root);
    Ok(json!({
        "platform": platform,
        "file": path.display().to_string(),
        "exists": path.is_file(),
        "format": match l.format { Format::Json => "json", Format::Jsonc => "jsonc", Format::Toml => "toml", Format::Yaml => "yaml" },
        "singleEndpoint": false,
        "note": l.note,
        "count": models.len(),
        "models": models,
    }))
}

/// 保存（新增 / 编辑）某平台的一条原生模型配置。
pub fn save(platform: &str, model: Value, previous_id: Option<String>) -> Result<Value, String> {
    if let Some(target) = codebuddy_family(platform) {
        return crate::platforms::workbuddy::models::save(target, model, previous_id);
    }
    let backup;
    let message = if platform == "copilot-cli" {
        let path = resolve_file(".copilot/providers.json");
        let mut root = read_tree(&path, Format::Json)?;
        save_copilot(&mut root, &model)?;
        backup = backup_once(&path, platform)?;
        write_tree(&path, Format::Json, &root)?;
        "已保存模型配置".to_string()
    } else if platform == "kimi" {
        let path = resolve_file(".kimi-code/config.toml");
        let mut root = read_tree(&path, Format::Toml)?;
        save_kimi(&mut root, &model)?;
        backup = backup_once(&path, platform)?;
        write_tree(&path, Format::Toml, &root)?;
        "已保存模型配置".to_string()
    } else if platform == "zcode" {
        let path = zcode_provider_config_path();
        let mut root = read_tree(&path, Format::Json)?;
        save_zcode(&mut root, &model)?;
        backup = backup_once(&path, platform)?;
        write_tree(&path, Format::Json, &root)?;
        "已保存模型配置".to_string()
    } else if let Some(l) = env_layout_for(platform) {
        backup = backup_once(&l.config, platform)?;
        save_env(&l, &model)?;
        "已保存当前生效端点".to_string()
    } else {
        let l = layout_for(platform).ok_or_else(|| "该平台暂不支持原生模型配置编辑".to_string())?;
        let path = resolve_file(&l.file);
        let mut root = read_tree(&path, l.format)?;
        save_nested(&l, &mut root, &model)?;
        backup = backup_once(&path, platform)?;
        write_tree(&path, l.format, &root)?;
        "已保存模型配置".to_string()
    };
    let payload = list(platform)?;
    Ok(json!({ "message": message, "backup": backup.map(|p| p.to_string_lossy().to_string()), "payload": payload }))
}

/// 批量删除某平台的原生模型配置（一次备份、一次写入）。
pub fn batch_delete(platform: &str, ids: Vec<String>) -> Result<Value, String> {
    if ids.is_empty() {
        return Err("请先选择要删除的模型".into());
    }
    if let Some(target) = codebuddy_family(platform) {
        return crate::platforms::workbuddy::models::batch_delete(target, ids);
    }
    let backup;
    let message = if platform == "copilot-cli" {
        let path = resolve_file(".copilot/providers.json");
        let mut root = read_tree(&path, Format::Json)?;
        delete_copilot(&mut root, &ids);
        backup = backup_once(&path, platform)?;
        write_tree(&path, Format::Json, &root)?;
        format!("已删除 {} 个模型", ids.len())
    } else if platform == "kimi" {
        let path = resolve_file(".kimi-code/config.toml");
        let mut root = read_tree(&path, Format::Toml)?;
        delete_kimi(&mut root, &ids);
        backup = backup_once(&path, platform)?;
        write_tree(&path, Format::Toml, &root)?;
        format!("已删除 {} 个模型", ids.len())
    } else if platform == "zcode" {
        let path = zcode_provider_config_path();
        let mut root = read_tree(&path, Format::Json)?;
        delete_zcode(&mut root, &ids);
        backup = backup_once(&path, platform)?;
        write_tree(&path, Format::Json, &root)?;
        format!("已删除 {} 个模型", ids.len())
    } else if let Some(l) = env_layout_for(platform) {
        backup = backup_once(&l.config, platform)?;
        clear_env(&l)?;
        "已清除当前生效端点".to_string()
    } else {
        let l = layout_for(platform).ok_or_else(|| "该平台暂不支持原生模型配置编辑".to_string())?;
        let path = resolve_file(&l.file);
        let mut root = read_tree(&path, l.format)?;
        delete_nested(&l, &mut root, &ids)?;
        backup = backup_once(&path, platform)?;
        write_tree(&path, l.format, &root)?;
        format!("已删除 {} 个模型", ids.len())
    };
    let payload = list(platform)?;
    Ok(json!({ "message": message, "backup": backup.map(|p| p.to_string_lossy().to_string()), "payload": payload }))
}

/// 在原生配置树中按模型 ID 找出已保存的明文密钥（仅后端内部使用，不返回前端）。
fn find_api_key_in_raw(raw: &Value) -> Option<String> {
    for key in [
        "apiKey",
        "api_key",
        "experimental_bearer_token",
        "bearerToken",
        "token",
    ] {
        if let Some(v) = find_string_field(raw, key) {
            let t = v.trim();
            if !t.is_empty() && !t.starts_with('$') && !t.starts_with('{') {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn find_string_field(v: &Value, key: &str) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(s) = map.get(key).and_then(Value::as_str) {
                return Some(s.to_string());
            }
            for val in map.values() {
                if let Some(found) = find_string_field(val, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(|item| find_string_field(item, key)),
        _ => None,
    }
}

/// 测试某平台原生模型的连通性：密钥只在后端从原生配置读取。
pub async fn test_model(
    platform: &str,
    model_id: &str,
    url: &str,
    api: &str,
) -> Result<Value, String> {
    let payload = list(platform)?;
    let model = payload["models"]
        .as_array()
        .and_then(|arr| arr.iter().find(|m| m["id"].as_str() == Some(model_id)))
        .ok_or_else(|| "未找到该模型配置".to_string())?;
    let api_key = find_api_key_in_raw(&model["raw"]);
    crate::platforms::workbuddy::models::test_model(
        "vscode-codebuddy",
        url,
        model_id,
        true,
        api,
        api_key,
        None,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_platform_has_native_model_layout() {
        for platform in crate::platforms::registry::all_platform_ids() {
            let payload = crate::application::platform_catalog::platforms_payload();
            let supported = payload["platforms"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == platform)
                .and_then(|p| p["supported"].as_bool())
                .unwrap_or(false);
            if supported {
                assert!(supports(platform), "平台 {platform} 缺少原生模型配置实现");
            }
        }
    }

    #[test]
    fn jsonc_strip_handles_comments_and_trailing_commas() {
        let raw = r#"{
            // 注释
            "a": "https://x/v1", /* 块注释 */
            "b": [1, 2,],
        }"#;
        let v: Value = serde_json::from_str(&strip_jsonc(raw)).unwrap();
        assert_eq!(v["a"], "https://x/v1");
        assert_eq!(v["b"], json!([1, 2]));
    }

    #[test]
    fn nested_provider_crud_preserves_unknown_fields() {
        let l = layout_for("pi").unwrap();
        let mut root = json!({
            "providers": {
                "relay": {
                    "baseUrl": "https://relay.example/v1",
                    "apiKey": "sk-secret-key",
                    "api": "openai-completions",
                    "headers": { "X-Test": "1" },
                    "models": [{ "id": "m1", "name": "M1", "contextWindow": 128000 }]
                }
            },
            "other": true
        });
        let listed = list_nested(&l, &root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], "relay/m1");
        assert_eq!(listed[0]["hasApiKey"], true);
        assert_eq!(listed[0]["apiKeyMasked"], mask_key("sk-secret-key"));

        save_nested(
            &l,
            &mut root,
            &json!({ "id": "relay/m2", "provider": "relay", "name": "M2", "url": "https://relay.example/v1" }),
        )
        .unwrap();
        assert_eq!(root["providers"]["relay"]["models"].as_array().unwrap().len(), 2);
        assert_eq!(root["providers"]["relay"]["headers"]["X-Test"], "1");
        assert_eq!(root["other"], true);

        delete_nested(&l, &mut root, &["relay/m1".into()]).unwrap();
        assert_eq!(root["providers"]["relay"]["models"].as_array().unwrap().len(), 1);
        delete_nested(&l, &mut root, &["relay/m2".into()]).unwrap();
        assert!(root["providers"]["relay"].get("models").is_none());
    }

    #[test]
    fn copilot_and_kimi_crud() {
        let mut root = json!({
            "providers": [{ "name": "p1", "baseUrl": "https://a/v1", "apiKey": "sk-abc" }],
            "models": [{ "id": "m1", "provider": "p1" }]
        });
        assert_eq!(list_copilot(&root).len(), 1);
        save_copilot(&mut root, &json!({ "id": "p1/m2", "name": "M2", "url": "https://a/v1" })).unwrap();
        assert_eq!(root["models"].as_array().unwrap().len(), 2);
        delete_copilot(&mut root, &["p1/m1".into()]);
        assert_eq!(root["models"].as_array().unwrap().len(), 1);
        assert_eq!(root["providers"].as_array().unwrap().len(), 1);

        let mut kimi = json!({
            "providers": { "p1": { "base_url": "https://a/v1", "type": "openai" } },
            "models": { "m1": { "provider": "p1" } }
        });
        assert_eq!(list_kimi(&kimi).len(), 1);
        save_kimi(&mut kimi, &json!({ "id": "p1/m2", "name": "M2" })).unwrap();
        assert_eq!(kimi["models"].as_object().unwrap().len(), 2);
        delete_kimi(&mut kimi, &["p1/m1".into()]);
        assert_eq!(kimi["models"].as_object().unwrap().len(), 1);
    }

    #[test]
    fn zcode_provider_rules_crud() {
        let mut root = json!({
            "schemaVersion": 1,
            "config": {
                "providerConfigRules": {
                    "providerRules": [{
                        "providerId": "local",
                        "config": {
                            "api": { "baseUrl": "https://local/v1", "apiType": "openai-completions" },
                            "access": { "apiKey": "sk-local" },
                            "personalModelIds": ["m1"]
                        }
                    }]
                },
                "modelConfigRules": {
                    "providerModelRules": [{ "providerId": "local", "modelId": "m1" }],
                    "manualProviderModelRules": []
                }
            }
        });
        let listed = list_zcode(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], "local/m1");
        assert_eq!(listed[0]["apiKeyMasked"], mask_key("sk-local"));

        save_zcode(
            &mut root,
            &json!({ "id": "local/m2", "provider": "local", "url": "https://local/v1" }),
        )
        .unwrap();
        assert_eq!(list_zcode(&root).len(), 2);
        delete_zcode(&mut root, &["local/m1".into()]);
        assert_eq!(list_zcode(&root).len(), 1);
        assert_eq!(list_zcode(&root)[0]["id"], "local/m2");
        assert!(root.pointer("/config/modelConfigRules/providerModelRules").unwrap().as_array().unwrap().is_empty());
    }

    #[test]
    fn toml_and_yaml_roundtrip() {
        let toml_text = "[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://a/v1\"\n";
        let root = read_tree(Path::new("unused.toml"), Format::Toml).unwrap();
        let _ = toml_text;
        assert!(root.is_object());
        let value = json!({ "model_providers": { "custom": { "name": "custom", "base_url": "https://a/v1" } } });
        let toml_v: toml::Value = toml::Value::try_from(&value).unwrap();
        let out = toml::to_string_pretty(&toml_v).unwrap();
        assert!(out.contains("[model_providers.custom]"));
        assert!(out.contains("base_url"));
        let yaml = serde_yaml::to_string(&value).unwrap();
        let back: Value = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(back["model_providers"]["custom"]["base_url"], "https://a/v1");
    }
}
