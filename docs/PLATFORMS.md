# 多平台架构说明

Nexum 定位为「多智能体平台 · 账号与会话管理面板」。当前完整支持 **WorkBuddy**，
其余主流平台（Claude Code、Codex CLI、Gemini CLI、Cursor 等）**已预留统一的接入框架**。

本文说明这套框架的结构与扩展方式。

## 分层设计

```
前端（平台无关）
  ├─ 侧边栏：渲染 providers::platforms_payload() 返回的平台列表
  ├─ 支持平台 → AccountsPanel + MigratePanel（统一操作面板）
  └─ 规划中平台 → PlatformSoon（能力矩阵 + 数据位置占位页）

后端（Rust）
  ├─ providers.rs   平台注册表（元数据：id / name / status / variants / capabilities / locations）
  ├─ paths.rs       数据根 / 登录态路径解析（按平台扩展）
  ├─ auth_file.rs   登录态读写（按平台协议实现）
  ├─ accounts.rs    账号库（通用：按 variant 分档）
  ├─ oauth.rs       OAuth 扫码登录（按平台登录协议实现）
  ├─ switch.rs      一键切换 / 切换并迁移（通用流程）
  ├─ migrate.rs     迁移执行（按平台数据模型实现）
  └─ dedup.rs       按关联组去重（通用策略）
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
| Claude Code | `~/.claude` | `~/.claude.json`（账号信息） | `~/.claude/projects/` |
| Codex CLI | `~/.codex` | `~/.codex/auth.json` | `~/.codex/sessions/` |
| Gemini CLI | `~/.gemini` | `~/.gemini/oauth_creds.json` | `~/.gemini/` |
| Cursor | `~/AppData/Roaming/Cursor` | 应用内状态 | 应用内状态 |

> 以上为规划中的调研线索，实际接入时以各平台当前版本的官方/实测格式为准。
