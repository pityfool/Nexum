# Nexum × cc-switch 能力适配蓝图

> 目标：把 Nexum 做成**个人 AI 会话资产管理器** —— 一站式纳管本机所有 AI 智能体工具的会话、账号与相关资产。
> cc-switch（`E:\open\cc-switch`，v4.0.61）覆盖了 19 个 AI 编程工具的配置与生态，是目前最完整的参考实现；
> 本文记录我们向它学到了什么、第一批已经适配了什么、后续按什么顺序补齐。

---

## 1. 两者的定位差异

| | cc-switch | Nexum |
|---|---|---|
| 核心对象 | **供应商 / 配置**（API Key、地址、模型） | **会话资产**（对话记录、标题、分组、归属） |
| 覆盖工具 | 19 个 AI 编程工具 | 逐步对齐 cc-switch 的工具矩阵 |
| 会话能力 | 浏览、搜索、阅读页、恢复命令、永久删除 | **完整资产管理**：重命名、置顶、分组、回收站、恢复、彻底删除、备份、分页懒加载 |
| 多账号 | 授权中心（保存多个官方登录） | 账号库（OAuth / 导入 / 捕获），一键切换与数据合并 |
| 差异化 | 路由 / 聚合 / 供应商切换 | 绝对控制 + 可逆（所有删除先进回收站，彻底删除前自动备份） + 不破坏其他工具原文件 |

一句话：**cc-switch 管「工具怎么连模型」，Nexum 管「对话产生了什么、放在哪、怎么整理」。**
cc-switch 的会话管理器只做「看 + 恢复 + 删」，Nexum 把它补成「读得全、管得住、可恢复」。

---

## 2. cc-switch 能力全景与 Nexum 适配映射

### 2.1 会话资产（Nexum 的核心）

| cc-switch 能力 | Nexum 适配策略 | 状态 |
|---|---|---|
| 18 个应用的会话发现与列表 | 按应用分页的「会话管理」：各应用页内搜索 + 正常/回收站 + 复制恢复命令 | ✅ 已接 20 个会话来源（WorkBuddy、CodeBuddy IDE / CLI、VS Code 扩展 + 16 个独立 AI 工具应用页：Claude Code、Codex、Gemini CLI、Copilot CLI、Qoder CLI、OpenCode、OpenClaw、Hermes、Pi、Oh My Pi、MiniMax Code、Kimi Code、DeepSeek Harness、Antigravity、Grok Build、ZCode）；19 个工具 / agent 平台另有「空间管理」 |
| 会话阅读页（正文、工具调用、思考分开） | 正文分页懒加载（最新优先、上滚加载更早、不截断）；后续加结构化执行过程与对话目录 | 🟡 分页懒加载已上线；结构化阅读在 P1 |
| 会话内搜索 / 全文索引 | 先标题、目录、ID 搜索；后续引入本地全文索引 | ⬜ P1 |
| 复制恢复命令 / 终端恢复 | 每条会话提供恢复命令复制（`claude --resume`、`codex resume`、`gemini --resume`、`copilot --resume=`、`qodercli` / `qoderclicn --resume`、`opencode -s`、`pi --session`、`omp --resume`、`mcode --session`、`kimi --session`、`agy --conversation=`（仅 CLI 根）、`grok --resume`；OpenClaw / Hermes / DeepSeek Harness / ZCode 当前无可用恢复命令，不显示复制按钮） | ✅ 已做「复制恢复命令」，终端启动在 P1 |
| 导出 Markdown / 复制整段对话 | 复用正文加载结果导出 | ⬜ P1 |
| 永久删除（直接删文件） | **升级**：先移入回收站（可恢复）；彻底删除前自动备份到 `~/.nexum/backups/agent-sessions/` | ✅ 本轮已做 |
| 重命名 / 置顶 / 分组 | Nexum 独有：自定义标题、置顶、回收站、恢复 | ✅ 本轮已做（sidecar 状态，不改其他工具原文件） |
| 工作目录 / 所属空间 | 按会话工作目录归属空间并级联 CRUD；编辑会话修改所属空间 / 工作目录真正写回各工具原始存储（Claude / Qoder / Gemini 还会搬桶或搬文件） | ✅ 本轮已做（19 个工具 / agent 平台；Antigravity 会话不含工作目录） |

