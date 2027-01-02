use super::platform::SourceId;

/// 会话在某个来源内的稳定标识。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub source: SourceId,
    pub native_id: String,
}

/// 一条规范化消息。目标平台特有的扩展字段由目标导入器自行处理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMessage {
    pub role: String,
    pub text: String,
    pub timestamp: Option<i64>,
}

/// 跨平台迁移与导入使用的标准会话快照。
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    pub key: SessionKey,
    pub title: String,
    pub workspace: Option<String>,
    pub space_name: Option<String>,
    pub pinned: bool,
    pub pinned_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub model: Option<String>,
    pub messages: Vec<SessionMessage>,
}

/// 一次写操作的统一结果，保留备份路径与逐项问题明细。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteReport {
    pub changed: usize,
    pub failed: Vec<String>,
    pub warnings: Vec<String>,
    pub backup: Option<String>,
}
