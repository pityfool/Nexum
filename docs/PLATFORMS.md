# 多平台架构说明

Nexum 定位为「多 AI 智能体平台 · 账号、会话与空间管理面板」。当前接入 **21 个平台条目**
（`providers.rs` 与前端 `src/lib/platformManifest.ts` 镜像同一份清单）：

- **WorkBuddy**（国内版 / 国际版）：账号库、一键切换、数据归属迁移、去重、会话 / 空间 / 任务管理。
- **3 个 CodeBuddy 工具平台**（CodeBuddy IDE、CodeBuddy CLI、VS Code CodeBuddy 插件）：账号切换 + 会话管理（含去重）+ 空间管理。
- **16 个 AI 工具平台**（Claude Code、Codex、Gemini CLI、GitHub Copilot CLI、Qoder CLI、OpenCode、OpenClaw、
  Hermes、Pi、Oh My Pi、MiniMax Code、Kimi Code、DeepSeek Harness、Antigravity、Grok Build、ZCode）：
  统一的账号档案管理 + 会话管理（含去重）+ 空间管理（Antigravity 会话不保存工作目录，无空间管理、也不能改工作目录）。
- **Cursor**：`status: "planned"`，仅展示能力矩阵与数据位置占位页。

共 **20 个会话来源**（WorkBuddy + 3 个 CodeBuddy 工具来源 + 16 个 AI 工具来源）。

## 分层设计

```
前端（平台无关的页面复用层）
  ├─ 平台元数据：src/lib/platformManifest.ts（镜像后端清单：id / 会话来源 / agentTool / monogram / folderKey）
  ├─ 公共视图：SessionsView / SpacesView / AccountsView / SessionEditDialog / SessionDedupDialog / ScopeBarShell
  │    （只负责布局、加载 / 空态、搜索筛选、多选与确认弹窗，不写平台分支）
  ├─ 平台适配器：src/lib/adapters/*Adapter.ts（数据映射、CRUD 调用、全部确认 / 空态 / 提示文案）
  └─ 页面：AgentSessionsPage / ToolSessionsPage / WorkBuddy 页面、AgentAccountsPanel / AccountsPanel、ToolSpacesPage…

后端（Rust）
  ├─ platforms/registry.rs  平台静态注册表（唯一元数据来源：id / name / status / accounts / sessions /
  │                         session_source / agent_tool / variants / capabilities / locations）
  ├─ application/platform_catalog.rs  聚合注册表与本机数据探测，生成前端平台列表
  ├─ providers.rs       兼容门面，仅重导出平台注册表
  ├─ platforms/agents/  平台纵向切片：16 个来源的扫描、正文、标题、工作目录与原生删除均已迁出
  ├─ platforms/codebuddy/ CodeBuddy 路径、旧历史、5.1 JSONL、索引、工作区与迁移切片
  ├─ domain/ + ports/   领域类型、错误与窄能力接口
  ├─ infrastructure/    通用文件操作等基础设施
  ├─ transcript.rs      平台无关的正文解析、清洗、提问索引与分页
  ├─ agent_sessions.rs  剩余 AI 工具会话 CRUD 与统一生命周期
  ├─ agent_accounts（tool_accounts.rs） 16 个 AI 工具账号档案管理（捕获 / 当前识别 / 切换 / 备份）
  ├─ tool_sessions.rs   3 个 CodeBuddy 工具平台的会话 CRUD（ADAPTERS：vscode-ext / codebuddy-ide / codebuddy-cli）
  ├─ tool_spaces.rs     工具 / agent 平台空间管理（~/.nexum/tool-spaces.json）+ 空间级会话级联 CRUD
  ├─ spaces.rs           WorkBuddy 空间管理（数据库实体：sessions.space_id / space_folders）
  ├─ sessions.rs         WorkBuddy 会话读取；公共正文分页已移到 transcript.rs
  ├─ paths.rs            数据根 / 登录态路径解析
  ├─ auth_file.rs        登录态读写（WorkBuddy 按平台协议实现）
  ├─ accounts.rs         账号库（按 variant 分档）
  ├─ oauth.rs            OAuth 扫码登录（按平台登录协议实现）
  ├─ platform_models.rs 全平台原生模型管理（各 CLI/Agent 原生 JSON / TOML / YAML / .env 配置直改与批量操作）
  ├─ workbuddy_models.rs 自定义模型管理（WorkBuddy / VS Code CodeBuddy 插件共用 models.json：上游中转站 CRUD / 上游模型列表 / 连通测试）
  ├─ switch.rs           一键切换 / 切换并迁移（通用流程）
  ├─ migrate.rs          迁移执行（按平台数据模型实现）
  ├─ dedup.rs            WorkBuddy 按关联组 / 正文指纹去重
  ├─ session_dedup.rs    工具 / Agent 平台通用正文指纹去重（复用 transcript + delete 适配器）
  ├─ safe_storage.rs     Chromium / Electron Safe Storage 加解密
  ├─ tool_process.rs     跨平台进程枚举 / 优雅关闭 / 启动
  ├─ codebuddy_ide.rs    CodeBuddy IDE 检测与切换（国内版 / 国际版）
  ├─ codebuddy_cli.rs    CodeBuddy CLI 配置与切换（settings.json + 档位缓存）
  ├─ vscode_ext.rs       VS Code CodeBuddy 插件检测与切换（state.vscdb）
  └─ db.rs / fsutil.rs / settings.rs / updates.rs 等基础设施（时间戳、原子写、设置、更新检查）
```

