import { invoke } from "@tauri-apps/api/core";

export type Variant = "cn" | "ai";
export type Theme = "system" | "light" | "dark";

/**
 * 凭据有效期状态（后端按本机时间判断，不联网）：
 * `valid` 有效 / `expiring` 即将过期 / `refreshable` 访问令牌已过期但可续期 /
 * `expired` 已过期 / `unknown` 未记录有效期（API Key、加密凭据等）/ `missing` 未保存凭据。
 */
export type CredentialState = "valid" | "expiring" | "refreshable" | "expired" | "unknown" | "missing";

/** 账号凭据有效期探测结果。 */
export interface CredentialInfo {
  state: CredentialState;
  /** 访问令牌到期时间（毫秒时间戳）；未记录时为 null。 */
  expiresAt?: number | null;
  /** 刷新令牌到期时间（毫秒时间戳）；未记录时为 null。 */
  refreshExpiresAt?: number | null;
  /** 是否保存了刷新令牌。 */
  hasRefresh: boolean;
}

/**
 * 凭据联网校验结论（后端向平台官方接口发一次只读请求后判定）：
 * `valid` 平台确认有效 / `invalid` 平台判定失效 / `indeterminate` 暂时无法判断
 * （网络不可达、403 地区限制、429、5xx 等）/ `unsupported` 该平台或凭据形态不支持联网校验。
 */
export type ProbeOutcome = "valid" | "invalid" | "indeterminate" | "unsupported";

/** 凭据联网校验结果。 */
export interface ProbeResult {
  outcome: ProbeOutcome;
  /** 平台返回的 HTTP 状态码；网络失败或未发送请求时为 null。 */
  httpStatus?: number | null;
  /** 面向用户的中文结论（不含凭据或响应正文）。 */
  message: string;
  /** 检测时间（毫秒时间戳）。 */
  checkedAt: number;
}

export interface AccountItem {
  uid: string;
  name: string;
  /** 官方头像地址（可能为空或签名过期；为空/加载失败时前端回退首字母头像）。 */
  avatarUrl?: string | null;
  variant: Variant;
  note: string;
  email: string;
  phone: string;
  source: string;
  isCurrent: boolean;
  shortUid: string;
  hasToken: boolean;
  /** 是否保存了明文 token（可注入 CodeBuddy IDE / CLI / VS Code 插件）；加密信封账号为 false。 */
  plainToken?: boolean;
  /** 凭据有效期探测结果（本机时间判断）。 */
  credential?: CredentialInfo | null;
  createdAt?: number | null;
}

export interface AccountsPayload {
  accounts: AccountItem[];
  currentUidCn: string | null;
  currentUidAi: string | null;
  accountsFile: string;
}

export interface OAuthStart {
  loginId: string;
  verificationUri: string;
  expiresIn: number;
}

export interface OAuthPoll {
  done: boolean;
  result?: { uid: string; name: string; variant: Variant };
  error?: string;
  payload?: AccountsPayload;
}

/** 单个平台的 OAuth 2.0 授权码 + PKCE 配置。 */
export interface OAuth2Config {
  authorizeUrl: string;
  tokenUrl: string;
  userinfoUrl: string;
  clientId: string;
  clientSecret: string;
  scope: string;
  redirectPath: string;
  tokenAuthMethod: "none" | "client_secret_post" | "client_secret_basic";
  extraAuthParams: string;
  credentialFile: string;
  credentialJson: string;
  note: string;
}

export interface OAuth2PlatformConfig {
  platform: string;
  ready: boolean;
  customized: boolean;
  config: OAuth2Config;
  builtin: OAuth2Config;
}

export interface OAuth2ConfigsPayload {
  platforms: OAuth2PlatformConfig[];
  configFile: string;
}

export interface OAuth2Start {
  loginId: string;
  platform: string;
  authorizationUri: string;
  redirectUri: string;
  expiresIn: number;
}

export interface OAuth2Poll {
  done: boolean;
  result?: {
    platform: string;
    name: string;
    uid?: string | null;
    email?: string | null;
    credentialFile?: string | null;
    warnings?: string[];
  };
  error?: string;
  payload?: unknown;
}

export interface MigrationReport {
  ok: boolean;
  sourceUid: string;
  sourceShort: string;
  targetUid: string;
  variant: Variant;
  /** 本次被合并掉的账号数（除目标外，本机有本地数据的账号）。 */
  accountsMerged?: number;
  mergedUids?: string[];
  sessionsMoved: number;
  cloudSkipped: number;
  spacesMoved: number;
  spacesMerged?: number;
  spacesMergeGroups?: number;
  spacesReassignedSessions?: number;
  modelSwitchEventsMoved: number;
  edgeMappingMoved: number;
  linkMembersRemoved: number;
  dedupHidden: number;
  dedupContentHidden?: number;
  dedupLinkMembersRemoved: number;
  backup: string;
  edgeBackup?: string | null;
  appWasRunning: boolean;
  note: string;
}

export interface AccountDataStats {
  sessions: number;
  spaces: number;
  cloudSessions: number;
}

/** 合并范围内的一个账号（目标账号排首位）。 */
export interface MergeScopeAccount {
  uid: string;
  short: string;
  name: string;
  /** 是否已在 Nexum 账号库中（未入库也能被合并）。 */
  known: boolean;
  isTarget: boolean;
  isCurrent: boolean;
  localSessions: number;
  cloudSessions: number;
  spaces: number;
}

/** 切换 / 迁移前的合并范围预览：目标 + 本机所有其它账号。 */
export interface MergeScope {
  variant: Variant;
  targetUid: string;
  targetName: string;
  targetShort: string;
  currentUid: string | null;
  /** 目标账号（首位）+ 待合并账号。 */
  accounts: MergeScopeAccount[];
  /** 除目标外将被合并的账号数。 */
  mergeAccounts: number;
  /** 除目标外将被并入的本地会话数（可见口径）。 */
  localSessions: number;
  spaces: number;
  cloudSessions: number;
  targetLocalSessions: number;
  targetSpaces: number;
  targetCloudSessions: number;
}

export interface SwitchReport {
  ok: boolean;
  mode: "switch" | "migrate-and-switch";
  variant: Variant;
  targetUid: string;
  targetName: string;
  targetShort: string;
  sourceUid: string | null;
  appWasRunning: boolean;
  launched: boolean;
  backup: string;
  authBackup?: string | null;
  migration?: MigrationReport;
  targetStats?: AccountDataStats;
}

export interface SystemStatus {
  cn: { dataRoot: string; hasDb: boolean; currentUid: string | null };
  ai: { dataRoot: string; hasDb: boolean; currentUid: string | null };
  accountsFile: string;
}

export interface PlatformCapability {
  name: string;
  done: boolean;
}

export interface PlatformInfo {
  id: string;
  name: string;
  tagline: string;
  status: "supported" | "planned";
  supported: boolean;
  /** 是否支持在本工具内切换 / 管理登录账号。 */
  accounts: boolean;
  /** 是否支持在本工具内管理会话（应用页下的「会话管理」）。 */
  sessions: boolean;
  /** 会话数据来源标识（`tool_sessions` / `agent_sessions` 的 `source`）。 */
  sessionSource: string;
  /** 是否属于 16 个 AI 工具会话资产（走 agent_sessions 引擎）。 */
  agentTool: boolean;
  /** 本机是否探测到该平台的用户数据（「只显示有数据的应用」按此过滤）。 */
  hasData: boolean;
  /** 会话标题写回方式：native = 写回工具原始存储；overlay = 仅本地覆盖层；非 agent 平台为 null。 */
  titleWrite: "native" | "overlay" | null;
  variants: { id: string; label: string }[];
  capabilities: PlatformCapability[];
  locations: { label: string; path: string }[];
}

