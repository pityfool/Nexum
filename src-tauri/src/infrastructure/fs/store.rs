//! 文件与目录的复制、删除、跨卷移动。复制跳过符号链接，删除不跟随链接。

use std::path::Path;

pub(crate) fn remove_path(path: &Path) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("读取路径失败：{e}")),
    };
    if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
        std::fs::remove_dir_all(path).map_err(|e| format!("删除目录失败：{e}"))
    } else {
        std::fs::remove_file(path).map_err(|e| format!("删除文件失败：{e}"))
    }
}

pub(crate) fn copy_path(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(src).map_err(|e| format!("读取备份源失败：{e}"))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.file_type().is_dir() {
        std::fs::create_dir_all(dst).map_err(|e| format!("创建备份目录失败：{e}"))?;
        for entry in std::fs::read_dir(src).map_err(|e| format!("读取备份源目录失败：{e}"))? {
            let entry = entry.map_err(|e| format!("读取备份源目录失败：{e}"))?;
            copy_path(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建备份目录失败：{e}"))?;
        }
        std::fs::copy(src, dst).map_err(|e| format!("备份文件失败：{e}"))?;
        Ok(())
    }
}

pub(crate) fn move_path(src: &Path, dst: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(src).is_err() {
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目标目录失败：{e}"))?;
    }
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_path(src, dst)?;
            remove_path(src)
        }
    }
}