### 2.2 工具矩阵与配置/账号

| 模块 | cc-switch 做法 | Nexum 适配策略 | 阶段 |
|---|---|---|---|
| 19 个工具的配置格式探测（JSON / TOML / YAML / `.env`） | 每工具一个 adapter + 配置路径表 | 先把「会话来源适配器」做扎实，再逐个接入配置与账号 | P1–P2 |
| 供应商管理（切换 / 共存、90+ 预设、只改关键字段、自动备份） | 切换前备份原文件，保留插件/Hook/MCP/注释 | 复用 Nexum 的账号库 + 备份思路，给每个工具加「供应商 / 账号」页 | P2 |
| 授权中心（多官方账号登录、订阅当供应商用） | 官方 OAuth 登录并存 | **已做统一「账号管理」**：16 个 AI 工具按「配置文件快照」捕获 / 一键切换 / 备份（见 §4.2）；官方 OAuth 登录并存待补 | 🟡 快照式账号管理已上线；OAuth 登录流在 P2 |
| 项目（整套配置快照切换） | 保存/切换供应商 + MCP + Skills + 提示词 | 后续映射到 Nexum 的「空间 / 任务分组」资产模型 | P2 |
| 本地路由 / 故障转移 / 聚合 | 本地 HTTP 代理转换协议 | ❗不默认照搬：涉及常驻代理与网络转发，与「本机资产管理」定位不同；作为独立可选模块另评 | P4（可选） |

### 2.3 生态资产（MCP / 提示词 / Skills / 用量）

| 模块 | cc-switch 能力 | Nexum 适配策略 | 阶段 |
|---|---|---|---|
| MCP | 统一矩阵表，按工具勾选同步，模板 / 粘贴导入 / 从工具导入 | 统一 MCP 管理页，按工具同步开关；写入前备份原配置 | P2 |
| 提示词 | 按工具维护 Markdown 提示词库（`CLAUDE.md` / `AGENTS.md` / `GEMINI.md` / `CODEBUDDY.md` / `MEMORY.md`…），启用即写入文件，原内容先存回库 | 纳入「资产」模型：提示词属于可版本化的个人资产；先支持读写各工具提示词文件 | P2 |
| Skills | 搜索 skills.sh / GitHub 仓库 / ZIP 安装，按工具同步（自动 / 软链 / 复制） | 复用其数据源与同步策略，安装前记录清单便于卸载 | P3 |
| 工作区 / 记忆 | OpenClaw 工作区编辑器、Hermes 记忆管理 | 以「资产编辑器」形式提供（AGENTS.md、SOUL.md、MEMORY.md、USER.md） | P3 |
| 用量与成本 | 本地会话记录统计 Token / 花费、额度、余额、自定义定价 | 直接读取本机会话 / 用量文件做聚合看板（不做代理也可统计） | P3 |
| 云同步 / 备份 | WebDAV / S3 | 先做本地备份中心（列出备份位置 / 占用 / 一键恢复），云同步后置 | P4 |
| CLI 工具管理 | 版本检测、安装、升级、诊断 | 工具检测（是否安装、版本、数据目录）| P3 |
| Deep Link | `ccswitch://` 导入供应商 / MCP / 提示词 | 可选 | P4 |

---

## 3. 会话来源适配矩阵

