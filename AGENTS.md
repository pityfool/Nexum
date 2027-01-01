# AGENTS.md — Nexum 开发约定

面向在本仓库工作的 AI / 开发者：先读本文件，再动手。超出本文件范围的细节见 `docs/`。

## 项目与常用命令

Nexum 是 Tauri v2 桌面应用（Rust 后端 `src-tauri/` + React/TS 前端 `src/`），用于多 AI 智能体平台的
账号切换、会话管理与空间管理。文档：`docs/PLATFORMS.md`（平台接入分层）、`docs/SPACE_CRUD.md`（空间级 CRUD 约定）、
`docs/cc-switch-adaptation.md`、`CHANGELOG.md`。

```bash
cd src-tauri && cargo test --lib          # 后端单测（当前基线 267 passed）
cd src-tauri && cargo check --all-targets # 后端全目标编译告警检查
npm test                                  # 前端单测（Vitest：tests/*.test.ts，当前基线 118 passed）
npx tsc --noEmit                          # 前端类型检查
npm run build                             # 前端构建
```

## 最高原则：对平台原始数据「绝对 CRUD」

- Nexum 不是只读查看器。会话 / 空间的删除、恢复、重命名、置顶、改目录、彻底删除都要真正写回
  **平台自己的原始存储**（文件 / SQLite / 扩展索引 / `state.vscdb` 等），不允许"只改 Nexum 自己的索引"。
- **任何改写平台原始数据前必须先备份**，并把备份路径随返回值交给前端展示。
  备份受设置 `backupBeforeWrite`（`~/.nexum/settings.json`，默认 `true`，设置页「数据与备份 → 操作前自动备份」开关）
  统一控制：开启时所有保护性备份照常执行并创建备份目录；关闭时所有备份点统一跳过，不创建备份目录，
  返回 `backup: null`，写操作本身仍照常执行。新增备份点必须走 `settings::backup_enabled()` 判定
  （或 `db::backup_sqlite_if_enabled`），不得绕过开关直接写备份目录。
- 平台无原生空间实体时，空间定义由 Nexum 维护（`~/.nexum/tool-spaces.json`），但这只是索引层；
  空间级操作必须级联落到平台会话模块（见下节）。
- 不把「纳入空间」「只读打开」这类弱语义重新加回来；用户明确要求「会话管理 / 空间管理都是完整 CRUD」。

## 插件 5.1（VS Code / CodeBuddy IDE）存储约定

- 两代存储必须同时兼容：旧版 `<ext_root>/<uid>/<seg>/<ns>/history/<wsHash>/<cid>/messages/*.json`，
  插件 5.1 的目录索引 `codebuddy.db.conversations` + 正文
  `~/.codebuddy/projects/<cli_project_dir_name(cwd)>/<cid>.jsonl`。`cli_project_dir_name` 必须先按
  `fs_path_norm` 把盘符小写、去尾分隔符，否则在区分大小写的文件系统上目录对不上插件。
- **runtime_provider 决定正文读取方**：`cbc` → 读 5.1 jsonl；`codebuddy-ide-4` → 触发插件的
  legacy materialization 去读旧 `history` 目录。凡是把正文转成 jsonl / 删除旧 history 副本的会话，
  `conversations.runtime_provider` **必须为 `cbc`** 且登记 `conversation_runtime_sources`，
  否则列表能显示标题但点开会报「legacy body materialization failed」。
- 迁移引擎 `tool_sessions::migrate_to_v51` 幂等：先写 jsonl / 补 db 行，成功后再备份并删旧目录与索引；
  单条失败完整回滚（撤销本次新建 jsonl 与 db 行、从备份恢复旧副本），同时自愈已迁移 / 插件导入行的
  provider 错绑。任何写回前都备份 `codebuddy.db` 与被删目录，结果 `backup` 返回整个备份目录。
- **归属定位铁律**：5.1 jsonl 与 CLI 共用 `~/.codebuddy/projects`，所有按 `convId` 的读写 / 删除
  必须经 `resolve_ext_jsonl` 校验 `(uid, workspace)`（工作区顺序由 `ext_workspace_of_conv` 统一给出），
  绝不能仅凭裸 `convId` 全局匹配；批内去重 key 与列表去重 key 也必须带 `uid`。
- `cleanup_empty_history_ws` 只在目录除 `index.json` / `.index_bak.json` 外完全为空时才能删索引，
  且索引备份失败即中止；否则未索引的旧正文目录会在插件与 Nexum 两侧同时隐身。
- `open_ext_write` 补建 db 行时按正文位置选择 provider（已有 jsonl → `cbc` + runtime source；
  仅有旧 `history` → `codebuddy-ide-4`）；批量软删逐条容错并回报 `failed`，不得中断整批。
- **jsonl 行结构必须与插件 5.1 自身转换器同构**（`convert_ext_conv_to_jsonl`）：`providerData` 按插件
  `createHistoryProviderData(extra)` 映射，绝不把旧 `extra` 原样塞进去；ISO8601 `createdAt` 解析成
  毫秒并强制单调；`parentId` 逐行链式；assistant `message` 带 `status: "completed"` 与
  `providerData.messageId`；`reasoning` 用 `rawContent`；`function_call_result` 同时写
  `output: {type:"text",text}` 与 `providerData.toolResult`；每个请求结束写 `acp-terminal-state`。
  否则插件侧会出现「标题可见、正文只显示用户提问、助手回复与工具调用丢失」。

## 空间级 CRUD 约定（必须遵守，细则见 `docs/SPACE_CRUD.md`）

对工具 / AI Agent 平台的空间执行 CRUD，**默认作用于该空间下的全部归属会话**：

