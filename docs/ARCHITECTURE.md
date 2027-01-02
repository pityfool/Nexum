# 后端架构与重构边界

本文记录 Nexum 后端从平铺模块迁移到模块化单体的当前边界。批次 0～3 已完成，后续批次继续沿用同一方向。

## 依赖方向

```text
Tauri commands
      ↓
application（用例聚合）
      ↓
domain + ports
      ↑
platforms（平台纵向切片）
      ↓
infrastructure（文件、SQLite、Zstd 等通用能力）
```

- `domain/` 只放平台身份、会话快照、写结果与错误类型。
- `ports/` 定义目录、正文、标题、工作目录、回收站、迁入等窄能力。
- `application/` 组合静态平台元数据与本机探测，不依赖具体会话实现。
- `platforms/` 按平台切片，切片内部处理自己的存储格式、版本差异和原生写回。
- `infrastructure/` 放跨平台复用的文件操作等基础能力。
- `providers.rs` 只保留兼容门面；静态平台元数据位于 `platforms/registry.rs`。

## 已迁移的试点

| 平台 | 位置 | 覆盖能力 |
|---|---|---|
| Claude Code / Qoder CLI 共用格式 | `platforms/agents/claude_code.rs` | JSONL 发现、正文、标题、工作目录与分桶搬移 |
| Codex | `platforms/agents/codex/` | rollout 明文/Zstd、附属索引、正文、标题、工作目录 |
| ZCode | `platforms/agents/zcode.rs` | SQLite 发现、正文、标题、工作目录、原生行删除 |

`agent_sessions.rs` 保留统一生命周期与兼容入口，上述平台调用均委托到对应切片。Codex 索引清理与恢复仍由旧引擎负责备份编排，索引本身的读写已位于 `codex/index.rs`。

`transcript.rs` 承载平台无关的正文解析、清洗、提问索引与分页；WorkBuddy 的 `sessions.rs` 不再拥有这些公共实现。

## 规模守卫

执行：

```bash
npm run arch:check
```

规则：

- 新 Rust 模块生产代码不超过 800 行；测试模块不计入生产规模。
- 既有超大文件使用只减不增预算，拆出职责后同步下调，预算增长直接失败。
- 注册表门面不得反向依赖应用查询、探测或具体会话实现。
- 领域层和端口层不得依赖平台实现或命令层。

当前尚未拆完的大文件仍在预算表内。批次 4 起继续迁出其余 Agent 平台、拆分 CodeBuddy 扩展/CLI 及 5.1 迁移，再收口空间、去重和跨平台迁移编排。