export interface PlatformsPayload {
  platforms: PlatformInfo[];
}

export interface SettingsPayload {
  theme: Theme;
  checkUpdatesOnStart: boolean;
  backupBeforeWrite: boolean;
  /** 侧边栏应用栏只显示本机探测到用户数据的应用。 */
  onlyShowDetectedApps: boolean;
  proxy: string;
  appVersion: string;
  repoUrl: string;
  license: string;
  dataDir: string;
  accountsFile: string;
  backupsDir: string;
  backupCount: number;
  backupBytes: number;
}

export interface UpdateAsset {
  name: string;
  size: number;
  url: string;
}

export interface UpdateInfo {
  ok: boolean;
  current: string;
  latest?: string;
  hasUpdate?: boolean;
  tag?: string;
  title?: string;
  url?: string;
  notes?: string;
  publishedAt?: string;
  prerelease?: boolean;
  assets?: UpdateAsset[];
  downloadUrl?: string | null;
  downloadName?: string | null;
  checkedAt?: number;
  error?: string;
}

/* ============ 会话管理 ============ */

export interface SessionItem {
  id: string;
  title: string;
  rawTitle: string | null;
  customTitle: string | null;
  cwdLabel: string;
  spaceId: string | null;
  spaceName: string | null;
  spaceMissing: boolean;
  groupId: string | null;
  groupTitle: string | null;
  model: string | null;
  createdAt: number;
  updatedAt: number;
  lastActivityAt: number | null;
  deleted: boolean;
  pinned: boolean;
  cloud: boolean;
  isPlayground: boolean;
  /** 本机是否存在非空正文文件（云端会话恒为 false）。 */
  hasBody: boolean;
}

/** 会话数据源：全部 / 本地 / 云端。 */
export type SessionSource = "all" | "local" | "cloud";

export interface SessionListPayload {
  variant: Variant;
  uid: string;
  /** 本次生效的数据源（未知值按 all 处理）。 */
  source: SessionSource;
  sessions: SessionItem[];
  total: number;
  truncated: boolean;
  counts: { all: number; active: number; deleted: number };
  /** 当前搜索 / 空间 / 任务 / 回收站条件下，本地与云端各自的会话数（不含空占位会话）。 */
  sourceCounts: { local: number; cloud: number; all: number };
  spaces: { id: string; name: string }[];
  taskGroups: { groupId: string; title: string | null; count: number }[];
}

export interface SessionListOptions {
  query?: string;
  space?: string;
  group?: string;
  source?: SessionSource;
  includeDeleted?: boolean;
  limit?: number;
}

export interface SessionPatch {
  title?: string;
  pin?: boolean;
  spaceId?: string | null;
  groupId?: string | null;
}

/** 会话正文中的一条消息（只读查看用）。 */
export interface TranscriptMessage {
  /** 消息在整个会话中的顺序号（0 起，按时间正序）。 */
  seq: number;
  role: string;
  text: string;
  timestamp: number | null;
}

/** 一条历史提问（用于「历史提问 / 快速跳转」导航）。 */
export interface TranscriptQuestion {
  /** 在全文中的顺序号（与消息 seq 对齐，跳转定位用）。 */
  seq: number;
  /** 压缩空白后的简要摘要（列表展示）。 */
  summary: string;
  /** 完整提问原文。 */
  text: string;
  timestamp: number | null;
}

/** 正文分页返回：首屏为最新一页，`nextCursor` 传给下一次的 `before` 继续取更早的消息。 */
export interface TranscriptPage {
  /** 本机是否找到该会话的正文文件（云端 / 已清理的会话可能没有）。 */
  found: boolean;
  messages: TranscriptMessage[];
  /** 历史提问索引（仅首屏返回，翻页为空）。 */
  questions?: TranscriptQuestion[];
  count: number;
  totalMessages: number;
  /** 是否还有更早的消息未加载。 */
  hasMore: boolean;
  /** 下一页游标（取更早一页时作为 `before` 传入）；无更多消息时为 null。 */
  nextCursor: number | null;
}

export interface SessionTranscript extends TranscriptPage {
  variant: Variant;
  sessionId: string;
}

/** 去重组的单个会话成员。 */
export interface DedupMember {
  id: string;
  title: string;
  updatedAt: number;
  lastActivityAt: number | null;
  createdAt: number;
  hasContent: boolean;
}

export interface DedupGroup {
  /** `content` = 正文指纹一致；`title` = 正文缺失、按标题 + 目录保守归入。 */
  reason: "content" | "title";
  title: string;
  cwdLabel: string;
  count: number;
  /** 保留的最新活跃一份。 */
  keep: DedupMember;
  /** 将被移入回收站的副本。 */
  hide: DedupMember[];
}

export interface DedupPreview {
  variant: Variant;
  uid: string;
  /** 扫描的本地活跃会话数。 */
  scanned: number;
  withContent: number;
  missingContent: number;
  groups: number;
  duplicates: number;
  items: DedupGroup[];
}

export interface DedupRunReport {
  ok: boolean;
  scanned: number;
  groups: number;
  hidden: number;
  linkMembersRemoved?: number;
  backup?: string | null;
}

/** 旧版扩展历史会话 → 插件 5.1（catalog）存储的批量迁移结果。 */
export interface ToolV51MigrateResult {
  ok: boolean;
  source: string;
  /** 本次完成迁移（写正文 / 补目录记录 / 清理旧副本）的会话数 */
  migrated: number;
  /** 其中「db 已有目录记录、旧正文已不存在、仅清理僵尸索引条目」的会话数 */
  cleanedOnly: number;
  /** 本次新写入 5.1 jsonl 正文的会话数 */
  jsonlWritten: number;
  /** 本次新补进 codebuddy.db 的目录记录数 */
  rowsInserted: number;
  /** 本次修正 5.1 jsonl 正文运行时绑定（runtime_provider -> cbc）的会话数 */
  runtimeRepaired?: number;
  /** 本次清理掉的旧 history 副本数（目录 + 索引条目） */
  legacyCleaned: number;
  skipped: { id: string; reason: string }[];
  failed: { id: string; error: string }[];
  backup?: string | null;
}

/** 工具平台 / AI Agent 平台的通用去重预览（与 WorkBuddy `DedupPreview` 主体同构）。 */
export type SessionDedupPreview = Omit<DedupPreview, "variant" | "uid">;

/** 通用去重执行报告（软删移入回收站，可恢复）。 */
export interface SessionDedupRunReport {
  ok: boolean;
  scanned: number;
  groups: number;
  hidden: number;
  failed: string[];
  backup: string | null;
}

/* ============ 空间管理 ============ */

export interface SpaceItem {
  id: string;
  name: string;
  folders: string[];
  path: string | null;
  pinned: boolean;
  sortOrder: number | null;
  active: boolean;
  deleted: boolean;
  sessionCount: number;
  createdAt: number;
  updatedAt: number;
  sourceKind: string | null;
  duplicateOf: string | null;
}

