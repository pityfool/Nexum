/**
 * 平台原始条目 → 统一行模型的纯函数映射（不依赖 Tauri 运行时，便于单元测试）。
 */
import type {
  AccountItem,
  AgentAccountItem,
  AgentSessionItem,
  ProbeResult,
  SessionItem,
  SpaceItem,
  ToolSessionItem,
  ToolSpaceCascade,
  ToolSpaceItem,
} from "@/lib/api";
import { credentialBadge, tokenControlOf } from "@/lib/credential";
import { formatSessionTime, formatTime } from "@/lib/format";
import { folderKey } from "@/lib/platformManifest";
import type { AccountRow, BadgeSpec, SessionRow, SpaceRow } from "./types";

/** 按工作目录匹配所属空间（忽略大小写与路径分隔符差异；空目录不匹配）。 */
export function matchSpaceByWorkspace<T extends { folders: string[] }>(
  spaces: T[],
  workspace: string | null | undefined
): T | null {
  const target = folderKey(workspace ?? "");
  if (!target) return null;
  for (const sp of spaces) {
    if (sp.folders.some((f) => folderKey(f) === target)) return sp;
  }
  return null;
}

/** 不区分大小写的关键字匹配（空关键字恒为 true）。 */
export function matchesQuery(values: (string | null | undefined)[], query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return values.some((v) => (v ?? "").toLowerCase().includes(q));
}

/** 工具会话按登录账号去重（顺序保持首次出现）。 */
export function toolSessionAccounts(sessions: ToolSessionItem[]): { uid: string; label: string }[] {
  const map = new Map<string, string>();
  for (const s of sessions) {
    if (!map.has(s.uid)) map.set(s.uid, s.accountLabel);
  }
  return [...map.entries()].map(([uid, label]) => ({ uid, label }));
}

/** 工具平台会话行。 */
export function toolSessionRow(s: ToolSessionItem, anyEditable: boolean): SessionRow<ToolSessionItem> {
  const badges: BadgeSpec[] = [];
  if (s.model) badges.push({ label: s.model, tone: "neutral" });
  if (s.deletedAt !== null) badges.push({ label: "回收站", tone: "danger" });
  if (!s.dbBacked && anyEditable) badges.push({ label: "旧版索引", tone: "neutral" });

  const meta = [
    s.uid ? s.accountLabel : null,
    s.cwdLabel ? `工作区 · ${s.cwdLabel}` : "未识别工作区",
    s.messageCount > 0 ? `${s.messageCount} 条消息` : "暂无消息",
    formatSessionTime(s.lastMessageAt || s.createdAt),
  ].filter((x): x is string => !!x);

  return {
    id: s.id,
    raw: s,
    title: s.title,
    pinned: s.pinned,
    deleted: s.deletedAt !== null,
    editable: s.canEdit,
    badges,
    meta,
  };
}

/** AI 工具应用会话行。 */
export function agentSessionRow(s: AgentSessionItem): SessionRow<AgentSessionItem> {
  const badges: BadgeSpec[] = [];
  if (s.deletedAt !== null) badges.push({ label: "回收站", tone: "danger" });
  badges.push({ label: s.toolName, tone: "neutral" });

  const meta = [
    s.projectName ? `项目 · ${s.projectName}` : "未识别项目目录",
    formatSessionTime(s.lastActiveAt || s.createdAt),
    s.deletedAt !== null ? `${formatSessionTime(s.deletedAt)} 移入回收站` : null,
  ].filter((x): x is string => !!x);

  return {
    id: s.id,
    raw: s,
    title: s.title,
    pinned: s.pinned,
    deleted: s.deletedAt !== null,
    editable: true,
    badges,
    meta,
  };
}