**关键设计**：前端只依赖 `providers::platforms_payload()` 返回的元数据渲染，
不为每个平台写死 UI。新增平台后，侧边栏会自动出现入口，状态为 `supported`
时展示对应页面，为 `planned` 时展示占位页。

## 会话 / 空间管理层

- 会话与空间都是**对平台原始数据的 CRUD**（不是只读视图）：删除先进回收站可恢复，
  彻底删除前自动备份；约定见仓库根 `AGENTS.md` 与 `docs/SPACE_CRUD.md`。
- **回收站两种形态**（与适配器 `agentTrashMode` 一致）：
  - 文件型（Claude Code / Codex / Gemini CLI / Copilot CLI / Qoder CLI / Pi / Oh My Pi / Kimi Code /
    DeepSeek Harness / Grok Build 及旧版 OpenCode / OpenClaw / Hermes 文件）：软删把会话文件 / 目录移到
    `~/.nexum/trash/agent-sessions/<tool>/<sid>/`，恢复移回原位置。
  - SQLite 虚拟回收站（OpenCode / OpenClaw / Hermes 的 SQLite 会话，以及 MiniMax Code / ZCode）：
    软删只在 `~/.nexum/agent-sessions-state.json` 标记 `deletedAt`，不改动第三方数据库；彻底删除前先备份
    数据库文件，再清理库内记录并保留隐藏标记，避免被重新扫描出来。
  - 工具平台会话单独走 `tool_sessions` 回收站（扩展数据库 `deleted_at` / CLI 会话文件移入
    `~/.nexum/trash/tool-sessions-cli/`）。
- **工作目录 = 所属空间**：工具平台与 agent 平台都在通用 `SessionEditDialog` 的「所属空间」下拉里修改
  （弹窗结构与 WorkBuddy 对齐：标题 / 所属空间 / 置顶；空间绑定多个目录时，各目录以「空间名 · 目录名」作为
  该空间下的选项，不单独放工作目录输入框），保存时真正写回平台原始存储：工具平台走
  `toolSessionMigrateWorkspace`，agent 平台走 `agent_session_set_workspace`（各工具写回口径见
  `docs/SPACE_CRUD.md` 4.1）。
- **重命名优先原生写回**（`agent_session_set_title`）：13 个有标题字段的 AI 工具把标题写回各自原始存储
  （SQLite `title` 列 / JSON `title` / JSONL `custom-title` / `session_info` / `session_index.jsonl` 等，
  改写前备份，`title` 留空清除原生标题）；Gemini CLI / DeepSeek Harness / Antigravity 没有标题字段（标题由首条
  提问或目录名派生），与旧版 OpenClaw JSONL 一起退回 `~/.nexum/agent-sessions-state.json` 本地覆盖层。
  能力契约 `titleWrite: "native" | "overlay"` 随 `platforms_payload` 输出，前端 `agentTitleWriteMode` 镜像；
  写回口径表见 `docs/SPACE_CRUD.md` 4.2。置顶（`pin`）仍只保存在本地 state。
