/**
 * 页面复用层的「适配器」类型：所有平台页面（会话 / 空间 / 账号）共用同一套视图与布局，
 * 平台差异只体现在适配器里：把平台原始数据映射成统一行模型，并封装底层增删改查调用与文案。
 */

export type BadgeTone = "neutral" | "ok" | "warn" | "danger" | "accent";

/** 视图层的徽章描述（平台适配器只产出数据，不直接写 JSX）。 */
export interface BadgeSpec {
  label: string;
  tone?: BadgeTone;
  /** 可选前置图标（如空间置顶徽章的小图钉）。 */
  icon?: "pin";
  /** 可选前置圆点（如「当前登录」状态徽章）。 */
  dot?: boolean;
}

/* ============ 会话管理 ============ */

export type SessionTab = "active" | "trash";

export interface SessionRow<T = unknown> {
  id: string;
  /** 平台原始条目（查看正文 / 迁移 / 编辑等需要原始数据时取用）。 */
  raw: T;
  title: string;
  pinned: boolean;
  deleted: boolean;
  /** 是否允许勾选与行内操作（工具平台的 `canEdit`；其它平台恒为 true）。 */
  editable: boolean;
  /** 除「置顶」外的徽章（按展示顺序排列，含「回收站」）。 */
  badges: BadgeSpec[];
  /** 标题下方的元信息片段。 */
  meta: string[];
}

export interface SessionListQuery {
  query: string;
  tab: SessionTab;
  filters: Record<string, string>;
}

export interface SessionListResult<T = unknown> {
  rows: SessionRow<T>[];
  counts: { active: number; deleted: number };
  /** 未经搜索 / 筛选的总数（用于区分「没有数据」与「没有符合条件」）。 */
  total: number;
  filtered: boolean;
  /** 整个平台是否允许编辑（false 时列表只显示「仅浏览」）。 */
  canEdit: boolean;
  /** 列表头右侧的统计说明。 */
  listHint: string;
  /** 空态文案。 */
  empty: { title: string; description: string };
  /** 空态附加说明（如扫描目录）。 */
  emptyExtra?: string | null;
  /** 平台自定义元数据（供页面渲染筛选器 / 批量操作，例如账号列表、空间与任务分组）。 */
  meta?: unknown;
  /** 加载后需要展示的成功提示（如自动回退数据源）。 */
  hint?: string;
  /** 加载后需要覆盖的筛选值（如自动回退数据源）。 */
  filterOverride?: Record<string, string>;
}

export interface SessionAdapter<T = unknown> {
  list(q: SessionListQuery): Promise<SessionListResult<T>>;
  /** 快速置顶 / 取消置顶，返回成功提示文案。 */
  togglePin(row: SessionRow<T>): Promise<string>;
  /** 移入回收站 / 彻底删除，返回成功提示文案。 */
  remove(ids: string[], hard: boolean): Promise<string>;
  /** 从回收站恢复，返回成功提示文案。 */
  restore(ids: string[]): Promise<string>;
  /** 删除确认弹窗正文。 */
  confirmDelete(count: number): string;
  /** 彻底删除确认弹窗正文。 */
  confirmPurge(count: number): string;
  /** 手动切换筛选后调用（用于关闭「自动回退数据源」等内部状态）。 */
  markManualFilter?(): void;
}

/* ============ 空间管理 ============ */

export interface SpaceRow<T = unknown> {
  id: string;
  raw: T;
  name: string;
  pinned: boolean;
  deleted: boolean;
  /** 是否可编辑 / 可删除（工具平台的「自动」聚合分组不可编辑）。 */
  editable: boolean;
  badges: BadgeSpec[];
  /** 目录标签；`null` 表示不显示目录标签（目录信息已放进 meta）。 */
  folders: string[] | null;
  meta: string[];
  /** 行内附加说明（如重复空间合并去向）。 */
  note?: string | null;
  /** 行高亮（如重复空间用 warn 边框）。 */
  highlight?: "warn" | null;
}

export interface SpaceListQuery {
  tab: SessionTab;
  query: string;
}

export interface ConfirmCopy {
  body: string;
  secondary?: string;
  /** `danger` 渲染成危险 Notice，默认渲染成普通段落。 */
  tone?: "danger" | "plain";
}