export interface SpaceListPayload {
  variant: Variant;
  uid: string;
  spaces: SpaceItem[];
  duplicateIds: string[];
  totals: {
    spaces: number;
    active: number;
    deleted: number;
    duplicates: number;
    mergeableGroups: number;
    sessions: number;
  };
}

/** WorkBuddy 空间目录变更对归属会话目录（cwd）的级联结果。 */
export interface SpaceFolderCascade {
  /** 目录已跟随空间目录变更的会话数。 */
  sessions: number;
  /** 迁移到的目标目录（sessions > 0 时有值）。 */
  target: string | null;
  /** 正文文件搬移等非致命问题的说明。 */
  warnings: string[];
  /** 操作前数据库（及正文）备份目录（未开启自动备份时为 null）。 */
  backup: string | null;
}

export interface SpaceFolderRemoveReport {
  ok: boolean;
  spaceId: string;
  removed: string;
  dirDeleted: boolean;
  remaining: string[];
  cascade?: SpaceFolderCascade;
}

export interface MergeReport {
  ok: boolean;
  mergedGroups: number;
  mergedSpaces: number;
  movedSessions: number;
  backup: string | null;
}

export interface FolderProbe {
  path: string;
  exists: boolean;
  isDir: boolean;
  symlink: boolean;
  isEmpty: boolean;
  error?: string;
}

/* ============ 工具 / AI Agent 平台空间管理（工作空间 = 一组工作目录） ============ */

/** 空间里的一个目录及其实时会话统计。 */
export interface ToolSpaceFolderView {
  path: string;
  label: string;
  sessions: number;
  /** 该目录当前是否存在（磁盘上）。 */
  exists: boolean;
}

/** 工具平台的一个空间（手动定义或按目录自动聚合）。 */
export interface ToolSpaceItem {
  id: string;
  name: string;
  folders: string[];
  folderViews: ToolSpaceFolderView[];
  path: string | null;
  pinned: boolean;
  sortOrder: number | null;
  active: boolean;
  deleted: boolean;
  sessionCount: number;
  folderCount: number;
  /** `manual` = 用户新建；`auto` = 由未归入目录实时聚合（虚拟分组，不可编辑）。 */
  sourceKind: "manual" | "auto";
  duplicateOf: string | null;
  createdAt: number;
  updatedAt: number;
}

/** 空间级 CRUD 操作（删除 / 恢复 / 彻底删除）对归属会话的级联结果（见 docs/SPACE_CRUD.md）。 */
export interface ToolSpaceCascade {
  action: "delete" | "restore" | "purge" | "update";
  /** 实际被移入回收站 / 从回收站恢复 / 彻底删除 / 随空间目录变更迁移的会话数。 */
  sessions: number;
  /** 未能处理的会话或问题明细（为空表示全部成功）。 */
  failed: string[];
  /** 操作前备份的空间状态文件路径（彻底删除时返回）。 */
  backup: string | null;
}

export interface ToolSpaceListPayload {
  platformId: string;
  spaces: ToolSpaceItem[];
  totals: {
    spaces: number;
    active: number;
    deleted: number;
    auto: number;
    manual: number;
    sessions: number;
  };
  /** 仅删除 / 恢复 / 彻底删除空间的返回带此字段。 */
  cascade?: ToolSpaceCascade;
}

export interface ToolSpaceProbe {
  path: string;
  exists: boolean;
  isDir: boolean;
  isEmpty: boolean;
  entries: number;
}

export interface ToolSpaceMergeReport {
  ok: boolean;
  mergedGroups: number;
  mergedSpaces: number;
  /** 因目录并入保留空间而自动改归保留空间的会话数。 */
  movedSessions: number;
  backup: string | null;
}

/* ============ 任务管理（任务分组） ============ */

export interface TaskGroupMember {
  id: string;
  title: string;
  spaceId: string | null;
  spaceName: string | null;
  updatedAt: number;
}

export interface TaskGroupItem {
  groupId: string;
  title: string | null;
  sessionCount: number;
  updatedAt: number;
  members: TaskGroupMember[];
}

export interface TaskGroupListPayload {
  uid: string;
  groups: TaskGroupItem[];
  totals: { groups: number; sessions: number };
}

/* ============ 其它工具平台：CodeBuddy IDE / CodeBuddy CLI / VS Code CodeBuddy 插件 ============ */

export interface IdeFlavorStatus {
  variant: "cn" | "ai";
  label: string;
  product: string;
  installed: boolean;
  running: boolean;
  loggedIn: boolean;
  dataDir: string | null;
  dbPath: string | null;
  dbExists: boolean;
  appPath: string | null;
  activeAccountId: string | null;
  activeAccountName: string | null;
}

export interface CodebuddyIdeStatus {
  cn: IdeFlavorStatus;
  ai: IdeFlavorStatus;
}

export interface ToolDetectResult {
  found: boolean;
  matched: boolean;
  accountId?: string | null;
  accountName?: string | null;
  uid?: string | null;
  message?: string;
}

export interface CodebuddyIdeDetect {
  ok: boolean;
  cn: ToolDetectResult;
  ai: ToolDetectResult;
}

export interface CodebuddyCliStatus {
  configured: boolean;
  authMode: string;
  environmentOverride: boolean;
  settingsPresent: boolean;
  settingsPath: string;
  statePath: string;
  region: string | null;
  activeIndex: number | null;
  activeAccountId: string | null;
  activeAccountName: string | null;
  activeAccountVariant: string | null;
  expectedAccountId: string | null;
  syncPending: boolean;
  accountCount: number;
  running: boolean;
  runningCount: number;
}

export interface VscodeExtStatus {
  installed: boolean;
  extensionInstalled: boolean;
  running: boolean;
  loggedIn: boolean;
  dataDir: string | null;
  dbPath: string | null;
  dbExists: boolean;
  activeAccountId: string | null;
  activeAccountName: string | null;
  detectedFrom: string;
  statePath: string;
}

export interface ToolSwitchResult {
  ok: boolean;
  account: string;
  accountId: string;
  message: string;
  variant?: string;
  product?: string;
  dbPath?: string;
  restarted?: boolean;
  closedByUs?: boolean;
  existingSession?: boolean;
  regionChanged?: boolean;
  cliClosed?: boolean;
  closedProcessCount?: number;
  settingsPath?: string;
}

/** 其它工具平台（VS Code 插件 / CodeBuddy IDE / CodeBuddy CLI）的本地会话条目。 */
export interface ToolSessionItem {
  /** 复合定位键：`source|uid|ns|ws|convId`，用于读取正文与写入。 */
  id: string;
  convId: string;
  source: string;
  uid: string;
  accountLabel: string;
  /** 展示标题：自定义标题优先，否则为自动标题。 */
  title: string;
  /** 扩展自动生成的默认标题（编辑框留空时回退到这里）。 */
  rawTitle: string;
  /** 自定义标题（重命名后写入扩展会话目录的 `custom_title`）。 */
  customTitle: string | null;
  workspace: string | null;
  cwdLabel: string | null;
  workspaceHash: string;
  createdAt: number;
  lastMessageAt: number;
  messageCount: number;
  type: string;
  model: string | null;
  pinned: boolean;
  pinnedAt: number | null;
  /** 软删除时间（非空表示在回收站）。 */
  deletedAt: number | null;
  archived: boolean;
  /** 是否已有扩展会话目录（`codebuddy.db`）记录；旧版历史索引里的会话为 false。 */
  dbBacked: boolean;
  /** 是否支持在 Nexum 中修改（现在所有来源都支持，恒为 true；保留字段向后兼容）。 */
  canEdit: boolean;
}