- 工具 / agent 平台的空间定义由 Nexum 维护（`~/.nexum/tool-spaces.json`），归属按会话工作目录
  （`workspace` / `projectDir`）用 `norm_dir` / `folderKey` 归一后精确匹配；**未归属任何空间的会话目录会在
  读取时自动登记为真实空间（名称取目录名），没有只读的「自动」分组，所有空间行都可编辑 / 删除 / 恢复，
  并与「编辑会话 → 所属空间」下拉同源**；**空间级 CRUD 级联作用于归属会话**：
  编辑空间目录会把因移除旧目录而失去归属的活跃会话逐条迁移到新目录（写回平台原始存储、改写前备份，
  全部成功才保存空间定义，避免旧目录残留成幽灵 / 重复空间）；软删空间连带移入活跃会话并记
  `cascaded_sessions`，恢复空间只恢复这一批，彻底删除空间先备份再硬删全部归属会话（全部干净才移除空间定义），
  合并重复空间（同名或同目录，按连通分量）的会话随目录自动归入保留空间。
  详见 [SPACE_CRUD.md](./SPACE_CRUD.md)。
- Antigravity（`agy`）的会话记录不含工作目录：会话页编辑弹窗禁用「所属空间」并提示，空间页以
  `blockedNotice` 说明空间管理不可用，标题与置顶仍可修改。

## 平台注册表

`src-tauri/src/platforms/registry.rs` 中的 `PlatformDef` 是唯一静态入口；`providers.rs` 只保留兼容重导出：

```rust
struct PlatformDef {
    id: &'static str,             // 稳定标识，前后端约定
    name: &'static str,           // 展示名
    tagline: &'static str,        // 一句话定位
    status: &'static str,         // "supported" | "planned"
    accounts: bool,               // 是否管理 / 切换账号
    sessions: bool,               // 是否管理会话
    session_source: &'static str, // 会话来源（如 vscode-codebuddy → vscode-ext）
    agent_tool: bool,             // 是否走 agent_sessions 引擎（16 个 AI 工具）
    variants: Vec<(&'static str, &'static str)>,   // 档位，如 国内版/国际版
    capabilities: Vec<(&'static str, bool)>,       // 能力矩阵（必须与实现一致）
    locations: Vec<(&'static str, &'static str)>,  // 数据/配置位置
}
```

`metadata_payload()` 生成静态字段，`application::platform_catalog::platforms_payload()` 再补充本机 `hasData`；
`supported` 布尔值由 `status` 推导，`titleWrite`（agent 平台为 `"native"` / `"overlay"`，非 agent 平台为
`null`）由注册表的 `title_write_mode()` 直接声明，前端镜像为 `platformManifest.ts::agentTitleWriteMode`。
**能力矩阵必须如实**：

- 19 个工具 / agent 平台都声明「空间管理（工作目录归属 / 级联会话）」；
- 15 个 AI 工具声明「修改工作目录（改写原始会话存储）」，Antigravity 标为 `false`；
- 只有扫描结果真有 `resumeCommand` 的工具才声明「复制恢复命令 = true」；OpenClaw / Hermes /
  DeepSeek Harness / ZCode 没有可复制命令，标为 `false`。
- `providers.rs::tests::capability_matrix_matches_space_workspace_and_resume_reality` 守护以上口径。

## 图标与回退策略

`src/components/brand.tsx::PlatformGlyph` 的优先级：

1. `PLATFORM_LOGO` 中的本地官方图标资源（`src/assets/platforms/`）；
2. 内联官方字形 SVG（Codex、Qoder CLI、GitHub Copilot CLI、VS Code 插件）；
3. **双字母缩写块回退**（`platformManifest.ts::platformMonogram`）。

Pi、Oh My Pi、Kimi Code、Grok Build 暂无官方图标素材，**不在仓库里伪造 logo**，统一走第 3 档双字母回退；
`tests/platformManifest.test.ts` 断言所有平台都有非空 monogram。新增平台若没有官方素材，只需填 `monogram`。

## 接入一个新平台的步骤

### 第 0 步：确定走哪条引擎

