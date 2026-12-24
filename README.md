<div align="center">

<img src="./src-tauri/icons/128x128@2x.png" width="96" alt="Nexum" />

# Nexum

**多智能体平台的账号与会话管理面板 · AI Agent Control**

一键切换账号、迁移会话数据、按逻辑会话去重 —— 当前完整支持 **WorkBuddy**，
并为 **Claude Code / Codex / 等 CLI 与插件平台** 预留统一的操作框架。

[![License: MIT](https://img.shields.io/badge/License-MIT-7c3aed.svg)](./LICENSE)
[![Tauri](https://img.shields.io/badge/Tauri-2.x-24C8D8.svg)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-1.7x-b7410e.svg)](https://www.rust-lang.org)
[![React](https://img.shields.io/badge/React-19-61dafb.svg)](https://react.dev)

</div>

---

## 这是什么

Nexum 是一个 **本地优先（local-first）** 的桌面工具，用来管理你在一台机器上使用多个
AI 智能体平台 / 多个账号时产生的混乱：

- **多个 WorkBuddy 账号**（国内版 / 国际版双档位）在同一台机器上切换使用时，
  本地会话、空间分组、模型切换记录都绑在每个账号的 `user_id` 上，切号后就"看不到"了。
- 用不同账号积累的历史会话彼此割裂，想合并又怕出现一堆重复副本。

Nexum 解决这些问题：

| 能力 | 说明 |
|---|---|
| ➕ **OAuth 扫码添加账号** | 国内版扫码授权 / 国际版网页授权，自动保存登录凭据并入库；也支持捕获本机当前登录、导入导出账号文件。 |
| 🔁 **一键切换账号** | 点一下就以目标账号身份重启 WorkBuddy（本机保存登录凭据）。 |
| 📦 **切换并迁移** | 切换登录的同时，把来源账号的会话/空间数据改归属到目标账号。 |
| 🧹 **逻辑会话去重** | 按「同一会话的多账号副本」只保留最新一份，其余软隐藏、可恢复。 |
| ⚙️ **设置与应用更新** | 主题切换、网络代理、数据目录管理；启动自动检查 GitHub Releases 新版本并一键下载。 |

> 定位：一个可以把「账号库 / 登录态 / 会话数据」集中管理的 **AI Agent 控制台**，
> 而不是只服务单一平台的脚本。WorkBuddy 是目前第一个完整接入的平台。

---

## 核心概念：为什么是「改归属」而不是「复制」

- **复制**：每次合并都新增一批副本，越切越多，本地库迅速膨胀。
- **改归属**：一条 `UPDATE ... SET user_id=...` 即可，秒级、零复制。

代价是语义为「搬家」：迁移后来源账号的这批数据会被清空，工具**不做自动回填**。
执行前会整库备份，需要时可以手动回滚。

---

## 多账号合并的重复问题

实测本机 4 个账号：**164 条活跃会话，按「目录 + 标题」归一后只有 66 个逻辑会话**——
同一个会话在多个账号上各有一份副本，且多数内容已经分叉（各自继续演进）。

如果直接全量合并，目标账号侧栏会出现大量同名、不同版本的重复会话。Nexum 的处理策略
（**按关联组去重，作用域限定来源+目标**）：

1. 识别「哪些会话 id 属于同一个逻辑会话」（关联组）。
2. 在**本次参与合并的两个账号**范围内，同一关联组只保留 `last_activity_at` 最新的一份。
3. 其余副本用 `deleted_at` 隐藏 —— **不动正文 `projects/*.jsonl`，可恢复**。
4. 迁移后把这些被隐藏的副本从关联组里移除（移除前先备份），避免悬空成员。

> **作用域铁律**：只在「来源 + 目标」之间去重，绝不隐藏尚未合并的其它账号的行。
> 多次「逐账号合并」会单调收敛到每组最新版。

---

## 不迁移 / 特殊处理的内容

| 对象 | 处理 |
|---|---|
| `transport='cloud'` 会话 | **不迁移**（归属在服务端），原地保留并计数提示 |
| `automations.*.owner_user_id` | **不处理**（与云端账号强绑定，风险高） |
| `sessions` / `spaces` / `session_model_switch_events` | 改 `user_id` |
| `edge-sync-mapping*.db` 的 `msg_channel`（`convmsg:<uid>`） | 同步改为目标 uid |
| 正文 `projects/*/*.jsonl` | **不动**（按 cwd 存储，与 uid 无关） |

---

## 安全与隐私

- **本地优先**：所有数据都在你本机，**不上传任何数据**。仅两类功能会访问网络：OAuth 扫码登录
  （向 WorkBuddy 官方登录接口换取 token）、检查应用更新（读取 GitHub Releases）。
  两者都支持在「设置 → 网络代理」中配置代理。
- **凭据保存**：为实现一键切换，账号库会在本机保存登录 token（遵循 WorkBuddy 登录态协议，
  含 5.6+ 的加密信封格式，原样读入原样写回）。账号库文件 `~/.nexum/accounts.json`
  **请勿分享**；导出账号文件同样含凭据，请妥善保管。
- **执行前关闭 WorkBuddy**：迁移/切换前工具会自动探测并关闭进程（`WorkBuddy-app.exe`）。
- **整库备份**：每次迁移前在线备份到 `~/.nexum/backups/`（`workbuddy.db` + `edge-sync-mapping.db`
  + 迁移报告），使用 SQLite 在线备份 API 生成一致快照。
- **二次确认**：迁移要求输入来源账号名称（或 uid 前 8 位）以防选错账号；切换前弹窗确认。
- **可恢复**：去重通过 `deleted_at` 软隐藏 + 关联组备份，理论上可回滚。

> ⚠️ 这是操作本地数据库与登录态的工具，**请务必先在测试账号上试**，并对重要数据做好独立备份。

---

## 多平台路线图

Nexum 的架构从第一天就按「多平台」设计：统一的账号库、切换、迁移、去重操作框架，
每个平台实现自己的「数据位置探测 + 登录态读写 + 进程管理」适配层。

| 平台 | 状态 | 说明 |
|---|---|---|
| **WorkBuddy**（国内版 / 国际版） | ✅ 已支持 | 账号捕获与切换、会话迁移、去重 |
| Claude Code | 🧭 规划中 | `~/.claude` 配置与 `~/.claude.json` 账号/project 数据 |
| Codex | 🧭 规划中 | `~/.codex` 认证与会话历史 |
| Gemini CLI / 其他 CLI | 🧭 规划中 | 待调研数据格式 |
| 插件 / 扩展数据 | 🧭 规划中 | 统一插件配置与凭据管理 |

平台的适配层接口在 `src-tauri/src/providers.rs` 中定义（`PlatformDef`），新增平台只需：
1. 在 `all_platforms()` 注册一条 `PlatformDef`；
2. 实现该平台的数据路径探测、登录态读写、进程管理；
3. 前端侧边栏会自动出现该平台入口，支持后即展示完整操作面板。

详见 [docs/PLATFORMS.md](./docs/PLATFORMS.md)。

---

## 技术架构

```
┌─────────────────────────────────────────────────────────┐
│  前端 (React 19 + TypeScript + Tailwind 4 + Vite)        │
│  平台栏 + 二级导航 · 账号管理 / 切换迁移 / 设置 / 更新      │
└───────────────────────┬─────────────────────────────────┘
                        │ Tauri IPC (invoke)
┌───────────────────────▼─────────────────────────────────┐
│  Rust 后端 (Tauri 2)                                     │
│  providers  平台注册表（多平台骨架）                        │
│  paths      数据根 / 登录态路径解析                        │
│  auth_file  登录态读写（明文 / 加密信封 / 退出标记 / 原子写）│
│  accounts   账号库（含凭据）· 捕获 / 导入 / 导出 / OAuth 入库 │
│  oauth      OAuth 扫码登录（state → token → 账号资料）      │
│  switch     一键切换 / 切换并迁移                          │
│  migrate    预检 + 备份 + 事务改写 + 去重                    │
│  dedup      按关联组去重（作用域限定）                      │
│  process    进程探测与关闭 · exe 定位 · 脱离作业启动         │
│  settings   设置持久化（主题 / 代理 / 自动检查更新）          │
│  updates    检查 GitHub Releases 并比对版本                 │
│  net/opener HTTP 客户端封装 · 系统浏览器 / 目录打开          │
└─────────────────────────────────────────────────────────┘
```

**登录态文件协议**（WorkBuddy）：`~/.workbuddy/auth/workbuddy-desktop.info`，四段 JSON
`{account, accounts, allAccounts, auth}`；国际版为 `workbuddy-desktop-ai.info` + `~/.workbuddy-ai`。
token 有明文与 `{"$wbEncrypted":1,...}` 加密信封两种形态，**必须原样写回**。

---

## 快速开始

### 环境要求

- Node.js ≥ 20（推荐 22，与 CI 一致）
- Rust ≥ 1.77（stable）
- Windows（当前主力平台；macOS/Linux 理论可编译，WorkBuddy 平台适配以 Windows 为准）

### 开发

```bash
npm install
npm run tauri dev       # 启动开发（前端热更新 + Rust 后端）
```

### 打包

```bash
npm run tauri build     # 产出 Windows .msi / .exe 安装包
```

产物位于 `src-tauri/target/release/bundle/`。

### 自动发布 Release

仓库内置 GitHub Actions 发布流水线（`.github/workflows/release.yml`），**推送 `v*` 标签即自动发布**：

```bash
# 1) 更新 CHANGELOG.md（新增 ## [0.3.0] 段落）并升级 package.json / Cargo.toml / tauri.conf.json 版本号
# 2) 提交后打标签
git tag v0.3.0
git push origin v0.3.0
```

流水线会依次执行前端类型检查、构建前端产物、Rust 单元测试，然后用 Tauri 打包 Windows 安装包，
创建正式 Release（非 draft，应用内「检查更新」才能检测到），并把 `CHANGELOG.md` 中对应版本的段落
自动作为发布说明。也可以在 GitHub Actions 页面手动触发 `Release` 工作流并填写 `tag`。

### 测试

```bash
cd src-tauri && cargo test     # Rust 单元测试（21 项）
cd src-tauri && cargo clippy --all-targets -- -D warnings
npm run typecheck              # 前端类型检查
```

---

## 使用流程

1. **添加账号**（任选其一）：
   - 在「账号管理 → 添加账号」选择**扫码登录 · 国内版**或**网页登录 · 国际版**，在浏览器完成 OAuth 授权后自动入库；
   - 或先登录 WorkBuddy 客户端，再点「添加账号 → 捕获当前登录」保存本机已登录账号；
   - 也可以导入含凭据的账号文件。
2. 账号库里有多个账号后：
   - 想**只切登录**：在目标账号行点「切换」并确认，WorkBuddy 会以该账号重启。
   - 想**切登录 + 把数据搬过去**：在「切换与迁移」选择档位与目标账号，预检后输入当前账号名称确认。
3. 迁移完成后会自动重启 WorkBuddy，用目标账号查看合并后的会话。
4. 在「设置」中可切换主题、配置网络代理、打开数据 / 备份目录；在「应用更新」中检查并下载新版本。

> 早期版本（无凭据）的账号记录只能做迁移目标，不能一键切换；重新添加（OAuth 或捕获当前登录）即可获得凭据。

---

## 项目结构

```
src/                     前端（React）
  App.tsx                平台栏 + 二级导航（账号 / 迁移 / 设置 / 更新）
  components/
    brand.tsx            Nexum logo / 平台图标
    icons.tsx            内联 SVG 图标
    ui.tsx               Card / Button / Modal / Badge / Switch 等基础组件
    AccountsPanel.tsx    账号管理（列表 / 切换确认）
    AddAccountDialog.tsx 添加账号（OAuth / 捕获 / 手动）
    OAuthLoginDialog.tsx OAuth 授权进度弹窗
    AccountDetailDialog.tsx 账号详情与备注编辑
    MigratePanel.tsx     切换与迁移
    SettingsPage.tsx     设置
    UpdatesPage.tsx      应用更新
    PlatformSoon.tsx     规划中平台占位
  lib/api.ts             Tauri 命令封装 + 类型
src-tauri/src/           后端（Rust）
  providers.rs           多平台注册表
  paths.rs               路径解析
  auth_file.rs           登录态读写
  accounts.rs            账号库
  oauth.rs               OAuth 扫码登录
  switch.rs              切换 / 切换并迁移
  migrate.rs             迁移执行
  dedup.rs               去重
  process.rs             进程管理
  settings.rs            设置持久化与备份统计
  updates.rs             GitHub Releases 更新检查
  net.rs / opener.rs     HTTP 客户端 · 打开链接 / 目录
```

---

## 贡献

欢迎提交 Issue 与 PR。请先阅读 [CONTRIBUTING.md](./CONTRIBUTING.md)。

- 新增平台适配：参考 `src-tauri/src/providers.rs` 的 `PlatformDef`。
- 提交前请确保 `cargo test` 与 `npm run typecheck` 通过。

---

## 许可证

[MIT](./LICENSE) © Nexum Contributors

> 本项目为独立第三方工具，与 WorkBuddy 官方无隶属关系。使用前请自行评估风险并备份数据。