/** 扩展会话更新（重命名 / 置顶）返回。 */
export interface ToolSessionUpdateResult {
  ok: boolean;
  id: string;
  updated: number;
  customTitle: string | null;
  pinned: boolean;
  /** 扩展目录 revision；写入历史索引 / CLI 时为 null。 */
  revision: number | null;
}

/** 扩展会话删除返回：`backup` 为彻底删除前的数据库备份路径。 */
export interface ToolSessionsDeleteResult {
  ok: boolean;
  changed: number;
  backup?: string | null;
  filesRemoved?: number;
  warnings?: string[];
}

export interface ToolSessionsPayload {
  source: string;
  sourceLabel: string;
  found: boolean;
  root: string | null;
  /** 未过滤的全量会话总数（区分「没有数据」与「没有匹配」）。 */
  total: number;
  sessions: ToolSessionItem[];
  /** 全量口径的账号选项（不受搜索词 / 目录过滤影响）。 */
  accounts?: { uid: string; label: string }[];
  /** 全量口径的各账号正常 / 回收站计数（不受搜索词 / 目录过滤影响）。 */
  countsByUid?: Record<string, { active: number; deleted: number }>;
}

/** 工作目录迁移结果（真写平台原始数据）。 */
export interface WorkspaceMigrateResult {
  ok: boolean;
  /** 是否真的发生了迁移（工作目录未变化时为 false）。 */
  changed: boolean;
  source: string;
  sessionId: string;
  from?: string | null;
  to: string;
  oldDir?: string;
  newDir?: string;
  /** 迁移前备份目录（数据库 / 会话文件）。 */
  backup?: string | null;
  steps: string[];
  warnings: string[];
}

/** 目标工作目录探测结果。 */
export interface WorkspaceProbeResult {
  path: string;
  exists: boolean;
  isDir: boolean;
  absolute: boolean;
}

export interface ToolSessionTranscript extends TranscriptPage {
  source: string;
  sessionId: string;
}

/** AI 工具应用会话管理（Claude Code / Codex / Gemini CLI / Copilot CLI / Qoder CLI）。 */
export interface AgentToolInfo {
  id: string;
  name: string;
  /** 正常会话数。 */
  count: number;
  /** 回收站会话数。 */
  trashCount: number;
}

export interface AgentSessionItem {
  /** 复合定位键：`tool|sid`。 */
  id: string;
  tool: string;
  toolName: string;
  sid: string;
  /** 展示标题：自定义标题优先，否则为默认标题。 */
  title: string;
  /** 从会话文件提取的默认标题（编辑框留空时回退到这里）。 */
  rawTitle: string;
  /** 自定义标题（保存在 Nexum 本地状态，不改原始文件）。 */
  customTitle: string | null;
  projectDir: string | null;
  projectName: string | null;
  createdAt: number;
  lastActiveAt: number;
  pinned: boolean;
  pinnedAt: number | null;
  /** 软删除时间（非空表示在回收站）。 */
  deletedAt: number | null;
  /** 继续对话的恢复命令（如 `claude --resume <sid>`）。 */
  resumeCommand: string | null;
  /** 原始会话文件路径（回收站条目为原路径）。 */
  sourcePath: string;
}

export interface AgentSessionsPayload {
  tools: AgentToolInfo[];
  sessions: AgentSessionItem[];
  total: number;
}

export interface AgentSessionTranscript extends TranscriptPage {
  tool: string;
  sessionId: string;
}

export interface AgentSessionsDeleteResult {
  ok: boolean;
  changed: number;
  failed: string[];
  /** 彻底删除前的备份目录（未触发备份时为 null）。 */
  backup: string | null;
}

export interface AgentWorkspaceResult {
  ok: boolean;
  tool: string;
  sid: string;
  previousWorkspace: string;
  workspace: string;
  /** 目标目录与当前工作目录一致时为 true（未改写任何文件）。 */
  unchanged: boolean;
  /** 实际执行的改写步骤（每条为一句可读说明）。 */
  steps: string[];
  /** 改写前备份目录（未触发备份时为 null）。 */
  backup: string | null;
}

export interface AgentTitleResult {
  ok: boolean;
  tool: string;
  sid: string;
  /** 写入后的标题（空串表示恢复默认标题）。 */
  title: string;
  /** true = 写回工具原始会话存储；false = 保存在 Nexum 本地覆盖层。 */
  native: boolean;
  /** 走本地覆盖层时的原因说明。 */
  reason?: string;
  /** 走本地覆盖层时保存的自定义标题。 */
  customTitle: string | null;
  /** 实际执行的改写步骤（每条为一句可读说明）。 */
  steps: string[];
  /** 改写前备份目录（未触发备份时为 null）。 */
  backup: string | null;
}

export interface AgentSessionsRestoreResult {
  ok: boolean;
  changed: number;
  failed: string[];
}

/** 账号档案里保存的一个配置文件（顺序即快照文件序号）。 */
export interface AgentAccountStoredFile {
  key: string;
  /** 捕获时的本机绝对路径。 */
  path: string;
  size: number;
  hash: string;
}

export interface AgentAccountItem {
  id: string;
  name: string;
  note: string;
  createdAt: number;
  updatedAt: number;
  /** 脱敏摘要（邮箱 / 登录名 · 域名 · Key 末四位）。 */
  summary: string;
  files: AgentAccountStoredFile[];
  /** 本机当前文件与该账号快照逐文件一致时为 true。 */
  isCurrent: boolean;
  /** 凭据有效期探测结果（按快照内保存的凭据与本机时间判断）。 */
  credential?: CredentialInfo | null;
}

/** 本机某工具的一个账号相关文件（含尚未生成的）。 */
export interface AgentAccountEntry {
  key: string;
  path: string;
  exists: boolean;
}

export interface AgentAccountsPayload {
  tool: string;
  accounts: AgentAccountItem[];
  /** 本机当前生效的账号档案 id；未收录时为 null。 */
  currentId: string | null;
  /** 本机是否已存在可捕获的账号文件。 */
  hasLiveConfig: boolean;
  /** 该平台是否内置联网校验端点（false 时界面不显示「联网检测」）。 */
  probeSupported?: boolean;
  entries: AgentAccountEntry[];
  notes: string[];
  stateFile: string;
  snapshotRoot: string;
  backupRoot: string;
}

export interface AgentAccountActionResult {
  ok: boolean;
  message: string;
  /** 切换前备份目录（没有本机文件可备份时为 null）。 */
  backup: string | null;
  payload: AgentAccountsPayload;
}

/** 模型配置目标：WorkBuddy 国内 / 国际版，或 VS Code CodeBuddy 插件。 */
export type ModelTarget = "workbuddy-cn" | "workbuddy-ai" | "vscode-codebuddy";

