//! Chromium / Electron Safe Storage 加解密（`state.vscdb` secret 注入）。
//!
//! 把账号会话 JSON 加密写入 `state.vscdb` 的 `ItemTable`，键形如
//! `secret://{"extensionId":"<ext>","key":"<key>"}`。CodeBuddy IDE（国内版 / 国际版）
//! 与 VS Code 的 CodeBuddy 插件（`tencent-cloud.coding-copilot`）共用这一套流程，
//! 差异（数据目录 / secret key / 系统密钥环名称）收敛在 [`VscodeSafeStorageTarget`]。
//!
//! 加密模型对齐 Chromium Safe Storage：
//! - Windows：Local State `os_crypt.encrypted_key` + DPAPI → AES-256-GCM `v10`
//! - macOS：Keychain「<app> Safe Storage」→ PBKDF2-SHA1(1003) → AES-128-CBC `v10`
//! - Linux：`secret-tool`（若已安装）→ PBKDF2-SHA1(1) → AES-128-CBC `v11`，
//!   否则退回 Chromium 固定 peanuts 密钥 `v10`

use std::path::{Path, PathBuf};

#[cfg(not(target_os = "windows"))]
use aes::Aes128;
#[cfg(target_os = "windows")]
use aes_gcm::aead::generic_array::GenericArray;
#[cfg(target_os = "windows")]
use aes_gcm::aead::{Aead, AeadCore, OsRng};
#[cfg(target_os = "windows")]
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
#[cfg(target_os = "windows")]
use base64::{engine::general_purpose, Engine as _};
#[cfg(not(target_os = "windows"))]
use cbc::cipher::block_padding::Pkcs7;
#[cfg(not(target_os = "windows"))]
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
#[cfg(not(target_os = "windows"))]
use pbkdf2::pbkdf2_hmac;
use rusqlite::{Connection, OpenFlags};
#[cfg(not(target_os = "windows"))]
use sha1::Sha1;

#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{LocalFree, HLOCAL};
#[cfg(target_os = "windows")]
use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

#[cfg(not(target_os = "windows"))]
type Aes128CbcEnc = cbc::Encryptor<Aes128>;
#[cfg(not(target_os = "windows"))]
type Aes128CbcDec = cbc::Decryptor<Aes128>;

const V10_PREFIX: &[u8] = b"v10";
#[cfg(not(target_os = "windows"))]
const V11_PREFIX: &[u8] = b"v11";
#[cfg(not(target_os = "windows"))]
const CBC_IV: [u8; 16] = [b' '; 16];
#[cfg(not(target_os = "windows"))]
const SALT: &[u8] = b"saltysalt";

/// CodeBuddy 系扩展共用的 marketplace 扩展 id（secret key 中的 `extensionId`）。
pub const SECRET_EXTENSION_ID: &str = "tencent-cloud.coding-copilot";
/// CodeBuddy IDE 国内版（CodeBuddy CN）的 secret key。
pub const CN_SECRET_KEY: &str = "planning-genie.new.accessTokencn";
/// CodeBuddy IDE 国际版（CodeBuddy）的 secret key。
pub const INTL_SECRET_KEY: &str = "planning-genie.new.accessToken";

/// 一个基于 Electron / Chromium Safe Storage 的应用目标描述符。
pub struct VscodeSafeStorageTarget {
    /// 数据根目录解析函数；返回 `None` 表示当前平台无法定位。
    pub data_dir_resolver: fn() -> Option<PathBuf>,
    /// 目标展示名（用于错误文案）。
    pub display_name: &'static str,
    /// secret key 中的 `extensionId` 字段。
    pub secret_item_prefix_extension_id: &'static str,
    /// secret key 中的 `key` 字段。
    pub secret_key: &'static str,
    /// macOS Keychain 通用密码服务名。
    #[cfg_attr(windows, allow(dead_code))]
    pub macos_keychain_service: &'static str,
    /// Linux 密钥环应用名候选（按顺序尝试）。
    #[cfg_attr(windows, allow(dead_code))]
    pub linux_secret_tool_app_names: &'static [&'static str],
}