| 工具 | 会话存储位置 | Nexum 支持 | 可写策略 |
|---|---|---|---|
| WorkBuddy | `~/.workbuddy*/`（WorkBuddy 数据根） | ✅ 已有（独立会话管理页） | 原生数据库 / 回收站 |
| CodeBuddy CLI | `~/.codebuddy/projects/<project>/<sid>.jsonl` | ✅ 已有 | 追加 `custom-title`、移入 Nexum 回收站 |
| VS Code CodeBuddy 扩展 / CodeBuddy IDE | 扩展数据目录 `codebuddy.db` + 历史索引 | ✅ 已有 | 写 `codebuddy.db` / `index.json` + 本地状态 |
| **Claude Code** | `~/.claude/projects/<project>/<sid>.jsonl` | ✅ 本轮 | sidecar 标题 / 置顶；回收站；备份 |
| **Codex** | `~/.codex/sessions/**/*.jsonl`、`archived_sessions`、`session_index.jsonl`（线程标题） | ✅ 本轮 | 同上 |
| **Gemini CLI** | `~/.gemini/tmp/<project>/chats/session-*.json(.jsonl)`（含 JSONL 回放） | ✅ 本轮 | 同上 |
| **GitHub Copilot CLI** | `~/.copilot/session-state/<sid>/`（`events.jsonl` + `workspace.yaml`） | ✅ 本轮 | 同上（整目录软删） |
| **Qoder CLI** | `~/.qoder/projects` 与 `~/.qoder-cn/projects`（Claude 格式） | ✅ 本轮 | 同上 |
| **OpenCode** | `~/.local/share/opencode/opencode.db`（v1 `session`/`message`/`part`、v2 `session_v2`/`session_message`/`session_part`）与旧版 `storage/session|message|part/*.json` | ✅ 本轮 | 虚拟回收站；彻底删除前备份 DB，再清理库内记录 |
| **OpenClaw** | `~/.openclaw/agents/<agent>/agent/openclaw-agent.sqlite`（`transcript_events` zstd 事件 + `session_windows`/`session_nodes`）或旧版 `sessions/*.jsonl` | ✅ 本轮 | SQLite 虚拟回收站；JSONL 移动文件回收站 |
| **Hermes** | `%LOCALAPPDATA%\hermes\state.db`（macOS / Linux `~/.hermes/state.db`）或 `sessions/*.jsonl` | ✅ 本轮 | SQLite 虚拟回收站 + 库内记录清理 |
| **Pi** | `~/.pi/agent/sessions/**/*.jsonl`（v2 会话树，活动分支回溯） | ✅ 本轮 | sidecar 状态；移动文件回收站 |
| **Oh My Pi** | `~/.omp/agent/sessions/**/*.jsonl`（同 Pi 格式，含 `title` 首行与同名产物目录） | ✅ 本轮 | 文件 + 产物目录一起回收 / 恢复 |
| **MiniMax Code** | `~/.minimax/v2/sqlite/runtime-state.sqlite`（`local_runtime_sessions` / `local_runtime_message_rows`） | ✅ 本轮 | 虚拟回收站 + 库内记录清理 |
| **Kimi Code** | `~/.kimi-code/sessions/<workspace>/<sid>/state.json` + `agents/main/wire.jsonl` | ✅ 本轮 | 整个会话目录回收 / 恢复 |
| **DeepSeek Harness** | `~/.dsh/sessions/<project>/<sid>/session.jsonl[.zstd]` 或 `session.vN.jsonl[.zstd]`（多 frame zstd，去重，过滤子代理） | ✅ 本轮 | 整个会话目录回收 / 恢复 |
| **Antigravity** | `~/.gemini/antigravity*/brain/<sid>/.system_generated/logs/transcript_full.jsonl` | ✅ 本轮 | 对话记录文件回收 / 恢复；仅 CLI 根给恢复命令 |
| **Grok Build** | `~/.grok/sessions/**/<sid>/summary.json` + `chat_history.jsonl`（含 `archived_sessions`） | ✅ 本轮 | 整个会话目录回收 / 恢复 |
| **ZCode** | `~/.zcode/cli/db/db.sqlite`（`session` / `message` / `part`） | ✅ 本轮 | 虚拟回收站 + 库内记录清理 |

> 说明：文件型来源沿用「移动原文件 / 整个会话目录进回收站 → 恢复移回原路径 → 彻底删除前备份」；SQLite 型（OpenCode / OpenClaw / Hermes / MiniMax Code / ZCode）以只读打开，软删只在 `~/.nexum/agent-sessions-state.json` 标记、不改第三方数据库，彻底删除前先备份数据库文件，再尽力清理库内记录并保留隐藏墓碑，避免被重新扫描出来。

---

## 4. 第一批落地（本轮已完成）

**更多 AI 应用接入（各应用页下的「会话管理」）**：新增 `src-tauri/src/agent_sessions.rs`；侧栏「应用」新增 Claude Code、Codex、Gemini CLI、GitHub Copilot CLI、Qoder CLI 五个独立入口（带官方图标），每个应用页下提供自己的「会话管理」（`AgentSessionsPage.tsx`，按 `platformId` 只扫描并展示该应用的会话）。

