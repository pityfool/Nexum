import { invoke } from "@tauri-apps/api/core";

export type Variant = "cn" | "ai";

export interface AccountItem {
  uid: string;
  name: string;
  variant: Variant;
  note: string;
  isCurrent: boolean;
  shortUid: string;
  hasToken: boolean;
}

export interface AccountsPayload {
  accounts: AccountItem[];
  currentUidCn: string | null;
  currentUidAi: string | null;
  accountsFile: string;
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
};