/** WorkBuddy 会话行。 */
export function workbuddySessionRow(s: SessionItem): SessionRow<SessionItem> {
  const badges: BadgeSpec[] = [];
  if (s.cloud) badges.push({ label: "云端", tone: "neutral" });
  if (!s.cloud && !s.hasBody) badges.push({ label: "无正文", tone: "neutral" });
  if (s.isPlayground) badges.push({ label: "操练场", tone: "neutral" });
  if (s.deleted) badges.push({ label: "回收站", tone: "danger" });
  if (s.spaceMissing) badges.push({ label: "空间已删除", tone: "warn" });

  const meta = [
    s.spaceName ? `空间 · ${s.spaceName}` : "未归入空间",
    s.groupTitle ? `任务 · ${s.groupTitle}` : null,
    s.cwdLabel ? `目录 · ${s.cwdLabel}` : null,
    formatSessionTime(s.lastActivityAt ?? s.updatedAt),
  ].filter((x): x is string => !!x);

  return {
    id: s.id,
    raw: s,
    title: s.title,
    pinned: s.pinned,
    deleted: s.deleted,
    editable: true,
    badges,
    meta,
  };
}

/** 工具平台空间行（自动聚合分组不可编辑）。 */
export function toolSpaceRow(s: ToolSpaceItem): SpaceRow<ToolSpaceItem> {
  const badges: BadgeSpec[] = [];
  if (s.pinned) badges.push({ label: "置顶", tone: "accent", icon: "pin" });
  if (s.deleted) badges.push({ label: "回收站", tone: "danger" });

  const meta = [
    `${s.folderCount} 个目录 · ${s.sessionCount} 条会话`,
    s.folders[0] ?? null,
    s.updatedAt > 0 ? formatTime(s.updatedAt) : null,
  ].filter((x): x is string => !!x);

  return {
    id: s.id,
    raw: s,
    name: s.name,
    pinned: s.pinned,
    deleted: s.deleted,
    // 未归属任何空间的会话目录会在后端自动登记为真实空间，所有空间行都可编辑 / 删除。
    editable: true,
    badges,
    folders: null,
    meta,
  };
}

/** WorkBuddy 空间行（重复空间高亮并提示合并去向）。 */
export function workbuddySpaceRow(s: SpaceItem, canonicalName: string | null): SpaceRow<SpaceItem> {
  const badges: BadgeSpec[] = [{ label: `${s.sessionCount} 条会话`, tone: "neutral" }];
  if (s.duplicateOf) badges.push({ label: "重复", tone: "warn" });
  if (s.deleted) badges.push({ label: "回收站", tone: "danger" });
  if (s.pinned) badges.push({ label: "置顶", tone: "accent", icon: "pin" });

  return {
    id: s.id,
    raw: s,
    name: s.name,
    pinned: s.pinned,
    deleted: s.deleted,
    editable: true,
    badges,
    folders: s.folders,
    meta: [],
    note: s.duplicateOf
      ? `合并时会并入同名空间「${canonicalName ?? "同名分组"}」，会话自动归到该分组`
      : null,
    highlight: s.duplicateOf ? "warn" : null,
  };
}

/** 空间级级联操作（删除 / 恢复）的结果提示：成功文案 + 未处理干净的会话明细。 */
export function cascadeHint(base: string, cascade: ToolSpaceCascade | undefined): string {
  if (!cascade || cascade.failed.length === 0) return base;
  const sample = cascade.failed.slice(0, 3).join("；");
  const more = cascade.failed.length > 3 ? ` 等 ${cascade.failed.length} 条` : "";
  return `${base}；仍有会话未能处理，可稍后重试：${sample}${more}`;
}

