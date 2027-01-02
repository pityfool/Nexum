/// 产品入口身份（例如 `vscode-codebuddy`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlatformId(&'static str);

impl PlatformId {
    pub const fn new(value: &'static str) -> Self {
        Self(value)
    }

    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

/// 会话存储实现身份（例如 `vscode-ext`）。它与产品入口分开，避免把映射散落到业务分支。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceId(&'static str);

impl SourceId {
    pub const fn new(value: &'static str) -> Self {
        Self(value)
    }

    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

/// 平台档位（国内版、国际版、默认档位等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VariantId(&'static str);

impl VariantId {
    pub const fn new(value: &'static str) -> Self {
        Self(value)
    }

    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

/// 原始存储格式版本。版本只由对应平台的编解码器和迁移器解释。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StorageRevision(pub u32);