| 平台类型 | 典型例子 | 接入位置 |
|---|---|---|
| AI 工具应用（最常见） | Claude Code / Codex / ZCode… | `agent_sessions.rs`（`TOOLS` + `ADAPTERS`）+ `tool_accounts.rs` + `tool_spaces.rs` 自动级联 |
| CodeBuddy 系工具平台 | IDE / CLI / VS Code 插件 | `tool_sessions.rs` 的 `ADAPTERS` + `tool_spaces.rs` |
| 独立账号主库平台 | WorkBuddy | `spaces.rs` / `sessions.rs` / `accounts.rs` 等专用模块 |

### 第 1 步：确认原始存储（只读探测，不靠猜测）

在动代码前摸清：各系统 / 环境变量下的数据根目录；会话主键、标题、时间、工作目录字段；存储介质
（JSONL / JSON / YAML / SQLite）及 SQLite 表名列名；删除是删文件还是删库行、有无虚拟回收站；
是否按工作目录分桶（改目录要搬文件）；账号 / 凭据文件清单。这一步决定 `Scanned` 或工具会话行模型能否填全。

### 第 2 步：前后端同步注册清单（各加一行）

1. `src-tauri/src/providers.rs::all_platforms()` 加一条 `PlatformDef`：`accounts` / `sessions` /
   `session_source` / `agent_tool` / `variants` / `capabilities` / `locations` 全部如实填写，
   新能力尚未实现时先 `status: "planned"`。
2. `src/lib/platformManifest.ts` 在对应数组加一条 `PlatformMeta`（`id`、`name`、`dataPath`、
   `sessionSource`、`agentTool`、`accounts`、`toolSessions`、`monogram`）。前后端清单必须一致，
   `providers.rs` 与 `platformManifest.test.ts` 会守护。
3. `src/components/brand.tsx` 可选：有官方素材就放 `src/assets/platforms/` 并登记 `PLATFORM_LOGO`，
   没有就只填 `monogram` 走统一回退。

### 第 3 步：在会话引擎里实现适配

- **AI 工具（`agent_sessions.rs`）**：
  1. `AgentEnv` 加根目录字段（`real()` 读环境变量 / 家目录；测试用 `AgentEnv::at` 指到临时目录）；
  2. 写 `scan_<tool>`：产出 `Scanned { tool, sid, raw_title, project_dir, created_at, last_active_at,
     resume_command, read_path, move_paths }`（`move_paths` 用于回收站 / 恢复 / 备份 / 改目录搬移）；
  3. 写 `load_<tool>_ad` 把原始消息统一成 `{ role, text, ts }` 列表；
  4. 写删除逻辑：文件型直接 `del_none`（由通用文件回收站接管），SQLite 型实现 `delete_native_rows` 的库内清理；
  5. 在 `TOOLS` 加 `ToolDef`，在 `ADAPTERS` 加一行 `AgentAdapter { id, scan, load, delete_native }`；
  6. 在 `apply_workspace_change` 的 `match s.tool` 加分支写 `apply_<tool>_workspace`：真正改写原始存储里的
     工作目录字段；按目录分桶的工具同步搬会话文件（先预检目标冲突再改写 / 搬移）；没有工作目录字段的平台返回
     明确错误并在前端禁用字段。SQLite 写列 0 行命中 / 文件字段缺失时必须报错，不静默成功；
  7. 有原生标题字段时，在 `apply_title_change` 加分支写 `apply_<tool>_title`（非空标题写回、空标题清除），
     同步 `title_write_mode`（`native`）与 `platformManifest.ts` 的 `titleWrite`；没有标题字段就登记为 `overlay`，
     由 `set_title` 自动写本地覆盖层；
  8. 如有本地凭据文件，在 `tool_accounts.rs` 登记账号文件清单；没有就保持 `accounts: false`。

- **CodeBuddy 工具平台（`tool_sessions.rs`）**：在 `ADAPTERS` 加一行 `ToolAdapter { source, label, segment,
  list, transcript, update, delete, restore, migrate }`，按 [SPACE_CRUD.md](./SPACE_CRUD.md) 返回
  `{ changed, failed?, warnings?, backup? }` 口径；空间级 CRUD 自动按 `platform_id` 分派，无需改 `tool_spaces.rs`。

### 第 4 步：命令与前端 API

