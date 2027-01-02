//! 应用层：组合平台元数据、本机探测与用例，不把具体存储实现暴露给命令层。

pub(crate) mod platform_catalog;
pub(crate) mod migration;
pub(crate) mod session_gateway;
pub(crate) mod sessions;
pub(crate) mod spaces;
pub(crate) mod settings;
pub(crate) mod updates;
