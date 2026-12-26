# 空间级 CRUD 约定（工具 / AI Agent 平台）

本文档固化 Nexum 对**工具 / AI Agent 平台「空间管理」**的实现约定，参照 WorkBuddy 真实空间
（`src-tauri/src/spaces.rs` 的 `spaces` 表）语义：**对空间的操作不是只改空间定义本身，而是作用于
该空间下的全部归属会话**。新增平台接入空间管理、或修改任何空间操作时，默认按本约定实现，不再另行设计。

> 适用范围：除 WorkBuddy 之外的平台（tool 平台：CodeBuddy IDE / CodeBuddy CLI / VS Code CodeBuddy 插件；
> agent 平台：Claude Code、Codex、Gemini CLI 等 16 个会话来源）。WorkBuddy 自身空间在数据库里，
> 走 `spaces.rs`，其 `delete / purge / merge_duplicates` 是与本约定同源的行为。

## 1. 数据模型与归属判定

- **空间定义**是 Nexum 维护的索引层，持久化在 `~/.nexum/tool-spaces.json`：
  `{ version, platforms: { <platformId>: Space[] } }`，按平台独立。
- `Space` 字段（前端 `ToolSpaceItem` 对应视图字段）：

  | 字段 | 说明 |
  |---|---|
  | `id` | `sp-<ts>-<uuid>`，稳定标识 |
  | `name` | 空间名（合并重复时按 trim + 忽略大小写比较） |
  | `folders` | 工作目录列表；`clean_folders` 按 `norm_dir` 去重 |
  | `pinned` / `sort_order` | 置顶 / 排序 |
  | `deleted_at` | 非空 = 在回收站 |
  | `cascaded_sessions` | 软删本空间时被连带移入回收站（或恢复未成功仍留在回收站）的会话 id |
  | `created_at` / `updated_at` | 毫秒时间戳 |

- **归属判定**：会话工作目录（tool 平台取 `workspace`，agent 平台取 `projectDir`）经 `norm_dir`
  归一（去首尾空白、去尾部路径分隔符、Windows 下统一 `\` 并转小写），与空间 `folders` 归一后的集合
  **精确匹配**（不是前缀匹配）。与前端 `src/lib/platformManifest.ts` 的 `folderKey` 同口径。
  `folders` 为空的空间没有归属会话（允许先建空空间再挂目录）。
- **列表口径**：`sessionCount` / `folderViews[].sessions` 统计目录下**全部**会话（含各平台回收站）；
  前端 `SpaceDetailDialog` 只列活跃会话。
- **两种空间**（`sourceKind`）：
  - `manual`：持久化的空间定义，可编辑 / 置顶 / 删除 / 合并；
  - `auto`：未绑定到任何活跃空间的目录实时聚合出的只读分组，`id = orphan:<norm>`，不落盘、不可编辑。
- **会话 id**：tool 平台为 5 段复合键 `source|uid|ns|ws|convId`（CLI 为 `codebuddy-cli||proj||sid`）；
  agent 平台为 `tool|sid`。

## 2. CRUD 语义总表

| 操作 | 后端入口 | 空间定义 | 归属会话 | 写前备份 |
|---|---|---|---|---|
| 列出 | `list` | 只读 | 只读扫描、聚合 | — |
| 新建 / 编辑 | `create` / `update` | 写 `folders`、`name`、`pinned` | **不改会话数据**；归属随目录集合实时变化（加目录立即归入，删目录立即回到「自动」分组） | — |
| 软删空间 | `delete(restore=false)` | `deleted_at = now`，空间进回收站 | 把目录下**活跃**（未在回收站）会话移入各平台回收站；实际移入的 id 写入 `cascaded_sessions` | 各会话模块自己备份（tool CLI 移入 `~/.nexum/trash/tool-sessions-cli/`，agent 移入 `~/.nexum/trash/agent-sessions/<tool>/<sid>`） |
| 恢复空间 | `delete(restore=true)` | 清 `deleted_at` | 只恢复 `cascaded_sessions` 中**仍处于回收站**的会话；恢复失败（仍 deleted）的保留在 `cascaded_sessions` 供下次重试；软删空间前就已单独删掉的会话**不复活** | 各会话模块按自身恢复流程处理 |
| 彻底删除空间 | `purge` | 先备份，再级联删会话；**全部干净才移除空间定义**；有残留保留空间可重试 | 对目录下**全部**归属会话（活跃 + 回收站）执行硬删（`hard = true`），各会话模块内部先备份原始数据 | 空间状态文件 → `~/.nexum/backups/tool-spaces/tool-spaces-<ts>.json`；会话原始数据由会话模块备份 |
| 合并重复空间 | `merge_duplicates` | 同名（忽略大小写）且目录重叠 / 同为空目录的活跃空间合并：目录并入保留空间，冗余空间软删进回收站 | **不改会话数据**：冗余空间独有目录下的会话因目录并入自动归入保留空间，返回值 `movedSessions` 统计条数 | 空间状态文件备份 |
| 探测目录 | `probe_dir` | 只读 | 只读 | — |

要点：

- **幂等**：软删已在回收站的空间返回 `(0, [])`；恢复 / purge 都以重扫后的真实 `deleted` / 存在状态
  核对结果，不只看会话模块返回值。
- **空间操作一律级联会话**，不要写成"只改 `tool-spaces.json`"。
- **新建 / 编辑空间不碰会话数据**（归属是派生的），这是与级联操作的分界线。

## 3. 实现分层与返回约定

全部在 `src-tauri/src/tool_spaces.rs` 内完成，不新增命令签名：

```
公开命令（commands.rs → Result<Value, String>）
  list / create / update / delete / purge / merge_duplicates / probe_dir
        │