如果沿用现有引擎，**通常不需要新增命令**：`agent_sessions_list` / `agent_session_update` /
`agent_session_set_title` / `agent_session_set_workspace` / `agent_sessions_delete` / `agent_sessions_restore` 等按 `tool` 参数自动分派，
前端 `AgentSessionsPage` + `agentSessionAdapter` 已通用（并会自动带出活跃空间做归属匹配，未归属目录会被 `tool_spaces::list` 自动登记为真实空间）。
只有出现引擎没有的新能力时，才在 `commands.rs` 新增 `#[tauri::command]` → `lib.rs::invoke_handler` 注册 →
`api.ts` 加封装与返回类型 → 适配器里调用；不要在页面写 `if (platform === …)`。

### 第 5 步：测试与文档

- **Rust 单测**：全部用临时目录构造样本，不碰真实用户目录；覆盖扫描 / 排序 / 正文解析 / 删除与恢复 /
  彻底删除备份 / 改工作目录写回（含搬桶、冲突预检、0 命中报错、归一后 `unchanged`）。
- **前端单测**：`tests/platformManifest.test.ts` 改平台数量断言；新增 / 调整适配器文案与分支时补
  `tests/adapters.test.ts`（含虚拟回收站确认文案）。
- **文档**：`docs/PLATFORMS.md`（本文件：平台清单、能力、数据位置）、`docs/SPACE_CRUD.md` 4.1 / 4.2 节写回口径表、
  `README.md` 支持状态表、`CHANGELOG.md`、`AGENTS.md` 基线数字；`providers.rs` 的 `capabilities` /
  `locations` 同步真实口径。
- **回归**：`cargo test --lib`、`cargo check --all-targets`、`npx tsc --noEmit`、`npm test`、`npm run build`。

## 各平台数据位置（实现口径）

