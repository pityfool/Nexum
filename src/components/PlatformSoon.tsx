import type { PlatformInfo } from "@/lib/api";
import { Badge, Card, Mono, Notice } from "./ui";
import { PlatformGlyph } from "./brand";

/** 计划中平台的占位页：展示能力矩阵与将支持的数据位置，说明「预留中」。 */
export function PlatformSoon({ platform }: { platform: PlatformInfo }) {
  return (
    <Card className="flex flex-col gap-3">
      <div className="flex items-center gap-3">
        <PlatformGlyph id={platform.id} name={platform.name} size={34} />
        <div>
          <div className="flex items-center gap-2">
            <h2 className="text-[14px] font-semibold">{platform.name}</h2>
            <Badge tone="warn" dot>
              规划中
            </Badge>
          </div>
          <p className="mt-0.5 text-[12px]" style={{ color: "var(--muted)" }}>
            {platform.tagline}
          </p>
        </div>
      </div>

      <Notice tone="info">
        该平台的数据管理尚在规划中。当前版本已支持 WorkBuddy、CodeBuddy IDE / CLI、VS Code 插件的账号与会话管理，
        以及 Claude Code、Codex、Gemini CLI、Copilot CLI、Qoder CLI、OpenCode、OpenClaw、Hermes、Pi、Oh My Pi、
        MiniMax Code、Kimi Code、DeepSeek Harness、Antigravity、Grok Build、ZCode 共 16 个来源的账号档案管理、
        会话管理与空间管理（Antigravity 的会话不保存工作目录，不提供空间管理）。
        <br />
        本面板已为其预留统一的操作框架（账号库、切换、迁移、去重、会话管理、空间管理），后续接入后即可在此管理。
      </Notice>

      <div>
        <div className="mb-2 text-[12px] font-medium" style={{ color: "var(--muted)" }}>
          能力规划
        </div>
        <div className="grid gap-2 sm:grid-cols-2">
          {platform.capabilities.map((c) => (
            <div
              key={c.name}
              className="flex items-center justify-between rounded-lg border px-3 py-1.5 text-[12px]"
              style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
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
            <div key={l.label} className="flex flex-wrap items-center gap-2 text-[12px]">
              <span style={{ color: "var(--muted)" }}>{l.label}</span>
              <Mono>{l.path}</Mono>
            </div>
          ))}
        </div>
      </div>
    </Card>
  );
}