- 归属判定：会话工作目录（tool 平台 `workspace` / agent 平台 `projectDir`）经 `norm_dir` 归一后与空间
  `folders` 归一集合**精确匹配**；后端 `norm_dir` 与前端 `platformManifest.ts::folderKey` **跨平台完全一致**
  （统一 `\`、去尾分隔符、转小写，不加 `#[cfg(windows)]` 条件），避免非 Windows 构建下前后端口径撕裂。
- 会话 id 口径：tool 平台为 5 段复合键，agent 平台为 `tool|sid`。`delete` / `restore` / 会话列表用复合键，
  而 `agent_sessions::set_workspace` 用纯 sid；`migrate_session` 必须 `split_once('|')` 并校验平台前缀
  （`set_workspace` 也兼容复合键作为防御），否则 16 个 agent 平台编辑空间目录会 100% 迁移失败。
- 软删空间 → 目录下活跃会话全部移入各平台回收站后才置 `deleted_at`，被连带移入的 id 记入
  `Space::cascaded_sessions`；有活跃会话删不掉时**保留空间定义**便于重试，避免隐形孤儿会话。
- 恢复空间 → 拒绝与活跃空间目录 / 名称重叠的恢复（防止合并后遗留项 / 重复空间复活），其余清空间
  `deleted_at` + 只恢复 `cascaded_sessions` 中仍 deleted 的会话；恢复失败的留在清单里可重试；
  删空间前就已单独删除的会话不复活。
- 彻底删除空间 → 先拒绝与活跃空间目录重叠的清理（避免回收站里的冗余空间误删活跃空间会话），再备份空间状态文件，
  对目录下**全部**归属会话（活跃 + 回收站）硬删（各会话模块内部再各自备份），全部干净才移除空间定义；
  有残留保留空间以便重试。例外：已在回收站、目录被活跃空间占用且 `cascaded_sessions` 为空的历史冗余定义，
  **仅移除这条定义、不删任何会话**，保证旧版合并遗留的回收站条目仍可清理。
- 回收站空间的 `sessionCount` / `folderViews[].sessions` 只显示 `cascaded_sessions` 条数，不得显示活跃目录的会话数
  （那些会话属于重叠的活跃空间，否则界面会误以为彻底删除会删掉它们）；改名只改 `name`，绝不置 `deleted_at`。
- 合并重复空间 → 同名（忽略大小写）或绑定同一归一目录的活跃空间按连通分组合并，冗余目录并入保留空间、
  **冗余空间定义直接移除**（合并前整文件备份，可从备份回滚；不软删进回收站以免恢复时复活重复），
  会话不改数据（随目录自动归入），返回 `movedSessions`。前端 `countDuplicateSpaces` 同口径。
- **编辑空间目录 = 连带迁移空间下的归属会话**：`update_with_ops` 比较新旧 `folders` 的 `norm_dir` 集合，
  把因移除旧目录而失去归属的活跃会话逐条写回新目录（目标取第一个新增目录，否则第一个目录；走
  `tool_sessions::migrate_workspace` / `agent_sessions::set_workspace`，改写前会话模块各自备份）。
  全部成功才保存空间定义；有失败或新目录为空且有归属会话时报错并保持空间原状，**部分失败时逐条回滚
  已成功迁移的会话到原目录**（回滚也失败如实列出），返回
  `cascade: { action: "update", sessions, failed[], backup }` 供前端提示「N 条会话已同步迁移到新目录」。
  千万不要再写成「编辑空间只改 folders、不动会话」，否则旧目录残留会话会被 `adopt_orphan_spaces`
  二次登记成幽灵 / 重复空间。仅改名 / 置顶 / 大小写或分隔符变化不触发迁移。
- 空间模型与 WorkBuddy 对齐（**没有只读的「自动」分组**）：未归属任何活跃空间的会话目录在 `list` 时由
  `adopt_orphan_spaces` 自动登记为真实空间（名称取目录名，落盘 `tool-spaces.json`），与手动空间完全同权
  （编辑 / 置顶 / 删除 / 恢复），并进入「编辑会话 → 所属空间」下拉（适配器取全部活跃空间，不按 `sourceKind` 过滤）。
  判断目录是否「已登记」时要包含**回收站里的空间**，避免删空间后同一目录被重新登记；
  `scan_platform_dirs` 只统计**活跃会话**所在目录（仅剩回收站会话的旧目录不会复活成幽灵空间）。
  所有 `tool-spaces.json` 读-改-写入口都在 `STORE_LOCK` 内串行执行，避免并发 `tool_spaces_list` 重复登记同目录空间。
- 返回口径：删除 / 恢复 / 彻底删除 / 编辑在列表视图上附 `cascade: { action, sessions, failed[], backup }`；
  合并返回 `{ ok, mergedGroups, mergedSpaces, movedSessions, backup }`。
- 级联实现统一在 `src-tauri/src/tool_spaces.rs`（`SessionOps` 抽象 + `update_with_ops` / `run_delete` /
  `run_purge` / `merge_duplicates_in_store` 纯内存函数，便于注入内存桩单测）；批量会话操作失败时逐条重试隔离坏会话。
- 前端 `src/lib/adapters/toolSpaceAdapter.ts` + `src/components/ToolSpacesPage.tsx` 必须展示
  `cascade.sessions` / `cascade.failed` / `movedSessions`，`remove` / `purge` 有 `failed` 时抛错提示
  （空间定义被保留可重试），确认弹窗与底部说明不得再写「不会改动平台会话数据」。
- 修改或新增空间级操作时**补单测**（`tool_spaces.rs::tests` 的 `FakeSessions` 内存桩，不碰真实平台数据）。
- WorkBuddy（`spaces.rs`，数据库实体）同口径：空间 `pinned` 随 `space_update` patch 可选持久化（不传保持原值）；
  软删空间把 `sessions.space_id` 置空并把受影响的会话 id 记入 `~/.nexum/space-cascade.json`，恢复空间时回填；
  彻底删除先备份整库，连带硬删归属会话（含已在回收站的）后再删空间行；`delete / restore / purge` 返回都附 `cascade`
  与 `clearedSessions / restoredSessions / deletedSessions`，前端 `workbuddySpaceAdapter` 据此生成提示。