| 平台 | 配置 / 账号位置 | 会话 / 主数据位置 | 空间 / 回收站备注 |
|---|---|---|---|
| WorkBuddy（国内版） | `~/.workbuddy`（登录态 `auth/workbuddy-desktop.info`） | `workbuddy.db` · `projects/*/*.jsonl` | 原生空间（数据库实体）；任务分组同库 |
| WorkBuddy（国际版） | `~/.workbuddy-ai`（`auth/workbuddy-desktop-ai.info`） | 同上 | 同上 |
| CodeBuddy IDE | `%APPDATA%\CodeBuddy CN` / `%APPDATA%\CodeBuddy`（`User\globalStorage\state.vscdb`，Safe Storage 加密） | `%LOCALAPPDATA%\CodeBuddyExtension\Data\<uid>\CodeBuddyIDE\`（旧版 `history/<wsHash>/<cid>/messages/*.json` + `index.json`；插件 5.1 起为 `codebuddy.db` 索引 + `~/.codebuddy/projects/<cwd编码>/<cid>.jsonl` 正文） | 空间按工作目录归属（`tool-spaces.json`）；软删写 `codebuddy.db.deleted_at`，彻底删除同时清理 5.1 jsonl |
| CodeBuddy CLI | `~/.codebuddy/settings.json`（`env.CODEBUDDY_AUTH_TOKEN`）、`~/.codebuddy-rotate/state.json`、`~/.codebuddy/local_storage` | `~/.codebuddy/projects/<编码 cwd>/<sid>.jsonl`、`<sid>/` 侧目录、`~/.codebuddy/file-history/<sid>/` | 软删移文件到 `~/.nexum/trash/tool-sessions-cli/` |
| VS Code CodeBuddy 插件 | `%APPDATA%\Code`（`User\globalStorage\state.vscdb`，key `Tencent-Cloud.coding-copilot.new.accessToken`）；自定义模型 `~/.codebuddy/models.json`（`WORKBUDDY_CONFIG_DIR` / `CODEBUDDY_CONFIG_DIR` 可覆盖，前者优先） | `%LOCALAPPDATA%\CodeBuddyExtension\Data\<uid>\VSCode\`（同 IDE 结构） | 同 IDE |
| Claude Code | `~/.claude`（`.credentials.json` / `config.json` / `settings.json`，账号信息 `~/.claude.json`） | `~/.claude/projects/<project_slug>/<sid>.jsonl`（+ 同名侧目录） | 改工作目录搬桶；文件型回收站 |
| Codex | `~/.codex`（`auth.json` / `config.toml`） | `~/.codex/sessions/**/*.jsonl`、`~/.codex/archived_sessions` | 改工作目录写 rollout `cwd`；文件型回收站 |
| Gemini CLI | `~/.gemini`（`.env` / `settings.json` / `oauth_creds.json` / `google_accounts.json`） | `~/.gemini/tmp/<sha256(cwd)>/chats/session-*.json(.jsonl)` + `.project_root` | 改工作目录按新目录 sha256 建桶并搬 chats |
| GitHub Copilot CLI | `~/.copilot`（`config.json` / `providers.json`，登录令牌在系统凭据存储） | `~/.copilot/session-state/<sid>/`（`events.jsonl` + `workspace.yaml`） | 整个会话目录回收 / 恢复 |
| Qoder CLI | `~/.qoder` / `~/.qoder-cn`（`.auth/*`、`settings.json`） | `~/.qoder/projects/<slug>/<sid>.jsonl`、`~/.qoder-cn/projects/...` | 与 Claude 同格式，改目录搬桶；恢复命令 `qodercli` / `qoderclicn` |
| OpenCode | `~/.config/opencode/opencode.json(c)`、`~/.local/share/opencode/auth.json` | `opencode.db`（v1 `session`/`message`/`part`、v2 `session_v2`/`session_message`/`session_part`）与旧版 JSON `storage/` | SQLite 会话为虚拟回收站；旧版 JSON 文件型回收站 |
| OpenClaw | `~/.openclaw/openclaw.json` | `~/.openclaw/agents/<agent>/agent/openclaw-agent.sqlite`（`transcript_events` zstd/明文事件）或旧版 `sessions/*.jsonl` | SQLite 虚拟回收站 / 旧版文件搬移 |
| Hermes | `%LOCALAPPDATA%\hermes`（Windows）或 `~/.hermes`（`.env` / `config.yaml`） | `state.db`（`sessions` + `messages`）或 `sessions/*.jsonl` | SQLite 虚拟回收站 / 旧版文件搬移 |
| Pi | `~/.pi/agent`（`auth.json` / `settings.json` / `models.json`） | `~/.pi/agent/sessions/**/*.jsonl` | 文件型回收站；改目录只写会话头 `cwd` |
| Oh My Pi | `~/.omp/agent`（含各 profile 的 agent 配置） | `~/.omp/agent/sessions/**/*.jsonl`（+ 同名产物目录） | 会话文件与产物目录一起回收 / 恢复 |
| MiniMax Code | `~/.minimax/config.yaml` | `~/.minimax/v2/sqlite/runtime-state.sqlite`（`local_runtime_sessions` / `local_runtime_message_rows`） | 虚拟回收站；改目录写 `workspace_dir` |
| Kimi Code | `~/.kimi-code/config.toml`、`credentials/*.json` | `~/.kimi-code/sessions/<workspace>/<sid>/`（`state.json` + `agents/main/wire.jsonl`） | 整个会话目录回收 / 恢复；改目录写 `state.json` |
| DeepSeek Harness | `~/.dsh`（`.credentials.yaml` / `cordis.patch.yml` / `profiles/*/cordis.patch.yml`） | `~/.dsh/sessions/<project>/<sid>/session[.vN].jsonl[.zstd]` | 整个会话目录回收 / 恢复；改目录重写 zstd 头部 |
| Antigravity | `~/.gemini/config/config.json`、`~/.gemini/antigravity-cli/settings.json`（官方登录在系统凭据存储） | `~/.gemini/antigravity-cli/brain/<sid>/`、`~/.gemini/antigravity/brain/<sid>/` 等 `transcript_full.jsonl` | **不保存工作目录**：无空间管理、不能改所属空间；仅 CLI 根有恢复命令 |
| Grok Build | `~/.grok`（`auth.json` / `config.toml`） | `~/.grok/sessions/**/` 与 `archived_sessions/`（`summary.json` + `chat_history.jsonl`） | 整个会话目录回收 / 恢复；改目录写 `summary.json` |
| ZCode | `~/.zcode`（`provider_config.json` / `credentials.json`） | `~/.zcode/cli/db/db.sqlite`（`session` / `message` / `part`） | 虚拟回收站；改目录写 `session.directory` |
| Cursor（规划中） | `~/AppData/Roaming/Cursor`（`%APPDATA%\Cursor`） | 待调研 | 仅能力矩阵占位 |

> 补充：文件型来源的回收站目录为 `~/.nexum/trash/agent-sessions/<tool>/<sid>/`（工具平台 CLI 会话为
> `~/.nexum/trash/tool-sessions-cli/`）；备份目录为 `~/.nexum/backups/agent-sessions/`（工具平台为
> `~/.nexum/backups/tool-sessions/`）。实际路径以各平台当前版本为准，遇到差异以 `scan_*` / `ADAPTERS`
> 实现与对应单测为准。

### 工具平台切换的约束

- **仅明文 token 账号可注入**：账号库里 `access_token` 为字符串（或 `uid+token`）的账号才能写入
  CodeBuddy IDE / CLI / VS Code 插件；`{"$wbEncrypted": …}` 加密信封账号由 `accounts::plain_access_token`
  返回 `None`，前端标注「加密凭据」并禁用切换，后端返回明确错误。
- **产品域规范化**：写入前按账号档位把 `workbuddy.cn` / `workbuddy.ai` 域映射为对应的
  `www.codebuddy.cn` / `www.codebuddy.ai`，空域按档位补齐。
- **不破坏既有数据**：IDE / VS Code 只替换目标 secret 行的值，保留 `state.vscdb` 中其它键；
  VS Code 插件会话 JSON 采用 merge（保留 `accounts[]` 其它账号与 `auth` 私有字段）；
  CLI 保留 `settings.json` 中除 `env.CODEBUDDY_AUTH_TOKEN` / 档位环境外的全部字段，写入失败会回滚。
- **进程处理**：IDE / VS Code 运行中未勾选重启时拒绝写入；勾选后先优雅关闭（VS Code 绝不强杀，
  超时即报错并在编辑器由我们关闭时尽量重新打开）；CLI 关闭后写入并回读校验。

### 插件 5.1（catalog）兼容与旧会话迁移

- `vscode-ext` / `codebuddy-ide` 两源共用扩展数据根与 5.1 catalog：目录表 `conversations` 的
  `workspace_key = "uri-v1:" + workspace_uri`，`workspace_uri` 形如 `file:///E%3A/project/...`；
  `catalog_metadata.head_revision` 单调递增作为乐观锁 revision。