/// CodeBuddy IDE 国内版（CodeBuddy CN）目标。
pub const CODEBUDDY_CN_TARGET: VscodeSafeStorageTarget = VscodeSafeStorageTarget {
    data_dir_resolver: codebuddy_cn_data_dir,
    display_name: "CodeBuddy CN",
    secret_item_prefix_extension_id: SECRET_EXTENSION_ID,
    secret_key: CN_SECRET_KEY,
    macos_keychain_service: "CodeBuddy CN Safe Storage",
    linux_secret_tool_app_names: &[
        "CodeBuddy CN",
        "codebuddy cn",
        "codebuddy-cn",
        "codebuddycn",
    ],
};

/// CodeBuddy IDE 国际版（CodeBuddy）目标。
pub const CODEBUDDY_INTL_TARGET: VscodeSafeStorageTarget = VscodeSafeStorageTarget {
    data_dir_resolver: codebuddy_intl_data_dir,
    display_name: "CodeBuddy",
    secret_item_prefix_extension_id: SECRET_EXTENSION_ID,
    secret_key: INTL_SECRET_KEY,
    macos_keychain_service: "CodeBuddy Safe Storage",
    linux_secret_tool_app_names: &["CodeBuddy", "codebuddy"],
};

/// CodeBuddy 桌面 IDE 档位：国内 CN 与国际版共用加密流程，目录 / secret key 不同。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeBuddyIdeFlavor {
    Cn,
    Intl,
}

impl CodeBuddyIdeFlavor {
    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Intl => "intl",
        }
    }

    pub fn product_label(self) -> &'static str {
        match self {
            Self::Cn => "CodeBuddy CN",
            Self::Intl => "CodeBuddy",
        }
    }

    pub fn target(self) -> &'static VscodeSafeStorageTarget {
        match self {
            Self::Cn => &CODEBUDDY_CN_TARGET,
            Self::Intl => &CODEBUDDY_INTL_TARGET,
        }
    }

    pub fn data_dir(self) -> Option<PathBuf> {
        codebuddy_ide_data_dir(self)
    }

    pub fn state_db_path(self) -> Option<PathBuf> {
        state_db_path_for(self.target())
    }
}

/// CodeBuddy 桌面 IDE 数据目录（Windows: `%APPDATA%\<产品名>`）。
pub fn codebuddy_ide_data_dir(flavor: CodeBuddyIdeFlavor) -> Option<PathBuf> {
    let name = flavor.product_label();
    #[cfg(target_os = "macos")]
    {
        Some(crate::platforms::workbuddy::paths::home_dir().join("Library/Application Support").join(name))
    }
    #[cfg(target_os = "windows")]
    {
        dirs::data_dir().map(|d| d.join(name))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        dirs::config_dir().map(|d| d.join(name))
    }
}

pub fn codebuddy_cn_data_dir() -> Option<PathBuf> {
    codebuddy_ide_data_dir(CodeBuddyIdeFlavor::Cn)
}

pub fn codebuddy_intl_data_dir() -> Option<PathBuf> {
    codebuddy_ide_data_dir(CodeBuddyIdeFlavor::Intl)
}

/// 指定目标的 `state.vscdb` 路径。
pub fn state_db_path_for(target: &VscodeSafeStorageTarget) -> Option<PathBuf> {
    (target.data_dir_resolver)().map(|d| d.join("User").join("globalStorage").join("state.vscdb"))
}

/// 构造指定目标的 ItemTable 完整 key。
pub fn secret_storage_item_key_for(target: &VscodeSafeStorageTarget) -> String {
    format!(
        r#"secret://{{"extensionId":"{}","key":"{}"}}"#,
        target.secret_item_prefix_extension_id, target.secret_key
    )
}

