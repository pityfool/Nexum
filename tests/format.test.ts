import { describe, expect, it } from "vitest";
import { bytesText, errText, formatSessionTime, formatTime, shortPath } from "@/lib/format";

describe("format.ts", () => {
  it("formatTime 处理空值与非法时间", () => {
    expect(formatTime(0)).toBe("");
    expect(formatTime(null)).toBe("");
    expect(formatTime(undefined)).toBe("");
  });

  it("formatTime 处理相对时间", () => {
    const now = Date.now();
    expect(formatTime(now)).toBe("刚刚");
    expect(formatTime(now - 5 * 60_000)).toBe("5 分钟前");
    expect(formatTime(now - 2 * 3_600_000)).toBe("2 小时前");
  });

  it("formatTime 处理更早日期（当年 MM-DD，跨年 YYYY-MM-DD）", () => {
    const now = new Date();
    const sameYear = new Date(now.getFullYear(), 0, 2, 12, 0, 0).getTime();
    // 若当前时间刚好在 1 月 2 日附近，相对时间分支可能命中，这里仅校验稳定格式
    if (now.getMonth() > 0 || now.getDate() > 3) {
      expect(formatTime(sameYear)).toBe("01-02");
    }
    const old = new Date(now.getFullYear() - 1, 5, 7, 12, 0, 0).getTime();
    expect(formatTime(old)).toBe(`${now.getFullYear() - 1}-06-07`);
  });

  it("formatSessionTime 保留原始时分秒，日期粒度不补时钟", () => {
    const now = new Date();
    expect(formatSessionTime(0)).toBe("");
    expect(formatSessionTime(null)).toBe("");
    // 当年带时分秒（补零）
    const withClock = new Date(now.getFullYear(), 0, 2, 9, 5, 3).getTime();
    expect(formatSessionTime(withClock)).toBe("01-02 09:05:03");
    // 跨年带时分秒
    const old = new Date(now.getFullYear() - 1, 5, 7, 23, 59, 58).getTime();
    expect(formatSessionTime(old)).toBe(`${now.getFullYear() - 1}-06-07 23:59:58`);
    // 只有日期粒度（本地 00:00:00）不补时钟
    const dateOnly = new Date(now.getFullYear() - 1, 5, 7, 0, 0, 0).getTime();
    expect(formatSessionTime(dateOnly)).toBe(`${now.getFullYear() - 1}-06-07`);
  });

  it("errText 把任意异常转成字符串", () => {
    expect(errText("出错了")).toBe("出错了");
    expect(errText(42)).toBe("42");
  });

  it("bytesText 按 B / KB / MB 格式化", () => {
    expect(bytesText(0)).toBe("0 B");
    expect(bytesText(512)).toBe("512 B");
    expect(bytesText(2048)).toBe("2.0 KB");
    expect(bytesText(5 * 1024 * 1024)).toBe("5.0 MB");
  });

  it("shortPath 折叠 Windows 用户目录", () => {
    expect(shortPath("C:\\Users\\alice\\AppData\\Roaming\\x")).toBe("C:/…\\AppData\\Roaming\\x");
    expect(shortPath("/home/alice/.config/x")).toBe("/home/alice/.config/x");
  });
});
