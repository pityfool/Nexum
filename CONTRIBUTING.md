# 贡献指南

感谢你对 Nexum 的兴趣！这个项目致力于成为一个「本地优先、多平台」的 AI 智能体平台账号与
会话管理面板。下面是参与贡献的一些约定。

## 行为准则

- 尊重、友善、就事论事。
- 不提交任何真实用户的账号凭据、token 或私人会话数据（哪怕是测试里）。
- 涉及删除/改写本地数据的改动，必须提供备份与回滚路径。

## 开发环境

```bash
# 依赖
node >= 20
rust >= 1.77 (stable)

# 安装 & 启动
npm install
npm run tauri dev
```

## 提交前自检

请确保以下命令通过，再提交 PR：

```bash
cd src-tauri && cargo test        # 后端单元测试
cd .. && npm run typecheck        # 前端类型检查
cd src-tauri && cargo clippy -- -D warnings   # 可选：静态检查
```

## 代码约定

### Rust 后端

- 模块划分清晰：一个平台适配关注「数据路径 / 登录态读写 / 进程管理」三件事。
- **登录态写入**必须遵循协议：
  - 明文 token 与 `{"$wbEncrypted":1,"envelope":"..."}` 加密信封都要**原样写回**，禁止强转字符串。
  - 原子写（临时文件 → `sync_all` → `rename`）+ 写后按值校验 `auth.accessToken`。
  - 退出标记为 `<auth_file>.logged-out`（**追加后缀**，不是替换扩展名）。
- 涉及本地数据库改写，必须：
  - 使用 SQLite 在线备份 API（`rusqlite` 的 `backup`）先生成快照；
  - 在事务中执行；
  - 提供可恢复路径（软删除 `deleted_at` 优先于物理删除）。
- 去重作用域铁律：只在「来源 + 目标」两个账号之间去重，绝不隐藏其它账号的行。

### 前端

- 品牌色通过 CSS 变量（`--brand-1` / `--brand-2` / `--brand-grad`）驱动，禁止硬编码主题色。
- 统一使用 `components/ui.tsx` 的 `Card / Button / Badge / Field`，保持观感一致。
- 类型定义集中在 `src/lib/api.ts`，与后端命令一一对应。

## 新增一个平台适配

1. 在 `src-tauri/src/providers.rs` 的 `all_platforms()` 注册一条 `PlatformDef`，
   定义 `id / name / tagline / status / variants / capabilities / locations`。
2. 为该平台实现：数据路径探测（`paths` 层）、登录态读写（`auth_file` 层）、进程管理（`process` 层）。
3. 若要有真正的切换/迁移能力，按该平台的数据格式实现对应的 `migrate` / `dedup` 逻辑。
4. 前端侧边栏会自动出现入口；未实现前会展示 `PlatformSoon` 占位页。

## 提交 PR

- 一个 PR 聚焦一件事，附简短说明：做了什么、为什么、如何验证。
- 涉及行为变更请同步更新 `README.md` 与 `CHANGELOG.md`。
- 新功能请附带单元测试。

## 报告问题

请通过 Issue 模板提交，尽量包含：

- 操作系统与版本、WorkBuddy / 平台版本
- 复现步骤与期望结果
- 相关日志（**注意脱敏，不要粘贴真实 uid / token**）