/// 只读探测：只返回已存在的 `state.vscdb` 候选路径，不创建任何目录或文件。
fn find_existing_state_db_path(root: &Path) -> Option<PathBuf> {
    [
        root.join("User").join("globalStorage").join("state.vscdb"),
        root.join("globalStorage").join("state.vscdb"),
        root.join("state.vscdb"),
    ]
    .into_iter()
    .find(|path| path.exists())
}

/// 解析指定目标的 `state.vscdb` 路径；优先返回已存在的候选，否则准备首选路径（会建目录）。
pub fn resolve_state_db_path_for(
    target: &VscodeSafeStorageTarget,
    user_data_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let root = match user_data_dir {
        Some(p) => p.to_path_buf(),
        None => (target.data_dir_resolver)()
            .ok_or_else(|| format!("无法定位 {} 数据目录", target.display_name))?,
    };
    let candidates = [
        root.join("User").join("globalStorage").join("state.vscdb"),
        root.join("globalStorage").join("state.vscdb"),
        root.join("state.vscdb"),
    ];
    if let Some(path) = candidates.iter().find(|p| p.exists()) {
        return Ok(path.clone());
    }
    let preferred = candidates[0].clone();
    if let Some(parent) = preferred.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 globalStorage 失败: {e}"))?;
    }
    Ok(preferred)
}

fn data_root_from_db(db_path: &Path) -> Result<&Path, String> {
    db_path
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .ok_or_else(|| format!("无法从 db 路径推断数据目录: {}", db_path.display()))
}

fn decode_buffer_data(buffer: &serde_json::Value) -> Result<Vec<u8>, String> {
    let data_arr = buffer["data"]
        .as_array()
        .ok_or_else(|| "Secret data is not in Buffer format".to_string())?;
    let mut bytes = Vec::with_capacity(data_arr.len());
    for (idx, v) in data_arr.iter().enumerate() {
        let n = v
            .as_u64()
            .ok_or_else(|| format!("Secret data element at index {idx} is not an integer"))?;
        if n > 255 {
            return Err(format!(
                "Secret data element at index {idx} is out of range ({n} > 255)"
            ));
        }
        bytes.push(n as u8);
    }
    Ok(bytes)
}

fn encode_secret_buffer(encrypted: Vec<u8>) -> Result<String, String> {
    let buffer_json = serde_json::json!({
        "type": "Buffer",
        "data": encrypted
    });
    serde_json::to_string(&buffer_json).map_err(|e| format!("Failed to serialize Buffer: {e}"))
}

fn detect_prefix(encrypted: &[u8]) -> Option<&'static str> {
    if encrypted.starts_with(V10_PREFIX) {
        Some("v10")
    } else if cfg!(not(target_os = "windows")) && encrypted.starts_with(b"v11") {
        Some("v11")
    } else {
        None
    }
}

#[cfg(not(target_os = "windows"))]
fn pbkdf2_sha1_key(password: &str, iterations: u32) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2_hmac::<Sha1>(password.as_bytes(), SALT, iterations, &mut key);
    key
}

#[cfg(not(target_os = "windows"))]
fn decrypt_cbc_prefixed(
    encrypted: &[u8],
    expected_prefix: &[u8],
    key: &[u8; 16],
) -> Result<Vec<u8>, String> {
    if !encrypted.starts_with(expected_prefix) {
        return Err(format!(
            "Unexpected ciphertext prefix: {:?}",
            &encrypted[..encrypted.len().min(3)]
        ));
    }
    let raw = &encrypted[expected_prefix.len()..];
    let cipher = Aes128CbcDec::new_from_slices(key, &CBC_IV)
        .map_err(|e| format!("Failed to init AES-CBC decryptor: {e}"))?;
    let mut buf = raw.to_vec();
    let plain = cipher
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .map_err(|e| format!("AES-CBC decryption failed: {e}"))?
        .to_vec();
    Ok(plain)
}

