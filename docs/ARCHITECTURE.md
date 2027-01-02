# 后端架构与重构边界

本文记录 Nexum 后端从平铺模块迁移到模块化单体的当前边界。批次 0～12 按同一依赖方向持续推进。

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
- `src-tauri/src/` 根目录只保留 `lib.rs` 与 `main.rs`，其余代码位于领域、应用、平台、基础设施与命令模块。
- 静态平台元数据位于 `platforms/registry.rs`，旧 `providers.rs` 门面已删除。

## 已迁移的平台切片

| 平台 | 位置 | 覆盖能力 |
|---|---|---|
| Claude Code / Qoder CLI 共用格式 | `platforms/agents/claude_code.rs` | JSONL 发现、正文、标题、工作目录与分桶搬移 |
| Codex | `platforms/agents/codex/` | rollout 明文/Zstd、附属索引、正文、标题、工作目录 |
| ZCode | `platforms/agents/zcode.rs` | SQLite 发现、正文、标题、工作目录、原生行删除 |
| Gemini CLI / GitHub Copilot CLI | `platforms/agents/gemini.rs`、`copilot.rs` | 扫描、正文、标题、工作目录 |
| Pi / Oh My Pi | `platforms/agents/pi.rs` | JSONL 会话树、正文、标题、工作目录 |
| OpenCode | `platforms/agents/opencode/` | JSON、SQLite v1/v2、标题、工作目录、原生删除 |
| OpenClaw / Hermes | `platforms/agents/openclaw.rs`、`hermes.rs` | SQLite/旧 JSONL、正文、标题、工作目录、原生删除 |
| MiniMax Code / Kimi Code | `platforms/agents/mcode.rs`、`kimi.rs` | 扫描、正文、标题、工作目录、原生删除 |
| DeepSeek Harness / Antigravity / Grok Build | `platforms/agents/dsh.rs`、`agy.rs`、`grok.rs` | 版本/压缩/会话树、正文、标题、工作目录 |

`application/sessions/agent_service.rs` 保留统一生命周期与兼容入口，16 个来源的扫描、正文、标题、工作目录和原生删除均委托到对应切片。Codex 索引清理与恢复由该服务负责备份编排，索引本身的读写位于 `codex/index.rs`。

CodeBuddy 平台切片位于 `platforms/codebuddy/`：路径、旧历史读取、5.1 JSONL 转换、索引、工作区、迁移、扩展会话 CRUD 与 CLI 会话编排均已拆出；扩展和 CLI 的列表/正文/更新/回收站/工作目录迁移入口由 `platforms/codebuddy/session_service.rs` 委托新模块。旧宿主重复实现和重复测试已清理，仅保留适配表、环境注入和公共入口。

空间级联、去重与跨平台迁移的生产路径通过 `application/session_gateway.rs` 访问会话引擎；这些用例不再直接判断 Agent / 工具引擎。

命令层已拆为 `commands/` 下的领域模块，旧命令名由根模块重导出保持兼容；所有返回错误的命令统一返回可序列化为字符串的结构化 `AppError`，前端 wire 契约保持原有字符串格式。

`domain/transcript.rs` 承载平台无关的正文解析、清洗、提问索引与分页；WorkBuddy 的 `platforms/workbuddy/sessions.rs` 不再拥有这些公共实现。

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

当前仍有 `platforms/workbuddy/spaces.rs` 的 WorkBuddy 业务、部分账号/模型模块处于只减不增预算内。后续继续拆分这些业务大文件，并细化 `AppError` 变体映射。