- 发现：自动扫描 5 个工具的会话目录，跳过 Claude 子代理 / journal / Codex 子代理 / Gemini 迁移残留的旧 `.json`。
- 列表：只显示当前应用的会话，置顶优先、按最近活跃时间排序；搜索（标题 / 原默认标题 / 项目 / 会话 ID / 恢复命令）、正常 / 回收站切换、批量选择。
- 正文：复用 `paginate_transcript` 游标分页 + `TranscriptViewer` 滚动懒加载（首屏最新 60 条，上滚加载更早，不截断单条内容）。
- 管理：
  - 重命名（`title` 留空回退默认标题）与置顶：写入 `~/.nexum/agent-sessions-state.json`，不改原始文件；
  - 移入回收站：文件 / 侧目录 / 整个 Copilot 会话目录移动到 `~/.nexum/trash/agent-sessions/<tool>/<sid>/`，记录原路径与展示快照；
  - 恢复：按记录移回原位置（原位置冲突则报错不覆盖）；
  - 彻底删除：先备份到 `~/.nexum/backups/agent-sessions/<时间>-<tool>-<sid>/`（附 `manifest.json`），再删除回收站内容并清理状态；
  - 复制恢复命令。
- 真实数据只读验证：本机扫描 15 条会话（Claude/Codex 为空、Gemini CLI 5 条、Copilot CLI 10 条），耗时 ~0.1s，分页读取正常；未对真实文件做任何写入。

**测试**：`cargo test --lib` 110 项全部通过（`agent_sessions` 13 项：Claude 元数据/自定义标题/软删/恢复/彻底删除+备份/分页、Codex 线程标题与子代理过滤、Gemini JSON/JSONL 回放与 rewind、Copilot 目录级软删、Qoder 国内/国际恢复命令、状态往返、错误输入）。
- 真实数据只读验证：本机扫描 Claude/Codex/Gemini/Copilot/Qoder 会话，分页读取正常；未对真实文件做任何写入。

---

## 4.1 第二批落地（cc-switch 其余 11 个工具接入）

在 `agent_sessions.rs` 中新增 11 个会话来源（共 16 个），`providers.rs` 注册 11 个独立应用（初始仅会话管理，账号管理见 §4.2 补齐），侧栏「应用」直接进入各自「会话管理」页：

- **OpenCode**：`opencode.db` v1（`session` / `message` / `part`）与 v2（`session_v2` / `session_message` / `session_part`）+ 旧版 JSON `storage`（session / message / part 目录）；正文拼接 text / tool 分区，过滤 synthetic / ignored；恢复命令 `opencode -s <id>`。
- **OpenClaw**：每 agent 一个 `openclaw-agent.sqlite`，`transcript_events.event_zstd` zstd 解压后按 Pi 消息格式解析，标题来自 `session_nodes.label/display_name` 或窗口名；兼容旧版 `sessions/*.jsonl`（跳过 `.jsonl.deleted.`）。
- **Hermes**：`state.db` 的 `sessions` + `messages`（`\0json:` 结构化内容解码，`active=0 AND compacted!=1` 过滤）；兼容 `sessions/*.jsonl`。
- **Pi / Oh My Pi**：`session` 头 + 消息条目；v2 从最新条目沿 `parentId` 回溯活动分支（忽略被放弃的分支），支持 `session_info.name` 与 omp 首行 `title`；OMP 同时回收同名产物目录。
- **MiniMax Code**：`runtime-state.sqlite` 的 `local_runtime_sessions`（过滤隐藏 / 归档 / 子会话 / peek / channel / cron）+ `local_runtime_message_rows`（兼容 `local_runtime_messages` JSON 表）；恢复命令 `mcode --session <id>`。
- **Kimi Code**：`sessions/<workspace>/<sid>/state.json` + `agents/main/wire.jsonl`（有 human 消息时优先 `human.agent.message.appended`，过滤 child / archived）。
- **DeepSeek Harness**：`session.jsonl[.zstd]`（发行版布局）与 `session.vN.jsonl[.zstd]`（取最大版本）；支持多 zstd frame 串联、跳过不完整尾行、`surfaceOp.op == replace`、按 `data.id` 去重、过滤 `origin=subagent` / `delegationDepth>0` 与非用户来源注入。
- **Antigravity**：扫描 `antigravity-cli` / `antigravity` / `antigravity-ide` / `antigravity-acp` 的 `brain/<sid>/.system_generated/logs/transcript_full.jsonl`；`USER_INPUT`（抽取 `<USER_REQUEST>`）与 `PLANNER_RESPONSE`（无 `content` 时回退 `thinking`，并标注工具调用）；仅 CLI 根提供 `agy --conversation=<id>`。
- **Grok Build**：`sessions` 与 `archived_sessions` 下 `summary.json` + `chat_history.jsonl`，标题取 `generated_title` / `session_summary`。
- **ZCode**：`db.sqlite` 的 `session`（过滤 `time_deleted`、非交互任务与子任务，保留 `fork` / `workflow_parent`）+ `message` / `part` 拼装正文。

