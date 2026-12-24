import type { PlatformInfo } from "@/lib/api";
import { Badge, Card } from "./ui";
import { PlatformGlyph } from "./brand";

/** 计划中平台的占位页：展示能力矩阵与将支持的数据位置，说明「预留中」。 */
export function PlatformSoon({ platform }: { platform: PlatformInfo }) {
  return (
    <Card className="flex flex-col gap-4">
      <div className="flex items-center gap-3">
        <PlatformGlyph name={platform.name} size={40} />
        <div>
          <div className="flex items-center gap-2">
            <h2 className="text-[16px] font-semibold">{platform.name}</h2>
            <Badge tone="warn">规划中</Badge>
          </div>
          <p className="mt-0.5 text-[12px]" style={{ color: "var(--muted)" }}>
            {platform.tagline}
          </p>
        </div>
      </div>

      <div
        className="rounded-xl border p-4 text-[12.5px] leading-relaxed"
        style={{ borderColor: "var(--border)", background: "var(--panel-2)", color: "var(--muted)" }}
      >
        该平台的账号 / 会话数据管理尚在规划中。当前版本仅完整支持 <strong>WorkBuddy</strong>。
        <br />
        本面板已为其预留统一的操作框架（账号库、切换、迁移、去重），后续接入后即可在此管理。
      </div>

      <div>
        <div className="mb-2 text-[12px] font-medium" style={{ color: "var(--muted)" }}>
          能力规划
        </div>
        <div className="grid gap-2 sm:grid-cols-2">
          {platform.capabilities.map((c) => (
            <div
              key={c.name}
              className="flex items-center justify-between rounded-lg px-3 py-2 text-[13px]"
              style={{ background: "var(--panel-2)" }}
            >
              <span>{c.name}</span>
              <Badge tone={c.done ? "ok" : "neutral"}>{c.done ? "已支持" : "待接入"}</Badge>
            </div>
          ))}
        </div>
      </div>

      <div>
        <div className="mb-2 text-[12px] font-medium" style={{ color: "var(--muted)" }}>
          预计数据位置
        </div>
        <div className="flex flex-col gap-1.5">
          {platform.locations.map((l) => (
            <div key={l.label} className="flex items-center gap-2 text-[12px]">
              <span style={{ color: "var(--muted)" }}>{l.label}</span>
              <code className="rounded px-1.5 py-0.5 text-[11.5px]" style={{ background: "var(--panel-2)" }}>
                {l.path}
              </code>
            </div>
          ))}
        </div>
      </div>
    </Card>
  );
}