export interface SpaceListResult<T = unknown> {
  rows: SpaceRow<T>[];
  headerBadges: BadgeSpec[];
  /** 页签上的计数（工具平台显示，WorkBuddy 不显示）。 */
  tabCounts?: { active?: number; deleted?: number };
  /** 重复空间提示条（带一键合并按钮）。 */
  duplicateNotice?: { title: string; body: string; actionLabel: string };
  empty: { title: string; description: string };
  /** 空态里的新建按钮文案（不提供则空态不显示按钮）。 */
  emptyActionLabel?: string;
  /** 列表底部的约定说明。 */
  footerNote: string;
  /** 合并确认文案里需要的重复空间数量。 */
  duplicates?: number;
}

export interface SpaceAdapter<T = unknown> {
  list(q: SpaceListQuery): Promise<SpaceListResult<T>>;
  /** 置顶 / 取消置顶（不支持置顶的平台不提供），返回成功提示文案。 */
  togglePin?(row: SpaceRow<T>): Promise<string>;
  /** 删除（软删，级联语义由后端决定），返回成功提示文案。 */
  remove(row: SpaceRow<T>): Promise<string>;
  /** 彻底删除，返回成功提示文案；失败时抛错（如仍有会话未删干净）。 */
  purge(row: SpaceRow<T>): Promise<string>;
  /** 从回收站恢复，返回成功提示文案。 */
  restore(row: SpaceRow<T>): Promise<string>;
  /** 合并重复空间：`message` 作为成功提示，`notice` 作为常驻成功提示条。 */
  merge(): Promise<{ message: string; notice?: string }>;
  confirmDelete(row: SpaceRow<T>): ConfirmCopy;
  confirmPurge(row: SpaceRow<T>): ConfirmCopy;
  confirmMerge(result: SpaceListResult<T> | null): ConfirmCopy;
}

/* ============ 账号管理 ============ */

/** 列表行内「刷新 Token」控件状态：凭据过期或被平台判定失效时显示「掉线」。 */
export interface TokenControl {
  /** 是否显示「掉线」：凭据已过期（含可续期的过期访问令牌）或联网校验判定失效。 */
  offline: boolean;
  /** 是否可联网刷新（false 时按钮禁用，以 `disabledReason` 说明原因）。 */
  canRefresh: boolean;
  /** 不可联网刷新时的原因。 */
  disabledReason?: string | null;
  /** 悬停提示：凭据状态与最近一次联网校验结论。 */
  hint: string;
}

export interface AccountRow<T = unknown> {
  id: string;
  raw: T;
  name: string;
  avatarUrl?: string | null;
  isCurrent: boolean;
  badges: BadgeSpec[];
  /** 标题下方主副标题（如邮箱 / 脱敏摘要）。 */
  subtitle: string;
  /** 主副标题后的附加片段（渲染时以「· 」分隔）。 */
  meta: string[];
  /** 是否允许「切换」到该账号（当前账号与无凭据账号不允许）。 */
  canSwitch: boolean;
  /** 切换按钮禁用原因（非空时按钮保留但禁用，并作为悬停提示）。 */
  switchDisabledReason?: string | null;
  /** 行内「刷新 Token / 掉线」控件；`null` / 未提供表示该行不显示。 */
  tokenControl?: TokenControl | null;
}

export interface AccountAction {
  key: string;
  label: string;
  icon?: "plus" | "refresh";
  /** 禁用原因（非空即禁用，并作为悬停提示）。 */
  disabledReason?: string | null;
}

export interface AccountOverviewItem {
  label: string;
  value: string;
  /** 值使用次要文字色（未检测到 / 未在账号库时）。 */
  muted?: boolean;
}

export interface AccountListResult<T = unknown> {
  rows: AccountRow<T>[];
  /** 头部主操作按钮（添加账号 / 捕获当前账号）；`null` 表示不显示。 */
  primaryAction: AccountAction | null;
  /** 头部次级操作按钮（导入 / 导出 / 刷新）。 */
  secondaryActions?: AccountAction[];
  /** 顶部概览行（当前登录信息）。 */
  overview?: AccountOverviewItem[];
  /** 概览行后的状态徽章。 */
  overviewBadge?: BadgeSpec | null;
  /** 概览行后的附加说明。 */
  overviewExtra?: string | null;
  /** 列表上方的提示条（如检测到未入库的当前登录账号）。 */
  notice?: { tone: "info" | "warn"; text: string } | null;
  /** 加载中提示文案。 */
  loadingLabel: string;
  empty: {
    icon: "plus" | "capture";
    title: string;
    description: string;
    primaryLabel?: string;
    primaryIcon?: "plus";
    primaryDisabledReason?: string | null;
    secondaryLabel?: string;
  };
}

export interface AccountAdapter<T = unknown> {
  /** 返回 `null` 表示数据尚未就绪（加载中 / 加载失败）。 */
  list(): Promise<AccountListResult<T> | null>;
}