- **WorkBuddy 空间目录变更 = 归属会话目录（`sessions.cwd`）跟着走**：`space_update`（传 `folders`）与
  `space_folder_remove` 在目录集合变化（或集合未变但存在目录不属于本空间的存量陈旧会话）时，把该空间下
  `cwd` 不在新目录集合里的会话迁到目标目录（优先本次新加入的目录，否则新列表第一个目录），只改名 / 置顶不搬迁
  已匹配的会话；正文按 `~/.workbuddy/projects/<workbuddy_project_dir_name(cwd)>/`（去冒号、分隔符转 `-`、保留大小写）
  整包搬移 `<sid>.jsonl` / `<sid>.*` / `<sid>/` 并改写 jsonl 顶层的 `cwd`，目标冲突只记 warning 不覆盖；确有会话
  要迁移时先按 `backupEnabled` 备份整库并把正文备份到同一备份目录，返回 `cascade: { sessions, target, warnings, backup }`。
  前端 `SpacesPage` 通过 `spaceFolderCascadeNote` 提示「N 条会话的目录已同步为『…』」。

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
- **能力矩阵必须如实**（`providers.rs::tests::capability_matrix_matches_space_workspace_and_resume_reality` 守护）：
  19 个工具 / agent 平台声明「空间管理」；15 个 agent 工具声明「修改工作目录」，Antigravity 标 `false`；
  只有扫描结果真有 `resumeCommand` 的工具才声明「复制恢复命令 = true」（OpenClaw / Hermes / DeepSeek Harness /
  ZCode 没有可复制命令，标 `false`）。新增能力或修改实现时同步更新 `capabilities` 与测试。
- **官方图标未收录时统一走双字母回退**：`brand.tsx::PLATFORM_LOGO` 没有素材时不伪造 logo，只填
  `platformManifest.ts::monogram`（Pi / Oh My Pi / Kimi Code / Grok Build 即如此），`PlatformGlyph` 自动渲染缩写块。

## OAuth 2.0 登录约定（`src-tauri/src/oauth2.rs`）

- 这是面向**全部已适配平台**的标准 OAuth 2.0 授权码 + PKCE（S256）引擎（通用后端能力），但**当前真正完成的只有
  Gemini CLI**（内置端点 / 作用域 / `~/.gemini/oauth_creds.json` 原生写回）。WorkBuddy 的「扫码登录 / 网页登录」
  （`oauth.rs`）本身也是 OAuth 授权登录（官方 `/v2/plugin/auth/state|token` 的 `state` 轮询式，官方内置客户端，
  无 `redirect_uri` / `code` / PKCE），继续开箱即用：不要在文案里把扫码登录说成「不是 OAuth」。
  授权回调只允许 `127.0.0.1` 回环端口，不增加自定义 scheme 深链或 WebView 拦截。
- **「添加账号」入口白名单**：只有 `platformManifest.ts::OAUTH2_LOGIN_PLATFORM_IDS`（当前仅 `gemini-cli`）里的平台
  才在账号页提供 OAuth 2.0 登录入口，且**必须放在「添加账号」弹窗里作为方式选项**（与 WorkBuddy 的
  `AddAccountDialog` 同一交互：`AgentAccountsPanel` 点「添加账号」先弹方式选择，含 `OptionCard` 的
  「OAuth 2.0 登录」与「捕获当前账号」；`createAgentAccountAdapter(data, { oauth2 })` 把主按钮标签切为
  「添加账号」且不因本机未登录而禁用）。不要在头部额外放按钮（`AccountsView` 不再有 `extraActions`）。
  未完成平台（三个 CodeBuddy 工具平台与其他 15 个 Agent 工具）不得提供该选项，避免点了才提示“尚未配置”；
  WorkBuddy 账号页（`AccountsPanel`）已有官方「扫码登录 / 网页登录」，同样不重复放。
  设置页 `OAuth2ConfigDialog` 同样只列出白名单平台（配置了却没有发起入口的条目是死配置）。
- **诚实性红线 / 源码不内置凭据**：`builtin_config` 只能放已公开可查证的端点与 Scope，
  **任何平台的 `clientId` / `clientSecret` 都必须留空**，绝不猜测、伪造或复用闭源客户端凭据——公开客户端
  （如 Gemini CLI 的 Google OAuth 客户端）的字面量同样不得写进源码，否则会被 GitHub secret scanning
  推送保护拦在 push 阶段（当前仓库历史曾被此拦截）。Gemini CLI 的客户端凭据由用户通过设置页
  `~/.nexum/oauth2-config.json` 填写，或环境变量 `NEXUM_GEMINI_CLIENT_ID` / `NEXUM_GEMINI_CLIENT_SECRET`
  提供（配置优先、环境变量兜底，且不写入配置文件）。后端单测 `builtin_configs_never_embed_client_credentials`
  与 `ready_only_after_credentials_configured`（+ 前端 `tests/adapters.test.ts` 的白名单守卫）共同守护。
  未填写凭据时 `OAuth2LoginDialog` 会明确引导去设置页，而非假装可用。
- 逐平台配置存于 `~/.nexum/oauth2-config.json`（只保存与内置值不同的字段），`effective_config` 合并时校验
  端点必须 `https://` 或本机 `http://127.0.0.1|localhost`，`tokenAuthMethod` 只能是 `none` /
  `client_secret_post` / `client_secret_basic`。
