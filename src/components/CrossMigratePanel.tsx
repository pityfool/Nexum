import { useMemo, useState } from "react";
import type { PlatformInfo } from "@/lib/api";
import { ArrowRightIcon, Badge, Button, Card, Field, Notice, inputStyle } from "./ui";
import { PlatformGlyph } from "./brand";
import { ChatIcon, FolderIcon, MergeIcon, SwapIcon } from "./icons";

/**
 * 跨平台迁移（规划中）：把会话记录与分组从一个 AI 智能体平台迁到另一个，
 * 例如 WorkBuddy ↔ Codex / Claude Code。
 *
 * 同一平台内的多账号切换与数据合并已整合到「账号管理 → 切换」，
 * 所以本页不再承担 WorkBuddy 账号之间的合并，只做跨平台迁移的入口与能力说明。
 */
export function CrossMigratePanel({ platforms }: { platforms: PlatformInfo[] }) {
  const firstSupported = platforms.find((p) => p.supported)?.id ?? platforms[0]?.id ?? "";
  const [sourceId, setSourceId] = useState<string>(firstSupported);
  const [targetId, setTargetId] = useState<string>(
    platforms.find((p) => p.id !== firstSupported)?.id ?? ""
  );

  const source = platforms.find((p) => p.id === sourceId) ?? null;
  const target = platforms.find((p) => p.id === targetId) ?? null;
  const targetOptions = useMemo(() => platforms.filter((p) => p.id !== sourceId), [platforms, sourceId]);

  function changeSource(next: string) {
    setSourceId(next);
    if (next === targetId) {
      const alt = platforms.find((p) => p.id !== next);
      setTargetId(alt ? alt.id : "");
    }
  }

  function swap() {
    if (!targetId) return;
    const prevSource = sourceId;
    setSourceId(targetId);
    setTargetId(prevSource);
  }

  const plannedPairs = platforms
    .filter((p) => p.id !== "workbuddy")
    .map((p) => ({ id: p.id, name: p.name, tagline: p.tagline }));

  return (
    <Card className="flex flex-col gap-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-[14px] font-semibold">跨平台迁移</h2>
            <Badge tone="warn" dot>
              规划中
            </Badge>
          </div>
          <p className="mt-1 text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
            把对话记录与项目分组从一个 AI 智能体平台迁到另一个 —— 例如把 WorkBuddy 的会话迁到 Codex，或把 Codex 的记录迁回 WorkBuddy。
          </p>
        </div>
      </div>

      <Notice tone="info">
        <div className="flex flex-col gap-1">
          <span className="font-medium">同一平台内的账号切换与数据合并，现在都在「账号管理 → 切换」里完成</span>
          <span>
            在账号管理点「切换」并保持「同时合并本机数据」开启，就会把本机所有 WorkBuddy 账号的会话与空间合并到目标账号
            （自动去重、自动合并同名空间）。本页不再重复做这件事，只用于后续的跨平台记录迁移。
          </span>
        </div>
      </Notice>

      {/* 来源 → 目标 */}
      <div className="grid grid-cols-1 items-end gap-3 sm:grid-cols-[1fr_auto_1fr]">
        <Field label="来源平台">
          <select style={inputStyle} value={sourceId} onChange={(e) => changeSource(e.target.value)}>
            {platforms.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
                {p.supported ? "" : "（规划中）"}
              </option>
            ))}
          </select>
        </Field>
        <Button
          variant="soft"
          size="sm"
          onClick={swap}
          disabled={!targetId}
          title="交换来源与目标"
          className="mb-1.5"
        >
          <SwapIcon size={15} />
          交换
        </Button>
        <Field label="目标平台">
          <select style={inputStyle} value={targetId} onChange={(e) => setTargetId(e.target.value)}>
            {targetOptions.length === 0 ? <option value="">没有其它平台</option> : null}
            {targetOptions.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
                {p.supported ? "" : "（规划中）"}
              </option>
            ))}
          </select>
        </Field>
      </div>

      {/* 路线示意 */}
      <div
        className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border px-4 py-3.5"
        style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
      >
        <div className="flex min-w-0 items-center gap-3">
          {source ? <PlatformGlyph id={source.id} name={source.name} size={36} active /> : null}
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-[13px] font-medium">{source ? source.name : "未选择"}</span>
              {source ? (
                <Badge tone={source.supported ? "ok" : "neutral"}>{source.supported ? "已支持管理" : "规划中"}</Badge>
              ) : null}
            </div>
            <div className="mt-0.5 truncate text-[11px]" style={{ color: "var(--muted)" }}>
              {source ? source.tagline : ""}
            </div>
          </div>
        </div>

        <div className="flex items-center gap-1.5 text-[11px]" style={{ color: "var(--muted)" }}>
          <span className="h-px w-6" style={{ background: "var(--border)" }} />
          <ArrowRightIcon size={14} />
          <span>迁移</span>
          <span className="h-px w-6" style={{ background: "var(--border)" }} />
        </div>

        <div className="flex min-w-0 items-center gap-3">
          {target ? <PlatformGlyph id={target.id} name={target.name} size={36} active /> : null}
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-[13px] font-medium">{target ? target.name : "未选择"}</span>
              {target ? (
                <Badge tone={target.supported ? "ok" : "neutral"}>{target.supported ? "已支持管理" : "规划中"}</Badge>
              ) : null}
            </div>
            <div className="mt-0.5 truncate text-[11px]" style={{ color: "var(--muted)" }}>
              {target ? target.tagline : ""}
            </div>
          </div>
        </div>
      </div>

      {/* 计划迁移的内容 */}
      <div>
        <div className="mb-2 text-[12px] font-medium" style={{ color: "var(--muted)" }}>
          计划支持迁移的内容
        </div>
        <div className="grid gap-2 sm:grid-cols-3">
          {[
            { icon: <ChatIcon size={15} />, title: "对话记录", desc: "每段会话的消息正文与时间线" },
            { icon: <FolderIcon size={15} />, title: "项目 / 空间分组", desc: "按目录归组的空间与成员归属" },
            { icon: <MergeIcon size={15} />, title: "标题与整理结果", desc: "自定义标题、置顶、任务分组" },
          ].map((item) => (
            <div
              key={item.title}
              className="flex items-start gap-2.5 rounded-xl border px-3 py-2.5"
              style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
            >
              <span className="mt-0.5 shrink-0" style={{ color: "var(--accent)" }}>
                {item.icon}
              </span>
              <div className="min-w-0">
                <div className="flex items-center gap-1.5">
                  <span className="text-[12.5px] font-medium">{item.title}</span>
                  <Badge tone="neutral">待实现</Badge>
                </div>
                <div className="mt-0.5 text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
                  {item.desc}
                </div>
              </div>
            </div>
          ))}
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <Button disabled title="跨平台迁移正在开发中，敬请期待">
          开始预检
        </Button>
        <span className="text-[11.5px]" style={{ color: "var(--muted)" }}>
          跨平台迁移尚在开发中；当前版本只支持同一平台内的账号切换与数据合并（账号管理 → 切换）。
        </span>
      </div>

      {/* 规划路线 */}
      <div>
        <div className="mb-2 text-[12px] font-medium" style={{ color: "var(--muted)" }}>
          迁移路线
        </div>
        <div className="flex flex-col gap-1.5">
          <div
            className="flex flex-wrap items-center justify-between gap-2 rounded-xl border px-3 py-2 text-[12.5px]"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            <span>WorkBuddy 账号之间（国内版 / 国际版，同一或不同账号）</span>
            <Badge tone="ok">已支持 · 账号管理 → 切换</Badge>
          </div>
          {plannedPairs.map((p) => (
            <div
              key={p.id}
              className="flex flex-wrap items-center justify-between gap-2 rounded-xl border px-3 py-2 text-[12.5px]"
              style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
            >
              <span>
                WorkBuddy <span style={{ color: "var(--muted)" }}>↔</span> {p.name}
                <span className="ml-1.5 text-[11px]" style={{ color: "var(--muted)" }}>
                  {p.tagline}
                </span>
              </span>
              <Badge tone="warn">规划中</Badge>
            </div>
          ))}
        </div>
      </div>
    </Card>
  );
}
