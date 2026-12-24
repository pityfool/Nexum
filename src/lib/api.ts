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
  modelSwitchEvents: number;
  linkMembers: number;
  edgeMappingRows: number;
  dedup: {
    groups: number;
    hideCount: number;
    keepCount: number;
    unionActive: number;
    estimatedVisible: number;
  };
}

export interface MigrationReport {
  ok: boolean;
  sourceUid: string;
  sourceShort: string;
  targetUid: string;
  variant: Variant;
  sessionsMoved: number;
  cloudSkipped: number;
  spacesMoved: number;
  modelSwitchEventsMoved: number;
  edgeMappingMoved: number;
  linkMembersRemoved: number;
  dedupHidden: number;
  dedupLinkMembersRemoved: number;
  backup: string;
  edgeBackup?: string | null;
  appWasRunning: boolean;
  note: string;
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
  switchAccount: (targetUid: string, variant: Variant) =>
    invoke<SwitchReport>("switch_account", { targetUid, variant }),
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
};
