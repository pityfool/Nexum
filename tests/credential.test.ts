import { describe, expect, it } from "vitest";
import type { CredentialInfo, ProbeResult } from "@/lib/api";
import {
  credentialBadge,
  credentialNotice,
  credentialStatusText,
  formatCredentialTime,
  probeLine,
  probeTone,
  tokenControlOf,
} from "@/lib/credential";

function info(patch: Partial<CredentialInfo> = {}): CredentialInfo {
  return {
    state: "valid",
    expiresAt: null,
    refreshExpiresAt: null,
    hasRefresh: false,
    ...patch,
  };
}

const local = (y: number, m: number, d: number, hh: number, mm: number) =>
  new Date(y, m - 1, d, hh, mm, 0, 0).getTime();

describe("formatCredentialTime", () => {
  it("按本机时区格式化为 YYYY-MM-DD HH:mm", () => {
    expect(formatCredentialTime(local(2026, 1, 2, 3, 4))).toBe("2026-01-02 03:04");
  });

  it("空值或非法值返回空串", () => {
    expect(formatCredentialTime(null)).toBe("");
    expect(formatCredentialTime(undefined)).toBe("");
    expect(formatCredentialTime(0)).toBe("");
    expect(formatCredentialTime(-1)).toBe("");
  });
});

describe("credentialBadge", () => {
  it("仅异常状态给出徽章", () => {
    expect(credentialBadge(info({ state: "expired" }))).toEqual({ label: "登录已过期", tone: "danger" });
    expect(credentialBadge(info({ state: "expiring" }))).toEqual({ label: "凭据即将过期", tone: "warn" });
    expect(credentialBadge(info({ state: "refreshable" }))).toEqual({ label: "已到期 · 可续期", tone: "warn" });
    expect(credentialBadge(info({ state: "valid" }))).toBeNull();
    expect(credentialBadge(info({ state: "unknown" }))).toBeNull();
    expect(credentialBadge(info({ state: "missing" }))).toBeNull();
    expect(credentialBadge(null)).toBeNull();
    expect(credentialBadge(undefined)).toBeNull();
  });
});

describe("credentialStatusText", () => {
  it("各状态给出可读文案", () => {
    const exp = local(2026, 3, 4, 5, 6);
    expect(credentialStatusText(info({ state: "valid", expiresAt: exp }))).toBe("有效（至 2026-03-04 05:06）");
    expect(credentialStatusText(info({ state: "expiring", expiresAt: exp }))).toBe(
      "即将过期（2026-03-04 05:06 到期）"
    );
    expect(credentialStatusText(info({ state: "refreshable", expiresAt: exp }))).toBe(
      "访问令牌已过期，可用刷新令牌续期"
    );
    expect(
      credentialStatusText(info({ state: "refreshable", expiresAt: exp, refreshExpiresAt: exp }))
    ).toBe("访问令牌已过期，可用刷新令牌续期（刷新令牌至 2026-03-04 05:06）");
    expect(credentialStatusText(info({ state: "expired", expiresAt: exp }))).toBe("已过期（2026-03-04 05:06 到期）");
    expect(credentialStatusText(info({ state: "unknown" }))).toBe("未记录有效期（API Key 或加密凭据）");
    expect(credentialStatusText(info({ state: "missing" }))).toBe("未保存登录凭据");
    expect(credentialStatusText(null)).toBe("未知");
  });
});

describe("credentialNotice", () => {
  it("仅过期 / 即将过期 / 可续期时给出提醒", () => {
    const exp = local(2026, 3, 4, 5, 6);
    const expired = credentialNotice(info({ state: "expired", expiresAt: exp }));
    expect(expired?.tone).toBe("warn");
    expect(expired?.text).toContain("2026-03-04 05:06");
    expect(expired?.text).toContain("重新登录");

    const expiring = credentialNotice(info({ state: "expiring", expiresAt: exp }));
    expect(expiring?.tone).toBe("warn");
    expect(expiring?.text).toContain("2026-03-04 05:06 过期");
    expect(expiring?.text).toContain("建议尽快重新登录");

    const refreshable = credentialNotice(info({ state: "refreshable" }));
    expect(refreshable?.tone).toBe("info");
    expect(refreshable?.text).toContain("刷新令牌");

    expect(credentialNotice(info({ state: "valid" }))).toBeNull();
    expect(credentialNotice(info({ state: "unknown" }))).toBeNull();
    expect(credentialNotice(info({ state: "missing" }))).toBeNull();
    expect(credentialNotice(null)).toBeNull();
  });
});

