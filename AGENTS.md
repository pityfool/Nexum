# AGENTS.md — Nexum 开发约定

面向在本仓库工作的 AI / 开发者：先读本文件，再动手。超出本文件范围的细节见 `docs/`。

## 项目与常用命令

Nexum 是 Tauri v2 桌面应用（Rust 后端 `src-tauri/` + React/TS 前端 `src/`），用于多 AI 智能体平台的
账号切换、会话管理与空间管理。文档：`docs/PLATFORMS.md`（平台接入分层）、`docs/SPACE_CRUD.md`（空间级 CRUD 约定）、
`docs/cc-switch-adaptation.md`、`CHANGELOG.md`。

```bash
cd src-tauri && cargo test --lib          # 后端单测（当前基线 ≥ 155 passed）
cd src-tauri && cargo check --all-targets # 后端全目标编译告警检查
npm test                                  # 前端单测（Vitest：tests/*.test.ts，当前基线 55 passed）
npx tsc --noEmit                          # 前端类型检查
npm run build                             # 前端构建
```

## 最高原则：对平台原始数据「绝对 CRUD」

- Nexum 不是只读查看器。会话 / 空间的删除、恢复、重命名、置顶、改目录、彻底删除都要真正写回
  **平台自己的原始存储**（文件 / SQLite / 扩展索引 / `state.vscdb` 等），不允许"只改 Nexum 自己的索引"。
- **任何改写平台原始数据前必须先备份**，并把备份路径随返回值交给前端展示。
- 平台无原生空间实体时，空间定义由 Nexum 维护（`~/.nexum/tool-spaces.json`），但这只是索引层；
  空间级操作必须级联落到平台会话模块（见下节）。
- 不把「纳入空间」「只读打开」这类弱语义重新加回来；用户明确要求「会话管理 / 空间管理都是完整 CRUD」。

## 空间级 CRUD 约定（必须遵守，细则见 `docs/SPACE_CRUD.md`）

对工具 / AI Agent 平台的空间执行 CRUD，**默认作用于该空间下的全部归属会话**：

- 归属判定：会话工作目录（tool 平台 `workspace` / agent 平台 `projectDir`）经 `norm_dir` 归一后与空间
  `folders` 归一集合**精确匹配**；前端对应 `platformManifest.ts::folderKey`。
- 软删空间 → 空间进回收站 + 目录下活跃会话移入各平台回收站，被连带移入的 id 记入 `Space::cascaded_sessions`。
- 恢复空间 → 清空间 `deleted_at` + 只恢复 `cascaded_sessions` 中仍 deleted 的会话；恢复失败的留在清单里可重试；
  删空间前就已单独删除的会话不复活。
- 彻底删除空间 → 先备份空间状态文件，再对目录下**全部**归属会话（活跃 + 回收站）硬删（各会话模块内部再各自备份），
  全部干净才移除空间定义；有残留保留空间以便重试。
- 合并重复空间 → 同名（忽略大小写）且目录重叠 / 均空的活跃空间合并，冗余目录并入保留空间、冗余空间软删，
  会话不改数据（随目录自动归入），返回 `movedSessions`。
- 新建 / 编辑空间（改名、加删目录、置顶）**不改会话数据**，归属随目录集合实时变化。
- 返回口径：删除 / 恢复 / 彻底删除在列表视图上附 `cascade: { action, sessions, failed[], backup }`；
  合并返回 `{ ok, mergedGroups, mergedSpaces, movedSessions, backup }`。
- 级联实现统一在 `src-tauri/src/tool_spaces.rs`（`SessionOps` 抽象 + `run_delete` / `run_purge` 纯内存函数，
  便于注入内存桩单测）；批量会话操作失败时逐条重试隔离坏会话。
- 前端 `src/components/ToolSpacesPage.tsx` 必须展示 `cascade.sessions` / `cascade.failed` / `movedSessions`，
  确认弹窗与底部说明不得再写「不会改动平台会话数据」。