#[cfg(not(target_os = "windows"))]
fn encrypt_cbc_prefixed(
    prefix: &[u8],
    key: &[u8; 16],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    let cipher = Aes128CbcEnc::new_from_slices(key, &CBC_IV)
        .map_err(|e| format!("Failed to init AES-CBC encryptor: {e}"))?;
    let mut buf = plaintext.to_vec();
    let msg_len = buf.len();
    let pad_len = 16 - (msg_len % 16);
    buf.resize(msg_len + pad_len, 0);
    let ciphertext = cipher
        .encrypt_padded_mut::<Pkcs7>(&mut buf, msg_len)
        .map_err(|e| format!("AES-CBC encryption failed: {e}"))?
        .to_vec();
    let mut result = Vec::with_capacity(prefix.len() + ciphertext.len());
    result.extend_from_slice(prefix);
    result.extend_from_slice(&ciphertext);
    Ok(result)
}

/// 运行命令并取 trim 后的 stdout（带超时兜底）。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_command_get_trimmed(program: &str, args: &[&str], timeout_secs: u64) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

#[cfg(target_os = "macos")]
fn get_macos_safe_storage_password(service: &str) -> Result<String, String> {
    run_command_get_trimmed(
        "security",
        &["find-generic-password", "-w", "-s", service],
        10,
    )
    .ok_or_else(|| {
        format!("无法从 Keychain 读取「{service}」密码。请先手动打开对应应用并登录一次。")
    })
}

#[cfg(target_os = "linux")]
const LINUX_V10_KEY: [u8; 16] = [
    0xfd, 0x62, 0x1f, 0xe5, 0xa2, 0xb4, 0x02, 0x53, 0x9d, 0xfa, 0x14, 0x7c, 0xa9, 0x27, 0x27, 0x78,
];
#[cfg(target_os = "linux")]
const LINUX_EMPTY_KEY: [u8; 16] = [
    0xd0, 0xd0, 0xec, 0x9c, 0x7d, 0x77, 0xd4, 0x3a, 0xc5, 0x41, 0x87, 0xfa, 0x48, 0x18, 0xd1, 0x7f,
];

#[cfg(target_os = "linux")]
fn get_linux_v11_key(app_names: &[&str]) -> Option<[u8; 16]> {
    for app in app_names {
        if let Some(password) =
            run_command_get_trimmed("secret-tool", &["lookup", "application", app], 10)
        {
            return Some(pbkdf2_sha1_key(&password, 1));
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn linux_v11_key_error(target: &VscodeSafeStorageTarget) -> String {
    format!(
        "无法从系统密钥环读取「{}」的登录凭据密钥（v11）。请确认已安装 secret-tool 且密钥环已解锁，并先用 {} 手动登录一次。",
        target.display_name, target.display_name
    )
}

#[cfg(target_os = "windows")]
fn get_local_state_path(data_root: &Path) -> Result<PathBuf, String> {
    let path = data_root.join("Local State");
    if path.exists() {
        Ok(path)
    } else {
        Err(format!("未找到 Local State: {}", path.display()))
    }
}

#[cfg(target_os = "windows")]
fn dpapi_decrypt(encrypted: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: encrypted.len() as u32,
            pbData: encrypted.as_ptr() as *mut u8,
        };
        let mut data_out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        CryptUnprotectData(&data_in, None, None, None, None, 0, &mut data_out)
            .map_err(|e| format!("DPAPI CryptUnprotectData failed: {e}"))?;
        if data_out.pbData.is_null() || data_out.cbData == 0 {
            return Err("DPAPI returned empty data".to_string());
        }
        let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
        let result = slice.to_vec();
        let _ = LocalFree(HLOCAL(data_out.pbData as _));
        Ok(result)
    }
}

#[cfg(target_os = "windows")]
fn get_windows_encryption_key(data_root: &Path) -> Result<Vec<u8>, String> {
    let local_state = get_local_state_path(data_root)?;
    let text =
        std::fs::read_to_string(&local_state).map_err(|e| format!("读取 Local State 失败: {e}"))?;
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("解析 Local State 失败: {e}"))?;
    let encrypted_key_b64 = json["os_crypt"]["encrypted_key"]
        .as_str()
        .ok_or_else(|| "Local State 缺少 os_crypt.encrypted_key".to_string())?;
    let encrypted_key_bytes = general_purpose::STANDARD
        .decode(encrypted_key_b64)
        .map_err(|e| format!("Base64 decode failed for encrypted_key: {e}"))?;
    if encrypted_key_bytes.len() < 6 {
        return Err("encrypted_key data too short".to_string());
    }
    let prefix = String::from_utf8_lossy(&encrypted_key_bytes[..5]);
    if prefix != "DPAPI" {
        return Err(format!("encrypted_key prefix is not DPAPI, got: {prefix}"));
    }
    dpapi_decrypt(&encrypted_key_bytes[5..])
}