- 授权流程：`oauth2_start` 绑定回环随机端口、生成一次性 `state` 与 PKCE `code_verifier`；
  `oauth2_poll` 轮询取回调（常量时间比较 `state`、回调路径必须等于配置的 `redirectPath`），用授权码换令牌、
  拉资料、写凭据、建账号档案；`oauth2_cancel` 必须释放监听。前端轮询间隔 1.2s，关窗时调 `oauth2_cancel`。
- 凭据写回：平台内置格式（`builtin_credential_file`，目前仅 Gemini CLI）或用户自定义 `credentialJson`
  模板；文件已存在且 `settings::backup_enabled()` 为真时先备份到 `~/.nexum/backups/oauth2/<平台>/<时间>/`，
  写回走 `fsutil::durable_write_str`。`uses_account_library`（WorkBuddy 与三个 CodeBuddy 平台）走
  `accounts::save_collected`，其余 AI Agent 工具走 `tool_accounts::capture`；建档案失败只记 warning。
  （这些分支为后端通用能力保留；在对应平台补齐配置与写回格式前，账号页不会暴露入口。）
- **开放新平台前先做完**：在 `oauth2.rs` 补内置端点与 Scope + 原生凭据写回格式 + 单测，再登记
  `OAUTH2_LOGIN_PLATFORM_IDS` 并补前端白名单测试；只配置了端点但没有可用客户端配置入口 / 写回格式的平台继续不放入口。
- **登录凭据有效期探测（本机时间判断，不联网）**：`credential_expiry.rs` 是唯一判定口径——能解析出到期时间
  （`expiresAt` / `expiry_date` / `expires` 等，秒 / 毫秒 / RFC 3339 自动归一）时按当前时间比较：剩余超过 7 天
  `valid`、7 天内 `expiring`、已过期但仍有未过期（或未记录到期时间）的刷新令牌 `refreshable`、否则 `expired`；
  保存了凭据但无到期时间（API Key / 加密信封）为 `unknown`，没有凭据为 `missing`。
  `accounts::list_payload` 每条账号附 `credential`；`tool_accounts::payload_ctx` 按账号快照文件内容
  （JSON / JSONC / TOML / YAML / `.env`，最后回退逐行扫描）附 `credential`，只读快照、不联网、不改写文件。
  前端 `src/lib/credential.ts` 统一徽章与详情文案（`登录已过期` danger；`凭据即将过期` / `已到期 · 可续期` warn），
  列表映射与三个账号详情弹窗直接复用，不要在页面里另写一套判定或重复展示正常 / 无法判断的状态。
- **行内「刷新 Token / 掉线」控件**：`src/lib/credential.ts::tokenControlOf` 是唯一口径——把 `credential` 与
  最近一次联网校验结果映射为 `AccountRow.tokenControl`（凭据已过期 / 可续期，或联网判定 `invalid` 时
  `offline = true`，控件显示「掉线」；联网判定 `valid` 覆盖本机过期判定；`missing` 不显示；不支持联网刷新时
  禁用并在悬停提示原因）。三个账号页把最近一次校验结果（按账号 id / uid）传给适配器，
  `AccountsView` 行内渲染控件并在点击时回调 `onRefreshToken`，结果通过 `AccountsViewHelpers.notify` 提示；
  详情弹窗不再放联网检测按钮。
- **登录凭据联网校验（第二层，用户主动触发）**：`credential_probe.rs` 是唯一口径——只对内置稳定校验端点的
  平台发只读 GET（WorkBuddy 国内 `www.codebuddy.cn` / 国际 `www.workbuddy.ai` 的 `/v2/chat/completions`
  网关鉴权；claude-code `api.anthropic.com/v1/me`；gemini-cli Google userinfo 或 API Key 模型列表；
  codex `api.openai.com/v1/models`），其余平台返回 `unsupported` 并说明原因。凭据只发给签发方官方端点，
  请求头 / 响应正文不进日志、不回前端、不落盘；不刷新令牌、不改写任何账号文件；只在用户点账号列表行内
  「刷新 Token」控件（或掉线的「掉线」控件）时执行，绝不在列表加载时自动联网。结果 `outcome` 分 `valid` / `invalid` / `indeterminate`（网络失败、
  403 地区限制、429、5xx、未知状态）/ `unsupported`，`httpStatus` 与 `message` 均不含凭据；
  WorkBuddy 网关卡点：401 判失效，其它 4xx 说明已通过鉴权（有效），403 / 429 / 5xx 一律 `indeterminate`。
  新增平台校验规格时在 `tool_probe_spec` 增加分支、同步 `supports_tool` 并补单测（分类与快照提取是纯函数，
  单测不联网）；`tool_accounts::payload_ctx` 的 `probeSupported` 控制行内控件是否可联网刷新。

## 跨平台迁移（`src-tauri/src/cross_migrate.rs`）

- 口径：来源为全部支持会话管理的平台（写入成功的来源会话会移入来源平台回收站），目标限定 12 个文件 / JSONL / JSON 存储的平台
  （`TARGETS`：workbuddy、claude-code、qoder-cli、codex、gemini-cli、copilot-cli、pi、omp、kimi、dsh、agy、grokbuild）；
  其余平台会话在第三方数据库里，只可迁出，选为目标时返回明确错误。新增目标必须同步 `TARGETS`、`write_agent_target`
  分支与 `every_file_target_roundtrips_through_its_reader` 回读单测；`providers.rs` 的能力矩阵自动按
  `cross_migrate::supports_target` 为 12 个平台声明「可迁入 / 可迁出」、其余声明「仅可迁出」。
