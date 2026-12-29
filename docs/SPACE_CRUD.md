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
  归一（无条件去首尾空白、统一 `\`、去尾部路径分隔符、转小写），与空间 `folders` 归一后的集合
  **精确匹配**（不是前缀匹配）。与前端 `src/lib/platformManifest.ts` 的 `folderKey` 同口径。
  `folders` 为空的空间没有归属会话（允许先建空空间再挂目录）。
- **列表口径**：活跃空间的 `sessionCount` / `folderViews[].sessions` / `totals.sessions` 统计目录下**活跃**会话
  （不含各平台回收站），与「编辑会话 → 所属空间」和 `SpaceDetailDialog` 的口径一致。
  **回收站空间**不显示当前活跃目录的会话数（那些会话实际属于重叠的活跃空间），只显示 `cascaded_sessions` 条数，
  避免误以为彻底删除回收站空间会删掉活跃会话。
- **统一空间模型（与 WorkBuddy 一致，没有只读的「自动」分组）**：所有可见空间都是持久化的 `Space` 行
  （`sourceKind` 恒为 `manual`，`totals.auto` 恒为 `0`，仅作旧接口兼容）。`list` / `create` / `update` 等读取
  视图前会经 `adopt_orphan_spaces` 把**未归属任何空间**的会话目录自动登记成真实空间：名称取目录名、`folders` 只含
  该目录，之后与手动空间完全同权（编辑 / 置顶 / 删除 / 恢复 / 合并），也会出现在「编辑会话 → 所属空间」下拉
  （前端 `toolSessionAdapter` / `agentSessionAdapter` 取全部 `active && !deleted` 空间）。
  - 判定「已登记」要包含回收站里的空间（含 `deleted_at` 非空的空间的 `folders`），否则软删空间后其目录会被重新登记；
  - 编辑空间把仍有会话的目录从 `folders` 移出时，`update` 会先把这些会话迁移到新目录，
    因此旧目录不再有活跃会话，不会被 `list` 重新登记为幽灵空间；
  - 仅剩回收站会话的旧目录也不参与自动登记（`scan_platform_dirs` 只统计活跃会话）；
  - 彻底删除空间会硬删其目录下的全部会话，目录没有会话后不会再被登记；
  - 所有 `tool-spaces.json` 读-改-写入口由 `STORE_LOCK` 串行化，避免并发 `tool_spaces_list` 重复登记。
- **会话 id**：tool 平台为 5 段复合键 `source|uid|ns|ws|convId`（CLI 为 `codebuddy-cli||proj||sid`）；
  agent 平台为 `tool|sid`。

## 2. CRUD 语义总表

| 操作 | 后端入口 | 空间定义 | 归属会话 | 写前备份 |
|---|---|---|---|---|
| 列出 | `list` | 未归属目录自动登记为真实空间（幂等，只在有新目录时写盘） | 只读扫描、聚合 | 新登记空间写回 `tool-spaces.json` |
| 新建 / 编辑 | `create` / `update` | 写 `folders`、`name`、`pinned` | `create` 不改会话；`update` 改目录时，把失去归属的活跃会话逐条迁移到新目录（真正写回平台原始存储，全部成功才落盘空间定义，失败时回滚已成功迁移项，返回 `cascade: { action: "update", sessions }`）；仅改名 / 置顶 / 归一后目录集合未变则不迁移 | 各会话模块迁移前各自备份原始数据 |
| 软删空间 | `delete(restore=false)` | **全部活跃归属会话都移入回收站后**才置 `deleted_at = now`；有删不掉的会话则保留空间定义可重试 | 把目录下**活跃**（未在回收站）会话移入各平台回收站；实际移入的 id 写入 `cascaded_sessions` | 各会话模块自己备份（tool CLI 移入 `~/.nexum/trash/tool-sessions-cli/`，agent 移入 `~/.nexum/trash/agent-sessions/<tool>/<sid>`） |
| 恢复空间 | `delete(restore=true)` | 拒绝与活跃空间目录 / 名称重叠的恢复，其余清 `deleted_at` | 只恢复 `cascaded_sessions` 中**仍处于回收站**的会话；恢复失败（仍 deleted）的保留在 `cascaded_sessions` 供下次重试；软删空间前就已单独删掉的会话**不复活** | 各会话模块按自身恢复流程处理 |
| 彻底删除空间 | `purge` | 先拒绝与活跃空间目录重叠的清理，再备份并级联删会话；**全部干净才移除空间定义**；有残留保留空间可重试。例外：已在回收站、目录被活跃空间占用且 `cascaded_sessions` 为空的历史冗余定义，**仅移除这条定义、不删任何会话**，避免回收站无法清理 | 对目录下**全部**归属会话（活跃 + 回收站）执行硬删（`hard = true`），各会话模块内部先备份原始数据；上述例外不触碰会话 | 空间状态文件 → `~/.nexum/backups/tool-spaces/tool-spaces-<ts>.json`；会话原始数据由会话模块备份 |
| 合并重复空间 | `merge_duplicates` | 同名（忽略大小写）或绑定同一归一目录的活跃空间按连通分组合并：目录并入保留空间，**冗余空间定义直接移除**（不进回收站，避免恢复时复活重复） | **不改会话数据**：冗余空间独有目录下的会话因目录并入自动归入保留空间，返回值 `movedSessions` 统计条数 | 空间状态文件备份（合并前整文件备份，可回滚） |
| 探测目录 | `probe_dir` | 只读 | 只读 | — |

要点：

- **幂等**：软删已在回收站的空间返回 `(0, [])`；恢复 / purge 都以重扫后的真实 `deleted` / 存在状态
  核对结果，不只看会话模块返回值。
- **空间操作一律级联会话**，不要写成"只改 `tool-spaces.json`"。
- **目录归一口径**：后端 `norm_dir` 与前端 `folderKey` 跨平台完全一致（统一 `\`、去尾分隔符、转小写），
  避免 macOS / Linux 构建下前后端对「目录是否变化」的判断撕裂。
- **会话 id 口径**：tool 平台为 5 段复合键；agent 平台为 `tool|sid`。`delete` / `restore` / 空间列表
  用复合键，而 `agent_sessions::set_workspace` 接收纯 sid——`migrate_session` 必须拆 `split_once('|')`
  并校验平台前缀（`set_workspace` 也兼容复合键作为防御）。
- **新建空间不碰会话数据**；但**编辑空间目录必须连带迁移会话**（`update_with_ops`），否则旧目录残留会话会被自动登记成幽灵空间，这是与 WorkBuddy「改空间即改归属」一致的分界线。迁移部分失败时逐条回滚已成功项，失败明细如实返回。

## 3. 实现分层与返回约定

全部在 `src-tauri/src/tool_spaces.rs` 内完成，不新增命令签名：

```
公开命令（commands.rs → Result<Value, String>）
  list / create / update / delete / purge / merge_duplicates / probe_dir
        │