级联层
  scan_platform_sessions(platform_id)        // 读平台全部会话（正常 + 回收站）→ SpaceSession { id, raw_dir, dir(norm), deleted }
  filter_space_members(&sessions, folders, include_deleted)   // 按归一目录精确匹配
  SessionOps { scan, delete, restore }       // 生产 = real_session_ops；测试注入内存桩
  run_delete(store, platform_id, space_id, restore, &ops)     // 纯内存态，便于单测
  run_purge(store, platform_id, space_id, &ops) → ((changed, failed), removed)
  delete / purge：load_store → run_* → save_store（purge 仅 removed 时）→ build_view → with_cascade
        │
会话模块（真正写/删平台原始数据）
  tool 平台 → tool_sessions::{list, delete, restore}(&source, &ids, hard)
  agent 平台 → agent_sessions::{list_for, delete, restore}(&ids, hard)
```

- `changed_and_failed(payload)` 统一解析会话模块返回：`changed` 成功数，`failed[]` / `warnings[]` 汇总为失败明细。
- **批量失败逐条重试**：`delete_sessions` / `restore_sessions` 批量调用出错时逐条重试，隔离坏会话，
  避免一条出错拖累整批；单条失败写入 `failed`。
- **删除 / 恢复空间返回**：在列表视图根上附 `cascade`：

  ```jsonc
  {
    "platformId": "…", "spaces": [...], "totals": {...},
    "cascade": { "action": "delete" | "restore" | "purge", "sessions": 2, "failed": ["…"], "backup": null | "…json" }
  }
  ```

- **合并返回**：`{ ok, mergedGroups, mergedSpaces, movedSessions, backup }`。
- **前端**（`src/components/ToolSpacesPage.tsx`）：`runConfirm` / `restoreSpace` 用 `r.cascade.sessions`
  与 `r.cascade.failed` 组装提示；`purge` 且有 `failed` 时显示错误提示（空间定义被保留可重试）；
  合并提示带 `r.movedSessions`；确认弹窗与页面底部说明必须如实说明级联会改写平台会话数据。

## 4. 平台差异

| 维度 | tool 平台（3 来源） | agent 平台（16 工具） |
|---|---|---|
| 判定 | `!agent_sessions::is_agent_tool(platform_id)` | `is_agent_tool(platform_id)` |
| 平台 id → 会话来源 | `providers::session_source_of`（如 `vscode-codebuddy` → `vscode-ext`），前端 `toolSourceOf` 同映射 | 平台 id 即 `tool` |
| 列表接口 | `tool_sessions::list(source)` → `sessions[]` | `agent_sessions::list_for(Some(tool))` → `sessions[]` |
| 工作目录字段 | `workspace` | `projectDir` |
| 软删落地 | 扩展 `deleted_at` / 索引摘除 + 本地 `stash`；CLI 移文件到 `~/.nexum/trash/tool-sessions-cli/` 并记 `state.cliTrash` | 移文件到 `~/.nexum/trash/agent-sessions/<tool>/<sid>`；SQLite 型只在本地 state 标 `deleted`（虚拟回收站） |
| 硬删 | 删会话数据 + 索引/DB 行；先备份 | 删文件 / DB 行；先备份（SQLite 型 `db::backup_sqlite`） |

**接入新平台时**：在 `providers.rs` 注册平台、在 `src/lib/platformManifest.ts` 登记会话来源与
`isAgentTool`；若属于新会话类型，实现 `tool_sessions` 适配器（或 `agent_sessions` 的 16 工具表分支）
并返回 `{ changed, failed? , warnings? }`。空间级 CRUD 会自动按 `platform_id` 分派，**无需改 `tool_spaces.rs`**。

## 5. 绝对 CRUD 与备份原则

- Nexum 的目的不是只读预览，而是对平台原始数据做**绝对 CRUD**；空间级操作同样必须真正落到
  平台会话模块，不允许"只改 Nexum 索引、留下原始数据"的半截实现。
- **任何改写平台原始数据之前必须先备份**（空间状态文件 / 会话模块各自的数据备份），备份路径随返回体
  给前端展示（`cascade.backup`、合并 `backup`、会话模块 `backup`）。

## 6. 与 WorkBuddy `spaces.rs` 的对应

| 操作 | WorkBuddy（`spaces.rs`，数据库实体） | 工具 / agent 平台（`tool_spaces.rs`，索引 + 平台原始会话） |
|---|---|---|
| 软删 | `delete`：空间进回收站 + `sessions.space_id = NULL`，返回 `clearedSessions`（会话变未分组、不删除） | `delete`：空间进回收站 + 目录下活跃归属会话移入平台回收站，记 `cascaded_sessions`，返回 `cascade.sessions` |
| 恢复 | `delete(restore=true)`：恢复空间行 | `delete(restore=true)`：恢复空间 + 只恢复 `cascaded_sessions` 中仍 deleted 的会话 |
| 彻底删除 | `purge`：先 `db::backup_sqlite`，事务内清 `sessions.space_id`、删 `space_folders` / `space_library_folders`、置空 `automations.space_id`、删 `spaces` 行 | `purge`：先备份 `tool-spaces.json`，对归属会话（活跃 + 回收站）硬删，全部干净才移除空间定义 |
| 合并重复 | `merge_duplicates`：先探测重复，备份后 `consolidate_conn`，返回 `mergedGroups / mergedSpaces / movedSessions` | `merge_duplicates`：目录并入保留空间、冗余空间软删，会话随目录自动归入，返回同名字段 + `backup` |

## 7. 测试与回归

- 单元测试在 `tool_spaces.rs::tests`，用 `SessionOps` 注入内存桩（`FakeSessions`：内存会话表 +
  调用记录 + 可指定失败的会话），**不碰真实平台数据**。已有用例覆盖：
  - `cascade_soft_delete_moves_active_members_to_trash`（只级联目录内活跃会话、记 `cascaded_sessions`、空间外不受影响）
  - `cascade_soft_delete_is_idempotent_and_empty_space_is_noop`（幂等、空目录空间不级联、不存在空间报错）
  - `cascade_restore_only_restores_cascaded_sessions`（不复活删空间前就已单独删掉的会话）
  - `cascade_restore_keeps_failed_sessions_for_retry`（恢复失败留清单可重试）
  - `cascade_purge_keeps_space_until_all_sessions_are_gone`（含回收站一起硬删、有残留保留空间、重试成功才移除、空间外不受影响）
  - `filter_space_members_uses_exact_normalized_match`（归一化 + 精确匹配、空目录无归属）
  - `changed_and_failed_reads_session_module_payloads` / `with_cascade_attaches_payload_to_view`
- 改动空间级 CRUD 时**必须同步补/改用例**，并在文档（本文件 / `AGENTS.md` / `docs/PLATFORMS.md`）保持同步。
- 回归命令（仓库根）：
  ```bash
  cd src-tauri && cargo test --lib && cargo check --all-targets
  cd .. && npx tsc --noEmit && npm run build
  ```

## 8. 实现检查清单

新增平台或修改空间操作时逐条核对：

1. `scan_platform_sessions` 能读到该平台会话的 `id` 与工作目录（tool `workspace` / agent `projectDir`）。
2. 软删空间：把所有活跃归属会话移入平台回收站，只把**实际进回收站**的 id 写入 `cascaded_sessions`。
3. 恢复空间：只恢复 `cascaded_sessions` 中仍 deleted 的会话，失败项留清单可重试。
4. 彻底删除空间：先备份，硬删含回收站在内的全部归属会话；仍有残留时**保留空间定义**并返回 `failed`。
5. 合并重复：`movedSessions` 统计正确，不改会话原始数据；冗余空间软删。
6. 新建 / 编辑空间不改会话数据。
7. 前端提示读取 `cascade` / `movedSessions`，失败明细要展示，确认文案与底部说明不得再写"不会改动平台会话数据"。
8. 补单测 + 跑完第 7 节回归命令。