- 迁移语义：写入成功的来源会话一律移入来源平台回收站（WorkBuddy `sessions::delete(..., false)`、
  agent 平台   `agent_sessions::delete_with_env(env, &["tool|sid"], false)`、tool 平台
  `tool_sessions::delete(source_key, ids, false)`），之后可在来源平台回收站恢复；软删失败计入
  `trashFailed` / `trashError` 不中断，`ok = failed.is_empty() && trashFailed == 0`；前端接口与面板已无
  `move_source` / 复制 / 两边都留口径。
- Codex 回收站与 `session_index.jsonl` 同步：软删 / 彻底删除时备份并移除该会话在 `~/.codex/session_index.jsonl`
  的标题行（备份受全局备份开关控制），移动正文失败时补回索引行；恢复时先备份索引再补回标题行，
  避免迁移迁出后 Codex 侧仍显示已进回收站的会话。
- 字段映射（来源有对应字段的值必须带到目标，新增字段同步 `SourceMeta` / `FullSession`、各平台读写分支与
  `every_file_target_roundtrips_through_its_reader`）：标题、置顶与置顶时间（`pinnedAt`）、创建时间与最后活跃时间
  （`session_times` 优先会话级 `created_at` / `updated_at`，缺失才回退首末消息时间）、工作目录、来源空间名
  （WorkBuddy 取空间名；agent / tool 来源先查 Nexum 空间定义 `tool_spaces::space_name_for_folder_at`，否则目录名）、
  模型（Claude / Qoder 助手消息 `model`、WorkBuddy `sessions.model`）、正文与消息时间戳。Pi / OMP 标题写
  `session_info` 记录（不再写头部 `title`），Kimi `state.json.lastPrompt` 取最后一条用户消息。
- 幂等：`~/.nexum/cross-migrate.json` 按 `(source, sourceId, target)` 记录 `targetId` 与 `targetPaths`；
  `targetPaths` 全部存在才算有效，再次迁移跳过（`skipped`），目标文件缺失时重新迁移并替换旧记录。
  `sessions_payload(source, variant, target)` 的 `migrated` 只按给定目标统计，前端切换目标后已迁移标记不串台。
- 目标格式必须与 `agent_sessions` 读取器逐字段对齐（参考各 `write_*` 与回读单测）：Claude / Qoder `projects/<slug>/<sid>.jsonl`；
  Codex `sessions/YYYY/MM/DD/rollout-*.jsonl` + `session_index.jsonl` 标题；Gemini `tmp/<sha256(cwd)>/chats/session-*.json`；
  Copilot `session-state/<sid>/workspace.yaml` + `events.jsonl`；Pi / Oh My Pi `sessions/<slug>/<sid>.jsonl`；
  Kimi `sessions/<slug>/<sid>/state.json` + `agents/main/wire.jsonl`；DSH `sessions/<slug>/<sid>/session.jsonl`；
  Antigravity `brain/<sid>/.system_generated/logs/transcript_full.jsonl`；Grok `sessions/<sid>/summary.json` + `chat_history.jsonl`。
  无原生标题字段的平台（gemini-cli / dsh / agy）与置顶统一通过 `agent_sessions::update_with_env` 写本地覆盖层。
- WorkBuddy 目标：要求当前已登录对应版本（`auth::current_uid`）；写 `sessions` 表行（字段按 `table_info` 容错，
  含 `model` / `created_at` / `updated_at` / `space_id`）+ `projects/<workbuddy_project_dir_name(cwd)>/<sid>.jsonl`；
  `with_groups` 打开时用 `spaces::ensure_space_for_folder` 按工作目录复用或新建空间并回填 `space_id`
  （同名活跃空间命中时把新目录并入其 `space_folders`，不丢来源空间的多目录分组）；关闭时不建空间。
- 非 WorkBuddy 目标空间登记：`with_groups` 打开且目标不是 `agy`（Antigravity 不保存工作目录、无空间概念）时，
  用 `tool_spaces::ensure_space_for_folder_at(spaces_path, target, 来源空间名, cwd, now)` 复用（复用含该目录的活跃空间）/
  并入（同名活跃空间）/ 新建空间并写入 `tool-spaces.json`；`groups` 按 `(target|space_id)` 去重计数。
- 备份受 `settings::backup_enabled()` 控制：开启时只备份会被改写的既有文件（目标 WorkBuddy 数据库、Codex
  `session_index.jsonl`、来源 WorkBuddy 数据库，以及非 WorkBuddy 目标时存在的 `tool-spaces.json`）并写
  `manifest.json`（记录 `sourceTrashed` / `trashFailed` / `trashError`）；关闭时不建目录、返回 `backup: null`。
- 命令：`cross_migrate_targets` / `cross_migrate_sessions(source, variant, target)` /
  `cross_migrate_run(source, target, ids, source_variant, target_variant, with_groups)`；
  前端封装在 `src/lib/api.ts`，纯文案与校验口径在 `src/lib/crossMigrate.ts`（含 `tests/crossMigrate.test.ts`），
  页面为 `src/components/CrossMigratePanel.tsx`（默认开启空间分组、无「来源放进回收站」勾选项，文案按迁移语义说明来源会话会进入回收站）。

## 前端页面复用层（视图 + 适配器）

账号 / 会话 / 空间三类管理页采用「公共视图 + 平台适配器」，所有平台共用同一套布局与交互：

- 公共视图：`src/components/SessionsView.tsx`、`SpacesView.tsx`、`AccountsView.tsx`。视图只负责布局、
  加载态 / 空态、搜索防抖、多选与确认弹窗骨架；**不直接调用 `api`，不写 `if (platform === …)` 之类的平台分支**。
- 平台适配器：`src/lib/adapters/*Adapter.ts` 封装各平台的数据映射、增删改查调用与全部提示 / 确认 / 空态文案；
  纯映射函数放 `src/lib/adapters/mappers.ts`，统一行模型见 `src/lib/adapters/types.ts`。
  新增平台时写一个新适配器并复用对应视图，不要在页面里重新拼一套列表。
