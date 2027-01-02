# Changelog

本项目遵循 [语义化版本](https://semver.org/lang/zh-CN/)。

## [未发布] — 账号登录凭据有效期探测 · 跨平台迁移

### 新增（跨平台迁移）

- 「跨平台迁移」页正式可用：把会话记录从一个平台迁移到另一个平台。首批支持 12 个文件型存储平台互迁
  （WorkBuddy、Claude Code、Qoder CLI、Codex、Gemini CLI、GitHub Copilot CLI、Pi、Oh My Pi、Kimi Code、
  DeepSeek Harness、Antigravity、Grok Build），其余平台（CodeBuddy IDE / CLI、VS Code 插件、OpenCode、
  OpenClaw、Hermes、MiniMax Code、ZCode）的会话保存在数据库里，只作为来源迁出，选作目标时明确提示暂不支持。
- 迁移语义：写入目标平台原生格式后，本次迁移成功的来源会话一律移入来源平台回收站（之后可在来源平台回收站恢复）；
  迁移失败的来源会话保持原样。目标平台按自身原生格式写入，可直接在该平台与 Nexum 的「会话管理」中看到。
- 字段完整带过去：对话记录（消息正文与消息时间戳）、标题、置顶状态与置顶时间、创建时间与最后活跃时间、
  工作目录、所属空间名、模型。无原生标题 / 置顶字段的平台（Gemini CLI、DeepSeek Harness、Antigravity）
  把标题与置顶写入 Nexum 本地覆盖层；Pi / Oh My Pi 标题写到 `session_info` 记录，Kimi 最近提问取最后一条用户消息，
  Claude Code / Qoder CLI 助手消息带上来源模型；迁入 WorkBuddy 时写入会话数据库（含模型与时间）与
  `projects/<目录>/<会话>.jsonl`，并按来源空间名归入或新建空间（可取消）。
- 目标平台空间归组：除 Antigravity（不保存工作目录）外，默认按来源空间名 / 工作目录归入目录相同的已有空间，
  没有对应空间时用来源空间名新建（WorkBuddy 写入其空间表，其它平台写入 Nexum 空间管理；同名空间会并入新目录）；
  可取消勾选，取消后仍写入会话但不归入空间。
- 幂等：按「来源会话 → 目标平台」记录迁移关系（`~/.nexum/cross-migrate.json`），再次迁移已迁过的会话自动跳过，
  目标文件被删除后可重新迁移。
- 安全：遵守「操作前自动备份」开关，开启时先备份会被改写的既有数据（WorkBuddy 数据库、Codex `session_index.jsonl`、
  `tool-spaces.json` 等）并写入 `manifest.json`（含来源移入回收站结果），完成后返回备份目录、界面可一键打开；
  关闭时不创建备份目录。
- 平台能力矩阵为 12 个可迁入平台声明「跨平台迁移（可迁入 / 可迁出）」，其余会话平台如实声明「仅可迁出」。

### 修复（跨平台迁移）

- 迁入 DeepSeek Harness 改为 dsh 现行后端原生格式：此前写明文 `session.jsonl`（版本 0 遗留名），
  dsh 的 session-persistence-jsonl 后端配置为 compression=`zstd`，会因 encodingMismatch 拒绝激活
  workspace 服务（表现为 `dsh web` 报「N entries did not activate」、会话不显示）。现在按
  `session-<id>/session.v4.jsonl.zstd` 原生同构写入：项目目录按 dsh `projectKey`（首尾 `--`，
  分隔符折叠、非安全字符 `~XXXX` 转义）计算，满足 `assertStoredIdentity` 由头部 `cwd` 推导的
  规范路径；zstd 按「逐行独立帧」压缩（首帧必须恰好只有头部一行，否则 dsh 判损坏日志并从
  `list()` 静默排除）；头部带 `version` / `isSeeded` / `delegationDepth` / `agentPreset`，
  目录名与头部 `id` 一致，消息 `content` 用 `[{type:"text",text}]` 数组并带
  `surfaceOp:"append"`，事件行带从 0 连续递增的 `seq` 与 producer-owned `source.kind`（用户
  `user` / 助手 `model`），并按 `turn/start` → `step/start` → 消息 → `step/end` → `turn/end`
  补齐原生 turn/step 生命周期（闭合 `turn/end` 须带 `reason:{"kind":"completed"}`，否则 dsh
  `subagentTiming` 投影读取 `data.reason.kind` 报 `Cannot read properties of undefined`；
  否则 dsh 恢复解码拒绝正文渲染，报「complete frame contains a torn JSONL record」或
  「does not match an open turn and step」）；助手消息的 `source` 还必须带
  非空 `provider`/`model` 且 `data.stream` 为数组（迁移无原始模型元数据时用
  `nexum-migration/migrated` 哨兵值），否则 gateway 校验报「message must have model source」或
  「invalid settlement fields」；末尾补写 `session/title` 事件（`source:{kind:"user"}` 固定标题，
  否则 dsh web 侧栏显示为「未命名」，标题此前只写在 Nexum 本地覆盖层）；迁移返回的原生会话 id
  供幂等记录与标题 / 置顶覆盖层使用。
- 迁入 DeepSeek Harness 同步登记 dsh 工作区注册表（`~/.dsh/storages/workspace.json`）：dsh web 的
  会话列表按工作区 `sessionIds` 组织，只写工件文件不会出现在任何工作区里。归属口径与 dsh
  `resolveByPath` 一致（工作区默认环境主目录 = 会话 cwd，分隔符 / 大小写不敏感），无匹配工作区时
  新建「目录名」工作区 + 同目录环境并前插注册表顺序；registry 缺失或未初始化时跳过；登记失败
  清掉刚写的工件并报错，避免来源已进回收站、目标却不可见的半截迁移。注意 dsh web 运行期间退出
  时可能回写覆盖，迁移前建议先退出 dsh。

### 新增（登录凭据过期提醒）

- 账号列表与详情新增「凭据状态」：按本机时间判断保存的登录凭据是否过期（不联网、不改写文件）。
  WorkBuddy 账号库读取 `expiresAt` / `refreshExpiresAt`；工具账号读取快照内保存的凭据文件
  （JSON / JSONC / TOML / YAML / `.env`，兼容秒 / 毫秒 / RFC 3339 时间格式）。
- 判定口径：未到期为「有效」；剩余不足 7 天为「即将过期」；访问令牌已过期但刷新令牌仍可用为
  「已到期 · 可续期」（不算失效）；已过期且无可用刷新令牌为「已过期」；只有 API Key / 加密信封等
  无法判断的标为「未记录有效期」，不会误报。
- 列表仅在异常时追加徽章（登录已过期 / 凭据即将过期 / 已到期 · 可续期）；WorkBuddy、工具平台与
  16 个 AI 工具账号详情弹窗展示具体到期时间，并在过期或即将过期时提示重新登录（AI 工具账号更新快照后即刷新）。

### 新增（联网校验凭据有效性）

- 账号列表每行新增「刷新 Token」控件（原详情弹窗里的「联网检测凭据」按钮移出）：点击后向平台官方接口发一次
  只读 GET，确认保存的凭据是否仍被平台接受（未被吊销 / 未被改密），解决本地没有到期时间字段的凭据
  （如 API Key、无过期时间的 OAuth 令牌）无法判断的问题；凭据已过期（含可续期的过期访问令牌）或联网判定失效时，
  该控件显示为「掉线」，联网校验通过后恢复为「刷新 Token」；不支持联网校验的账号（加密凭据、无内置校验端点）
  控件禁用并在悬停提示原因，凭据过期时同样显示「掉线」。
- 覆盖范围：WorkBuddy 国内 / 国际版（明文令牌）、Claude Code（OAuth 令牌）、Gemini CLI（OAuth 令牌或
  `GEMINI_API_KEY`）、Codex（`OPENAI_API_KEY`）；其余平台或加密凭据明确提示暂不支持，不会误报。
- 判定口径：平台确认有效为「通过」；401（及 Gemini API Key 的 400 / 403）为「已失效」；403 地区限制、
  429 限流、5xx、网络超时 / 不可达均归为「暂时无法判断」，不把网络问题当成登出；结果在列表下方以对应色调提示。
- 安全约束：凭据只发给签发方官方端点，请求头与响应正文不写日志、不回传界面、不落盘；不刷新令牌、
  不改写任何账号文件；列表加载时不自动联网，超时 12 秒，走设置里的代理。

### 修复

- Codex 回收站与 `~/.codex/session_index.jsonl` 同步：软删 / 彻底删除时按备份开关先备份再移除该会话的标题行，
  恢复时先备份再补回标题行；避免跨平台迁移迁出后 Codex 侧仍显示已进入回收站的会话。
- 会话列表切换「正常 / 回收站」页签时先清空旧列表，避免回收站页签下仍显示正常会话行与「置顶 / 编辑 / 删除」按钮。

## [0.4.2] — 全平台模型管理 · 插件 5.1 兼容与数据迁移

### 修复（CI 检查与 macOS 打包稳定性）

- 修复 `cargo clippy -- -D warnings` 报错（冗余闭包、`while let` 迭代器、多余借用与 `mut`），并清理
  macOS 编译时只在 Windows 使用的未使用函数告警。
- 发布工作流为 macOS 构建增加 `hdiutil` 重试包装（`scripts/hdiutil-retry/hdiutil`，仅重试
  `Resource busy` / `DiskArbitration` 等瞬时故障）与打包前清理（卸载残留卷、删除半成品 rw 镜像、
  关闭 Spotlight 索引），规避 runner 上 `hdiutil: create failed - Resource busy` 导致的 dmg 偶发失败。

### 优化（会话时间显示到时分秒）

- 会话列表 / 详情 / 正文 / 空间会话条目等统一改用 `formatSessionTime`：保留原始时间戳的时分秒
  （如 `12-30 14:23:05`），不再把超过 24 小时的会话压成「MM-DD」；原始数据只有日期粒度（本地
  00:00:00）时仍只显示日期。账号 / 空间 / 任务等非会话时间维持原有相对时间展示。

### 修复（Codex 压缩会话解析）

- 新版 Codex 默认把会话写成 zstd 压缩的 `~/.codex/sessions/**/*.jsonl.zst`，Nexum 原先只收集明文 `.jsonl`，
  导致本机 269 个会话文件里只解析出 2 条、界面显示「本机还没有 Codex 的会话」。现补齐压缩 rollout 全链路：
  扫描、头尾解析、正文加载、修改工作目录（保持 zstd 压缩写回）；列表扫描仅流式解压前 512KB（约 1.5s 完成 269 个文件），
  同时补压缩会话单测与真实数据回归。

### 新增（全平台适配原生模型管理）

- 所有已适配平台统一开放「模型管理」：CodeBuddy 家族共用 `models.json`，其余 16 个平台按各自原生配置直改
  （JSON / JSON5 / TOML / YAML / `.env`），支持新增 / 编辑 / 删除、多选全选、批量测试连接与批量删除。
- 写前按备份开关统一备份到 `~/.nexum/backups/platform-models/<platform>/`；密钥只脱敏展示，
  测试连接的明文密钥仅在后端读取。Claude / Gemini / Antigravity 单端点与 Qoder 别名管理限制如实提示。

### 新增（所有模型管理支持多选批量操作）

- WorkBuddy 国内 / 国际版与 VS Code CodeBuddy 插件的模型管理统一支持全选、逐项选择、批量测试连接与批量删除；批量删除一次校验、一次备份、一次写入，部分目标不存在时不修改文件。

### 新增（VS Code CodeBuddy 插件模型管理）

- VS Code CodeBuddy 插件新增「模型管理」入口，与 WorkBuddy 共用 `ModelsPage` 与后端模型核心：
  新增 / 编辑 / 删除自定义模型、从上游 `GET /models` 批量导入、单模型连通测试、API Key 脱敏与操作前备份。
- 后端把 `workbuddy_models.rs` 的路径解析抽象为 `ModelTarget`：`workbuddy-cn` / `workbuddy-ai` /
  `vscode-codebuddy`；插件读写 `~/.codebuddy/models.json`，支持 `WORKBUDDY_CONFIG_DIR` /
  `CODEBUDDY_CONFIG_DIR` 覆盖（前者优先），备份到 `~/.nexum/backups/vscode-codebuddy-models/<时间>/`。
- 新增统一 `platform_models_*` 命令；旧 `workbuddy_models_*` 命令继续兼容。平台能力矩阵与文档同步更新。

### 新增（侧边栏只显示有数据的应用）与更新入口去重

- 设置 → 外观新增「侧边栏只显示有数据的应用」开关（默认关闭）：后端新增只读探测
  `app_detect.rs::platform_has_data`（`providers::platforms_payload` 返回 `hasData`），按各平台用户数据目录 /
  关键文件是否存在判断（WorkBuddy 识别 `workbuddy.db` / 登录态，Gemini CLI 与 Antigravity 共用 `~/.gemini`
  但分别识别各自子目录，Claude Code 与 Codex 按会话数据识别：Claude Code 的
  `projects/**/*.jsonl` / `sessions/` / `history.jsonl` / 旧版 `~/.claude.json`，Codex 的
  `sessions/**/*.jsonl[.zst]` / `archived_sessions/` / `session_index.jsonl` / `history.jsonl`，
  兼容 `projects/` 被清空但历史索引仍在的情况；空目录与 0 字节占位文件不误报）；
  开启后应用栏只显示探测到数据的平台，切换开关时重新探测并保证当前选中项有效。
- 去掉重复更新入口：设置页「关于 Nexum」不再放「检查更新」按钮（侧栏「应用更新」与底部版本卡已提供），
  并修正过时的平台支持文案；「应用更新」页移除与设置 → 通用重复的「启动时自动检查更新」开关，
  自动检查偏好统一收敛在「设置 → 通用」。

### 新增（OAuth 2.0 登录引擎，当前仅 Gemini CLI 开放入口）

- 新增独立 OAuth 2.0 引擎 `src-tauri/src/oauth2.rs`：标准授权码 + PKCE（S256）、本地 `127.0.0.1` 回环
  回调（`state` 一次性随机 + 常量时间校验、回调路径精确匹配）、三种客户端认证方式（`none` /
  `client_secret_post` / `client_secret_basic`）、`refresh_token` 刷新；令牌响应兼容 JSON 与
  form-urlencoded，用户资料取自可选 `userinfo` 或 `id_token` 声明。
- 逐平台配置存于 `~/.nexum/oauth2-config.json`（只保存与内置值不同的字段，可一键恢复内置）：
  授权 / 令牌 / 用户信息端点、Client ID / Secret、Scope、回调路径、认证方式、额外授权参数、
  凭据写回文件与 JSON 模板（`{{access_token}}` / `{{refresh_token}}` / `{{id_token}}` /
  `{{token_type}}` / `{{scope}}` / `{{expires_in}}` / `{{expiry_date}}`）。
  内置仅收录已公开可查证的端点 / Scope：Gemini CLI（Google 桌面客户端端点，写回 `~/.gemini/oauth_creds.json`
  并把 `~/.gemini/settings.json` 的 `selectedAuthType` 置为 `oauth-personal`），是目前唯一提供入口的平台；
  所有平台的 Client ID / Secret 都不写进源码（避免公开客户端凭据触发 GitHub 推送保护），Gemini CLI 的凭据请在
  「设置 → OAuth 2.0 平台配置」填写，或用环境变量 `NEXUM_GEMINI_CLIENT_ID` / `NEXUM_GEMINI_CLIENT_SECRET` 提供；
  Claude Code / Codex / Copilot CLI 只保留端点占位（Client ID 留空，绝不猜测），尚未开放入口。
- 凭据写回前受「操作前自动备份」开关控制先备份到 `~/.nexum/backups/oauth2/<平台>/<时间>/`；
  写回后自动生成账号档案（Gemini CLI 走 `tool_accounts::capture`，失败仅记为 warning，不否定授权结果）。
- 新增 Tauri 命令 `oauth2_configs` / `oauth2_update_config` / `oauth2_reset_config` / `oauth2_start` /
  `oauth2_poll` / `oauth2_cancel` / `oauth2_refresh`。前端新增 `OAuth2LoginDialog`（发起授权、复制链接、
  每 1.2s 轮询回调、取消时释放回环端口）与 `OAuth2ConfigDialog`（设置页「OAuth 2.0 平台配置」）。
- **「添加账号」入口只对已完成平台开放**：仅 Gemini CLI 的「添加账号」弹窗里提供「OAuth 2.0 登录」选项
  （与 WorkBuddy 同一交互：点「添加账号」先选方式，前端白名单 `platformManifest.ts::OAUTH2_LOGIN_PLATFORM_IDS`
  守护）；WorkBuddy 继续用官方「扫码登录 / 网页登录」；三个 CodeBuddy 工具平台与其他 15 个 AI 工具的
  OAuth 2.0 登录尚未完成，不提供该选项（避免点了才提示未配置）；设置页配置弹窗同样只列出白名单平台。
- WorkBuddy 的「扫码登录 / 网页登录」本身即官方 OAuth 授权登录（`state` 轮询式，已内置），继续开箱即用。
- 回归基线：`cargo test --lib` 220 通过、`cargo check --all-targets` 通过、`npx tsc --noEmit` 通过、
  `npx vitest run` 78 通过、`npm run build` 通过。

### 新增（模型管理：WorkBuddy 自定义模型 / 上游中转站接入）

- WorkBuddy 平台新增「模型管理」页（`src/components/ModelsPage.tsx`），完整管理 WorkBuddy 的**自定义模型**：
  直接读写 `~/.workbuddy/models.json`（国内版）/ `~/.workbuddy-ai/models.json`（国际版，页内切换档位），
  与客户端「设置 → 模型 → 自定义模型」是同一份文件。后端新增 `src-tauri/src/workbuddy_models.rs`，
  读-改-写保持原文件形态（顶层数组或 `{ models: [...] }` 包装）与每条记录里未识别的字段
  （本地模型 `local: true` 的 `modelPath` / `mmProjPath` 等原样保留）。
- 模型配置覆盖上游中转站接入的完整字段：模型 ID、显示名称、厂商标记、接口地址、API Key、
  接口协议（Chat Completions / `openai-responses`）、自定义协议开关（`useCustomProtocol`）、
  工具调用 / 图片 / 推理能力、仅推理模式、推理档位（默认档位、允许档位、是否允许关闭思考）、
  最大输入 / 输出 Tokens 与 `temperature`；地址规则与 WorkBuddy 客户端一致
  （未开自定义协议时自动补全 `/chat/completions`，表单实时预览实际请求地址）。
- 新增「从上游拉取」：填中转站地址与 API Key（可复用已有模型保存的密钥），请求 `GET <base>/models`
  （兼容 `{data}` / `{models}` / 数组响应）后搜索、勾选并批量添加，已存在的模型 ID 自动跳过；
  新增「测试连接」：Chat Completions 发 `max_tokens: 8` 的极短对话并展示耗时与回复摘要，
  Responses 协议改为探测模型列表接口校验地址与密钥。
- 安全与备份：列表只返回脱敏后的 API Key（`hasApiKey` + `apiKeyMasked`），明文不回传前端；
  每次写入前按「操作前自动备份」开关备份到 `~/.nexum/backups/workbuddy-models/<档位>/<时间>/models.json`，
  关闭开关时不创建备份目录、返回 `backup: null`。
- 新增 Tauri 命令 `workbuddy_models_list` / `workbuddy_models_save` / `workbuddy_models_delete` /
  `workbuddy_models_batch_add` / `workbuddy_models_fetch_upstream` / `workbuddy_models_test`。
  新增 Rust 单测 9 项（地址归一与 `/models` 推导、脱敏与两种文件形态、保存保留未知字段与 Key 语义、
  校验与推理字段、删除/备份开关、批量导入复用密钥、响应解析与错误提取）与前端 API 测试 3 项。
- 回归基线：`cargo test --lib` 229 通过、`cargo check --all-targets` 通过、`npx tsc --noEmit` 通过、
  `npx vitest run` 81 通过、`npm run build` 通过。

### 新增（操作前自动备份开关）

- 设置页「数据与备份」新增「操作前自动备份」开关（默认开启，存于 `~/.nexum/settings.json`
  的 `backupBeforeWrite`）。开启时所有改动平台数据前的保护性备份照常执行；关闭后所有备份点统一跳过，
  不创建备份目录、返回值 `backup` 为 `null`，写操作本身照常执行。覆盖 WorkBuddy 会话/空间/切换/迁移/去重、
  工具账号切换、工具会话删除/改名/改工作目录/5.1 迁移与 Agent 会话改名/改工作目录/彻底删除。

### 新增（VS Code / CodeBuddy IDE 插件 5.1 catalog 兼容）

- 插件 5.1.0 起会话索引迁到 `codebuddy.db.conversations`，正文改存
  `~/.codebuddy/projects/<cwd编码>/<会话ID>.jsonl`（与 CodeBuddy CLI 共用目录）。
  Nexum 统一兼容两代存储：列表补录仅在 db 中的会话、正文优先读 5.1 jsonl 再回退旧
  `history/<ws>/<cid>/messages/*.json`，重命名 / 置顶 / 软删 / 恢复 / 彻底删除 / 改工作目录
  都对 db-only 会话生效；彻底删除同时清理 5.1 jsonl，改工作目录连带搬移 jsonl 并重写每行 `cwd`。
- 工具会话页在 `vscode-ext` / `codebuddy-ide` 下新增「迁移到 5.1」：把旧版 `history` 会话正文按
  插件 `ide-main-craft-jsonl/34` 行结构转换成 jsonl（保留图片引用，过滤辅助消息），在 `codebuddy.db`
  补目录记录并写入 `runtime_provider = cbc` + `conversation_runtime_sources`，然后**备份并彻底删除**
  旧会话目录、索引条目、无正文无工作区的空壳索引与残留 `.index_bak.json` / 空工作区目录。
  单条失败自动回滚该条新建的 jsonl、旧副本不动，可重复点击重试（幂等）。
- 迁移同时自愈既有的 provider 错绑：对正文已在 jsonl、但 `runtime_provider` 仍为 `codebuddy-ide-4`
  （插件会据此去旧 `history` 做 legacy 转换并报渲染失败）的目录行统一切到 `cbc`。
  新增 Tauri 命令 `tool_sessions_migrate_to_v51`。
- jsonl 生成严格对齐插件 5.1 自身的 `createHistoryProviderData` / `create*Record` /
  `createConversationHistoryStream`：`providerData` 只写 5.1 认识的字段（含 `agent`、
  `conversationRequestId`、`messageId`、`rawUsage` 等，不再原样塞旧 `extra`）；`createdAt`
  的 ISO8601 字符串按真实毫秒解析并强制单调递增；`parentId` 逐行链式；assistant 文本行带
  `status: "completed"`；`reasoning` 带 `rawContent`；`function_call_result` 带
  `output: {type:"text",text}` 与 `providerData.toolResult`；每个请求收尾写 `acp-terminal-state`。
  这修复了「列表能看到标题、点进去只剩用户提问不显示助手回复 / 工具调用」的渲染缺漏。
- 修复 `cli_project_dir_name` 盘符未小写归一的问题，与插件生成的 `e-project-...` 目录名一致
  （区分大小写的文件系统上也能正确读取正文）。
- 复查修复 3 个 P0 数据风险：旧工作区索引为空但目录里仍有未索引正文时不再删 `index.json`
  （且 `.index_bak.json` 备份失败即中止）；彻底删除 5.1 正文按 `(uid, workspace)` 归属精确定位，
  不再仅凭 `convId` 误删同 cid 的 CLI / 其它工作区文件；批量迁移插入记录按 `(uid, convId)`
  去重，避免跨账号同 cid 跳过补行却删除旧副本。
- 复查修复 6 个 P1 问题：补建 db 行按正文位置决定 `runtime_provider`（有 jsonl 写 `cbc` 并登记
  runtime source）；列表与正文读取统一经 `resolve_ext_jsonl` 按归属定位；provider 自愈只处理
  本归属且非空合法的 jsonl、不覆盖 `updated_by` 且写前备份；改工作目录先预检 5.1 同名冲突再动旧目录，
  失败清理新建正文；列表去重 key 带 `uid`；批量软删逐条容错并回报 `failed`。
- 回归基线：`cargo test --lib` 220 通过、`cargo check --all-targets` 通过、`npx tsc --noEmit` 通过、
  `npx vitest run` 78 通过、`npm run build` 通过。
- 迁移失败完整回滚（撤销本次新建 jsonl 与 db 行、从备份恢复已删旧副本），结果 `backup`
  返回整个备份目录；确认弹窗文案与回滚行为同步。

## [0.4.1] — 全平台会话去重 · 空间级联一致性修复

### 新增（全平台会话管理去重）

- WorkBuddy 会话管理的「去重」此前仅限 WorkBuddy；现在 3 个 CodeBuddy 工具平台与 16 个 AI Agent 工具的
  会话管理页也在范围条右侧提供同一「去重」入口，共用抽取出的 `SessionDedupDialog` 弹窗
  （只读预览 → 确认后把多余副本移入回收站，可恢复）。
- 后端新增通用 `session_dedup.rs`：复用各平台既有 `transcript` 按游标翻页取全量 `(role, text)` 消息序列算
  正文指纹，相同指纹即同一段对话的副本；缺正文时只在「标题 + 目录」完全一致的缺正文会话间保守归组；
  每组保留最近活跃一份，其余调各平台既有 `delete(hard=false)` 软删并各自备份，不修改会话正文。
  工具平台按所选账号限定范围，Agent 平台按当前工具限定范围；新增平台无需重写去重解析。
- 新增 4 个 Tauri 命令：`tool_sessions_dedup_preview` / `tool_sessions_dedup_run` /
  `agent_sessions_dedup_preview` / `agent_sessions_dedup_run`。
- 回归基线：`cargo test --lib` 188 通过、`cargo check --all-targets` 通过、`npx tsc --noEmit` 通过、
  `npx vitest run` 72 通过、`npm run build` 通过。

### 修复（用户可见界面不再暴露内部 ID / 哈希）

- 会话列表与弹窗不再展示原始 `sid` 前 8 位、工作区哈希、内部会话类型（`chat` / `craft`）与账号 `uid`：
  `agentSessionRow` 移除 sid meta，`toolSessionRow` 去掉 `shortHash` 回退与类型徽章（缺失目录显示「未识别工作区」），
  账号列表副标题无邮箱 / 手机 / 备注时显示「本机账号」，工具账号详情移除「账号 UID」，WorkBuddy 账号详情
  移除含账号 ID 的「高级信息」，Agent 账号详情副标题改为脱敏摘要，搜索提示不再引导按会话 ID 搜索。
- 后端失败明细与空间正文搬移警告改为友好中文文案，不再拼接 `tool|sid`、5 段复合键、裸 `sid` 或冲突文件名；
  前端照常展示失败条数与原因，但用户不会看到内部标识。
- 新增映射层单测守卫（不出现 sid / 哈希 / uid / 内部类型），同步更新 `AGENTS.md` 文案约定。

### 修复（WorkBuddy 空间目录变更后会话目录不跟随）

- **编辑 / 移除空间目录时归属会话的「目录」（`sessions.cwd`）同步跟随**：`space_update` 传 `folders` 或
  `space_folder_remove` 时，把该空间下目录不在新目录集合里的会话迁到目标目录（优先本次新加入的目录，
  否则第一个目录；目录集合未变但存在陈旧会话时也会校准回主目录，保存一次即可自愈存量数据）；仅改名 / 置顶
  不会改动目录已匹配的会话。
- 同步按 `~/.workbuddy/projects/<编码目录>/`（去盘符冒号、分隔符转 `-`、保留大小写）整包搬移会话正文
  `<sid>.jsonl` / `<sid>.*` / `<sid>/` 并改写 jsonl 顶层 `cwd`，目标已有同名文件时只记 warning 不覆盖；
  确有会话要迁移时先按「操作前自动备份」备份整库与正文，返回 `cascade: { sessions, target, warnings, backup }`。
- 前端空间编辑弹窗移除 / 保存目录后提示「N 条会话的目录已同步为『新目录』」，并更新字段说明文案。

### 修复（回收站显示误导与历史冗余空间无法清理）

- **改名不会把空间放进回收站**：`update` 只写 `name` / `folders` / `pinned`，不改 `deleted_at`。界面里 3 条
  「回收站」记录的 `deletedAt` 全是此前一次「合并重复空间」的时间，旧版合并会把冗余空间软删进回收站，
  新版合并已改为直接移除冗余定义并备份。
- **回收站空间不再显示活跃目录的会话数**：`render_view` 过去按空间 `folders` 聚合当前活跃会话数，
  导致与活跃空间目录重叠的回收站条目也显示「5 条会话」，实际那 5 条属于活跃空间。现在回收站空间只显示
  `cascaded_sessions` 条数。
- **旧版合并遗留的冗余回收站条目可清理**：此前为防止误删活跃会话，`run_purge` 拒绝清理目录与活跃空间重叠的
  回收站空间，导致这类历史条目既不能恢复也不能彻底删除。现在对「已在回收站 + 目录被活跃空间占用 +
  `cascaded_sessions` 为空」的冗余定义仅移除定义、绝不触碰任何会话；带级联会话的仍拒绝以防误删。
  前端确认弹窗与结果提示同步说明。
- 回归基线：`cargo test --lib` 181 通过、`cargo check --all-targets` 通过、`npx tsc --noEmit` 通过、
  `npx vitest run` 70 通过、`npm run build` 通过。

### 复查修复（P0 → P1 → P2，空间级联 / 一致性）

- **P0 agent 平台空间迁移必然失败**：`tool_spaces::scan_platform_sessions` 输出的 agent 会话 id 为
  `tool|sid` 复合键，但 `migrate_session` 把整串传给只接受纯 sid 的 `agent_sessions::set_workspace`，
  导致 16 个 AI Agent 工具「编辑空间目录 → 连带迁移会话」100% 报「未找到会话文件」。
  新增 `agent_sid_of` 拆键并校验平台前缀，`set_workspace` 也兼容复合键作为防御；补真实分派链路单测。
- **P1 空间目录迁移部分失败回滚**：`update_with_ops` 逐条迁移若部分失败，过去直接报错但已成功会话
  已写回平台原始数据，空间仍指向旧目录 → 下一次读取自动登记出幽灵 / 重复空间。现在逐条回滚已成功项
  到原目录，回滚失败也如实列出。
- **P1 合并重复空间不再复活重复**：`merge_duplicates_in_store` 过去仅软删冗余空间并保留
  `cascaded_sessions`，回收站点「恢复」即复活重叠目录；现在合并时直接移除冗余空间定义（合并前整文件
  备份可回滚），`run_delete(restore=true)` 拒绝与活跃空间目录 / 名称重叠的恢复，
  `run_purge` 拒绝彻底删除与活跃空间目录重叠的空间（避免回收站里的冗余空间误删活跃空间会话）；
  前端确认文案同步。
- **P1 软删空间有会话删不掉时保留空间**：`run_delete(restore=false)` 过去无论成败都置 `deleted_at`，
  残留活跃会话变成「空间在回收站、会话无可见空间可归属」的隐形孤儿；现在仅在全部活跃归属会话都移入
  回收站后才标记删除，前端 `remove` 有 `failed` 时抛错提示可重试。
- **P2 前后端目录归一跨平台一致**：`norm_dir` 去掉 `#[cfg(windows)]`，无条件统一 `\`、去尾分隔符、
  转小写，与前端 `folderKey` 跨平台同口径，避免 macOS / Linux 构建下判断撕裂。
- **P2 编辑会话避免部分生效**：`ToolSessionsPage` / `AgentSessionsPage` 调整保存顺序，先做高风险的
  工作目录迁移，成功后再写标题 / 置顶。
- **P2 所属空间下拉去重**：`SessionOwnershipFields` 按 `folderKey` 去重同目录选项，与
  `matchSpaceByWorkspace` 取第一个匹配空间同口径，消除重复空间下的死选项。
- 文档同步：`docs/SPACE_CRUD.md`、`AGENTS.md`、前端确认与提示文案全部按上述语义更新。
- 回归基线：`cargo test --lib` 179 通过、`cargo check --all-targets` 通过、`npx tsc --noEmit` 通过、
  `npx vitest run` 70 通过、`npm run build` 通过。

### 修复（编辑空间目录导致幽灵 / 重复空间，严重 bug）

- **根因**：`tool_spaces::update` 过去只改 `Space.folders`、不动会话数据（沿用「编辑空间不改会话」旧约定），
  导致改目录后旧目录仍残留归属会话；`adopt_orphan_spaces` 下次读取又将其自动登记成新空间，
  加上并发 `tool_spaces_list` 竞态（同一毫秒各读一份旧 store 再写回），出现多条同名同目录的空间与
  「发现 2 个重复的空间」告警，且空间下的会话没有跟着更新。
- **空间目录变更连带迁移会话**：`tool_spaces::update_with_ops` 按 `norm_dir` 比较新旧目录集合，
  把失去归属的活跃会话逐条调用 `tool_sessions::migrate_workspace` / `agent_sessions::set_workspace`
  迁移到新目录（真正写回平台原始存储，改写前会话模块各自备份）；新目录为空且仍有归属会话、或任一会话
  迁移失败时报错并保持空间定义原状；全部成功才保存空间目录并返回
  `cascade: { action: "update", sessions }`，前端提示「N 条会话已同步迁移到新目录」。仅改名 / 置顶 /
  大小写或分隔符变化不触发迁移。
- **杜绝幽灵与并发重复登记**：`scan_platform_dirs` 只统计活跃会话所在目录（仅剩回收站会话的旧目录不复活），
  目录展示路径按字典序固定以保证自动登记名称稳定；`tool-spaces.json` 全部读-改-写入口由 `STORE_LOCK`
  串行执行；`merge_duplicates` 与前端 `countDuplicateSpaces` 改为按「同名或绑定同一目录」连通分组合并，
  一键合并可清理已有的同名 / 同目录重复空间。
- 单测：Rust 新增 `update_with_ops_*`（迁移、失败回滚、空目标拒绝、仅改名不迁移）与
  `merge_duplicates_in_store_merges_same_dir_different_names` 共 4 项；前端新增同目录不同名重复检测与
  底部说明用例。当前基线：后端 173 通过、前端 70 通过。

### 优化（空间模型统一：所有平台与 WorkBuddy 同样可 CRUD）

- **未归属任何空间的会话目录自动登记为真实空间**：`tool_spaces::build_view` 读取时经 `adopt_orphan_spaces`
  把还没归属任何空间的会话目录（tool 平台 `workspace` / agent 平台 `projectDir`）自动写成 `tool-spaces.json`
  里的空间（名称取目录名、只绑定该目录），与手动新建的空间同权：可编辑 / 置顶 / 删除 / 恢复 / 合并，列表每行都有
  「编辑 / 删除」按钮，不再有只读的「自动」分组（`sourceKind` 恒为 `manual`、`totals.auto` 恒为 `0`）。
  判定已登记包含回收站里的空间，避免软删空间后目录被重新登记；彻底删除空间硬删会话后不会再生成。
- **「编辑会话 → 所属空间」与空间管理同源**：`toolSessionAdapter` / `agentSessionAdapter` 取全部活跃空间
  （不再只取 `sourceKind === "manual"` 的手动空间），VS Code 插件等平台编辑会话时能直接看到并选中空间管理里
  的空间；`workbuddySpaceRow` / `toolSpaceRow` 统一去掉只读「自动」徽章逻辑，空间行全部可编辑。
- 前端单测同步：工具 / Agent 会话适配器活跃空间口径、空间排序（置顶 → 最近更新）、置顶切换调用
  `tool_space_update`、`toolSpaceRow` 全部可编辑；后端新增 `adopt_orphan_spaces_*` 两项单测（幂等、已归属 /
  回收站空间不重复登记、目录移出后重新登记）。

### 优化（P1 → P2 → P3 优化落地）

- **P1 工具平台账号页并入公共视图 + WorkBuddy 空间置顶对齐**：
  - 新增 `toolAccountAdapter.ts`（`toolAccountList` / `isCurrentToolAccount` / `toolSwitchDisabledReason`）与
    `ToolAccountsPanel.tsx`，CodeBuddy IDE / CLI / VS Code 插件账号页改用 `AccountsView`（与 WorkBuddy 账号页同一套布局），
    删除独立 `ToolPlatformPanel.tsx`；`AccountRow` 新增 `switchDisabledReason`（加密凭据 / 未检测到客户端 / 未检测到
    VS Code 数据目录时禁用切换并展示原因），`mappers.ts` 新增 `toolAccountRow`。
  - WorkBuddy 空间编辑弹窗新增「置顶空间」开关（`space_update` patch 可选 `pinned`，不传保持原值，后端
    `spaces::update` / `update_conn` 持久化 `spaces.pinned`）；`workbuddySpaceRow` 徽章统一为「置顶」（与工具平台空间一致）。
- **P2 空间删除 / 恢复 / 彻底删除级联落库 + 工具会话搜索与过滤后端化**：
  - WorkBuddy 空间软删时把受影响的会话 id 记入 `~/.nexum/space-cascade.json`；恢复空间按记录回填 `space_id`
    （删空间前就已单独改派的会话不抢回）；彻底删除先备份整库，连带硬删归属会话（含已在回收站的）后再移除空间行。
    `space_delete` / `space_restore` / `space_purge` 返回 `cascade` 及 `clearedSessions / restoredSessions / deletedSessions`，
    `workbuddySpaceAdapter` 的提示与确认文案同步为「会话本身不会被删除；恢复空间时自动回到该空间」「彻底删除会连带其下
    归属会话（含回收站）」。
  - `tool_sessions::list_query`（查询词 + 分页 + 目录过滤）与 `agent_sessions::list_for_dirs`（空间目录过滤）下沉到后端；
    搜索 / 分页结果保留全量口径 `accounts` 与 `countsByUid`（页签计数不受搜索词影响）。`ToolSpacesPage` 空间详情会话列表
    直接按空间目录向后端过滤，`ToolSessionsPage` 增加 250ms 搜索防抖（对齐 WorkBuddy）。
- **P3 会话标题原生写回（写回工具原始存储，而不是只改 Nexum 本地）**：
  - 新增 `agent_sessions::set_title`（命令 `agent_session_set_title`）：13 个有原生标题字段的工具真正写回各自存储——
    Claude Code / Qoder CLI 追加或清除 JSONL `custom-title` 记录、Codex 改写 `session_index.jsonl` 的 `thread_name`
    （无记录时追加）、Copilot CLI 改 `workspace.yaml` 的 `name`、OpenCode / OpenClaw / Hermes / MiniMax Code / ZCode 改
    SQLite `title` / 标签列（及 OpenCode / Hermes 旧版 JSON / JSONL）、Pi / Oh My Pi 追加 `session_info.name`、Kimi 改
    `state.json.title`、Grok Build 改 `summary.json.generated_title`。改写前备份到 `~/.nexum/backups/agent-sessions/`
    （Codex 额外备份 `session_index.jsonl`），返回 `{ native, customTitle, steps, backup }`；清空标题时移除 / 清空原生
    标题字段恢复默认标题；写回成功后清除旧本地覆盖层。底层 SQLite 0 行 / 表缺列必须报错。
  - 3 个无标题字段的工具（Gemini CLI / DeepSeek Harness / Antigravity）与旧版 OpenClaw JSONL 退回
    `~/.nexum/agent-sessions-state.json` 本地覆盖层（`native: false` + 原因说明）。
  - 能力契约新增 `titleWrite: "native" | "overlay"`：后端 `providers.rs::platforms_payload`（由
    `agent_sessions::title_write_mode` 派生），前端 `platformManifest.ts::agentTitleWriteMode`；`AgentSessionsPage`
    按能力决定调 `agent_session_set_title` 还是本地 `agent_session_update`，并更新页内说明文案。
  - 重复逻辑下沉：新增 `SessionOwnershipFields.tsx`（「所属空间」下拉；空间绑定多个工作目录时各目录合并为
    「空间名 · 目录名」选项），工具平台会话页与 AI 工具会话页共用（`agy` 提示通过 props 注入）。
  - 编辑会话弹窗对齐 WorkBuddy：工具平台与 AI 工具的「编辑会话」只保留 会话标题 / 所属空间 / 置顶会话，
    移除工作目录路径输入、选择目录按钮、路径探测 / 迁移校验复选框与长说明，保存时按所属空间对应的目录
    静默调用迁移 / 改目录写回。
- **测试与回归**：新增 `set_title_native_writeback_jsonl_tools_and_overlay_fallback`（8 类原生/覆盖层写回与清除返默认）、
  `set_title_native_writeback_sqlite_tools_and_missing_row_errors`（SQLite 写回 / 0 行报错）、
  `agent_tools_declare_title_write_mode`；前端新增工具账号适配器、`toolAccountRow`、WorkBuddy 空间级联提示与确认文案、
  工具会话搜索透传 / 全量计数、`agentTitleWriteMode` 用例。当轮基线：后端单测 167 通过、前端 69 通过（随后空间模型统一后后端 169 通过）；
  `npx tsc --noEmit`、`cargo check --all-targets`、`npm run build` 通过。

### 重构

- **平台接入审计修复（P0 → P2）**：
  - **文档同步（P0）**：重写 `docs/PLATFORMS.md`（21 个平台条目 / 20 个会话来源现状、前端复用层 + 后端模块分层、
    平台注册表字段、能力矩阵、图标回退策略、五步接入流程、全部平台数据位置表）；修正 `README.md` 支持状态表里
    「AI 工具账号切换与配置管理仍规划中」的矛盾表述，改为真实规划项（Cursor 接入 / 跨平台记录迁移 / 结构化阅读等）。
  - **能力矩阵如实（P1）**：`providers.rs` 为 19 个工具 / agent 平台补齐「空间管理（工作目录归属 / 级联会话）」，
    为 15 个 AI 工具补「修改工作目录（改写原始会话存储）」，Antigravity 标为不支持；OpenClaw / Hermes /
    DeepSeek Harness / ZCode 实无恢复命令，把「复制恢复命令」由 `true` 改为 `false`；新增能力矩阵一致性单测。
  - **虚拟回收站文案对齐（P1）**：新增 `agentSessionAdapter.ts::agentTrashMode`（`file` / `virtual` / `mixed`），
    OpenCode / OpenClaw / Hermes 为混合、MiniMax Code / ZCode 为纯虚拟回收站；删除 / 彻底删除确认弹窗、成功提示与
    `AgentSessionsPage` 底部说明不再把 SQLite 虚拟回收站写成「移动文件到 `~/.nexum/trash/`」。
  - **Antigravity 空间页禁用（P1）**：`ToolSpacesPage` 对 `agy` 用 `blockedNotice` 说明会话不保存工作目录、空间管理不可用，
    并隐藏「新建空间」按钮，避免空转。
  - **写回失败不再静默成功（P1）**：SQLite 工具（OpenCode / OpenClaw / Hermes / MiniMax Code / ZCode）在列缺失或
    0 行命中、文件型工具在 0 条字段命中 / 缺关键文件时一律返回明确错误；`OpenCode` 旧版 JSON 缺 `directory`、
    缺 `summary.json`、缺 `transcript_events` 表同样报错。
  - **改目录搬移先预检再落盘（P2）**：Claude Code / Qoder CLI 在改写 JSONL 前预检目标桶主文件与同名侧目录冲突；
    Gemini CLI 在创建新桶 / 写 `.project_root` 前预检目标聊天文件冲突；搬移中途失败会回滚已搬文件。
  - **补齐测试（P2）**：新增 `tool_sessions::tests::codebuddy_ide_segment_list_update_delete_restore_and_migrate`
    （CodeBuddyIDE 目录段 list / 正文 / 编辑 / 软删恢复 / 迁移）、`set_workspace_prechecks_move_conflicts_before_writing`、
    `set_workspace_fails_when_no_underlying_field_or_row_updated`、`capability_matrix_matches_space_workspace_and_resume_reality`；
    前端补虚拟 / 混合 / 文件型回收站文案与 monogram 回退用例。当轮后端单测 163、前端 62。
  - 其它：更新 `platformManifest.ts` 注释、`PlatformSoon.tsx` 能力说明、`docs/SPACE_CRUD.md` 4.1 写回口径、
    `docs/cc-switch-adaptation.md` 会话来源 / 恢复命令 / 空间管理状态。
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
    （`ToolPlatformPanel.tsx` 因带工具状态检测保持独立面板，但头部与账号行布局已对齐 `AccountsView`）。
  - 细节修正：会话 / 空间视图在切换平台或首次加载失败时不再闪现上一平台数据或空白虚线框；
    `SessionsView` / `SpacesView` 的 `BadgeList` 支持状态圆点徽章。
- **前端单元测试（Vitest）**：`npm test` 运行 `tests/` 下 5 个测试文件（v0.4.1 共 72 项）：`format.ts`、
  `platformManifest.ts`（`folderKey` / `toolSourceOf` / 平台清单 / monogram 回退）、`adapters/mappers.ts` 行映射与 `cascadeHint`、
  `matchSpaceByWorkspace`、账号与会话 / 空间适配器的筛选、排序、自动回退、重复空间统计与确认文案、虚拟回收站文案；`vitest.config.ts` 同步 `@` 路径别名。
- **AI 工具应用会话 CRUD 对齐（工作目录 = 所属空间）**：16 个 agent 工具平台的「编辑会话」弹窗新增
  「所属空间 / 空间内工作目录 / 工作目录」字段（与工具平台同一套 `SessionEditDialog` 布局与归属匹配），
  保存时通过新命令 `agent_session_set_workspace`（`agent_sessions::set_workspace`）**真正改写各工具原始会话存储里的
  工作目录字段**，不再只是改 Nexum 本地状态：
  - 逐工具写回口径：Claude Code / Qoder CLI 改 JSONL 的 `cwd` / `relocatedCwd`；Codex 改 rollout JSONL 顶层与 `payload.cwd`；
    Gemini CLI 按 `sha256(新目录)` 建新项目桶并写 `.project_root`；Copilot CLI 改 `workspace.yaml` 的 `cwd:` 与
    `events.jsonl`；Pi / Oh My Pi 改会话头 `cwd`；OpenCode / ZCode 改 SQLite `session.directory`；OpenClaw 改
    `transcript_events` 里的会话事件（含 zstd 解压重压）；Hermes / MiniMax Code 改 SQLite 列；Kimi Code 改 `state.json`；
    DeepSeek Harness 改 `session*.jsonl[.zstd]` 头部；Grok Build 改 `summary.json`。
  - 按目录分桶存放的 Claude Code / Qoder CLI / Gemini CLI 会把会话文件（含同名侧目录）搬到新目录对应的位置，
    目标桶已有同名文件时报错不覆盖；改写前统一备份到 `~/.nexum/backups/agent-sessions/<时间>-<tool>-<sid>/`，
    返回 `steps` 与 `backup`；目录经斜杠 / 大小写 / 尾斜杠归一后相同则直接返回 `unchanged: true`（不备份不改写）。
  - Antigravity（`agy`）的会话记录不保存工作目录，字段禁用并提示「无法修改所属空间」，标题与置顶仍可改。
  - `agentSessionAdapter` 列表附带活跃手动空间（`meta.spaces`，读取失败降级为空）供归属匹配；
    新增依赖 `sha2`（Gemini CLI 项目桶命名）与 4 个后端单测（`set_workspace*`），前端适配器补 2 个用例。
- **「迁移」并入「编辑会话 · 所属空间」**：工具平台不再有单独的「迁移」行按钮与迁移表单弹窗——它本质就是修改会话的
  所属空间 / 工作目录。通用 `SessionEditDialog` 增加 `savedMessage`，工具平台在其内提供「所属空间 / 空间内工作目录 /
  工作目录」字段（`matchSpaceByWorkspace` 用 `folderKey` 归一匹配活跃手动空间，选空间即填入目录，保留空目录空间标注），
  保存时按需调 `toolSessionUpdate` + `toolSessionMigrateWorkspace` 真正写平台数据，迁移结果只作为成功后的只读结果弹窗。
- **三平台视觉与布局统一对齐 WorkBuddy**：
  - 新增 `AccountScope.tsx::ScopeBarShell`，会话 / 空间页的头部下方统一为同一行范围条（左范围选择 → 刷新图标按钮 → 右主操作），
    WorkBuddy `ScopeBar` 内部复用；`SessionsView` / `SpacesView` 去掉 `searchFlex` / `showRefresh` / `confirmWidth` /
    `renderRowActionsBefore` / `iconVariant` / `emptyIcon` / `pinAction` / `headerRight` 等平台差异参数，标题区不再自带刷新按钮。
  - 工具平台会话页改用公共 `SessionsView` 标准头部（标题 + 会话数 / 回收站徽章 + 描述 + 范围条），Agent 平台会话页移除行内
    「复制命令」（查看器内仍保留），统一标题 / 搜索占位 / 清空按钮 / 空态文案。
  - 空间页：工具平台 `headerBadges` 改为「N 个空间 / 回收站 / N 个重复」，新增与后端 `merge_duplicates` 同口径的
    `countDuplicateSpaces` 与 `duplicateNotice`（一键合并）、`duplicates`、`emptyActionLabel`；行内「置顶」移入「编辑空间」
    弹窗的「置顶空间」开关（随 `toolSpaceUpdate` 提交），行操作统一为「编辑 / 删除」；空态补「新建空间」按钮；空间图标统一为
    WorkBuddy 的描边方块样式；WorkBuddy 空间适配器补上搜索（`query`）与 `tabCounts`，三平台空间页都有搜索框与页签计数。
  - 账号页：`ToolPlatformPanel` 合并为单张卡片，头部对齐 `AccountsView`（「我的账号 + N 个 + · 凭据仅保存在本机」+ 主/次操作），
    账号行高亮沿用与 `AccountsView` 一致的当前账号描边 / 底色。
  - `ToolPlatformPanel` 仍保留独立的工具状态区（CodeBuddy IDE / CLI / VS Code 插件的安装、登录与数据目录检测）；WorkBuddy 空间
    `space_update` 后端无 `pinned` 参数，故其编辑弹窗暂不含置顶开关（工具平台空间自带 `pinned` 字段）。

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
  - 新建空间不碰会话数据；**编辑空间目录则连带把失去归属的活跃会话迁移到新目录**（详见上文「编辑空间目录导致幽灵 / 重复空间」修复），仅改名 / 置顶不触发迁移。
  - 页面确认弹窗与底部说明按新语义重写：删除 / 恢复 / 彻底删除空间会真正改写工作区对应平台的会话原始数据。
  - 后端 `tool_spaces.rs` 新增内存桩单元测试（不碰真实平台数据），v0.4.1 最终 `cargo test --lib` 共 188 项通过。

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
