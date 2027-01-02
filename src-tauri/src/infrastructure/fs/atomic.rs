//! 文件原子写与持久化辅助。

use std::io::Write;
use std::path::Path;

/// 写入临时文件 → fsync → rename，避免半写文件。
pub fn durable_write_str(path: &Path, content: &str) -> std::io::Result<()> {
    durable_write_bytes(path, content.as_bytes())
}

/// 二进制版本的原子写：临时文件 → fsync → rename。
pub fn durable_write_bytes(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let tmp = path.with_file_name(format!("{file_name}.tmp-{}", uuid::Uuid::new_v4().simple()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(content)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}
