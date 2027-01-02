//! 通用基础设施：不包含平台业务语义，可被平台切片与旧模块共同复用。

pub(crate) mod fs;
pub(crate) mod credentials;
pub(crate) mod hashing;
pub(crate) mod links;
pub(crate) mod net;
pub(crate) mod oauth2;
pub(crate) mod secure_storage;
pub(crate) mod sqlite;
pub(crate) mod system;
