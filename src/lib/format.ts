/** 时间展示：把毫秒时间戳转成「刚刚 / N 分钟前 / N 小时前 / 昨天 / MM-DD / YYYY-MM-DD」。 */
export function formatTime(ms?: number | null): string {
  if (!ms || ms <= 0) return "";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  const now = new Date();
  const diff = now.getTime() - d.getTime();
  if (diff >= 0 && diff < 60_000) return "刚刚";
  if (diff >= 0 && diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
  if (diff >= 0 && diff < 86_400_000) return `${Math.floor(diff / 3_600_000)} 小时前`;

  const pad = (n: number) => String(n).padStart(2, "0");
  const dayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  if (ms >= dayStart - 86_400_000 && ms < dayStart) return "昨天";
  const sameYear = d.getFullYear() === now.getFullYear();
  return sameYear
    ? `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
    : `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/**
 * 会话时间展示：保留原始时间戳的精度（到时分秒），不做相对时间或日期截断。
 * 仅当本地时分秒全为 0（原始数据只有日期粒度）时省略时钟部分。
 */
export function formatSessionTime(ms?: number | null): string {
  if (!ms || ms <= 0) return "";
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  const sameYear = d.getFullYear() === new Date().getFullYear();
  const date = sameYear
    ? `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
    : `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const hasClock = d.getHours() !== 0 || d.getMinutes() !== 0 || d.getSeconds() !== 0;
  return hasClock
    ? `${date} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
    : date;
}

/** 把 unknown 错误统一转成可展示文本（Tauri 命令通常抛字符串）。 */
export function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

/** 文件大小展示（账号快照文件列表用）。 */
export function bytesText(n: number): string {
  if (!n) return "0 B";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

/** 本机路径脱敏：Windows 用户目录折叠为 `<盘符>/…`。 */
export function shortPath(path: string): string {
  return path.replace(/^([A-Za-z]:)[\\/]Users[\\/][^\\/]+/, "$1/…");
}
