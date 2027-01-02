//! 端口层：应用用例依赖的窄能力接口。具体平台在 `platforms` 中实现这些接口。

use crate::domain::error::AppError;
use crate::domain::session::{SessionKey, SessionSnapshot, WriteReport};

/// 平台定位与档位上下文。
#[derive(Debug, Clone, Default)]
pub struct PlatformContext {
    pub variant: Option<String>,
}

/// 会话发现能力。
pub trait SessionCatalog {
    fn scan(&self, ctx: &PlatformContext) -> Result<Vec<SessionKey>, AppError>;
}

/// 正文读取能力。
pub trait TranscriptReader {
    fn read_transcript(
        &self,
        ctx: &PlatformContext,
        key: &SessionKey,
    ) -> Result<Vec<crate::domain::session::SessionMessage>, AppError>;
}

/// 原生标题写入能力。
pub trait MetadataWriter {
    fn set_title(
        &self,
        ctx: &PlatformContext,
        key: &SessionKey,
        title: Option<&str>,
    ) -> Result<WriteReport, AppError>;
}

/// 原生工作目录写入能力。
pub trait WorkspaceWriter {
    fn set_workspace(
        &self,
        ctx: &PlatformContext,
        key: &SessionKey,
        workspace: &str,
    ) -> Result<WriteReport, AppError>;
}

/// 回收站能力：软删与恢复都由平台切片保证原始存储一致性。
pub trait TrashStore {
    fn delete(
        &self,
        ctx: &PlatformContext,
        keys: &[SessionKey],
        hard: bool,
    ) -> Result<WriteReport, AppError>;

    fn restore(
        &self,
        ctx: &PlatformContext,
        keys: &[SessionKey],
    ) -> Result<WriteReport, AppError>;
}

/// 跨平台迁入能力：目标格式的读写规则留在同一个平台切片。
pub trait SessionImporter {
    fn import(
        &self,
        ctx: &PlatformContext,
        snapshot: &SessionSnapshot,
    ) -> Result<WriteReport, AppError>;
}