/** 自定义模型（models.json 条目，API Key 仅返回脱敏摘要；WorkBuddy 与 VS Code 插件共用格式）。 */
/** 全平台原生模型配置项（直接对应各平台自己的配置文件）。 */
export interface NativeModelItem {
  id: string;
  name: string;
  provider: string;
  url: string;
  hasApiKey: boolean;
  apiKeyMasked: string;
  protocol: string;
  raw: Record<string, unknown>;
}

export interface NativeModelsPayload {
  platform: string;
  file: string;
  exists: boolean;
  format: "json" | "jsonc" | "toml" | "yaml";
  singleEndpoint: boolean;
  note: string;
  count: number;
  models: NativeModelItem[];
}

export interface NativeModelDraft {
  id: string;
  name?: string;
  provider?: string;
  url?: string;
  apiKey?: string;
  clearApiKey?: boolean;
  protocol?: string;
}

export interface WorkbuddyModelItem {
  id: string;
  name: string;
  vendor: string;
  url: string;
  /** 按 WorkBuddy 规则解析后的实际请求地址（未开自定义协议时自动补 /chat/completions）。 */
  resolvedUrl: string;
  /** `""` 或 `"openai-responses"`。 */
  api: string;
  useCustomProtocol: boolean;
  hasApiKey: boolean;
  apiKeyMasked: string;
  supportsToolCall: boolean;
  supportsImages: boolean;
  supportsReasoning: boolean;
  onlyReasoning: boolean;
  maxInputTokens: number | null;
  maxOutputTokens: number | null;
  temperature: number | null;
  reasoning: {
    defaultEffort?: string;
    supportedEfforts?: string[];
    canDisableThinking?: boolean;
    [key: string]: unknown;
  } | null;
  local: boolean;
}

export interface WorkbuddyModelsPayload {
  variant: string;
  file: string;
  exists: boolean;
  count: number;
  customCount: number;
  localCount: number;
  shape: "array" | "wrapped";
  models: WorkbuddyModelItem[];
}

export interface WorkbuddyModelMutation {
  message: string;
  backup: string | null;
  payload: WorkbuddyModelsPayload;
}

export interface WorkbuddyModelBatchResult extends WorkbuddyModelMutation {
  added: number;
  skipped: number;
}

export interface UpstreamModelItem {
  id: string;
  ownedBy?: string;
}

export interface UpstreamModelList {
  modelsUrl: string;
  latencyMs: number;
  count: number;
  models: UpstreamModelItem[];
}

export interface ModelTestResult {
  ok: boolean;
  mode: "chat" | "responses-probe" | string;
  endpoint: string;
  model: string;
  status: number;
  latencyMs: number;
  reply: string;
  note: string;
}

/* ============ 跨平台迁移 ============ */

/** 跨平台迁移可用的平台（来源均可用；能否作为接收方见 `canTarget`）。 */
export interface CrossMigratePlatform {
  id: string;
  name: string;
  /** 是否支持作为迁移接收方（会话以文件 / JSONL / JSON 存储的平台）。 */
  canTarget: boolean;
  variants: { id: string; label: string }[];
}

export interface CrossMigrateTargetsPayload {
  sources: CrossMigratePlatform[];
}

/** 来源平台的一条可迁移会话。 */
export interface CrossMigrateSession {
  id: string;
  title: string;
  /** 会话工作目录；来源未记录时为 null。 */
  cwd: string | null;
  /** 来源分组名（WorkBuddy 空间名；其它平台为目录名）。 */
  spaceName: string | null;
  createdAt: number;
  updatedAt: number;
  pinned: boolean;
  /** 是否已经迁移到当前选中的目标平台（目标文件仍在）。 */
  migrated: boolean;
}

export interface CrossMigrateSessionsPayload {
  platform: string;
  /** WorkBuddy 来源实际读取的版本（cn / ai）；其它平台为 null。 */
  variant: string | null;
  sessions: CrossMigrateSession[];
}

export interface CrossMigrateFailure {
  title?: string;
  error: string;
}

export interface CrossMigrateCreated {
  sourceId: string;
  targetId: string;
  title: string;
}

/** 跨平台迁移执行结果。 */
export interface CrossMigrateRunResult {
  ok: boolean;
  source: string;
  target: string;
  targetName: string;
  migrated: number;
  skipped: number;
  failed: CrossMigrateFailure[];
  /** 被归入或新建的目标平台空间数（目标支持分组时按来源空间名归组；不支持分组的目标为 0）。 */
  groups: number;
  /** 已移入来源平台回收站的会话数（迁移成功的来源会话）。 */
  sourceTrashed: number;
  /** 来源移入回收站失败的条数。 */
  trashFailed: number;
  /** 来源整体移入回收站失败时的错误信息。 */
  trashError: string | null;
  /** 备份目录；关闭「操作前自动备份」时为 null。 */
  backup: string | null;
  created: CrossMigrateCreated[];
}

export interface CrossMigrateRunOptions {
  source: string;
  target: string;
  ids: string[];
  sourceVariant?: string | null;
  targetVariant?: string | null;
  /** 迁入目标时按来源空间名 / 工作目录归入或新建空间（支持分组的目标默认 true）。 */
  withGroups?: boolean;
}