- 正文目录名由 `cli_project_dir_name(cwd)` 生成（盘符小写、去掉 `:`，把 `\` / `/` 换 `-`），例如
  `e:/project/qinglong/MyTask/chinaMobile` → `e-project-qinglong-MyTask-chinaMobile`，与插件一致。
- **provider 语义**：`runtime_provider = 'cbc'` 才读 `~/.codebuddy/projects/<cwd>/<cid>.jsonl`；
  `'codebuddy-ide-4'` 会让插件在打开会话时去旧 `history` 目录做 legacy 转换。凡迁移成 jsonl 的
  会话必须写 `cbc` 并登记 `conversation_runtime_sources`，否则列表可见标题但点开正文报错。
- 工具会话页的「迁移到 5.1」（`tool_sessions_migrate_to_v51`）会把旧 `history` 会话正文按
  `ide-main-craft-jsonl/34` 行结构转成 jsonl、补 db 行、修正 provider 绑定，再备份并彻底删除
  旧目录 / 索引条目 / 空壳索引 / 残留 `.index_bak.json` / 空工作区目录；幂等且单条失败完整回滚
  （撤销新建的 jsonl 与 db 行并从备份恢复旧副本）。备份输出到
  `~/.nexum/backups/tool-sessions/<时间戳>-v51-migrate/`，返回值 `backup` 指向该目录。
- 5.1 jsonl 与 CLI 共用根目录，列表、正文读取、彻底删除、工作区迁移与 provider 自愈都经
  `resolve_ext_jsonl` 按 `(uid, workspace)` 精确定位；旧工作区目录仅在确认没有未索引正文时回收。
- 生成 jsonl 时须与插件 5.1 自带转换器同构：规范化 `providerData`（`agent` / `conversationRequestId`
  / `messageId` / `rawUsage` / `toolResult`）、解析 ISO8601 时间戳并保证单调、`parentId` 链式、
  assistant 带 `status: "completed"`、`reasoning` 带 `rawContent`、`function_call_result` 带
  `output: {type:"text",text}`、每个请求收尾写 `acp-terminal-state`；缺少这些字段会导致插件
  只渲染用户提问而不显示助手回复与工具调用。