- 页面（`*Page.tsx` / `*Panel.tsx`）只保留平台特有的状态与插槽（如批量分配、账号详情 / 切换弹窗），
  通用操作句柄通过视图的 `helpers` / `feedback` 传入。
- 工具平台（CodeBuddy IDE / CLI / VS Code 插件）账号页复用 `AccountsView`：`ToolAccountsPanel.tsx` +
  `toolAccountAdapter.ts`（`isCurrentToolAccount` / `toolSwitchDisabledReason` / `toolAccountList`），
  不再用独立的 `ToolPlatformPanel`；禁用切换原因通过 `AccountRow.switchDisabledReason` 注入，
  状态卡与只读账号详情弹窗走 `renderAfter` / `renderExtra` 插槽。`mappers.ts::toolAccountRow` 负责行映射。
- **视觉与布局以 WorkBuddy 页为唯一基准**：所有平台的会话 / 空间 / 账号页共用同一套头部（标题 + 统计徽章 + 描述 +
  右侧主/次操作）、同一行范围条（`AccountScope.tsx::ScopeBarShell`：左范围选择 → 刷新图标按钮 → 右主操作）、
  同一搜索 / 筛选 / 页签区与行内操作（会话 `置顶 / 编辑 / 删除`，空间 `编辑 / 删除`）。
  不要给视图再加 `showRefresh` / `searchFlex` / `iconVariant` / `emptyIcon` / `pinAction` / `headerRight` /
  `confirmWidth` / `renderRowActionsBefore` 这类平台差异参数，也不要让页面自己拼头部或范围条。
- **「迁移」不是独立功能**：它就是「修改会话所属空间」。编辑会话弹窗的字段与 WorkBuddy 对齐（会话标题 / 所属空间 /
  置顶会话），不放「工作目录」路径输入、选择按钮或迁移复选框。工具平台在通用 `SessionEditDialog` 里只选
  所属空间（`SessionOwnershipFields.tsx`；空间绑定多个目录时各目录按「空间名 · 目录名」作为该空间下的独立选项），
  保存时内部调 `toolSessionMigrateWorkspace` 真写平台数据，迁移结果只作为成功后的只读结果弹窗；不要再单独加
  「迁移」按钮或迁移表单弹窗。
- **编辑会话归属字段公共组件**：`SessionOwnershipFields.tsx`（仅「所属空间」下拉，多目录空间合并进同一选项列表），
  工具平台 `ToolSessionsPage` 与 AI 工具 `AgentSessionsPage` 共用；`agy` 禁用提示等差异通过 props / children 注入，
  不要在两处各拼一套，也不要再恢复工作目录输入框。
- **CRUD 同样对齐（工作目录 = 所属空间）**：agent 平台（16 工具）会话在通用 `SessionEditDialog` 里同样只改
  「所属空间」。重命名优先调 `agent_session_set_title`（`agent_sessions::set_title`）：
  有原生标题字段的 13 个工具（Claude Code / Qoder CLI 的 JSONL `custom-title` 记录、Codex `session_index.jsonl`
  的 `thread_name`、Copilot CLI `workspace.yaml` 的 `name`、OpenCode / OpenClaw / Hermes / MiniMax Code / ZCode 的
  SQLite 列与旧版 JSON / JSONL、Pi / Oh My Pi 的 `session_info.name`、Kimi `state.json.title`、Grok Build
  `summary.json.generated_title`）真正写回原始存储（先备份到 `~/.nexum/backups/agent-sessions/`，返回
  `{ native, customTitle, steps, backup }`；`title` 留空清除原生标题、恢复默认标题）；没有标题字段的 3 个工具
  （Gemini CLI / DeepSeek Harness / Antigravity）与旧版 OpenClaw JSONL 退回本地覆盖层（`native: false`，
  `~/.nexum/agent-sessions-state.json`）。置顶仍只写本地 state（`agent_session_update`）。
  能力契约 `titleWrite: "native" | "overlay"` 由 `agent_sessions::title_write_mode` 派生并输出在
  `providers.rs::platforms_payload`，前端镜像 `platformManifest.ts::agentTitleWriteMode`；页面按它决定调用
  `agent_session_set_title` 还是把 `title` 写进 `agent_session_update`。改工作目录调 `agent_session_set_workspace`
  （`agent_sessions::set_workspace`）真正改写各工具原始存储里的工作目录字段（JSONL `cwd`、SQLite 列、`state.json`、
  `workspace.yaml`、`summary.json` 等），改写前备份到 `~/.nexum/backups/agent-sessions/`，返回 `steps` / `backup`。
  按目录分桶存放的工具（Claude Code / Qoder CLI 的 `projects/<slug>/`、Gemini CLI 的 `tmp/<sha256>/`）会把会话文件
  一并搬到新桶，目标已存在同名文件则报错不覆盖。Antigravity（`agy`）会话不保存工作目录，字段禁用并提示。
  适配器 meta 附带活跃空间 `spaces`（`agentSessionAdapter`，失败降级 `[]`）供 `matchSpaceByWorkspace` 归属匹配；
  `SessionOwnershipFields` 按 `folderKey` 对选项去重（与 `matchSpaceByWorkspace` 同口径），避免重复空间产生死选项。
  新增工具写回时在 `agent_sessions.rs::apply_workspace_change` 加分支并补单测（不碰真实用户目录）。
  写回失败语义：SQLite 更新 0 行 / 列缺失、文件型 0 条字段命中或关键文件缺失都必须报错，不能静默成功；
  按目录分桶的搬移（Claude / Qoder / Gemini）必须在改写和搬移前预检全部目标冲突，搬移失败回滚已搬文件。
