import { formatSessionTime } from "@/lib/format";
import type { SessionDedupPreview } from "@/lib/api";
import { MergeIcon } from "./icons";
import { Badge, Button, Modal, Notice, Spinner } from "./ui";

/** 三套会话管理（WorkBuddy / 工具平台 / AI Agent 平台）共用的去重弹窗。 */
export function SessionDedupDialog({
  open,
  loading,
  data,
  running,
  scopeLabel = "当前范围",
  backupHint = "执行前各平台会自动备份受影响的数据",
  onClose,
  onRun,
}: {
  open: boolean;
  loading: boolean;
  data: SessionDedupPreview | null;
  running: boolean;
  scopeLabel?: string;
  backupHint?: string;
  onClose: () => void;
  onRun: () => void;
}) {
  return (
    <Modal
      open={open}
      onClose={() => {
        if (!running) onClose();
      }}
      title="会话去重"
      subtitle="按会话正文内容识别「同一段对话的多份副本」，每组只保留最新活跃的一份，其余移入回收站"
      width={580}
      dismissible={!running}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={running}>
            取消
          </Button>
          <Button onClick={onRun} disabled={running || loading || !data || data.duplicates === 0}>
            {running ? <Spinner size={14} /> : <MergeIcon size={14} />}
            {running
              ? "正在移入回收站…"
              : data && data.duplicates > 0
                ? `移入回收站 ${data.duplicates} 条重复会话`
                : "无需去重"}
          </Button>
        </>
      }
    >
      {loading ? (
        <div
          className="flex flex-col items-center gap-2 py-10 text-[12px]"
          style={{ color: "var(--muted)" }}
        >
          <Spinner size={16} />
          <span>正在扫描会话正文指纹，会话较多时需要几秒钟…</span>
        </div>
      ) : data ? (
        <div className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center gap-2">
            <Badge tone="neutral">扫描 {data.scanned} 条本地会话</Badge>
            <Badge tone={data.groups > 0 ? "warn" : "neutral"}>{data.groups} 组重复</Badge>
            <Badge tone={data.duplicates > 0 ? "warn" : "neutral"}>
              可移入回收站 {data.duplicates} 条
            </Badge>
            {data.missingContent > 0 ? (
              <Badge tone="neutral">{data.missingContent} 条缺正文，按标题保守判断</Badge>
            ) : null}
          </div>

          {data.groups === 0 ? (
            <Notice tone="ok">
              没有发现重复会话：{scopeLabel}的本地会话都是独立的，无需去重。
            </Notice>
          ) : (
            <>
              <Notice tone="warn">
                <div className="flex flex-col gap-1">
                  <span className="font-medium">
                    发现 {data.groups} 组重复会话（同一段对话保存了多份副本）
                  </span>
                  <span>
                    每组只保留最近活跃的一份，其余 {data.duplicates} 条会移入回收站 —— 不删除会话正文文件，
                    之后可在「回收站」逐条恢复，想永久清理可在回收站里「彻底删除」；{backupHint}。
                    {data.missingContent > 0
                      ? " 缺少正文文件的会话只在「标题与目录完全相同」时才归为一组。"
                      : ""}
                  </span>
                </div>
              </Notice>
              <div className="flex max-h-[320px] flex-col gap-2 overflow-y-auto pr-0.5">
                {data.items.map((g) => (
                  <div
                    key={g.keep.id}
                    className="rounded-xl border px-3 py-2.5"
                    style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                  >
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="min-w-0 truncate text-[13px] font-medium">{g.title}</span>
                      <Badge tone="warn">{g.count} 份</Badge>
                      <Badge tone="neutral">{g.reason === "content" ? "正文一致" : "标题一致"}</Badge>
                      {g.cwdLabel ? (
                        <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                          目录 · {g.cwdLabel}
                        </span>
                      ) : null}
                    </div>
                    <div className="mt-1.5 flex flex-col gap-1 text-[11.5px]">
                      <div className="flex min-w-0 items-center gap-1.5">
                        <Badge tone="ok">保留</Badge>
                        <span className="min-w-0 flex-1 truncate">{g.keep.title}</span>
                        <span className="shrink-0" style={{ color: "var(--muted)" }}>
                          {formatSessionTime(g.keep.lastActivityAt ?? g.keep.updatedAt)}
                        </span>
                      </div>
                      {g.hide.map((h) => (
                        <div
                          key={h.id}
                          className="flex min-w-0 items-center gap-1.5"
                          style={{ color: "var(--muted)" }}
                        >
                          <Badge tone="neutral">移入回收站</Badge>
                          <span className="min-w-0 flex-1 truncate">{h.title}</span>
                          <span className="shrink-0">
                            {formatSessionTime(h.lastActivityAt ?? h.updatedAt)}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            </>
          )}
        </div>
      ) : null}
    </Modal>
  );
}