级联层
  scan_platform_sessions(platform_id)        // 读平台全部会话（正常 + 回收站）→ SpaceSession { id, raw_dir, dir(norm), deleted }
  filter_space_members(&sessions, folders, include_deleted)   // 按归一目录精确匹配
  SessionOps { scan, delete, restore, migrate }  // 生产 = real_session_ops；测试注入内存桩
  update_with_ops(...)                       // 改目录时逐条迁移会话，失败回滚已成功项
  migrate_session(platform_id, id, workspace)   // agent 拆 `tool|sid` → set_workspace；tool → migrate_workspace
  run_delete(store, platform_id, space_id, restore, &ops)     // 纯内存态，便于单测（恢复拒绝重叠、软删失败保留空间）
  run_purge(store, platform_id, space_id, &ops) → ((changed, failed), removed)
  delete / purge：load_store → run_* → save_store（purge 仅 removed 时）→ build_view → with_cascade
        │
会话模块（真正写/删平台原始数据）
  tool 平台 → tool_sessions::{list, delete, restore, migrate_workspace}(&source, …)
  agent 平台 → agent_sessions::{list_for, delete, restore}，set_workspace（兼容纯 sid / `tool|sid`）
```

- `changed_and_failed(payload)` 统一解析会话模块返回：`changed` 成功数，`failed[]` / `warnings[]` 汇总为失败明细。
- **批量失败逐条重试**：`delete_sessions` / `restore_sessions` 批量调用出错时逐条重试，隔离坏会话，
  避免一条出错拖累整批；单条失败写入 `failed`。
- **编辑 / 删除 / 恢复空间返回**：在列表视图根上附 `cascade`：

  ```jsonc
  {
    "platformId": "…", "spaces": [...], "totals": {...},
    "cascade": { "action": "update" | "delete" | "restore" | "purge", "sessions": 2, "failed": ["…"], "backup": null | "…json" }
  }
  ```

- **合并返回**：`{ ok, mergedGroups, mergedSpaces, movedSessions, backup }`。
- **前端**（`src/lib/adapters/toolSpaceAdapter.ts` → `SpacesView`）：`remove` / `purge` 用 `r.cascade.failed`
  判断是否失败并抛错提示（空间定义保留可重试）；`restore` 展示 `r.cascade.sessions`；合并提示带
  `r.movedSessions`；确认弹窗与页面底部说明必须如实说明级联会改写平台会话数据。

## 4. 平台差异

| 维度 | tool 平台（3 来源） | agent 平台（16 工具） |
|---|---|---|
| 判定 | `!agent_sessions::is_agent_tool(platform_id)` | `is_agent_tool(platform_id)` |
| 平台 id → 会话来源 | `providers::session_source_of`（如 `vscode-codebuddy` → `vscode-ext`），前端 `toolSourceOf` 同映射 | 平台 id 即 `tool` |
| 列表接口 | `tool_sessions::list(source)` → `sessions[]` | `agent_sessions::list_for(Some(tool))` → `sessions[]` |
| 工作目录字段 | `workspace` | `projectDir` |
| 软删落地 | 扩展 `deleted_at` / 索引摘除 + 本地 `stash`；CLI 移文件到 `~/.nexum/trash/tool-sessions-cli/` 并记 `state.cliTrash` | 移文件到 `~/.nexum/trash/agent-sessions/<tool>/<sid>`；SQLite 型只在本地 state 标 `deleted`（虚拟回收站） |
| 硬删 | 删会话数据 + 索引/DB 行；先备份 | 删文件 / DB 行；先备份（SQLite 型 `db::backup_sqlite`） |
| 改工作目录 / 所属空间 | `toolSessionMigrateWorkspace`（`tool_sessions::migrate_workspace`） | `agent_session_set_workspace`（`agent_sessions::set_workspace`），口径见 4.1 |

### 4.1 会话级「修改所属空间 / 工作目录」的写回口径

「工作目录就是所属空间」：会话归属由工作目录派生，因此修改所属空间 = 修改会话的工作目录，且必须真正写回
平台原始存储（不是只改 Nexum 索引）。前端统一在通用 `SessionEditDialog` 的「所属空间」下拉里选（字段形态与
WorkBuddy 对齐，不放工作目录路径输入 / 选择按钮；空间绑定多个目录时，每个目录作为该空间下的独立选项
「空间名 · 目录名」列出），保存时按需调用对应后端的迁移 / 改目录命令：

- 工具平台 → `toolSessionMigrateWorkspace`，结果弹窗只读展示。
- agent 平台 → `agent_session_set_workspace`（`agent_sessions::set_workspace`），返回
  `{ ok, tool, sid, previousWorkspace, workspace, unchanged, steps[], backup }`。
  空间级联层的会话 id 为 `tool|sid` 复合键，`migrate_session`（及 `set_workspace` 自身）会拆出纯 sid
  并校验平台前缀后再执行，避免把复合键当成 sid 导致迁移必然失败。
  目录经 `same_workspace`（`/`→`\`、去尾 `\`、忽略大小写）归一后相同 → `unchanged: true`，不备份也不改写。
  改写前把会话文件（`move_paths` 优先，否则 `read_path`）备份到
  `~/.nexum/backups/agent-sessions/<时间>-<tool>-<sid>/`。

| 工具（`tool`） | 写回位置 | 是否搬文件 |
|---|---|---|
| `claude-code` / `qoder-cli` | 逐行改会话 JSONL 的 `cwd` 与 `relocatedCwd` | 是：会话文件与同名侧目录搬到 `projects/<project_slug(新目录)>/`（非 ASCII 字母数字 → `-`） |
| `gemini-cli` | 按 `sha256_hex(新目录)` 新建 `~/.gemini/tmp/<hash>/` 桶并写 `.project_root` | 是：`move_paths` 里的会话文件搬到 `chats/` |
| `codex` | rollout JSONL 顶层 `cwd` 与 `payload.cwd` | 否 |
| `copilot-cli` | `workspace.yaml` 的 `cwd:` 行 + `events.jsonl` 的 `session.start.data.context.cwd` | 否 |
| `pi` / `omp` | JSONL 头部 `{"type":"session","cwd":…}` | 否 |
| `opencode` | SQLite `session.directory` / `session_v2.directory`，旧版 JSON `directory` | 否 |
| `openclaw` | SQLite `transcript_events` 里 `type=="session"` 事件的 `cwd`（`event_json` 或 `event_zstd` 解压→改写→重压缩），旧版 JSONL `session` 行 | 否 |
| `hermes` | SQLite `sessions` 表 `cwd` / `directory` 列，旧版 JSONL `session` / `init` 行 | 否 |
| `mcode` | SQLite `local_runtime_sessions.workspace_dir` | 否 |
| `zcode` | SQLite `session.directory` | 否 |
| `kimi` | 会话目录内 `state.json`（或 `session-meta/state.json`）的 `cwd` / `workDir` / `custom.cwd` | 否 |
| `dsh` | 逐个 `session*.jsonl[.zstd]` 头部行 `cwd`（zstd 重新压缩） | 否 |
| `grokbuild` | `summary.json` 的 `info.cwd` | 否 |
| `agy`（Antigravity） | 记录不含工作目录 → 返回错误「Antigravity 的会话记录不保存工作目录，无法修改所属空间」，前端禁用字段并提示 | 否 |

- SQLite 写列统一走 `sqlite_set_column`；返回 `false`（表 / 列不存在或未命中会话行）时各 `apply_*_workspace`
  必须返回错误，不得当作成功。JSON / JSONL 改写走 `rewrite_jsonl_lines` 与 `durable_write_bytes`
  （先写临时文件再 rename，解析失败的行原样保留）；关键文件和可改字段一条都没命中（0 条改写 / 缺 `summary.json` /
  缺 `transcript_events` 表等）同样返回明确错误。
- **先预检再落盘**：按目录分桶搬移的 Claude Code / Qoder CLI / Gemini CLI 先检查目标桶的主文件、同名侧目录 /
  聊天文件是否冲突，全部通过后才改写 JSONL、写 `.project_root` 或搬文件；目标已存在同名文件时报错不覆盖，
  侧目录或后续文件搬移失败时回滚已搬文件，避免半完成状态。找不到会话文件（例如已进回收站）返回「未找到会话文件…」。
- Antigravity（`agy`）不保存工作目录：除编辑弹窗禁用所属空间字段外，`ToolSpacesPage` 在 `agy` 下
  也以 `blockedNotice` 禁用空间管理并提示原因（仍可改标题与置顶）。
- 新增工具支持写回时：在 `agent_sessions.rs::apply_workspace_change` 增加分支，并在 `agent_sessions::tests`
  补 `set_workspace_*` 单测（用 `AgentEnv::at` 指到临时目录，不碰真实用户目录）。

### 4.2 会话级「重命名」的写回口径（`agent_session_set_title`）

agent 工具会话重命名优先真正写回该工具原始存储（改写前统一备份到
`~/.nexum/backups/agent-sessions/<时间>-<tool>-<sid>/`），返回
`{ ok, tool, sid, title, native, customTitle, steps[], backup }`；`title` 留空表示清除自定义标题、恢复默认标题。
能力契约 `titleWrite: "native" | "overlay"` 后在 `providers.rs::platforms_payload`（由
`agent_sessions::title_write_mode` 派生），前端镜像 `platformManifest.ts::agentTitleWriteMode`。

| 工具（`tool`） | 写回位置 | 清除方式 |
|---|---|---|
| `claude-code` / `qoder-cli` | JSONL 末尾追加 `{"type":"custom-title","customTitle":…,"sessionId":…}` 记录 | 移除全部 `custom-title` 记录 |
| `codex` | `~/.codex/session_index.jsonl` 里该 `id` 的 `thread_name`（无记录时追加一行） | 移除 `thread_name` 字段 |
| `copilot-cli` | 会话目录 `workspace.yaml` 的 `name:` 行（没有时追加） | 移除 `name:` 行 |
| `opencode` | SQLite `session.title` / `session_v2.title`，旧版 JSON `title` | 置空 / 移除字段（回退目录名） |
| `openclaw` | SQLite `session_nodes.label`（`current_session_id` 匹配）/ `session_windows.display_name`；旧版 JSONL 无字段 → 本地覆盖层 | 置空（回退首条提问或目录名） |
| `hermes` | SQLite `sessions.title`，旧版 JSONL `session` / `init` 头记录 `title` | 置空 / 移除字段 |
| `pi` / `omp` | JSONL 末尾追加 `{"type":"session_info","name":…}` 记录 | 移除 `session_info`（Oh My Pi 旧 `title`）记录 |
| `mcode` | SQLite `local_runtime_sessions.title` | 置空 |
| `kimi` | 会话目录 `state.json`（或 `session-meta/state.json`）`title` | 移除 `title` |
| `grokbuild` | `summary.json` 的 `generated_title` | 移除 `generated_title` / `session_summary` |
| `zcode` | SQLite `session.title` | 置空 |
| `gemini-cli` / `dsh` / `agy` | 无标题字段 → 本地覆盖层（`native: false`） | 清空本地 `customTitle` |

- 原生写回成功后会清除 `~/.nexum/agent-sessions-state.json` 里该会话的旧 `customTitle` 覆盖层，避免遮住新标题；
  置顶（`pin`）仍只保存在本地 state（`agent_session_update`）。
- SQLite 写列同样走 `sqlite_set_column`：表 / 列缺失或 0 行命中时，非空标题必须报错；清除不存在的标题记录不报错。
- JSONL 追加 / 过滤走 `append_jsonl_value` / `remove_jsonl_lines`（保留其余原始行）；JSON 改写走 `durable_write_str`。
- 新增工具支持标题写回时：在 `agent_sessions.rs::apply_title_change` 加分支、同步
  `title_write_mode` 与 `platformManifest.ts` 的 `titleWrite`，并补 `set_title_*` 单测。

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
| 编辑目录 / 移除目录 | `update(folders)` / `remove_folder`：目录集合变化（或存在陈旧会话）时把 `cwd` 不在新目录集合里的归属会话迁到目标目录（优先新加入目录，否则第一个目录），按 `projects/<编码目录>/` 整包搬移正文并改写 jsonl 的 `cwd`（冲突只记 warning 不覆盖）；确有会话要迁移时先备份整库与正文，返回 `cascade: { sessions, target, warnings, backup }` | `update` / `delete` 级联同上表（目录即归属，改空间目录 = 迁移会话工作目录） |
| 置顶 | `update(..., pinned: Option<bool>)` 持久化 `spaces.pinned`（不传保持原值）；前端 `SpaceEditDialog` 置顶开关随 `spaceUpdate` 提交 | `update` 写 `tool-spaces.json` 的 `pinned`；前端同一套置顶开关 |
| 软删 | `delete`：空间进回收站 + `sessions.space_id = NULL`，受影响会话 id 记入 `~/.nexum/space-cascade.json`，返回 `clearedSessions` 与 `cascade.sessions`（会话变未分组、不删除） | `delete`：活跃归属会话全部移入平台回收站后空间才进回收站，记 `cascaded_sessions`，返回 `cascade.sessions`；有会话删不掉则保留空间可重试 |
| 恢复 | `delete(restore=true)`：恢复空间行 + 按 `space-cascade.json` 记录回填这些会话的 `space_id`（删空间前已单独改派的会话不抢回），返回 `restoredSessions` | `delete(restore=true)`：拒绝与活跃空间目录 / 名称重叠的恢复；其余恢复空间 + 只恢复 `cascaded_sessions` 中仍 deleted 的会话 |
| 彻底删除 | `purge`：先 `db::backup_sqlite` 整库备份，收集级联记录与仍指向本空间的会话（含回收站），逐条硬删其会话行 / 消息 / 分组关联，再删 `space_folders` / `space_library_folders`、置空 `automations.space_id`、删 `spaces` 行并清空级联记录；返回 `deletedSessions` + `cascade` | `purge`：先备份 `tool-spaces.json`，对归属会话（活跃 + 回收站）硬删，全部干净才移除空间定义 |
| 合并重复 | `merge_duplicates`：先探测重复，备份后 `consolidate_conn`，返回 `mergedGroups / mergedSpaces / movedSessions` | `merge_duplicates`：目录并入保留空间、冗余空间直接移除（合并前整文件备份），会话随目录自动归入，返回同名字段 + `backup` |

## 7. 测试与回归

- 单元测试在 `tool_spaces.rs::tests`，用 `SessionOps` 注入内存桩（`FakeSessions`：内存会话表 +
  调用记录 + 可指定失败的会话），**不碰真实平台数据**。已有用例覆盖：
  - `cascade_soft_delete_moves_active_members_to_trash`（只级联目录内活跃会话、记 `cascaded_sessions`、空间外不受影响）
  - `cascade_soft_delete_is_idempotent_and_empty_space_is_noop`（幂等、空目录空间不级联、不存在空间报错）
  - `cascade_soft_delete_keeps_space_when_some_sessions_fail`（有会话删不掉时空间保留可重试、不产生隐形孤儿）
  - `cascade_restore_only_restores_cascaded_sessions`（不复活删空间前就已单独删掉的会话）
  - `cascade_restore_keeps_failed_sessions_for_retry`（恢复失败留清单可重试）
  - `cascade_restore_rejects_space_overlapping_active_space`（拒绝恢复出目录 / 名称重复的活跃空间）
  - `cascade_purge_rejects_overlapping_active_space`（拒绝彻底删除与活跃空间目录重叠且带级联会话的空间，避免误删其会话）
  - `cascade_purge_removes_stale_recycled_definition_without_touching_sessions`（回收站里无级联会话的历史冗余定义可仅移除定义、不删任何会话）
  - `render_view_deleted_space_shows_cascaded_sessions_not_active_dir_count`（回收站空间不显示活跃目录会话数、改名不产生回收站项）
  - `cascade_purge_keeps_space_until_all_sessions_are_gone`（含回收站一起硬删、有残留保留空间、重试成功才移除、空间外不受影响）
  - `filter_space_members_uses_exact_normalized_match`（归一化 + 精确匹配、空目录无归属）
  - `norm_dir_unifies_separators_and_case_on_all_platforms`（与前端 `folderKey` 跨平台同口径）
  - `agent_sid_of_splits_compound_key_and_rejects_mismatch` + `agent_sessions::tests::set_workspace_accepts_compound_key_from_space_cascade`（复合键拆分为纯 sid）
  - `update_with_ops_migrates_orphaned_members_to_new_dir` / `update_with_ops_rolls_back_partial_migrations_on_failure` / `update_with_ops_blocks_when_migration_fails_or_target_missing` / `update_with_ops_skips_migration_when_only_name_or_case_changes`
  - `merge_duplicates_in_store_merges_same_dir_different_names`（连通分集合并、冗余空间移除）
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
2. 软删空间：把所有活跃归属会话移入平台回收站，只把**实际进回收站**的 id 写入 `cascaded_sessions`；仍有活跃残留时**不标记 `deleted_at`**，保留空间可重试。
3. 恢复空间：只恢复 `cascaded_sessions` 中仍 deleted 的会话，失败项留清单可重试；与活跃空间目录 / 名称重叠时拒绝恢复。
4. 彻底删除空间：先拒绝与活跃空间目录重叠的清理（避免误删活跃空间会话；回收站里无级联会话的历史冗余定义例外，仅移除定义不删会话），再备份并硬删含回收站在内的全部归属会话；仍有残留时**保留空间定义**并返回 `failed`。
5. 合并重复：`movedSessions` 统计正确，不改会话原始数据；冗余空间直接移除（合并前整文件备份）；同名或同目录重复都能合并。
6. 新建空间不改会话数据；编辑空间目录时用 `update_with_ops` 把受影响的活跃归属会话迁移到新目录，失败时回滚已成功迁移项且空间定义保持原状；agent 复合键 `tool|sid` 必须拆为纯 sid 再调用 `set_workspace`。
7. 前端提示读取 `cascade` / `movedSessions`，失败明细要展示，确认文案与底部说明不得再写"不会改动平台会话数据"。
8. 会话级「修改所属空间 / 工作目录」是否真写回平台原始存储（改写前备份、按目录分桶的搬文件、目标冲突报错不覆盖）。
   会话重命名在有原生标题字段的工具上是否走 `agent_session_set_title` 写回并同步 `titleWrite` 能力声明。
9. 补单测 + 跑完第 7 节回归命令。