**测试**：`cargo test --lib` 117 项全部通过（新增 `agent_sessions` 11 项覆盖上述 16 个来源的列表 / 正文 / 软删 / 恢复 / 虚拟回收站 / 彻底删除备份 / 子代理与分支过滤 / 多 frame zstd）；`cargo clippy --all-targets` 0 警告；`npm run typecheck` 与 `npm run build` 通过。
- 真实数据只读验证：本机 `~/.dsh/sessions`（`session.jsonl.zstd`，1 条）与 `~/.gemini/antigravity-ide/brain`（1 条）扫描、正文分页正常，据此适配了 DSH 发行版命名与 Antigravity `thinking` 回退。

---

## 4.2 第三批落地（统一账号管理：16 个 AI 工具应用）

在 `tool_accounts.rs` 中新增统一的账号档案管理（16 个来源，WorkBuddy / CodeBuddy 系列沿用原有账号库），`providers.rs` 将 16 个平台全部标为 `accounts: true`；前端新增 `AgentAccountsPanel`，每个 AI 工具应用下都有「账号管理」+「会话管理」两个入口。

**模型**：不假设各工具登录态形态一致，而是把「该工具此刻的账号相关文件」整体当作一份账号档案：

- 捕获：把解析到的本机账号文件（含 glob：Qoder `.auth/*`、Kimi `credentials/*.json`、DSH `profiles/*/cordis.patch.yml`、OMP `profiles/*/agent/*`）保存到 `~/.nexum/tool-accounts/<tool>/<id>/`，元数据（名称、备注、文件哈希、脱敏摘要）记在 `~/.nexum/tool-accounts.json`。
- 摘要：从 JSON / JSONC / TOML / YAML / `.env` 文本中提取邮箱或登录名、基础地址域名与 Key 末 4 位（只显示脱敏信息）；留空名称时优先用识别到的邮箱 / 登录名自动命名，重名自动加序号。
- 当前识别：本机账号文件与某份档案逐文件哈希一致 → 标记「当前使用」；本机状态变化后自动变为「尚未保存为账号」。同一状态重复捕获会被拒绝。
- 切换：先校验快照完整（缺失 / 损坏直接报错，不改动本机文件）→ 备份本机当前文件到 `~/.nexum/backups/tool-accounts/<tool>/<时间>/`（含 `manifest.json`）→ 删除快照里没有的当前账号文件（避免残留旧 OAuth 凭据）→ 原子写回快照文件 → 写后复核哈希。
- 其它：重命名 / 备注（同名冲突校验）、用当前状态更新快照（令牌刷新后更新，覆盖前提示）、删除档案（只删快照，不动本机配置）。

**各工具账号文件**：Claude Code（`.credentials.json` / `config.json` / `settings.json`）、Codex（`auth.json` / `config.toml`）、Gemini CLI（`.env` / `settings.json` / `oauth_creds.json` / `google_accounts.json`）、Copilot CLI（`config.json` / `providers.json`，登录令牌在系统凭据存储）、Qoder CLI（`~/.qoder/.auth/*`、`~/.qoder-cn/.auth/*` 与两侧 `settings.json`）、OpenCode（`auth.json`、`opencode.json(c)`）、OpenClaw（`openclaw.json`）、Hermes（`.env` / `config.yaml`）、Pi（`auth.json` / `settings.json` / `models.json`）、Oh My Pi（默认 agent 目录与各 `profiles/<name>/agent` 下的 `auth.json` / `config.y(a)ml` / `models.y(a)ml` / `.env`）、MiniMax Code（`config.yaml`）、Kimi Code（`config.toml` / `credentials/*.json`）、DeepSeek Harness（`.credentials.yaml` / `cordis.patch.yml` / `profiles/*/cordis.patch.yml`）、Antigravity（`~/.gemini/config/config.json` / `antigravity-cli/settings.json`，官方登录在系统凭据存储）、Grok Build（`auth.json` / `config.toml`）、ZCode（`provider_config.json` / `credentials.json`）。