- **Codex rollout 支持 zstd 压缩**：新版 Codex 把会话写成 `~/.codex/sessions/**/*.jsonl.zst`（旧版明文 `.jsonl`），
  扫描 / 头尾解析 / 正文加载 / `apply_codex_workspace` 必须同时支持两种格式；列表扫描只流式解压前 512KB 取头部
  （尾时间退回文件 mtime），避免为读最后一行而全量解压；改写压缩 rollout 时保持 zstd 压缩写回，否则 Codex 自身无法读取。
- **回收站文案按 `agentSessionAdapter.ts::agentTrashMode` 区分**：`file` 文件型（写「移动到 ~/.nexum/trash/」）、
  `virtual` 纯 SQLite 虚拟回收站（MiniMax Code / ZCode：只在本地 state 标记，绝不写搬文件）、`mixed`
  （OpenCode / OpenClaw / Hermes：SQLite 虚拟 + 旧版文件搬移）；确认弹窗、底部说明要与实际行为一致。
- **Antigravity（`agy`）不保存工作目录**：会话编辑弹窗禁用所属空间 / 工作目录字段并提示；
  `ToolSpacesPage` 以 `blockedNotice` 禁用空间管理并隐藏「新建空间」按钮，避免空转。
- 工具平台空间置顶在 `SpaceEditDialog` 的开关里（随 `toolSpaceUpdate` 提交），不在列表行内单独放按钮；
  重复空间统一用适配器给出的 `duplicateNotice` + `duplicates` 走「一键合并」，不在头部另加按钮。
- **会话去重全平台统一**：三套会话管理页（`SessionsPage` / `ToolSessionsPage` / `AgentSessionsPage`）都在范围条右侧放
  「去重」按钮，共用 `SessionDedupDialog` 弹窗（只读预览 → 确认后把多余副本移入回收站，可恢复）。
  后端统一走 `session_dedup.rs`：复用各平台既有 `transcript` 按游标翻页取全量 `(role, text)` 消息序列算正文指纹，
  相同指纹归为一组；缺正文的只在「标题（≥4 字符且非占位）+ 目录归一后完全一致」的缺正文会话之间保守归组，
  绝不与有正文会话混并；每组保留最近活跃一份（平手按 id 稳定），其余交给既有 `tool_sessions::delete` /
  `agent_sessions::delete`（`hard = false`）软删，执行前各平台自动备份、不修改正文。
  工具平台按所选账号 `uid` 限定范围，Agent 平台按当前工具限定范围。新增平台无需重写解析 / 去重规则，
  只要 `transcript` 与 `delete` 适配器接入即可。
- 公共基础设施：`src/lib/format.ts`（`errText` / `formatTime` / `formatSessionTime` / `bytesText` / `shortPath` / `shortHash`；
  会话相关时间一律用 `formatSessionTime` 保留原始时分秒，非会话时间用 `formatTime` 的相对/日期展示）、
  `src/lib/hooks.ts`（`useFeedback` / `useSelection`）、`ConfirmDialog.tsx`、`SessionEditDialog.tsx`、
  `SessionDedupDialog.tsx`，`ui.tsx` 的 `TabButtons` / `BadgeList` / `smallSelect`；不要在各页面重复定义 `errText` / `folderKey` 等 helper。
- 前端单测用 Vitest（`npm test`），测试放 `tests/*.test.ts`，覆盖纯函数（`format.ts`、`platformManifest.ts`、
  `adapters/mappers.ts`）与适配器的筛选 / 排序 / 回退 / 确认文案；改动适配器逻辑时同步补测试。

## 全平台原生模型管理（`src-tauri/src/platform_models.rs`）

- 所有 `supported` 平台都必须有「模型管理」入口（`App.tsx`）与原生配置实现（`platform_models::supports`
  静态守卫逐平台校验）；`cursor` 仍为 `planned`，不得声明该能力。
- WorkBuddy / CodeBuddy IDE / CodeBuddy CLI / VS Code CodeBuddy 插件沿用 `workbuddy_models.rs` 的
  `models.json` 核心；其余平台按各自原生格式直改：JSON / JSON5 子集 / TOML / YAML / `.env`，
  覆盖 Claude Code、Codex、Gemini CLI、Copilot CLI、Qoder CLI、OpenCode、OpenClaw、Hermes、Pi、
  Oh My Pi、MiniMax Code、Kimi Code、DeepSeek Harness、Antigravity CLI、Grok Build、ZCode。
- 统一命令 `native_platform_models_list` / `native_platform_models_save` /
  `native_platform_models_batch_delete` / `native_platform_models_test`；列表只返回 `hasApiKey` +
  `apiKeyMasked`，测试连接的明文密钥仅在后端从原生配置读取，绝不下发前端。
- 写前必须走 `settings::backup_enabled()`，备份到 `~/.nexum/backups/platform-models/<platform>/<时间>/`；
  批量删除一次校验、一次备份、一次写入，任何异常不落半成品。单端点平台（Claude / Gemini / Antigravity）
  原生只支持一个生效端点，UI 与能力说明必须如实提示。Qoder CLI 的 BYOK 官方要求 `/model` 向导，
  这里仅管理 `settings.json` 的模型别名。
- 前端统一入口：`ModelsPage.tsx`（CodeBuddy 家族）与 `NativeModelsPage.tsx`（其它平台），
  两者都提供多选、全选、批量测试连接与批量删除。

## 自定义模型（`src-tauri/src/workbuddy_models.rs`，WorkBuddy / VS Code CodeBuddy 插件共用）