#[cfg(target_os = "windows")]
fn decrypt_windows_gcm_v10(key: &[u8], encrypted: &[u8]) -> Result<Vec<u8>, String> {
    if encrypted.len() < 31 {
        return Err("ciphertext too short for AES-GCM".to_string());
    }
    if &encrypted[..3] != V10_PREFIX {
        return Err(format!(
            "Unexpected ciphertext prefix: {:?}",
            &encrypted[..3]
        ));
    }
    let nonce_bytes = &encrypted[3..15];
    let ciphertext = &encrypted[15..];
    let cipher = Aes256Gcm::new(GenericArray::from_slice(key));
    let nonce = Nonce::from_slice(nonce_bytes);
    cipher
        .decrypt(nonce, ciphertext)
        .map_err(|e| format!("AES-GCM decryption failed: {e}"))
}

#[cfg(target_os = "windows")]
fn encrypt_windows_gcm_v10(key: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new(GenericArray::from_slice(key));
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .map_err(|e| format!("AES-GCM encryption failed: {e}"))?;
    let mut result = Vec::with_capacity(3 + nonce.len() + ciphertext.len());
    result.extend_from_slice(V10_PREFIX);
    result.extend_from_slice(&nonce);
    result.extend_from_slice(&ciphertext);
    Ok(result)
}

