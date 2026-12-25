# 多平台架构说明

Nexum 定位为「多智能体平台 · 账号与会话管理面板」。当前完整支持 **WorkBuddy**，
并已接入 **CodeBuddy IDE**、**CodeBuddy CLI**、**VS Code CodeBuddy 插件** 三个工具平台的账号切换；
其余主流平台（Claude Code、Codex CLI、Gemini CLI、Cursor 等）**已预留统一的接入框架**。

本文说明这套框架的结构与扩展方式。

## 分层设计

```
前端（平台无关）
  ├─ 侧边栏：渲染 providers::platforms_payload() 返回的平台列表
  ├─ 支持平台 → AccountsPanel + MigratePanel（WorkBuddy 统一操作面板）
  ├─ 工具平台 → ToolPlatformPanel（工具状态 + 从账号库切换）
  └─ 规划中平台 → PlatformSoon（能力矩阵 + 数据位置占位页）

后端（Rust）
  ├─ providers.rs     平台注册表（元数据：id / name / status / variants / capabilities / locations）
  ├─ paths.rs         数据根 / 登录态路径解析（按平台扩展）
  ├─ auth_file.rs     登录态读写（WorkBuddy 按平台协议实现）
  ├─ accounts.rs      账号库（通用：按 variant 分档）
  ├─ oauth.rs         OAuth 扫码登录（按平台登录协议实现）
  ├─ switch.rs        一键切换 / 切换并迁移（通用流程）
  ├─ migrate.rs       迁移执行（按平台数据模型实现）
  ├─ dedup.rs         按关联组去重（通用策略）
  ├─ safe_storage.rs  Chromium / Electron Safe Storage 加解密（Windows DPAPI+AES-GCM、macOS Keychain、Linux secret-tool）
  ├─ tool_process.rs  跨平台进程枚举 / 优雅关闭 / 启动
  ├─ codebuddy_ide.rs CodeBuddy IDE 检测与切换（国内版 / 国际版）
  ├─ codebuddy_cli.rs CodeBuddy CLI 配置与切换（settings.json + 档位缓存）
  └─ vscode_ext.rs    VS Code CodeBuddy 插件检测与切换（state.vscdb）
```

**关键设计**：前端只依赖 `providers::platforms_payload()` 返回的元数据渲染，
不为每个平台写死 UI。新增平台后，侧边栏会自动出现入口，状态为 `supported`
时展示完整操作面板，为 `planned` 时展示占位页。

## 平台注册表

`src-tauri/src/providers.rs` 中的 `PlatformDef` 是唯一入口：

```rust
struct PlatformDef {
    id: &'static str,             // 稳定标识，前后端约定
    name: &'static str,           // 展示名
    tagline: &'static str,        // 一句话定位
    status: &'static str,         // "supported" | "planned"
    variants: Vec<(&'static str, &'static str)>,   // 档位，如 国内版/国际版
    capabilities: Vec<(&'static str, bool)>,       // 能力矩阵
    locations: Vec<(&'static str, &'static str)>,  // 数据/配置位置
}
```

`platforms_payload()` 将其序列化为 JSON，`supported` 布尔值由 `status` 推导。

## 接入一个新平台的步骤

1. **注册元数据**：在 `providers.rs::all_platforms()` 增加一条 `PlatformDef`。
2. **路径探测**：在 `paths.rs` 增加该平台的数据根 / 配置 / 会话文件路径。
3. **登录态读写**：参考 `auth_file.rs`，实现该平台登录态文件的解析与安全写回。
4. **账号捕获与切换**：在 `accounts.rs` / `switch.rs` 中复用通用的「捕获 → 备份 → 写入 → 重启」流程。
5. **迁移与去重**：按该平台的数据模型（如 SQLite / JSON）实现 `migrate` / `dedup`。
6. **置为 supported**：把 `status` 改为 `SUPPORTED`，前端即自动展示完整面板。

## 各平台数据位置（调研线索）

| 平台 | 配置目录 | 登录态 | 会话/历史 |
|---|---|---|---|
| WorkBuddy（国内版） | `~/.workbuddy` | `~/.workbuddy/auth/workbuddy-desktop.info` | `workbuddy.db` · `projects/*/*.jsonl` |
| WorkBuddy（国际版） | `~/.workbuddy-ai` | `~/.workbuddy-ai/auth/workbuddy-desktop-ai.info` | 同上 |
| CodeBuddy IDE（国内版） | `%APPDATA%\CodeBuddy CN` | `User\globalStorage\state.vscdb`（Safe Storage 加密，key `planning-genie.new.accessTokencn`） | — |
| CodeBuddy IDE（国际版） | `%APPDATA%\CodeBuddy` | `User\globalStorage\state.vscdb`（key `planning-genie.new.accessToken`） | — |
| CodeBuddy CLI | `~/.codebuddy` | `~/.codebuddy/settings.json` 的 `env.CODEBUDDY_AUTH_TOKEN`；状态记录 `~/.codebuddy-rotate/state.json` | `~/.codebuddy/local_storage/` 档位缓存 |
| VS Code CodeBuddy 插件 | `%APPDATA%\Code` | `User\globalStorage\state.vscdb`（Safe Storage 加密，key `Tencent-Cloud.coding-copilot.new.accessToken`） | — |
| Claude Code | `~/.claude` | `~/.claude.json`（账号信息） | `~/.claude/projects/` |
| Codex CLI | `~/.codex` | `~/.codex/auth.json` | `~/.codex/sessions/` |
| Gemini CLI | `~/.gemini` | `~/.gemini/oauth_creds.json` | `~/.gemini/` |
| Cursor | `~/AppData/Roaming/Cursor` | 应用内状态 | 应用内状态 |

> 以上为规划中的调研线索，实际接入时以各平台当前版本的官方/实测格式为准。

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
