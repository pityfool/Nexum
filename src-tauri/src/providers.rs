//! 兼容门面：平台静态元数据已迁移到 `platforms::registry`。
//! 新代码直接依赖平台注册表或应用层查询，不再从这里反向引用具体实现。

pub use crate::platforms::registry::*;