**测试**：`cargo test --lib` 126 项全部通过（新增 `tool_accounts` 8 项：16 个来源清单与 key 唯一性、捕获 / 当前识别 / 切换 / 备份 / 重命名冲突 / 删除、损坏与缺失快照保护、切回 API 账号清理残留 OAuth 文件、Qoder/Kimi/DSH/OMP glob 与嵌套条目、邮箱自动命名与去重、用当前状态更新快照、错误输入）；`cargo clippy --all-targets` 0 警告；`npm run typecheck` 与 `npm run build` 通过。
- 真实数据只读验证：本机扫描 claude-code / codex / gemini-cli / copilot-cli / hermes / dsh 的账号文件清单与脱敏摘要正常（未写入任何真实账号文件）。

---

## 5. 路线图（按优先级）

### P1 — 应用会话管理补齐与阅读体验
1. ~~剩余 11 个工具的会话来源接入~~（已完成，见 §4.1：共 16 个来源）。
2. 结构化阅读页：把工具调用、执行结果、思考过程折叠为「执行过程 · N 步」，失败标红；对话目录、会话内查找。
3. 会话内全文搜索（本地索引，可随时关闭/删除）。
4. 导出 Markdown（整段 / 单轮）；「在终端恢复」（需处理端口/进程拉起策略，可先支持复制命令 + 打开终端）。
5. ~~各应用的会话支持空间 / 任务分组~~（已完成空间部分：19 个非 WorkBuddy 平台统一「空间管理」，按工作目录归属并级联会话，编辑会话修改工作目录会写回原始存储；任务分组待补）。

### P2 — 多工具配置与账号（cc-switch 的主场）
1. 工具检测页：安装状态、版本、数据目录、是否在运行。
2. 供应商管理：每工具一套预设（学习 cc-switch 的 90+ 预设结构与只改关键字段的写法），切换前自动备份原配置。
3. 统一 MCP 管理矩阵（按工具勾选同步、模板 / 粘贴导入、从已有配置导入）。
4. 提示词 / 记忆文件库（CLAUDE.md、AGENTS.md、GEMINI.md、CODEBUDDY.md、MEMORY.md 等）：保存原内容、启用覆盖、一键恢复。
5. ~~授权中心（快照式账号管理）~~（16 个 AI 工具已接入，见 §4.2）；后续补各工具官方 OAuth 登录流与供应商预设。

### P3 — 用量、Skills 与工作区
1. 用量与成本看板（扫描本机会话 / 用量记录，按模型统计 token 与花费；供应商额度 / 余额）。
2. Skills 管理（skills.sh、GitHub 仓库、ZIP 安装；按工具软链 / 复制同步；卸载与更新）。
3. 工作区 / 记忆编辑器（OpenClaw 工作区文件、Hermes MEMORY.md / USER.md）。
4. 备份中心（列出 `~/.nexum/backups/` 与回收站占用，支持一键恢复 / 清理）。

### P4 — 可选增强
1. 云同步（WebDAV / S3）与 Deep Link（`nexum://`）。
2. 本地路由 / 故障转移 / 聚合（cc-switch 的代理能力；独立模块、默认关闭，不纳入主流程）。
3. CLI 工具安装 / 升级管理。

---

## 6. 工程约定（延续既有规则）

- 数据目录统一在 `~/.nexum/` 下：状态 `agent-sessions-state.json`、回收站 `trash/agent-sessions/`、备份 `backups/agent-sessions/`。
- 对第三方工具**只读解析**，写操作优先写 Nexum 自己的 sidecar 状态；移动 / 删除原文件前必须可恢复（回收站）或已备份（彻底删除）。
- 每个新工具先补「解析 + 列表 + 正文 + 恢复命令」测试，再接入写操作；测试全部使用临时目录，`cargo test --lib` 与 `cargo clippy --all-targets` 必须全绿。
- 前端复用 `TranscriptViewer`（滚动懒加载）、`Modal` / `Notice` / `Badge` 等现有组件，不引入新的 UI 依赖。