export const api = {
  platformsList: () => invoke<PlatformsPayload>("platforms_list"),
  listAccounts: () => invoke<AccountsPayload>("list_accounts"),
  addAccount: (uid: string, name: string, variant: Variant, note: string) =>
    invoke<AccountsPayload>("add_account", { uid, name, variant, note }),
  captureCurrentAccount: (variant: Variant) =>
    invoke<AccountsPayload>("capture_current_account", { variant }),
  updateAccount: (
    uid: string,
    patch: { name?: string; note?: string; variant?: Variant }
  ) =>
    invoke<AccountsPayload>("update_account", {
      uid,
      name: patch.name,
      note: patch.note,
      variant: patch.variant,
    }),
  removeAccount: (uid: string) => invoke<AccountsPayload>("remove_account", { uid }),
  importAccounts: (path: string) =>
    invoke<{ payload: AccountsPayload; imported: number; skipped: number }>(
      "import_accounts",
      { path }
    ),
  exportAccounts: (path: string) => invoke<number>("export_accounts", { path }),
  detectCurrent: () => invoke<{ cn: string | null; ai: string | null }>("detect_current"),
  systemStatus: () => invoke<SystemStatus>("system_status"),
  switchAccount: (targetUid: string, variant: Variant, merge = true) =>
    invoke<SwitchReport>("switch_account", { targetUid, variant, merge }),
  /** 切换 / 迁移前预览合并范围：目标 + 本机所有其它账号。 */
  mergePreview: (variant: Variant, targetUid: string) =>
    invoke<MergeScope>("merge_preview", { variant, targetUid }),

  // OAuth 扫码添加
  oauthStart: (variant: Variant) => invoke<OAuthStart>("oauth_start", { variant }),
  oauthPoll: (loginId: string) => invoke<OAuthPoll>("oauth_poll", { loginId }),

  // 全平台通用 OAuth 2.0 授权码 + PKCE
  getOAuth2Configs: () => invoke<OAuth2ConfigsPayload>("oauth2_configs"),
  updateOAuth2Config: (platform: string, patch: Partial<OAuth2Config>) =>
    invoke<OAuth2PlatformConfig>("oauth2_update_config", { platform, patch }),
  resetOAuth2Config: (platform: string) =>
    invoke<OAuth2PlatformConfig>("oauth2_reset_config", { platform }),
  oauth2Start: (platform: string) => invoke<OAuth2Start>("oauth2_start", { platform }),
  oauth2Poll: (loginId: string) => invoke<OAuth2Poll>("oauth2_poll", { loginId }),
  oauth2Cancel: (loginId: string) => invoke<{ ok: boolean }>("oauth2_cancel", { loginId }),
  oauth2Refresh: (platform: string, uid: string) =>
    invoke<{ ok: boolean; platform: string; uid: string; credentialFile: string | null }>(
      "oauth2_refresh",
      { platform, uid }
    ),

  // 全平台原生模型配置管理
  nativePlatformModelsList: (platform: string) =>
    invoke<NativeModelsPayload>("native_platform_models_list", { platform }),
  nativePlatformModelsSave: (
    platform: string,
    model: NativeModelDraft,
    previousId?: string | null
  ) =>
    invoke<{ message: string; backup: string | null; payload: NativeModelsPayload }>(
      "native_platform_models_save",
      { platform, model, previousId: previousId ?? null }
    ),
  nativePlatformModelsBatchDelete: (platform: string, ids: string[]) =>
    invoke<{ message: string; backup: string | null; payload: NativeModelsPayload }>(
      "native_platform_models_batch_delete",
      { platform, ids }
    ),
  nativePlatformModelsTest: (platform: string, modelId: string, url: string, api: string) =>
    invoke<ModelTestResult>("native_platform_models_test", {
      platform,
      modelId,
      url,
      api,
    }),

  // 自定义模型（WorkBuddy / VS Code CodeBuddy 插件，models.json / 上游中转站接入）
  platformModelsList: (target: ModelTarget) =>
    invoke<WorkbuddyModelsPayload>("platform_models_list", { target }),
  platformModelsSave: (
    target: ModelTarget,
    model: Record<string, unknown>,
    previousId?: string | null
  ) =>
    invoke<WorkbuddyModelMutation>("platform_models_save", {
      target,
      model,
      previousId: previousId ?? null,
    }),
  platformModelsDelete: (target: ModelTarget, id: string) =>
    invoke<WorkbuddyModelMutation>("platform_models_delete", { target, id }),
  platformModelsBatchDelete: (target: ModelTarget, ids: string[]) =>
    invoke<WorkbuddyModelMutation>("platform_models_batch_delete", { target, ids }),
  platformModelsBatchAdd: (
    target: ModelTarget,
    entries: { id: string; name?: string }[],
    template: Record<string, unknown>,
    apiKeyFrom?: string | null
  ) =>
    invoke<WorkbuddyModelBatchResult>("platform_models_batch_add", {
      target,
      entries,
      template,
      apiKeyFrom: apiKeyFrom ?? null,
    }),
  platformModelsFetchUpstream: (
    target: ModelTarget,
    url: string,
    apiKey?: string | null,
    apiKeyFrom?: string | null
  ) =>
    invoke<UpstreamModelList>("platform_models_fetch_upstream", {
      target,
      url,
      apiKey: apiKey ?? null,
      apiKeyFrom: apiKeyFrom ?? null,
    }),
  platformModelsTest: (
    target: ModelTarget,
    url: string,
    modelId: string,
    useCustomProtocol: boolean,
    api: string,
    apiKey?: string | null,
    apiKeyFrom?: string | null
  ) =>
    invoke<ModelTestResult>("platform_models_test", {
      target,
      url,
      modelId,
      useCustomProtocol,
      api,
      apiKey: apiKey ?? null,
      apiKeyFrom: apiKeyFrom ?? null,
    }),

  // 设置 / 更新 / 打开外部资源
  getSettings: () => invoke<SettingsPayload>("get_settings"),
  updateSettings: (
    patch: Partial<
      Pick<
        SettingsPayload,
        "theme" | "checkUpdatesOnStart" | "backupBeforeWrite" | "onlyShowDetectedApps" | "proxy"
      >
    >
  ) => invoke<SettingsPayload>("update_settings", { patch }),
  checkUpdate: () => invoke<UpdateInfo>("check_update"),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  openAppDir: (target?: "root" | "backups") =>
    invoke<void>("open_app_dir", { target: target ?? "root" }),
  openBackupPath: (path: string) => invoke<void>("open_backup_path", { path }),

  // 账号数据概况 / 目录探测
  accountDataStats: (variant: Variant, uid: string) =>
    invoke<AccountDataStats>("account_data_stats", { variant, uid }),
  spaceFolderProbe: (path: string) => invoke<FolderProbe>("space_folder_probe", { path }),
  spaceFolderDeleteEmpty: (path: string) =>
    invoke<{ ok: boolean; path: string }>("space_folder_delete_empty", { path }),
  /** 移除空间的单个目录（只删点中的这一条关联；deleteDir 时同时删除空目录）。 */
  spaceFolderRemove: (variant: Variant, spaceId: string, path: string, deleteDir: boolean) =>
    invoke<SpaceFolderRemoveReport>("space_folder_remove", { variant, spaceId, path, deleteDir }),

  // 会话管理
  sessionsList: (variant: Variant, uid: string, opts: SessionListOptions = {}) =>
    invoke<SessionListPayload>("sessions_list", {
      variant,
      uid,
      query: opts.query ?? null,
      space: opts.space ?? null,
      group: opts.group ?? null,
      source: opts.source ?? null,
      includeDeleted: opts.includeDeleted ?? false,
      limit: opts.limit ?? null,
    }),
  /** 只读查看会话正文（解析本地 projects/*.jsonl，不改任何内容）；默认最新一页，`before` 向前翻页。 */
  sessionTranscript: (
    variant: Variant,
    sessionId: string,
    before?: number | null,
    limit?: number | null
  ) =>
    invoke<SessionTranscript>("session_transcript", {
      variant,
      id: sessionId,
      before: before ?? null,
      limit: limit ?? null,
    }),
  sessionUpdate: (variant: Variant, sessionId: string, patch: SessionPatch) =>
    invoke<{ ok: boolean; id: string }>("session_update", { variant, sessionId, patch }),
  sessionsDelete: (variant: Variant, ids: string[], hard = false) =>
    invoke<{ ok: boolean; changed: number; hard: boolean; backup?: string }>("sessions_delete", {
      variant,
      ids,
      hard,
    }),
  sessionsRestore: (variant: Variant, ids: string[]) =>
    invoke<{ ok: boolean; changed: number }>("sessions_restore", { variant, ids }),
  sessionsAssignSpace: (variant: Variant, ids: string[], spaceId: string | null) =>
    invoke<{ ok: boolean; changed: number }>("sessions_assign_space", { variant, ids, spaceId }),
  sessionsAssignGroup: (variant: Variant, ids: string[], groupId: string | null) =>
    invoke<{ ok: boolean; changed: number }>("sessions_assign_group", { variant, ids, groupId }),
  /** 去重预检：按正文指纹扫描重复会话（不写库）。 */
  sessionsDedupPreview: (variant: Variant, uid: string) =>
    invoke<DedupPreview>("sessions_dedup_preview", { variant, uid }),
  /** 去重执行：只保留每组最新活跃一份，其余移入回收站；执行前自动备份。 */
  sessionsDedupRun: (variant: Variant, uid: string) =>
    invoke<DedupRunReport>("sessions_dedup_run", { variant, uid }),

  // 空间管理
  spacesList: (variant: Variant, uid: string) =>
    invoke<SpaceListPayload>("spaces_list", { variant, uid }),
  spaceCreate: (variant: Variant, uid: string, name: string, folders: string[]) =>
    invoke<{ ok: boolean; spaceId: string }>("space_create", { variant, uid, name, folders }),
  spaceUpdate: (
    variant: Variant,
    spaceId: string,
    patch: { name?: string; folders?: string[]; pinned?: boolean }
  ) => invoke<{ ok: boolean; spaceId: string; name: string; cascade?: SpaceFolderCascade }>("space_update", { variant, spaceId, ...patch }),
  spaceDelete: (variant: Variant, spaceId: string) =>
    invoke<{ ok: boolean; clearedSessions: number; cascade?: ToolSpaceCascade }>("space_delete", { variant, spaceId }),
  spaceRestore: (variant: Variant, spaceId: string) =>
    invoke<{ ok: boolean; restoredSessions?: number; cascade?: ToolSpaceCascade }>("space_restore", { variant, spaceId }),
  spacePurge: (variant: Variant, spaceId: string) =>
    invoke<{ ok: boolean; backup: string; deletedSessions?: number; cascade?: ToolSpaceCascade }>(
      "space_purge",
      { variant, spaceId }
    ),
  spacesMergeDuplicates: (variant: Variant, uid: string) =>
    invoke<MergeReport>("spaces_merge_duplicates", { variant, uid }),

  // 任务管理（任务分组）
  taskGroupsList: (variant: Variant, uid: string) =>
    invoke<TaskGroupListPayload>("task_groups_list", { variant, uid }),
  taskGroupCreate: (variant: Variant, uid: string, title: string, sessionIds: string[]) =>
    invoke<{ ok: boolean; groupId: string; title: string; updated: number }>("task_group_create", {
      variant,
      uid,
      title,
      sessionIds,
    }),
  taskGroupUpdate: (
    variant: Variant,
    groupId: string,
    patch: { title?: string; addIds?: string[]; removeIds?: string[] }
  ) =>
    invoke<{ ok: boolean; groupId: string; renamed: number; added: number; removed: number }>(
      "task_group_update",
      { variant, groupId, ...patch }
    ),
  taskGroupDelete: (variant: Variant, groupId: string) =>
    invoke<{ ok: boolean; updated: number }>("task_group_delete", { variant, groupId }),

  // 其它工具平台
  codebuddyIdeStatus: () => invoke<CodebuddyIdeStatus>("codebuddy_ide_status"),
  codebuddyIdeDetect: () => invoke<CodebuddyIdeDetect>("codebuddy_ide_detect"),
  codebuddyIdeSwitch: (uid: string, restart = false) =>
    invoke<ToolSwitchResult>("codebuddy_ide_switch", { uid, restart }),
  codebuddyCliStatus: () => invoke<CodebuddyCliStatus>("codebuddy_cli_status"),
  codebuddyCliDetect: () => invoke<ToolDetectResult>("codebuddy_cli_detect"),
  codebuddyCliSwitch: (uid: string) => invoke<ToolSwitchResult>("codebuddy_cli_switch", { uid }),
  vscodeExtStatus: () => invoke<VscodeExtStatus>("vscode_ext_status"),
  vscodeExtDetect: () => invoke<ToolDetectResult>("vscode_ext_detect"),
  vscodeExtSwitch: (uid: string, restart = false) =>
    invoke<ToolSwitchResult>("vscode_ext_switch", { uid, restart }),

  // 其它工具平台会话
  toolSessionsList: (source: string, query?: string, limit?: number, offset?: number, dirs?: string[]) => {
    const args: Record<string, unknown> = { source };
    if (query && query.trim()) args.query = query.trim();
    if (limit !== undefined) args.limit = limit;
    if (offset !== undefined) args.offset = offset;
    if (dirs && dirs.length > 0) args.dirs = dirs;
    return invoke<ToolSessionsPayload>("tool_sessions_list", args);
  },
  toolSessionTranscript: (
    source: string,
    id: string,
    before?: number | null,
    limit?: number | null
  ) =>
    invoke<ToolSessionTranscript>("tool_session_transcript", {
      source,
      id,
      before: before ?? null,
      limit: limit ?? null,
    }),
  /** 修改扩展会话：重命名（title 留空恢复默认标题）与置顶（pin）。 */
  toolSessionUpdate: (source: string, id: string, patch: { title?: string; pin?: boolean }) =>
    invoke<ToolSessionUpdateResult>("tool_session_update", { source, id, patch }),
  /** 删除扩展会话：默认移入回收站（软删），`hard` 为彻底删除（先备份再清理目录记录、正文与索引）。 */
  toolSessionsDelete: (source: string, ids: string[], hard = false) =>
    invoke<ToolSessionsDeleteResult>("tool_sessions_delete", { source, ids, hard }),
  /** 从回收站恢复扩展会话。 */
  toolSessionsRestore: (source: string, ids: string[]) =>
    invoke<{ ok: boolean; changed: number }>("tool_sessions_restore", { source, ids }),
  /** 把旧版扩展历史会话批量迁移到插件 5.1（catalog）存储：写 jsonl 正文 + 补 codebuddy.db 目录记录；
   *  迁移成功后备份并彻底删除旧 history 副本。幂等，可重复调用。 */
  toolSessionsMigrateToV51: (source: string) =>
    invoke<ToolV51MigrateResult>("tool_sessions_migrate_to_v51", { source }),
  /** 去重预览（只读扫描正文指纹）；传入 uid 时只扫描该账号。 */
  toolSessionsDedupPreview: (source: string, uid?: string) =>
    invoke<SessionDedupPreview>("tool_sessions_dedup_preview", { source, uid: uid ?? null }),
  /** 去重执行：每组保留最新活跃一份，其余移入回收站（各平台软删前各自备份）。 */
  toolSessionsDedupRun: (source: string, uid?: string) =>
    invoke<SessionDedupRunReport>("tool_sessions_dedup_run", { source, uid: uid ?? null }),
  /** 迁移会话的工作目录（真写平台原始数据：搬正文目录 / 改索引 / 改写数据库工作区列）。 */
  toolSessionMigrateWorkspace: (source: string, id: string, workspace: string) =>
    invoke<WorkspaceMigrateResult>("tool_session_migrate_workspace", { source, id, workspace }),
  /** 迁移前探测目标工作目录是否合法。 */
  toolSessionProbeWorkspace: (path: string) =>
    invoke<WorkspaceProbeResult>("tool_session_probe_workspace", { path }),

  // 通用 AI 工具会话管理（Claude Code / Codex / Gemini CLI / Copilot CLI / Qoder CLI）
  /** 列出某个工具的会话（正常 + 回收站）；不传 `tool` 时列出全部工具。 */
  agentSessionsList: (tool?: string, dirs?: string[]) =>
    invoke<AgentSessionsPayload>(
      "agent_sessions_list",
      dirs && dirs.length > 0 ? { tool: tool ?? null, dirs } : { tool: tool ?? null }
    ),
  agentSessionTranscript: (
    tool: string,
    sid: string,
    before?: number | null,
    limit?: number | null
  ) =>
    invoke<AgentSessionTranscript>("agent_session_transcript", {
      tool,
      sid,
      before: before ?? null,
      limit: limit ?? null,
    }),
  /** 修改会话：重命名（title 留空恢复默认标题）与置顶（pin）。 */
  agentSessionUpdate: (tool: string, sid: string, patch: { title?: string; pin?: boolean }) =>
    invoke<{
      ok: boolean;
      id: string;
      customTitle: string | null;
      pinned: boolean;
      pinnedAt: number | null;
    }>("agent_session_update", { tool, sid, patch }),
  /** 修改会话标题：有原生标题字段的工具写回其原始存储（先备份），其余落本地覆盖层；`title` 留空恢复默认标题。 */
  agentSessionSetTitle: (tool: string, sid: string, title: string) =>
    invoke<AgentTitleResult>("agent_session_set_title", { tool, sid, title }),
  /** 修改会话的工作目录（= 所属空间）：真正改写工具原始会话存储里的工作目录字段。 */
  agentSessionSetWorkspace: (tool: string, sid: string, workspace: string) =>
    invoke<AgentWorkspaceResult>("agent_session_set_workspace", { tool, sid, workspace }),
  /** 删除会话：默认移入回收站，`hard` 为彻底删除（先备份再删除）。 */
  agentSessionsDelete: (ids: string[], hard = false) =>
    invoke<AgentSessionsDeleteResult>("agent_sessions_delete", { ids, hard }),
  /** 从回收站恢复会话。 */
  agentSessionsRestore: (ids: string[]) =>
    invoke<AgentSessionsRestoreResult>("agent_sessions_restore", { ids }),
  /** 去重预览（只读扫描正文指纹）。 */
  agentSessionsDedupPreview: (tool?: string) =>
    invoke<SessionDedupPreview>("agent_sessions_dedup_preview", { tool: tool ?? null }),
  /** 去重执行：每组保留最新活跃一份，其余移入回收站（各平台软删前各自备份）。 */
  agentSessionsDedupRun: (tool?: string) =>
    invoke<SessionDedupRunReport>("agent_sessions_dedup_run", { tool: tool ?? null }),

  // 通用 AI 工具账号管理（16 个会话来源）
  /** 列出某工具保存的账号档案、当前生效账号与账号相关文件清单。 */
  agentAccountsList: (tool: string) =>
    invoke<AgentAccountsPayload>("agent_accounts_list", { tool }),
  /** 把本机当前登录 / 配置捕获为账号档案（名称留空自动命名）。 */
  agentAccountCapture: (tool: string, name: string, note: string) =>
    invoke<AgentAccountActionResult>("agent_account_capture", { tool, name, note }),
  /** 切换到指定账号档案：先备份本机当前文件，再整体写回目标档案。 */
  agentAccountSwitch: (tool: string, id: string) =>
    invoke<AgentAccountActionResult>("agent_account_switch", { tool, id }),
  /** 修改账号名称 / 备注。 */
  agentAccountUpdate: (tool: string, id: string, patch: { name?: string; note?: string }) =>
    invoke<AgentAccountActionResult>("agent_account_update", {
      tool,
      id,
      name: patch.name ?? null,
      note: patch.note ?? null,
    }),
  /** 用本机当前登录 / 配置更新指定账号档案的快照。 */
  agentAccountRecapture: (tool: string, id: string) =>
    invoke<AgentAccountActionResult>("agent_account_recapture", { tool, id }),
  /** 删除账号档案（只删 Nexum 保存的快照，不改动本机当前配置）。 */
  agentAccountRemove: (tool: string, id: string) =>
    invoke<AgentAccountActionResult>("agent_account_remove", { tool, id }),
  /** 联网校验某账号档案保存的凭据是否仍有效（只读，仅访问平台官方接口）。 */
  agentAccountProbe: (tool: string, id: string) =>
    invoke<ProbeResult>("agent_account_probe", { tool, id }),
  /** 联网校验 WorkBuddy 账号库中某账号的登录凭据是否仍有效。 */
  accountProbe: (uid: string) => invoke<ProbeResult>("account_probe", { uid }),

  // 工具 / AI Agent 平台空间管理（工作空间 = 一组工作目录）
  /** 列出某平台的空间（含实时聚合的未归入目录虚拟分组与回收站）。 */
  toolSpacesList: (platform: string) =>
    invoke<ToolSpaceListPayload>("tool_spaces_list", { platform }),
  /** 新建空间（可含 0..n 个工作目录）。 */
  toolSpaceCreate: (platform: string, name: string, folders: string[]) =>
    invoke<ToolSpaceListPayload>("tool_space_create", { platform, name, folders }),
  /** 修改空间（重命名 / 调整目录 / 置顶）。 */
  toolSpaceUpdate: (
    platform: string,
    spaceId: string,
    patch: { name?: string; folders?: string[]; pinned?: boolean }
  ) =>
    invoke<ToolSpaceListPayload>("tool_space_update", {
      platform,
      spaceId,
      name: patch.name ?? null,
      folders: patch.folders ?? null,
      pinned: patch.pinned ?? null,
    }),
  /** 软删除空间（连带把空间目录下的活跃会话移入回收站；restore=true 恢复空间及这批会话）。 */
  toolSpaceDelete: (platform: string, spaceId: string, restore = false) =>
    invoke<ToolSpaceListPayload>("tool_space_delete", { platform, spaceId, restore }),
  /** 彻底删除空间（先备份空间状态文件，再彻底删除空间下全部归属会话，全部成功后移除空间定义）。 */
  toolSpacePurge: (platform: string, spaceId: string) =>
    invoke<ToolSpaceListPayload>("tool_space_purge", { platform, spaceId }),
  /** 合并同名且目录重叠的空间。 */
  toolSpacesMergeDuplicates: (platform: string) =>
    invoke<ToolSpaceMergeReport>("tool_spaces_merge_duplicates", { platform }),
  /** 探测目录是否存在 / 是否为空。 */
  toolSpaceProbe: (path: string) => invoke<ToolSpaceProbe>("tool_space_probe", { path }),

  // 跨平台迁移
  /** 跨平台迁移可用平台清单与能否作为接收方。 */
  crossMigrateTargets: () =>
    invoke<CrossMigrateTargetsPayload>("cross_migrate_targets"),
  /** 列出某来源平台的会话；传入 target 时「已迁移」按该目标平台统计。 */
  crossMigrateSessions: (source: string, variant?: string | null, target?: string | null) =>
    invoke<CrossMigrateSessionsPayload>("cross_migrate_sessions", {
      source,
      variant: variant ?? null,
      target: target ?? null,
    }),
  /** 执行跨平台迁移（写入目标平台原始存储后，成功的来源会话移入来源平台回收站）。 */
  crossMigrateRun: (opts: CrossMigrateRunOptions) =>
    invoke<CrossMigrateRunResult>("cross_migrate_run", {
      source: opts.source,
      target: opts.target,
      ids: opts.ids,
      sourceVariant: opts.sourceVariant ?? null,
      targetVariant: opts.targetVariant ?? null,
      withGroups: opts.withGroups ?? true,
    }),
};