function probe(patch: Partial<ProbeResult> = {}): ProbeResult {
  return {
    outcome: "valid",
    httpStatus: 200,
    message: "联网校验通过：平台确认该凭据有效",
    checkedAt: local(2026, 2, 3, 4, 5),
    ...patch,
  };
}

describe("probeTone", () => {
  it("按联网校验结论映射提示条色调", () => {
    expect(probeTone(probe({ outcome: "valid" }))).toBe("ok");
    expect(probeTone(probe({ outcome: "invalid" }))).toBe("danger");
    expect(probeTone(probe({ outcome: "indeterminate" }))).toBe("warn");
    expect(probeTone(probe({ outcome: "unsupported" }))).toBe("info");
    expect(probeTone(null)).toBe("info");
    expect(probeTone(undefined)).toBe("info");
  });
});

describe("probeLine", () => {
  it("在结论后附加检测时间", () => {
    expect(probeLine(probe())).toBe("联网校验通过：平台确认该凭据有效（检测于 2026-02-03 04:05）");
    expect(probeLine(probe({ checkedAt: 0, message: "该平台暂不支持联网校验" }))).toBe(
      "该平台暂不支持联网校验"
    );
  });
});

describe("tokenControlOf", () => {
  it("未保存凭据时不显示控件", () => {
    expect(tokenControlOf(null, null, { canRefresh: true })).toBeNull();
    expect(tokenControlOf(undefined, null, { canRefresh: true })).toBeNull();
    expect(tokenControlOf(info({ state: "missing" }), null, { canRefresh: true })).toBeNull();
  });

  it("过期或联网判定失效时显示掉线", () => {
    expect(tokenControlOf(info({ state: "expired" }), null, { canRefresh: true })?.offline).toBe(true);
    expect(tokenControlOf(info({ state: "refreshable" }), null, { canRefresh: true })?.offline).toBe(true);
    expect(
      tokenControlOf(info({ state: "valid" }), probe({ outcome: "invalid" }), { canRefresh: true })?.offline
    ).toBe(true);
    // 可续期时提示里仍保留「刷新令牌」说明
    expect(tokenControlOf(info({ state: "refreshable" }), null, { canRefresh: true })?.hint).toContain("刷新令牌");
  });

  it("有效 / 即将过期时保留刷新入口，联网校验通过可覆盖本机过期判定", () => {
    const valid = tokenControlOf(info({ state: "valid" }), null, { canRefresh: true });
    expect(valid).toMatchObject({ offline: false, canRefresh: true });
    expect(valid?.hint).toContain("有效");
    expect(tokenControlOf(info({ state: "expiring" }), null, { canRefresh: true })?.offline).toBe(false);

    const refreshed = tokenControlOf(info({ state: "expired" }), probe({ outcome: "valid" }), {
      canRefresh: true,
    });
    expect(refreshed?.offline).toBe(false);
    expect(refreshed?.hint).toContain("已过期");
    expect(refreshed?.hint).toContain("联网校验通过");

    // 无法判断（网络失败 / 不支持）时回退本机时间判断
    expect(
      tokenControlOf(info({ state: "expired" }), probe({ outcome: "indeterminate" }), { canRefresh: true })
        ?.offline
    ).toBe(true);
    expect(
      tokenControlOf(info({ state: "expired" }), probe({ outcome: "unsupported" }), { canRefresh: true })
        ?.offline
    ).toBe(true);
  });

  it("不支持联网刷新时保留禁用控件并说明原因", () => {
    const unknown = tokenControlOf(info({ state: "unknown" }), null, {
      canRefresh: false,
      disabledReason: "该平台没有统一的校验接口，暂不支持联网刷新 Token",
    });
    expect(unknown).toMatchObject({
      offline: false,
      canRefresh: false,
      disabledReason: "该平台没有统一的校验接口，暂不支持联网刷新 Token",
    });
    expect(tokenControlOf(info({ state: "valid" }), null, { canRefresh: false })?.offline).toBe(false);
    const offline = tokenControlOf(info({ state: "expired" }), null, {
      canRefresh: false,
      disabledReason: "该账号只保存了加密凭据，无法联网刷新 Token",
    });
    expect(offline).toMatchObject({
      offline: true,
      canRefresh: false,
      disabledReason: "该账号只保存了加密凭据，无法联网刷新 Token",
    });
  });
});