fn decrypt_secret_payload(
    encrypted: &[u8],
    data_root: &Path,
    target: &VscodeSafeStorageTarget,
) -> Result<Vec<u8>, String> {
    #[cfg(target_os = "windows")]
    {
        let _ = target;
        let key = get_windows_encryption_key(data_root)?;
        decrypt_windows_gcm_v10(&key, encrypted)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = data_root;
        let password = get_macos_safe_storage_password(target.macos_keychain_service)?;
        let key = pbkdf2_sha1_key(&password, 1003);
        decrypt_cbc_prefixed(encrypted, V10_PREFIX, &key)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = data_root;
        match detect_prefix(encrypted) {
            Some("v11") => {
                let key = get_linux_v11_key(target.linux_secret_tool_app_names)
                    .ok_or_else(|| linux_v11_key_error(target))?;
                decrypt_cbc_prefixed(encrypted, V11_PREFIX, &key)
                    .or_else(|_| decrypt_cbc_prefixed(encrypted, V11_PREFIX, &LINUX_EMPTY_KEY))
            }
            Some("v10") => decrypt_cbc_prefixed(encrypted, V10_PREFIX, &LINUX_V10_KEY)
                .or_else(|_| decrypt_cbc_prefixed(encrypted, V10_PREFIX, &LINUX_EMPTY_KEY)),
            _ => Err(format!(
                "Unsupported Linux ciphertext prefix: {:?}",
                &encrypted[..encrypted.len().min(3)]
            )),
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (encrypted, data_root, target);
        Err("Unsupported platform".to_string())
    }
}

fn encrypt_secret_payload(
    plaintext: &[u8],
    preferred_prefix: Option<&str>,
    data_root: &Path,
    target: &VscodeSafeStorageTarget,
) -> Result<Vec<u8>, String> {
    #[cfg(target_os = "windows")]
    {
        let _ = (preferred_prefix, target);
        let key = get_windows_encryption_key(data_root)?;
        encrypt_windows_gcm_v10(&key, plaintext)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (preferred_prefix, data_root);
        let password = get_macos_safe_storage_password(target.macos_keychain_service)?;
        let key = pbkdf2_sha1_key(&password, 1003);
        encrypt_cbc_prefixed(V10_PREFIX, &key, plaintext)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = data_root;
        let target_prefix = if let Some(prefix) = preferred_prefix {
            prefix
        } else if get_linux_v11_key(target.linux_secret_tool_app_names).is_some() {
            "v11"
        } else {
            "v10"
        };
        if target_prefix == "v11" {
            let key = get_linux_v11_key(target.linux_secret_tool_app_names)
                .ok_or_else(|| linux_v11_key_error(target))?;
            return encrypt_cbc_prefixed(V11_PREFIX, &key, plaintext);
        }
        encrypt_cbc_prefixed(V10_PREFIX, &LINUX_V10_KEY, plaintext)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (plaintext, preferred_prefix, data_root, target);
        Err("Unsupported platform".to_string())
    }
}

fn decode_secret_storage_value(
    raw_value: &str,
    data_root: &Path,
    target: &VscodeSafeStorageTarget,
) -> Result<String, String> {
    let parsed: serde_json::Value = match serde_json::from_str(raw_value) {
        Ok(value) => value,
        Err(_) => return Ok(raw_value.to_string()),
    };
    if parsed.get("data").is_some() {
        let encrypted_bytes = decode_buffer_data(&parsed)?;
        let decrypted = decrypt_secret_payload(&encrypted_bytes, data_root, target)?;
        return String::from_utf8(decrypted)
            .map_err(|e| format!("Decrypted data is not valid UTF-8: {e}"));
    }
    if let Some(value) = parsed.as_str() {
        return Ok(value.to_string());
    }
    Ok(raw_value.to_string())
}

/// 读取并解密指定目标的 secret（明文 JSON 字符串）。
///
/// 只读探测：db 不存在时返回 `Ok(None)`，绝不创建目录或文件。
pub fn read_secret_for(
    target: &VscodeSafeStorageTarget,
    user_data_dir: Option<&Path>,
) -> Result<Option<String>, String> {
    let root = match user_data_dir {
        Some(p) => p.to_path_buf(),
        None => (target.data_dir_resolver)()
            .ok_or_else(|| format!("无法定位 {} 数据目录", target.display_name))?,
    };
    let Some(db_path) = find_existing_state_db_path(&root) else {
        return Ok(None);
    };
    let data_root = data_root_from_db(&db_path)?.to_path_buf();
    let conn = Connection::open(&db_path).map_err(|e| format!("打开 state.vscdb 失败: {e}"))?;
    let key = secret_storage_item_key_for(target);
    let raw_value: Option<String> = match conn.query_row(
        "SELECT value FROM ItemTable WHERE key = ?1",
        [key.as_str()],
        |row| row.get(0),
    ) {
        Ok(value) => Some(value),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(err) => return Err(format!("查询 {} secret 失败: {err}", target.display_name)),
    };
    match raw_value {
        Some(value) => decode_secret_storage_value(&value, &data_root, target).map(Some),
        None => Ok(None),
    }
}

/// 目标 `state.vscdb` 中是否存在该 secret 行（只读查询、不解密、不建文件）。
pub fn has_secret_row_for(
    target: &VscodeSafeStorageTarget,
    user_data_dir: Option<&Path>,
) -> Result<bool, String> {
    let root = match user_data_dir {
        Some(path) => path.to_path_buf(),
        None => match (target.data_dir_resolver)() {
            Some(dir) => dir,
            None => return Ok(false),
        },
    };
    let Some(db_path) = find_existing_state_db_path(&root) else {
        return Ok(false);
    };
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("打开 state.vscdb 失败: {e}"))?;
    let key = secret_storage_item_key_for(target);
    match conn.query_row(
        "SELECT 1 FROM ItemTable WHERE key = ?1 LIMIT 1",
        [key.as_str()],
        |row| row.get::<_, i64>(0),
    ) {
        Ok(_) => Ok(true),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
        Err(err) if is_missing_table_error(&err) => Ok(false),
        Err(err) => Err(format!("查询 {} secret 行失败: {err}", target.display_name)),
    }
}