/** WorkBuddy 账号行（版本徽章 / 当前登录 / 仅迁移标记 + 邮箱或来源副标题）。 */
export function workbuddyAccountRow(a: AccountItem, probe?: ProbeResult | null): AccountRow<AccountItem> {
  const sourceLabel = a.source === "oauth" ? "OAuth 登录添加" : a.hasToken ? "已保存登录凭据" : "仅作迁移目标";
  const rawSubtitle = a.email || a.phone || "";
  // 手机号脱敏后常与展示名相同，避免重复显示同一串字符
  const subtitle = rawSubtitle && rawSubtitle !== a.name ? rawSubtitle : sourceLabel;

  const badges: BadgeSpec[] = [
    { label: a.variant === "cn" ? "国内版" : "国际版", tone: a.variant === "cn" ? "neutral" : "accent" },
  ];
  if (a.isCurrent) badges.push({ label: "当前登录", tone: "ok", dot: true });
  if (!a.hasToken) badges.push({ label: "仅迁移", tone: "warn" });
  const credential = credentialBadge(a.credential);
  if (credential) badges.push(credential);

  return {
    id: a.uid,
    raw: a,
    name: a.name,
    avatarUrl: a.avatarUrl,
    isCurrent: a.isCurrent,
    badges,
    subtitle,
    meta: a.note ? [a.note] : [],
    canSwitch: a.hasToken,
    tokenControl: tokenControlOf(a.credential, probe, {
      canRefresh: !!a.plainToken,
      disabledReason: "该账号只保存了加密凭据，无法联网刷新 Token",
    }),
  };
}

/** 工具平台账号行（版本 / 当前 / 加密凭据徽章；明文 token 才可切换）。 */
export function toolAccountRow(
  acc: AccountItem,
  options: {
    current: boolean;
    targetLabel?: string | null;
    disabledReason?: string | null;
    probe?: ProbeResult | null;
  }
): AccountRow<AccountItem> {
  const badges: BadgeSpec[] = [
    { label: acc.variant === "cn" ? "国内版" : "国际版", tone: acc.variant === "cn" ? "neutral" : "accent" },
  ];
  if (options.current) badges.push({ label: "当前", tone: "ok", dot: true });
  if (!acc.plainToken) badges.push({ label: "加密凭据", tone: "warn" });
  const credential = credentialBadge(acc.credential);
  if (credential) badges.push(credential);

  return {
    id: acc.uid,
    raw: acc,
    name: acc.name,
    avatarUrl: acc.avatarUrl,
    isCurrent: options.current,
    badges,
    subtitle: acc.email || acc.phone || acc.note || "本机账号",
    meta: options.targetLabel ? [`目标 ${options.targetLabel}`] : [],
    canSwitch: !options.current,
    switchDisabledReason: options.disabledReason ?? null,
    tokenControl: tokenControlOf(acc.credential, options.probe, {
      canRefresh: !!acc.plainToken,
      disabledReason: "该账号只保存了加密凭据，无法联网刷新 Token",
    }),
  };
}

/** AI 工具应用账号行（快照摘要 / 备注 / 文件数 / 更新时间）。 */
export function agentAccountRow(
  a: AgentAccountItem,
  options: { canRefresh?: boolean; probe?: ProbeResult | null } = {}
): AccountRow<AgentAccountItem> {
  const badges: BadgeSpec[] = [];
  if (a.isCurrent) badges.push({ label: "当前使用", tone: "ok", dot: true });
  const credential = credentialBadge(a.credential);
  if (credential) badges.push(credential);

  const meta: string[] = [];
  if (a.note) meta.push(a.note);
  meta.push(`${a.files.length} 个文件${a.updatedAt ? ` · 更新于 ${formatTime(a.updatedAt)}` : ""}`);

  return {
    id: a.id,
    raw: a,
    name: a.name,
    avatarUrl: null,
    isCurrent: a.isCurrent,
    badges,
    subtitle: a.summary || `${a.files.length} 个配置文件`,
    meta,
    canSwitch: !a.isCurrent,
    tokenControl: tokenControlOf(a.credential, options.probe, {
      canRefresh: options.canRefresh ?? false,
      disabledReason: "该平台没有统一的校验接口，暂不支持联网刷新 Token",
    }),
  };
}
