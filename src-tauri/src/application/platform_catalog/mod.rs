use serde_json::{json, Value};

pub(crate) mod detect;

/// 平台列表：静态元数据由平台注册表提供，本机数据存在性由应用层补充。
pub(crate) fn platforms_payload() -> Value {
    let mut payload = crate::platforms::registry::metadata_payload();
    if let Some(platforms) = payload.get_mut("platforms").and_then(Value::as_array_mut) {
        for platform in platforms {
            let id = platform
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            platform["hasData"] = json!(detect::platform_has_data(&id));
        }
    }
    payload
}