fn is_missing_table_error(err: &rusqlite::Error) -> bool {
    err.to_string()
        .to_ascii_lowercase()
        .contains("no such table")
}

/// 加密并写入指定目标 secret，返回写入的 `state.vscdb` 路径。
pub fn inject_secret_for(
    target: &VscodeSafeStorageTarget,
    plaintext: &str,
    user_data_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let db_path = resolve_state_db_path_for(target, user_data_dir)?;
    let data_root = data_root_from_db(&db_path)?.to_path_buf();
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 state.vscdb 父目录失败: {e}"))?;
    }
    let conn = Connection::open(&db_path).map_err(|e| format!("打开 state.vscdb 失败: {e}"))?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS ItemTable (key TEXT PRIMARY KEY, value TEXT)",
        [],
    )
    .map_err(|e| format!("初始化 ItemTable 失败: {e}"))?;

    let db_key = secret_storage_item_key_for(target);
    let existing_prefix: Option<String> = match conn.query_row(
        "SELECT value FROM ItemTable WHERE key = ?",
        [db_key.as_str()],
        |row| row.get::<_, String>(0),
    ) {
        Ok(val) => serde_json::from_str::<serde_json::Value>(&val)
            .ok()
            .and_then(|parsed| decode_buffer_data(&parsed).ok())
            .and_then(|bytes| detect_prefix(&bytes).map(|s| s.to_string())),
        Err(_) => None,
    };

    let encrypted = encrypt_secret_payload(
        plaintext.as_bytes(),
        existing_prefix.as_deref(),
        &data_root,
        target,
    )?;
    let buffer_str = encode_secret_buffer(encrypted)?;
    conn.execute(
        "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?, ?)",
        rusqlite::params![db_key, buffer_str],
    )
    .map_err(|e| format!("写入 state.vscdb 失败: {e}"))?;

    // 写后校验：行存在且为 Buffer JSON
    let written: String = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?",
            [db_key.as_str()],
            |row| row.get(0),
        )
        .map_err(|e| format!("写后校验失败: {e}"))?;
    let parsed: serde_json::Value =
        serde_json::from_str(&written).map_err(|e| format!("写后校验 JSON 失败: {e}"))?;
    if parsed.get("type").and_then(|v| v.as_str()) != Some("Buffer") {
        return Err("写后校验失败：value 不是 Buffer".to_string());
    }
    Ok(db_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_key_matches_verified_format() {
        assert_eq!(
            secret_storage_item_key_for(&CODEBUDDY_CN_TARGET),
            r#"secret://{"extensionId":"tencent-cloud.coding-copilot","key":"planning-genie.new.accessTokencn"}"#
        );
        assert_eq!(
            secret_storage_item_key_for(&CODEBUDDY_INTL_TARGET),
            r#"secret://{"extensionId":"tencent-cloud.coding-copilot","key":"planning-genie.new.accessToken"}"#
        );
        assert_ne!(CN_SECRET_KEY, INTL_SECRET_KEY);
    }

    #[test]
    fn flavor_data_dirs_are_distinct() {
        let Some(cn) = codebuddy_cn_data_dir() else {
            return;
        };
        let Some(intl) = codebuddy_intl_data_dir() else {
            return;
        };
        let cn_s = cn.to_string_lossy();
        let intl_s = intl.to_string_lossy();
        assert!(cn_s.contains("CodeBuddy CN"), "cn dir: {cn_s}");
        assert!(
            intl_s.contains("CodeBuddy") && !intl_s.contains("CodeBuddy CN"),
            "intl dir: {intl_s}"
        );
    }

    #[test]
    fn buffer_encode_decode_roundtrip() {
        let bytes = vec![0u8, 1, 2, 127, 128, 255];
        let encoded = encode_secret_buffer(bytes.clone()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(parsed["type"], "Buffer");
        assert_eq!(decode_buffer_data(&parsed).unwrap(), bytes);
    }

    #[test]
    fn has_secret_row_detects_row_without_creating_files() {
        let dir =
            std::env::temp_dir().join(format!("nexum-secret-row-test-{}", uuid::Uuid::new_v4()));
        let db = dir.join("User").join("globalStorage").join("state.vscdb");

        // ① 库文件不存在 → false，且不得顺手创建目录/文件
        assert!(!has_secret_row_for(&CODEBUDDY_CN_TARGET, Some(&dir)).unwrap());
        assert!(!db.exists(), "只读探测不得创建 state.vscdb");
        let missing_root = dir.join("no-such-data-dir");
        assert!(!has_secret_row_for(&CODEBUDDY_CN_TARGET, Some(&missing_root)).unwrap());
        assert!(!missing_root.exists(), "只读探测不得创建数据目录");

        // ② 空库 → false，不报错
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        std::fs::write(&db, b"").unwrap();
        assert!(!has_secret_row_for(&CODEBUDDY_CN_TARGET, Some(&dir)).unwrap());

        // ③ 表存在但无该 key → false
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ItemTable (key, value) VALUES ('other', 'x')",
            [],
        )
        .unwrap();
        drop(conn);
        assert!(!has_secret_row_for(&CODEBUDDY_CN_TARGET, Some(&dir)).unwrap());

        // ④ 有该 key → true（值不可解密，证明只查存在性）
        let key = secret_storage_item_key_for(&CODEBUDDY_CN_TARGET);
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?1, 'not-a-ciphertext')",
            [key.as_str()],
        )
        .unwrap();
        drop(conn);
        assert!(has_secret_row_for(&CODEBUDDY_CN_TARGET, Some(&dir)).unwrap());

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn read_secret_probe_creates_nothing() {
        let base =
            std::env::temp_dir().join(format!("nexum-readonly-probe-{}", uuid::Uuid::new_v4()));
        for (label, target, root) in [
            ("cn/缺失", &CODEBUDDY_CN_TARGET, base.join("cn-missing")),
            ("intl/缺失", &CODEBUDDY_INTL_TARGET, base.join("intl-missing")),
        ] {
            assert_eq!(read_secret_for(target, Some(&root)).unwrap(), None, "{label}");
            assert!(!root.join("User").exists(), "{label}: 不得创建 User/");
            assert!(!root.join("state.vscdb").exists(), "{label}: 不得创建 state.vscdb");
        }
        std::fs::remove_dir_all(base).ok();
    }

    #[test]
    fn resolve_prefers_existing_candidate() {
        let dir =
            std::env::temp_dir().join(format!("nexum-path-test-{}", uuid::Uuid::new_v4()));
        let db = dir.join("User").join("globalStorage").join("state.vscdb");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        std::fs::write(&db, b"").unwrap();
        let resolved = resolve_state_db_path_for(&CODEBUDDY_CN_TARGET, Some(&dir)).unwrap();
        assert_eq!(resolved, db);
        std::fs::remove_dir_all(dir).ok();
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn cbc_roundtrip_with_known_password() {
        let key = pbkdf2_sha1_key("test-password", 1003);
        let plain = br#"{"token":"abc","accessToken":"uid+abc"}"#;
        let encrypted = encrypt_cbc_prefixed(V10_PREFIX, &key, plain).unwrap();
        assert!(encrypted.starts_with(V10_PREFIX));
        let decrypted = decrypt_cbc_prefixed(&encrypted, V10_PREFIX, &key).unwrap();
        assert_eq!(decrypted, plain);
    }
}