- 修改或新增空间级操作时**补单测**（`tool_spaces.rs::tests` 的 `FakeSessions` 内存桩，不碰真实平台数据）。

## 平台适配分层

- 平台元数据唯一来源：`src-tauri/src/providers.rs`（`PlatformDef`，id / name / status / variants / capabilities / locations）。
- 工具平台空间：`src-tauri/src/tool_spaces.rs`；工具平台会话：`src-tauri/src/tool_sessions.rs`（`ADAPTERS` 适配器表：
  `vscode-ext` / `codebuddy-ide` / `codebuddy-cli`）；agent 平台会话：`src-tauri/src/agent_sessions.rs`（16 工具）。
- 注意：工具平台 **id ≠ 会话来源**（如平台 `vscode-codebuddy` 对应来源 `vscode-ext`），
  统一用后端 `providers::session_source_of` / 前端 `toolSourceOf`，不要手写映射表。
- 会话模块 `delete` / `restore` 统一返回 `{ changed, failed?, warnings?, backup? }`；接入新平台时实现同样口径，
  空间级级联会自动生效，通常无需改动 `tool_spaces.rs`。
- 前端平台清单镜像：`src/lib/platformManifest.ts`（`isAgentToolPlatform`、`toolSourceOf`、`folderKey`），
  后端 `providers.rs` 增删平台时需同步。
- 后端命令在 `src-tauri/src/commands.rs` 注册，前端封装在 `src/lib/api.ts`，返回类型要与后端 JSON 字段同步。

## 前端页面复用层（视图 + 适配器）

账号 / 会话 / 空间三类管理页采用「公共视图 + 平台适配器」，所有平台共用同一套布局与交互：

- 公共视图：`src/components/SessionsView.tsx`、`SpacesView.tsx`、`AccountsView.tsx`。视图只负责布局、
  加载态 / 空态、搜索防抖、多选与确认弹窗骨架；**不直接调用 `api`，不写 `if (platform === …)` 之类的平台分支**。
- 平台适配器：`src/lib/adapters/*Adapter.ts` 封装各平台的数据映射、增删改查调用与全部提示 / 确认 / 空态文案；
  纯映射函数放 `src/lib/adapters/mappers.ts`，统一行模型见 `src/lib/adapters/types.ts`。
  新增平台时写一个新适配器并复用对应视图，不要在页面里重新拼一套列表。
- 页面（`*Page.tsx` / `*Panel.tsx`）只保留平台特有的状态与插槽（如批量分配、去重弹窗、迁移弹窗、账号详情 / 切换弹窗），
  通用操作句柄通过视图的 `helpers` / `feedback` 传入。
- 公共基础设施：`src/lib/format.ts`（`errText` / `formatTime` / `bytesText` / `shortPath` / `shortHash`）、
  `src/lib/hooks.ts`（`useFeedback` / `useSelection`）、`ConfirmDialog.tsx`、`SessionEditDialog.tsx`，
  `ui.tsx` 的 `TabButtons` / `BadgeList` / `smallSelect`；不要在各页面重复定义 `errText` / `folderKey` 等 helper。
- 前端单测用 Vitest（`npm test`），测试放 `tests/*.test.ts`，覆盖纯函数（`format.ts`、`platformManifest.ts`、
  `adapters/mappers.ts`）与适配器的筛选 / 排序 / 回退 / 确认文案；改动适配器逻辑时同步补测试。

## 文档与记录

- 约定类变更必须固化到 `docs/`（空间与会话 CRUD 见 `docs/SPACE_CRUD.md`；平台分层见 `docs/PLATFORMS.md`），
  并在 `README.md` / `CHANGELOG.md` 引用的相关说明同步更新。
- 用户可见文案（确认弹窗、提示、页面说明）要如实描述对平台数据的改动，不要保守到与实际行为矛盾。

## 其它

- 写前端提示/文案用简体中文，与现有 UI 风格保持一致；不引入不必要的新依赖。
- 不要用脚本重写已有文档结构或大范围格式化无关代码；改完跑上面的回归命令。
