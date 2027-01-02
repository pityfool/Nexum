//! 文件系统基础设施：原子写与文件/目录复制移动。

pub(crate) mod atomic;
pub(crate) mod store;

pub(crate) use atomic::{durable_write_bytes, durable_write_str};
pub(crate) use store::{copy_path, move_path, remove_path};
