# Changelog

本项目遵循 [语义化版本](https://semver.org/lang/zh-CN/)。

## [未发布]

### 重构

- **前端页面复用层（视图 + 平台适配器）**：账号 / 会话 / 空间三类管理页从「每个平台各写一套 JSX」收敛为
  「公共视图 + 平台适配器」，行为与后端接口保持不变：
  - 公共视图：`src/components/SessionsView.tsx`（工具平台 / AI 工具应用 / WorkBuddy 会话页共用）、
    `SpacesView.tsx`（工具平台 / WorkBuddy 空间页共用）、`AccountsView.tsx`（WorkBuddy 账号页与 16 个 AI 工具的账号页共用）。
    视图只负责布局、加载态 / 空态、搜索防抖、多选与确认弹窗骨架，不直接调用 `api`，也不写平台分支判断。
  - 平台适配器：`src/lib/adapters/*Adapter.ts` 封装各平台的数据映射、增删改查调用与全部提示 / 确认 / 空态文案；
    纯映射函数集中在 `src/lib/adapters/mappers.ts`。新增平台时只需新增一个适配器并复用同一套视图。
  - 公共层补充：`src/lib/format.ts`（`errText` / `formatTime` / `bytesText` / `shortPath` 等）、`src/lib/hooks.ts`
    （`useFeedback` / `useSelection`）、`ConfirmDialog.tsx`、`SessionEditDialog.tsx`，以及 `ui.tsx` 中的
    `TabButtons` / `BadgeList` / `smallSelect`；各页面内重复的本地 helper 已移除。
  - 账号管理：`AccountsPanel.tsx` 与 `AgentAccountsPanel.tsx` 改用同一套账号卡布局、空态与提示区
    （`ToolPlatformPanel.tsx` 保持独立，仅复用基础 UI 组件）。
  - 细节修正：会话 / 空间视图在切换平台或首次加载失败时不再闪现上一平台数据或空白虚线框；
    `SessionsView` / `SpacesView` 的 `BadgeList` 支持状态圆点徽章。
- **前端单元测试（Vitest）**：`npm test` 运行 `tests/` 下 4 个测试文件（55 项）：`format.ts`、
  `platformManifest.ts`（`folderKey` / `toolSourceOf` / 平台清单）、`adapters/mappers.ts` 行映射与 `cascadeHint`、
  账号与会话 / 空间适配器的筛选、排序、自动回退与确认文案；`vitest.config.ts` 同步 `@` 路径别名。

### 构建与发布

- **适配 GitHub Release 多平台发布**：发布流程从仅 Windows 扩展为多平台矩阵，在各自原生 runner 上编译并
  上传到同一个 GitHub Release：
  - **Windows x64**：`*-setup.exe` / `.msi`
  - **macOS Apple Silicon（arm64）**：`*_aarch64.dmg`
  - **macOS Intel（x64）**：`*_x64.dmg`
  - **Linux x64**：`.AppImage` / `.deb`
  见 `.github/workflows/release.yml`（`tauri-action` + `--bundles` 按平台裁剪产物）。
- **修复跨平台编译阻塞**：`base64` 依赖原只在 `[target.'cfg(windows)'.dependencies]` 声明，但
  `tool_sessions.rs` 在跨平台代码里用它回解扩展命名空间的 base64 工作区路径，会导致 macOS/Linux 编译失败；
  已将 `base64` 提升为通用依赖。
- **应用内更新检查按平台挑选安装包**：`updates.rs` 不再固定推荐 Windows 的 `.exe`，改为按当前运行平台/架构
  选择对应安装包（Windows exe/msi、macOS dmg、Linux AppImage/deb/rpm），避免把错误平台的包推给用户。
- **CI 增加非 Windows 编译校验**：`.github/workflows/ci.yml` 新增 macOS / Linux 的 `cargo test` 任务，
  及时发现只在非 Windows 平台暴露的编译或测试问题。

### 新增

- **统一账号管理：16 个 AI 工具应用全部接入「账号管理」**（与 WorkBuddy 账号页同一套操作习惯）：
  侧栏每个 AI 工具应用下都有「账号管理」入口（此前仅 CodeBuddy IDE / CLI / VS Code 插件支持账号切换），支持
  **捕获当前账号**（把本机此刻的登录 / 配置保存为账号档案）、**一键切换**（先备份本机当前文件，再整体写回目标档案；
  快照里没有的账号文件会一并清理，避免残留旧登录态）、**重命名 / 备注**、**用当前状态更新快照**与**删除档案**
  （只删 Nexum 保存的快照，不改动本机当前登录 / 配置）。
  - 覆盖 16 个来源：Claude Code（`.claude/.credentials.json`、`config.json`、`settings.json`）、Codex（`auth.json`、`config.toml`）、
    Gemini CLI（`.env`、`settings.json`、`oauth_creds.json`、`google_accounts.json`）、GitHub Copilot CLI（`config.json`、`providers.json`）、
    Qoder CLI（`~/.qoder/.auth/*`、`~/.qoder-cn/.auth/*`、两侧 `settings.json`）、OpenCode（`auth.json`、`opencode.json(c)`）、
    OpenClaw（`openclaw.json`）、Hermes（`.env`、`config.yaml`）、Pi（`auth.json`、`settings.json`、`models.json`）、
    Oh My Pi（默认 agent 目录与 `profiles/<name>/agent` 下的同名文件）、MiniMax Code（`config.yaml`）、
    Kimi Code（`config.toml`、`credentials/*.json`）、DeepSeek Harness（`.credentials.yaml`、`cordis.patch.yml`、`profiles/*/cordis.patch.yml`）、
    Antigravity（`~/.gemini/config/config.json`、`antigravity-cli/settings.json`）、Grok Build（`auth.json`、`config.toml`）、
    ZCode（`provider_config.json`、`credentials.json`）。只读写这些账号 / 配置文件，不触碰会话记录。
  - 账号档案保存在 `~/.nexum/tool-accounts.json` 与 `~/.nexum/tool-accounts/<tool>/<id>/`；切换前把本机当前文件备份到
    `~/.nexum/backups/tool-accounts/<tool>/<时间>/`（含 `manifest.json`），可一键打开备份目录。
    列表只显示脱敏摘要（邮箱 / 登录名 · 基础地址域名 · Key 末 4 位），不展示明文凭据。
  - 本机当前文件与某份档案逐文件哈希一致时自动标为「当前使用」（此前登录的不同账号也会被识别为「尚未保存为账号」）；
    快照缺失或损坏会明确报错且不改动本机文件；切换后会复核写入结果。
  - Copilot CLI / Antigravity 的官方登录令牌由工具保存在系统凭据存储，页面会明确提示这里管理的是其本机配置文件档案。
- **平台能力与导航同步**：`providers.rs` 中 16 个 AI 工具平台均声明账号管理与会话管理能力；应用页二级导航统一为
  「账号管理」+「会话管理」，WorkBuddy 与 CodeBuddy 系列继续沿用原有账号库与工具切换面板。
- **对齐 cc-switch 工具矩阵：剩余 11 个 AI 工具接入「会话管理」**：侧栏「应用」新增 **OpenCode、OpenClaw、Hermes、Pi、
  Oh My Pi（omp）、MiniMax Code、Kimi Code、DeepSeek Harness、Antigravity、Grok Build、ZCode** 11 个独立入口（带图标），
  每个应用页下只扫描并管理自己的会话，能力与已有 5 个 CLI 应用一致（搜索、正文滚动懒加载、重命名、置顶、回收站、恢复、
  彻底删除前备份、复制恢复命令）。
  - **文件型来源**：Pi / Oh My Pi（v2 沿 `parentId` 回溯活动分支，支持 `session_info` / `title` 显式标题）、Kimi Code（`state.json` + `wire.jsonl`）、
    DeepSeek Harness（`session.jsonl[.zstd]` 与 `session.vN.jsonl[.zstd]`，单 / 多 zstd 帧、去重、跳过 `subagent`/`delegationDepth` 子会话）、
    Antigravity（`transcript_full.jsonl`，`USER_INPUT` / `PLANNER_RESPONSE`，无 `content` 时回退 `thinking`）、Grok Build（`summary.json` + `chat_history.jsonl`，含归档目录）。
    软删把会话文件 / 整个会话目录移入 `~/.nexum/trash/agent-sessions/`，恢复按原路径移回。
  - **SQLite 型来源**：OpenCode（`opencode.db` v1/v2 与旧版 `storage/session` JSON）、OpenClaw（`openclaw-agent.sqlite` 的 zstd 事件 + 旧版 JSONL）、
    Hermes（`state.db`，含 `active/compacted` 过滤与 `\0json:` 结构化内容 + JSONL）、MiniMax Code（`runtime-state.sqlite`）、ZCode（`db.sqlite`，过滤 `time_deleted`、父任务与非交互任务）。
    这些来源采用「虚拟回收站」：软删只在 `~/.nexum/agent-sessions-state.json` 里标记、不改第三方数据库；彻底删除前先把数据库文件备份到
    `~/.nexum/backups/agent-sessions/`，再尽力删除库内会话 / 消息 / 分区记录并保留隐藏墓碑，防止被重新扫描出来。
  - 每条会话可复制恢复命令：`opencode -s <id>`、`pi --session <path>`、`omp --resume <path>`、`mcode --session <id>`、
    `kimi --session <id>`、`agy --conversation=<id>`、`grok --resume <id>` 等。
- **更多 AI 应用接入：每个应用页下都有完整的「会话管理」**（对标 cc-switch 工具矩阵的第一步）：
  侧栏「应用」新增 **Claude Code**、**Codex**、**Gemini CLI**、**GitHub Copilot CLI**、**Qoder CLI** 五个独立应用入口
  （各有官方图标），进入后与该应用的账号 / 其他能力并列展示「会话管理」页签，只扫描并管理本应用自己的会话：
  Claude Code（`~/.claude/projects`）、Codex（`~/.codex/sessions` 与 `archived_sessions`，识别 `session_index.jsonl` 线程标题）、
  Gemini CLI（`~/.gemini/tmp/*/chats`，支持旧版 `.json` 与新版 `.jsonl` 回放 / rewind）、
  GitHub Copilot CLI（`~/.copilot/session-state/<sid>/`）与 Qoder CLI（`~/.qoder` / `~/.qoder-cn`）。
  会话管理支持搜索（标题 / 目录 / 会话 ID / 恢复命令）、正常 / 回收站切换、批量操作；正文沿用滚动懒加载分页且不截断；
  重命名与置顶写入 `~/.nexum/agent-sessions-state.json`（不改原始会话文件）；移入回收站把会话文件 / 侧目录 /
  Copilot 整个会话目录移动到 `~/.nexum/trash/agent-sessions/`，恢复时按原路径移回；彻底删除前自动备份到
  `~/.nexum/backups/agent-sessions/`；每条会话可一键复制恢复命令（`claude --resume`、`codex resume`、
  `gemini --resume`、`copilot --resume=`、`qodercli/qoderclicn --resume`）。
- **cc-switch 能力适配蓝图**：新增 `docs/cc-switch-adaptation.md`，梳理 cc-switch 的 19 个工具矩阵与
  供应商 / 授权中心 / 路由聚合 / MCP / 提示词 / Skills / 会话 / 用量 / 工作区 / 同步 / 工具管理能力，
  对照 Nexum 定位（个人 AI 会话资产管理器）给出 P1–P4 分阶段适配路线与已完成清单。
- **会话正文改为滚动懒加载**：会话详情不再一次性载入并提示「仅显示前 400 条消息、超长单条已截断」。现在默认只加载最新一页
  （每页 60 条），优先显示最新消息并滚动到底部，向上滚动时按需加载更早的历史（游标翻页、滚动位置自动锚定不跳动），
  取消条数与单条长度上限，超长单条消息完整显示。WorkBuddy 会话、VS Code 扩展 / CodeBuddy IDE 会话与 CodeBuddy CLI 会话统一生效。
- **工具会话「绝对控制」：所有会话都可重命名 / 置顶 / 删除 / 恢复 / 彻底删除**：不再有「只读」限制。
  - VS Code 扩展 / CodeBuddy IDE：有 `codebuddy.db` 目录记录的会话沿用扩展版本号与写入方标记写入数据库；只在旧版历史索引里的会话
    （甚至无法解析出工作区路径的空会话）直接改写 `<ws>/index.json`（`name` / `nameSource: "user"`），自定义标题、置顶与回收站暂存
    记在 `~/.nexum/tool-sessions-state.json`；软删从索引摘除并可恢复，彻底删除会先备份索引与数据库。
  - CodeBuddy CLI：重命名向会话 `.jsonl` 追加 `custom-title` 记录（清空标题时先备份再移除旧记录），置顶记在本地状态；
    软删把 `<sid>.jsonl`、`.file-rollback.ndjson`、侧目录与 `file-history` 移入 `~/.nexum/trash/tool-sessions-cli/`，
    恢复时移回，彻底删除前先备份到 `~/.nexum/backups/tool-sessions/`。
- **VS Code 扩展 / CodeBuddy IDE 会话管理支持完整 CRUD**：工具平台「会话管理」页从只读浏览升级为可管理：支持重命名（写入扩展
  `custom_title`，留空恢复自动标题）、置顶 / 取消置顶、移入回收站（`deleted_at` 软删，可恢复）、彻底删除（先自动备份扩展会话数据库，
  再清理目录记录、关联表、本地历史会话目录与历史索引条目）以及按账号筛选、正常 / 回收站切换与批量操作。
  写入与扩展自身的会话目录命令保持同一套语义：先递增 `catalog_metadata.head_revision` 并把新版本号写入 `conversations.revision`，
  更新语句带旧 `revision` 条件做乐观锁，`updated_by` 标记为 `nexum`；旧版只在历史索引里出现的会话在首次写入时按扩展导入格式
  自动补建目录记录（工作区路径取自历史消息里的 `Workspace Folder` 提示，`workspace_key` / `workspace_uri` 与扩展一致）。
  重命名、置顶与删除只调整会话目录，不改动消息正文；如 VS Code / CodeBuddy IDE 正打开对应工作区，重新加载窗口后生效。

### 变更

- **空间管理完整 CRUD，级联作用于空间下全部归属会话**（工具 / AI Agent 平台，约定固化到
  `docs/SPACE_CRUD.md` 与仓库根 `AGENTS.md`）：

  - **软删空间**：空间移入回收站的同时，把其目录下的活跃会话一并移入各平台回收站，被连带移入的会话记入
    `Space::cascaded_sessions`；页面上会提示连带移入了多少条会话。
  - **恢复空间**：恢复空间定义，并只恢复 `cascaded_sessions` 中仍处于回收站的会话（删除空间前就已单独删掉的
    会话不会被复活）；恢复失败的留在清单里，可再次恢复空间重试。
  - **彻底删除空间**：先备份空间状态文件，再对该目录下全部归属会话（正常 + 回收站）执行彻底删除
    （各会话模块内部各自先备份平台原始数据）；全部删干净才移除空间定义，仍有会话删不掉时保留空间定义并提示原因，
    可稍后重试。
  - **合并重复空间**：冗余空间目录下独有的会话随目录并入自动归入保留空间，提示里新增 `movedSessions` 条数。
  - **批量失败逐条重试**：级联删除 / 恢复批量调用出错时逐条重试，隔离坏会话避免拖累整批。
  - 新建 / 编辑空间（改名、加删目录、置顶）仍不改会话数据，归属按目录实时变化。
  - 页面确认弹窗与底部说明按新语义重写：删除 / 恢复 / 彻底删除空间会真正改写工作区对应平台的会话原始数据。
  - 后端 `tool_spaces.rs` 新增 8 个内存桩单元测试（不碰真实平台数据），`cargo test --lib` 共 155 项通过。

## [0.4.0] — 会话 / 空间 / 任务管理 · 重复空间合并

### 新增

- **接入 CodeBuddy IDE / CodeBuddy CLI / VS Code CodeBuddy 插件**：侧边栏新增三个工具平台入口（各自官方图标），
  进入后是「账号切换」页：展示工具状态（是否安装、是否运行、当前登录账号、配置 / 数据库路径），
  支持「检测当前登录」与「从账号库切换」。
  - **CodeBuddy IDE**：国内版（`%APPDATA%\CodeBuddy CN`）与国际版（`%APPDATA%\CodeBuddy`）分别检测与切换，
    写入 `User\globalStorage\state.vscdb` 的 Safe Storage 加密登录态（`planning-genie.new.accessTokencn` /
    `planning-genie.new.accessToken`）；运行中时可勾选「关闭并重启」，未勾选则拒绝写入并提示先退出。
  - **CodeBuddy CLI**：检测 / 切换 `~/.codebuddy/settings.json` 的 `env.CODEBUDDY_AUTH_TOKEN`，
    按账号档位自动设置 `CODEBUDDY_INTERNET_ENVIRONMENT`（cn→`internal`，ai→`public`）与 `CODEBUDDY_BASE_URL`，
    同步 `~/.codebuddy-rotate/state.json` 与 `~/.codebuddy/local_storage` 档位缓存；切换前优雅关闭正在运行的
    CLI 进程，写入后回读校验，失败自动回滚。
  - **VS Code CodeBuddy 插件**：检测 `tencent-cloud.coding-copilot` 扩展与 VS Code 运行状态，写入
    `state.vscdb` 的 `Tencent-Cloud.coding-copilot.new.accessToken` 会话 JSON（merge 保留其它账号与私有字段）；
    切换前需完全退出 VS Code 或勾选「关闭并重启」（优雅关闭，绝不强杀；失败时尽量重新打开编辑器）。
  - **安全存储层**：新增 `safe_storage.rs`（Windows DPAPI + AES-256-GCM、macOS Keychain、Linux secret-tool /
    peanuts 兼容 Chromium v10/v11）与 `tool_process.rs`（跨平台进程枚举、优雅关闭、启动）。
  - **限制**：只有账号库中保存明文 token 的账号才能切换到这些工具；`$wbEncrypted` 加密凭据账号在列表里标注
    「加密凭据」并禁用切换（WorkBuddy 桌面端仍可正常切换）。账号列表接口新增 `plainToken` 字段。
- **安装包发布者改为 `pityfool`**：`src-tauri/tauri.conf.json` 的 `bundle.publisher` 设为 `pityfool`。

- **切换账号默认合并数据**：账号管理页点「切换」不再只是换登录态——默认先关闭 WorkBuddy、整库备份，
  把本机**所有账号**（同档位数据库内全部 `user_id`）的本地会话、空间分组、模型切换记录统一归并到目标账号，
  按关联组只保留最新副本、同名重复空间自动合并，再写入目标登录态并重启。
  切换确认弹窗会列出本机每个账号的本地会话 / 空间数与合并后总数；不想合并时可关闭「同时合并本机数据」开关改为仅切换登录。
  原本独立的「切换与迁移」页不再重复提供账号间迁移，统一以「账号管理 → 切换」为入口。
- **跨平台迁移（规划中）**：「切换与迁移」导航改为全局的「跨平台迁移」页，用于后续不同 AI 智能体平台之间的
  记录迁移（例如 WorkBuddy ↔ Codex / Claude Code）：可选择来源与目标平台，展示计划支持迁移的内容
  （对话记录、项目 / 空间分组、标题与整理结果）与迁移路线；当前版本按钮置灰并注明规划中。
- **会话管理**：按账号查看与搜索会话（标题 / 目录关键词），按空间、任务分组筛选「正常 / 回收站」；
  新增**数据源筛选**（全部 / 本地 / 云端，默认本地）：后端 `sessions_list` 新增 `source` 参数，
  返回 `source`、`sourceCounts`（当前条件下本地 / 云端 / 全部各自条数）与每行 `hasBody`；
  前端默认只看本地，本地为 0 条且云端有数据时自动切换到「全部（本地 + 云端）」并提示；
  **点击任意一条会话即可只读查看完整对话内容**（命令 `session_transcript` 解析本地 `projects/*/<id>.jsonl`，
  自动过滤客户端注入的 `<system-reminder>` 上下文、优先取 `<user_query>` 里的真实提问，超长会话截断并提示）；
  单条或批量修改标题、置顶 / 取消置顶、改所属空间与任务分组；删除进入回收站（`deleted_at` 软删，可恢复），
  彻底删除前自动备份数据库并清理关联记录。
- **空间管理**：查看每个空间的会话数、目录与固定状态，**点击空间打开详情**可查看项目目录与空间内的正常会话，
  再点其中的会话可直接查看对话内容；支持新建、改名、维护目录列表；
  「编辑空间 → 项目目录」通过**系统文件管理器**选择文件夹（支持多选），移除空目录时询问是否一并从磁盘删除；
  删除为软删（空间内会话变为未分组），支持恢复、彻底删除（先备份）；
  自动识别同名重复空间并给出一键合并入口。
- **空占位会话不再当作会话展示**：WorkBuddy 打开项目会自动生成 `wbHomeTaskPrewarm` 预热会话
  （无标题、正文缺失或 0 字节），以及从未发消息的空会话。此前它们会以「未命名会话」出现在会话列表与
  空间详情里，点开却提示没有正文文件（例如 `kicad-cli` 空间显示 3 条，其中 2 条是空壳）。
  现在以「本机本地 + 无标题 + 无本机非空正文」识别为空占位（`sessions::placeholder_ids`），从会话列表、
  空间会话数（`active_session_counts`）、空间合并与去重扫描中统一排除；有标题但本机缺正文的会话保留，
  并在列表与查看器中标注「无正文」，查看器会区分云端会话与本机正文缺失给出说明。
- **会话去重（内容指纹）**：会话管理页新增「去重」入口，按会话正文 jsonl 中消息行的内容指纹
  （把同一条消息里的 session id 归一后做双路 FNV-1a）识别「同一段对话的多份副本」，不依赖关联组——
  迁移合并后关联组为空时也能找出重复。弹窗先只读预览分组（保留哪份、哪些将移入回收站、目录与时间），
  确认后每组保留最近活跃的一份，其余移入回收站（`deleted_at` 软删，不动正文、可恢复），执行前自动备份数据库。
  界面文案统一为「移入回收站」（按钮「移入回收站 N 条重复会话」、徽标「可移入回收站」、成员徽标「移入回收站」），
  不再使用「隐藏」的说法；想彻底清理可到回收站里「彻底删除」。
  正文缺失的会话仅在「同标题 + 同目录」下只出现一种正文指纹时保守并入，否则不猜；完全无正文可参照时，
  同标题 + 同目录且标题不少于 4 字的副本才按标题成组。迁移 / 切换合并同样并入这套内容指纹去重，回执新增 `dedupContentHidden`。
- **任务管理**：任务分组没有独立表，由 `sessions.group_id + group_title` 聚合而成；
  支持从会话中选择成员新建分组、添加 / 移出成员、重命名与删除（只解除归组，不删除会话）。
- **通用账号范围条**：三个管理页共用「档位 + 账号 + 刷新」切换，默认定位当前登录账号。
- **迁移时自动合并重复空间**：迁移完成后同一账号下不再出现同名空间。

### 改进

- **平台图标改用各平台官方 logo**：侧边栏、平台页标题、跨平台迁移页等处的平台标记改为本地官方图标资源
  （`src/assets/platforms/`）：WorkBuddy、Claude Code（官方珊瑚色花火）、Codex（OpenAI 官方花结，跟随主题着色）、
  Gemini CLI（官方渐变星芒）、Cursor（官方深色方块图标）；未收录官方图标的平台仍回退为双字母缩写块。
- **账号头像显示官方头像**：账号列表接口新增 `avatarUrl`（优先 `profile_raw.avatarUrl`，其次登录快照
  `workbuddy_auth.account.avatarUrl`，仅接受 http/https 地址）；重新捕获登录态或扫码采集账号时，新资料没带头像
  会保留账号库里的旧地址。前端账号卡片、切换确认弹窗与账号详情弹窗改为显示官方头像；没有头像地址或图片加载失败
  （签名过期 / 离线）时自动回退为首字母色块。手机号登录的账号官方本身不提供头像，仍显示首字母。

### 修复

- **编辑空间移除目录会清空全部关联目录**：原先在空目录询问里点「删除空目录」后，仍以整份 `folders` 列表
  调 `space_update` 整表替换，一旦本地列表与库不一致就会把其它目录一起清掉。现在改为增量命令
  `space_folder_remove`：按 `(space_id, path)` 只删除被点中的那一行，其余目录原样保留，
  `primary_folder_path` 指向被删目录时自动顺延到剩余的第一个目录；若选择同时删除空目录，
  会先探测并删除该空目录（非空 / 符号链接 / 盘根拒绝），删除失败则空间关联保持不变。
  移除成功后立即落库并回读列表，弹窗提示「已移除并删除空目录「…」，已保存；该空间还剩 N 个目录」。
- **迁移后出现同名且为空的空间分组**：迁移把来源账号空间改归属到目标账号后，若两边存在同名空间，
  会并排出现两个同名分组（来源那个通常是空壳）。现在迁移事务内自动按「同名 + 目录一致（或仅一边有目录）」
  合并：会话与目录并入保留项（优先保留会话更多、有目录、排序靠前、创建更早的一项），空壳移入回收站；
  目录不同的同名空间各自保留。迁移预检会提示将合并的空间数，完成回执展示「合并重复空间」计数。
- **切换账号后账号管理页不刷新**：点击切换成功后立即重新拉取账号列表与系统状态，当前登录标记、
  顶部「当前登录」与切换回执无需重启 Nexum 即可更新。
- **切换后账号昵称变成 uid**：WorkBuddy 5.6+ 登录态里的 `nickname` 是 `$wbEncrypted` 加密信封，
  原先「切换前记录当前登录快照」会把读不出的空昵称写回账号库，覆盖已有显示名。
  现在合并快照时保留账号库中的昵称 / 邮箱 / 手机号 / 备注；对已缺昵称的账号会从本机 WorkBuddy
  日志中的 `userId → userNickname` 本机回填（不联网），仍缺失时显示为「未命名账号 xxxxxxxx」。
- **切换后 WorkBuddy 侧栏为空**：原先「切换」只改登录态，切到本机没有数据的账号后侧栏是空的且没有解释。
  现在切换默认合并本机所有账号的数据到目标账号；弹窗同时给出每个账号的数据量与合并后总数，
  关闭合并开关时若目标账号没有数据会明确警告。切换回执展示合并账号数、会话数、去重与重复空间合并结果。

### 测试

- Rust 单元测试 89 项全通过（新增 SQLite 辅助、路径规范化、重复空间合并 / 幂等、空间 CRUD、
  工具平台会话扫描（VS Code 扩展 / CodeBuddy IDE / CodeBuddy CLI）与扩展正文解析（标签剥离 / 图片占位 / 时间解析）、
  会话数据源筛选（全部 / 本地 / 云端 + 各自条数）、空占位会话识别与排除、非空正文索引、
  会话正文解析（过滤系统注入上下文 / 取 user_query / 图片占位 / 字符串 content 兼容）、
  按 `(space_id, path)` 增量移除目录 / 主目录顺延 / 不存在目录无副作用、
  任务分组生命周期、会话列表筛选 / 更新 / 软删恢复 / 彻底删、空目录探测 / 删除保护、
  内容指纹去重（同正文成组、保留最新、云端会话不参与、缺正文按标题保守回退 / 多种正文不猜）、
  日志昵称解析与展示名回退、多账号统一合并 / 云端会话保留 / 幂等 / 去重隐藏时间戳、
  扩展会话目录 CRUD（重命名 / 置顶写 `custom_title` / `pinned` 并递增 `head_revision`、软删恢复、
  彻底删除清理关联表与历史目录并备份、旧版索引会话自动补建目录记录、扩展工作区 URI 归一等）。

## [0.3.0] — 账号体验焕新 · 设置 · 应用更新

### 新增

- **OAuth 扫码添加账号**：WorkBuddy 国内版扫码授权 / 国际版网页授权，授权完成后自动采集凭据入库，可直接一键切换。
- **二级侧边栏**：左侧平台栏 + 当前应用导航（账号管理 / 切换与迁移 / 设置 / 应用更新）。
- **账号详情弹窗**：查看邮箱 / 手机 / 档位 / 添加方式，编辑显示名与备注；账号 ID 收进「高级信息」按需查看与复制。
- **设置页**：主题（跟随系统 / 浅色 / 深色）、启动时自动检查更新、网络代理、数据与备份目录、安全提示。
- **应用更新页**：检查 GitHub Releases 最新版本、展示更新说明与安装包，一键下载安装包或打开发布页。
- **GitHub 自动发布**：推送 `v*` 标签（或手动触发并填写 tag）后自动运行测试、构建 Windows 安装包并发布正式 Release，发布说明自动从 CHANGELOG 提取。

### 界面优化

- 账号列表不再展示 uid、文件路径等技术信息，改为昵称 / 邮箱 / 手机号 / 备注；
- 切换前使用确认弹窗，迁移完成页备份路径默认折叠；
- 迁移确认由输入 uid 前 8 位改为输入来源账号名称（后端仍兼容 uid 前 8 位）；
- 更新说明支持标题 / 列表 / 粗体等基础 Markdown 渲染。

### 修复

- 窄窗口下迁移页标题与步骤条相互挤压的问题；
- 手机号与展示名相同时账号副标题重复显示的问题。

### 测试

- Rust 单元测试 21 项全通过（新增 OAuth 端点与域名校验、版本比较、Release 解析、打开链接白名单等）。

## [0.2.0] — 品牌化 · 一键切换 · 多平台骨架

### 新增

- **品牌重塑为 Nexum**：自有 logo、紫→青品牌渐变、侧边栏导航、light/dark 双主题。
- **一键切换账号**：本机保存登录凭据，点一下即以目标账号重启 WorkBuddy。
- **切换并迁移**：切换登录的同时把来源账号会话/空间数据改归属到目标账号。
- **多平台架构骨架**：`providers.rs` 平台注册表，WorkBuddy 已支持，Claude Code /
  Codex / Gemini CLI 等预留入口与占位页。
- 账号库支持完整凭据导入/导出（同构 JSON，可备份迁移）。

### 变更

- 退出标记修正为追加 `.logged-out` 后缀（原实现误替换扩展名）。
- exe 定位改为读取真实运行进程路径 + 扫描 `versions/*/`，修复启动失败。
- 登录态写入采用原子写 + 写后按值校验，加密信封原样保留。

### 测试

- Rust 单元测试 13 项全通过（登录态、去重、平台注册表等）。

## [0.1.0] — 初版

- WorkBuddy 会话数据归属迁移（改 `user_id`，不复制）。
- 按关联组去重（作用域限定来源 + 目标）。
- 整库在线备份、二次确认。