- 管理模型端点配置（上游中转站接入）：WorkBuddy 国内 / 国际版分别读写 `~/.workbuddy/models.json` /
  `~/.workbuddy-ai/models.json`；VS Code CodeBuddy 插件读写 `~/.codebuddy/models.json`（与插件自身
  「设置 → 模型 → 自定义模型」同一份文件）。插件路径与插件同口径：`WORKBUDDY_CONFIG_DIR` 优先于
  `CODEBUDDY_CONFIG_DIR`，均未设置时用 `~/.codebuddy`。`ModelTarget` 统一解析
  `workbuddy-cn` / `workbuddy-ai` / `vscode-codebuddy`，旧命令继续接受 `cn` / `ai`。
  前端入口是 `src/components/ModelsPage.tsx`（接受 `platform`）；其它平台见上一节 `platform_models.rs`。
- **读-改-写必须保形**：顶层可能是数组或 `{ models: [...] }` 包装对象（其余键保留）；每条记录里未识别的字段
  （本地模型 `local: true` 的 `modelPath` / `mmProjPath` 等）必须原样保留，不得整文件重写丢字段。
  列表过滤只针对展示，写入以原始数组为准。
- 字段语义：`id` 必填且不含空白 / 控制符；`url` 必填且仅 `http://` / `https://`；`apiKey` 键存在时写入或清空
  （空串 / null = 清除），**键不存在 = 保留原值**；`api` 只允许 `""` 或 `"openai-responses"`；
  `onlyReasoning` / `reasoning` 仅在 `supportsReasoning` 为真时保留，否则移除；`maxInputTokens` /
  `maxOutputTokens` 为正整数或 `null`（移除）；`temperature` 0–2 或 `null`；名称缺省回退为 id、`vendor` 缺省
  `Custom`。保存校验失败不得改动文件。
- 地址口径与 WorkBuddy 客户端一致：未开 `useCustomProtocol` 时 `normalize_chat_url` 自动补一个
  `/chat/completions`（保留 query/hash）；`models_url_for` 去掉尾部 `/chat/completions`、`/responses` 后拼 `/models`。
- 所有模型管理目标必须提供多选批量操作：`platform_models_batch_delete` 先校验全部所选 ID 存在，再一次性备份与写入；任一目标缺失时不得写入半成品。批量测试复用单模型测试逻辑，逐项展示结果。
- 写前备份必须走 `settings::backup_enabled()`：WorkBuddy 备份到
  `~/.nexum/backups/workbuddy-models/<variant>/<时间>/models.json`，VS Code 插件备份到
  `~/.nexum/backups/vscode-codebuddy-models/<时间>/models.json`；关闭开关时不创建备份目录、返回
  `backup: null`（与全局备份约定一致）。
- **密钥不外泄**：列表只返回 `hasApiKey` + `apiKeyMasked`（前 3 后 4，短 key 全打码），绝不返回明文 `apiKey`；
  上游探测 / 测试可以在后端用 `apiKeyFrom` 复用已保存到 models.json 的密钥，明文不出后端。
- 上游命令统一为 `platform_models_*`（旧 `workbuddy_models_*` 仅作兼容）：`platform_models_fetch_upstream`
  （`GET /models`，解析 `{data}` / `{models}` / 数组，兼容字符串条目并去重）与 `platform_models_test`
  （Chat Completions 发 `max_tokens: 8` 的极短对话取回复摘要；`api = openai-responses` 时仅探测 `/models`
  校验地址与密钥，不冒充对话测试）。批量导入 `platform_models_batch_add` 跳过已存在 / 非法 id，
  只在确有新增时写一次文件并只备一次份。
- 单测在 `workbuddy_models::tests`（临时目录 + `settings::backup_override`，不碰真实用户目录）。

## 文档与记录

- 约定类变更必须固化到 `docs/`（空间与会话 CRUD 见 `docs/SPACE_CRUD.md`；平台分层见 `docs/PLATFORMS.md`），
  并在 `README.md` / `CHANGELOG.md` 引用的相关说明同步更新。
- 用户可见文案（确认弹窗、提示、页面说明）要如实描述对平台数据的改动，不要保守到与实际行为矛盾。

## 其它

- **应用栏过滤与更新入口收敛**：`settings.rs::only_show_detected_apps`（`onlyShowDetectedApps`，默认 `false`）
  控制侧边栏是否只显示本机有数据的平台；数据判定唯一来源 `app_detect.rs::platform_has_data`（只读路径探测，
  `providers::platforms_payload` 输出 `hasData`，Gemini CLI 与 Antigravity 共用 `~/.gemini` 时须分别识别各自子目录，
  Claude Code 与 Codex 按**会话数据**识别（`projects/**/*.jsonl` / `sessions/` / `history.jsonl` / 旧版
  `~/.claude.json`；Codex 的 `sessions/**/*.jsonl[.zst]` / `archived_sessions/` / `session_index.jsonl` / `history.jsonl`），
  空目录与 0 字节占位文件不误报），新增平台时同步补探测分支与测试。更新相关入口不重复：偏好开关只在「设置 → 通用」，
  检查与下载只在侧栏「应用更新」，「关于 Nexum」仅展示版本与开源信息。

- **用户可见界面不暴露内部标识**：列表 meta / 徽章 / 弹窗副标题 / 搜索占位符 / 失败与警告明细里不得出现
  原始 `sid`、`convId`、账号 `uid`、复合会话键、工作区哈希或内部 kind（如 `chat` / `craft`），统一用标题、
  项目 / 空间名称、目录名或中文状态描述；后端 `failed` / `warnings` 文案同样不拼接这些标识（纯逻辑层
  `src/lib/adapters/mappers.ts` 配单测守卫）。仅业务必需字段例外：模型 ID、复制恢复命令、手动添加账号时
  输入的账号 ID、本机路径与备份路径。
- 写前端提示/文案用简体中文，与现有 UI 风格保持一致；不引入不必要的新依赖。
- 不要用脚本重写已有文档结构或大范围格式化无关代码；改完跑上面的回归命令。
