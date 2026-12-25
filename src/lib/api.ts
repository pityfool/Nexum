import { invoke } from "@tauri-apps/api/core";

export type Variant = "cn" | "ai";
export type Theme = "system" | "light" | "dark";

export interface AccountItem {
  uid: string;
  name: string;
  variant: Variant;
  note: string;
  email: string;
  phone: string;
  source: string;
  isCurrent: boolean;
  shortUid: string;
  hasToken: boolean;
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

export interface MigrationPreview {
  sourceUid: string;
  sourceName: string;
  sourceShort: string;
  targetUid: string;
  targetName: string;
  targetShort: string;
  variant: Variant;
  sameAccount: boolean;
  sessions: {
    total: number;
    active: number;
    localActive: number;
    cloud: number;
    targetLocalActive: number;
  };
  spaces: number;
  spaceMerge?: { mergedSpaces: number; mergedGroups: number };
  modelSwitchEvents: number;
  linkMembers: number;
  edgeMappingRows: number;
  dedup: {
    groups: number;
    hideCount: number;
    keepCount: number;
    unionActive: number;
    estimatedVisible: number;
    /** 其中按正文指纹识别出的重复数与缺失正文的会话数。 */
    contentGroups?: number;
    contentHideCount?: number;
    missingContent?: number;
  };
  /** 合并范围：目标账号 + 本机所有其它账号（都将被并入目标）。 */
  scope?: MergeScope;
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
}

export interface SessionListPayload {
  variant: Variant;
  uid: string;
  sessions: SessionItem[];
  total: number;
  truncated: boolean;
  counts: { all: number; active: number; deleted: number };
  spaces: { id: string; name: string }[];
  taskGroups: { groupId: string; title: string | null; count: number }[];
}

export interface SessionListOptions {
  query?: string;
  space?: string;
  group?: string;
  includeDeleted?: boolean;
  limit?: number;
}

export interface SessionPatch {
  title?: string;
  pin?: boolean;
  spaceId?: string | null;
  groupId?: string | null;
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

export interface SpaceFolderRemoveReport {
  ok: boolean;
  spaceId: string;
  removed: string;
  dirDeleted: boolean;
  remaining: string[];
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
  previewMigration: (targetUid: string, variant: Variant) =>
    invoke<MigrationPreview>("preview_migration", { targetUid, variant }),
  runMigration: (targetUid: string, variant: Variant, confirmUid: string) =>
    invoke<MigrationReport>("run_migration", { targetUid, variant, confirmUid }),
  switchAccount: (targetUid: string, variant: Variant, merge = true) =>
    invoke<SwitchReport>("switch_account", { targetUid, variant, merge }),
  /** 切换 / 迁移前预览合并范围：目标 + 本机所有其它账号。 */
  mergePreview: (variant: Variant, targetUid: string) =>
    invoke<MergeScope>("merge_preview", { variant, targetUid }),
  migrateAndSwitch: (targetUid: string, variant: Variant, confirmUid: string) =>
    invoke<SwitchReport>("migrate_and_switch", { targetUid, variant, confirmUid }),

  // OAuth 扫码添加
  oauthStart: (variant: Variant) => invoke<OAuthStart>("oauth_start", { variant }),
  oauthPoll: (loginId: string) => invoke<OAuthPoll>("oauth_poll", { loginId }),

  // 设置 / 更新 / 打开外部资源
  getSettings: () => invoke<SettingsPayload>("get_settings"),
  updateSettings: (patch: Partial<Pick<SettingsPayload, "theme" | "checkUpdatesOnStart" | "proxy">>) =>
    invoke<SettingsPayload>("update_settings", { patch }),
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
      includeDeleted: opts.includeDeleted ?? false,
      limit: opts.limit ?? null,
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
    patch: { name?: string; folders?: string[] }
  ) => invoke<{ ok: boolean; spaceId: string; name: string }>("space_update", { variant, spaceId, ...patch }),
  spaceDelete: (variant: Variant, spaceId: string) =>
    invoke<{ ok: boolean; clearedSessions: number }>("space_delete", { variant, spaceId }),
  spaceRestore: (variant: Variant, spaceId: string) =>
    invoke<{ ok: boolean }>("space_restore", { variant, spaceId }),
  spacePurge: (variant: Variant, spaceId: string) =>
    invoke<{ ok: boolean; backup: string }>("space_purge", { variant, spaceId }),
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
};
