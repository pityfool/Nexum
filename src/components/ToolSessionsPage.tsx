import { useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  api,
  type ToolSessionItem,
  type WorkspaceMigrateResult,
  type WorkspaceProbeResult,
} from "@/lib/api";
import { errText, formatTime } from "@/lib/format";
import { toolSourceOf } from "@/lib/platformManifest";
import { createToolSessionAdapter, type ToolSessionMeta } from "@/lib/adapters/toolSessionAdapter";
import { SessionEditDialog } from "./SessionEditDialog";
import { SessionsView } from "./SessionsView";
import { TranscriptViewer } from "./TranscriptViewer";
import { Badge, Button, Field, Modal, Notice, Spinner, TextButton, inputStyle, smallSelect } from "./ui";

const SOURCE_HINT: Record<string, string> = {
  "vscode-ext":
    "管理 VS Code 内 CodeBuddy 扩展保存在本机的会话（%LOCALAPPDATA%\\CodeBuddyExtension\\Data\\<账号>\\VSCode\\…）：重命名、置顶、移入回收站、恢复与彻底删除。有目录记录的写入扩展会话目录（codebuddy.db），只存在于旧版历史索引的写入索引与本地状态。",
  "codebuddy-cli":
    "管理 CodeBuddy CLI 保存在本机的会话（~/.codebuddy/projects/…）：重命名会向 .jsonl 追加 custom-title 记录，置顶记在本地状态，移入回收站会把会话文件移到 ~/.nexum/trash/，恢复时移回，彻底删除前先备份。",
  "codebuddy-ide":
    "管理 CodeBuddy IDE 保存在本机的会话：重命名、置顶、移入回收站、恢复与彻底删除，写入 IDE 的扩展会话目录（codebuddy.db）。",
};

/** 工具平台会话管理：搜索、账号筛选、正常 / 回收站、重命名、置顶、删除与恢复。 */
export function ToolSessionsPage({ platformId }: { platformId: string }) {
  const source = toolSourceOf(platformId);
  const adapter = useMemo(() => createToolSessionAdapter(platformId), [platformId]);
  const [uidFilter, setUidFilter] = useState("all");
  const [migrating, setMigrating] = useState<ToolSessionItem | null>(null);

  useEffect(() => {
    setUidFilter("all");
    setMigrating(null);
  }, [platformId]);

  const filters = useMemo(() => ({ uid: uidFilter }), [uidFilter]);

  return (
    <SessionsView
      adapter={adapter}
      title="会话管理"
      description={SOURCE_HINT[source] ?? "浏览该工具保存在本机的会话。"}
      searchPlaceholder="搜索标题、工作区或会话 ID…"
      loadingLabel="正在读取本地会话…"
      filters={filters}
      clear={{ label: "清空筛选", active: uidFilter !== "all", onClear: () => setUidFilter("all") }}
      renderFilters={(result) => {
        const accounts = (result?.meta as ToolSessionMeta | undefined)?.accounts ?? [];
        if (accounts.length <= 1) return null;
        return (
          <select
            aria-label="按账号筛选"
            value={uidFilter}
            onChange={(e) => setUidFilter(e.target.value)}
            style={smallSelect}
          >
            <option value="all">全部账号</option>
            {accounts.map((a) => (
              <option key={a.uid} value={a.uid}>
                {a.label}
              </option>
            ))}
          </select>
        );
      }}
      renderRowActionsAfter={(row, h) => (
        <TextButton
          onClick={() => setMigrating(row.raw)}
          disabled={h.busy}
          title="把这条会话迁移到另一个工作目录（真写平台数据）"
        >
          迁移
        </TextButton>
      )}
      renderEdit={(row, close, saved) => (
        <SessionEditDialog<null>
          key={row.id}
          rawTitle={row.raw.rawTitle}
          customTitle={row.raw.customTitle}
          pinned={row.raw.pinned}
          subtitle="只调整标题与置顶，不会改动会话内容"
          titleMaxLength={120}
          initialExtra={null}
          note={
            !row.raw.dbBacked ? (
              <p className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
                这条会话没有扩展目录记录：能确定工作区路径时会按导入格式补建记录，否则写入旧版历史索引与 Nexum 本地状态。
              </p>
            ) : null
          }
          onSave={async ({ title, pin, titleChanged, pinChanged }) => {
            const patch: { title?: string; pin?: boolean } = {};
            if (titleChanged) patch.title = title;
            if (pinChanged) patch.pin = pin;
            await api.toolSessionUpdate(source, row.id, patch);
          }}
          onClose={close}
          onSaved={saved}
        />
      )}
      renderViewer={(row, onClose) => <ToolSessionViewer source={source} session={row.raw} onClose={onClose} />}
      footerNote={(result) =>
        result?.canEdit
          ? "点击会话标题或内容区可查看对话记录（只读）。重命名 / 置顶 / 删除都可以直接操作：有目录记录的扩展会话写入 codebuddy.db（沿用扩展的 revision 与写入方标记），只存在于旧版索引的会话写入历史索引与本地状态，CLI 会话写入 .jsonl 与本地状态；「迁移」会真正改写平台原始数据，把会话搬到新的工作目录（搬迁目录 / 文件 + 更新数据库工作区字段，迁移前自动备份）。会话正文内容不会被修改，彻底删除前会自动备份。"
          : "点击会话标题或内容区可查看对话记录（只读）。"
      }
      renderExtra={({ ok, reload }) =>
        migrating ? (
          <WorkspaceMigrateDialog
            key={migrating.id}
            source={source}
            session={migrating}
            onClose={() => setMigrating(null)}
            onSaved={(msg) => {
              setMigrating(null);
              ok(msg);
              void reload();
            }}
          />
        ) : null
      }
    />
  );
}

/**
 * 迁移单条会话的工作目录：真正改写平台原始数据。
 *
 * - VS Code CodeBuddy 扩展：按扩展的 `md5(normalize(fsPath))` 算出新的历史目录哈希，
 *   把会话目录整体搬到新哈希下，同步 history/index.json，并 UPDATE codebuddy.db 的
 *   workspace / workspace_key / workspace_uri / workspace_authority / workspace_display_name
 *   （沿用扩展的 revision 递增与写入方标记）。
 * - CodeBuddy CLI：把项目目录从按旧 cwd 编码的目录搬到按新 cwd 编码的目录，
 *   逐行改写 .jsonl 里内嵌的 cwd 字段，并搬走回滚与附件目录。
 *
 * 迁移前会自动备份平台数据库 / 会话文件，正文内容不会被修改。
 */
function WorkspaceMigrateDialog({
  source,
  session,
  onClose,
  onSaved,
}: {
  source: string;
  session: ToolSessionItem;
  onClose: () => void;
  onSaved: (msg: string) => void;
}) {
  const current = session.workspace ?? "";
  const [target, setTarget] = useState(current);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [probe, setProbe] = useState<WorkspaceProbeResult | null>(null);
  const [result, setResult] = useState<WorkspaceMigrateResult | null>(null);
  const probeTimer = useRef<number | null>(null);

  const next = target.trim();
  const sameAsCurrent = next !== "" && next.toLowerCase() === current.trim().toLowerCase();
  // 即使目标与当前工作目录相同也允许执行：之前迁移可能只改了记录、正文目录还留在错误的哈希目录里，
  // 后端会检测目录位置并把它搬到正确位置（真没变化时返回「无需迁移」）。
  const canRun = next !== "";

  // 目标路径变化时防抖探测（是否存在 / 是否为目录 / 是否绝对路径）。
  useEffect(() => {
    setProbe(null);
    if (probeTimer.current) window.clearTimeout(probeTimer.current);
    if (!next) return;
    probeTimer.current = window.setTimeout(() => {
      void api
        .toolSessionProbeWorkspace(next)
        .then((p) => setProbe(p))
        .catch(() => setProbe(null));
    }, 320);
    return () => {
      if (probeTimer.current) window.clearTimeout(probeTimer.current);
    };
  }, [next]);

  async function pick() {
    try {
      const picked = await open({ directory: true, multiple: false, title: "选择迁移目标工作目录" });
      if (typeof picked === "string" && picked) setTarget(picked);
    } catch (e) {
      setError(errText(e));
    }
  }

  async function run() {
    setBusy(true);
    setError(null);
    try {
      const r = await api.toolSessionMigrateWorkspace(source, session.id, next);
      setResult(r);
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  }

  // 迁移成功后展示结果详情。
  if (result) {
    const title = result.changed ? "迁移完成" : "无需迁移";
    const summary = result.changed
      ? "会话已迁移到新的工作目录，平台原始数据已同步更新。"
      : "这条会话的正文已在目标工作区目录里，本次没有搬迁任何文件（未改写原平台数据）。";
    return (
      <Modal
        open
        onClose={() => onSaved(title)}
        title={title}
        subtitle={result.changed ? "已改写平台原始数据" : "未改动平台数据"}
        width={560}
        footer={<Button onClick={() => onSaved(title)}>完成</Button>}
      >
        <div className="flex flex-col gap-3">
          <Notice tone={result.changed ? "ok" : "info"}>{summary}</Notice>
          <div className="flex flex-col gap-1.5 text-[12px]" style={{ color: "var(--muted)" }}>
            {result.from ? (
              <div className="break-all">
                <span className="font-medium" style={{ color: "var(--text)" }}>
                  原目录：
                </span>
                {result.from}
              </div>
            ) : null}
            <div className="break-all">
              <span className="font-medium" style={{ color: "var(--text)" }}>
                新目录：
              </span>
              {result.to}
            </div>
            {result.changed && result.oldDir && result.newDir ? (
              <div className="break-all">
                <span className="font-medium" style={{ color: "var(--text)" }}>
                  目录位置：
                </span>
                {result.newDir}
              </div>
            ) : null}
          </div>
          {result.steps.length > 0 ? (
            <div>
              <div className="mb-1 text-[12px] font-medium">执行步骤</div>
              <ul className="flex flex-col gap-1 text-[11.5px]" style={{ color: "var(--muted)" }}>
                {result.steps.map((s, i) => (
                  <li key={i} className="flex gap-1.5">
                    <span>·</span>
                    <span className="break-all">{s}</span>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          {result.warnings.length > 0 ? (
            <Notice tone="warn">
              <ul className="flex flex-col gap-1">
                {result.warnings.map((w, i) => (
                  <li key={i} className="break-all">
                    {w}
                  </li>
                ))}
              </ul>
            </Notice>
          ) : null}
          {result.backup ? (
            <p className="break-all text-[11px]" style={{ color: "var(--muted)" }}>
              迁移前备份：{result.backup}
            </p>
          ) : null}
        </div>
      </Modal>
    );
  }

  return (
    <Modal
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title="迁移工作目录"
      subtitle="真正改写平台原始数据，把会话迁到新的工作目录"
      width={560}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            取消
          </Button>
          <Button onClick={() => void run()} disabled={busy || !canRun}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? "迁移中…" : "开始迁移"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        {error ? <Notice tone="danger">{error}</Notice> : null}

        <Field label="当前工作目录">
          <input
            style={{ ...inputStyle, opacity: 0.85 }}
            value={current || "（无工作目录记录）"}
            readOnly
            aria-label="当前工作目录"
          />
        </Field>

        <Field
          label="迁移到"
          hint="会同步搬迁会话目录、历史索引，并更新平台的会话数据库（codebuddy.db）中记录的工作区字段"
        >
          <div className="flex items-center gap-2">
            <input
              style={{ ...inputStyle, flex: 1 }}
              value={target}
              onChange={(e) => setTarget(e.target.value)}
              placeholder="例如 E:\project\新目录"
              autoFocus
              autoComplete="off"
            />
            <Button variant="soft" onClick={() => void pick()} disabled={busy}>
              选择…
            </Button>
          </div>
        </Field>

        {next ? (
          <div className="text-[11.5px]" style={{ color: "var(--muted)" }}>
            {sameAsCurrent ? (
              "与当前工作目录相同；若之前迁移没生效（正文目录不在正确位置），仍可点「开始迁移」修复"
            ) : probe ? (
              !probe.absolute ? (
                <span style={{ color: "var(--danger, #c44)" }}>请填写绝对路径</span>
              ) : probe.exists ? (
                probe.isDir ? (
                  <span style={{ color: "var(--ok, #2a7)" }}>目标目录已存在，可直接迁入</span>
                ) : (
                  <span style={{ color: "var(--danger, #c44)" }}>该路径是一个文件，不是目录</span>
                )
              ) : (
                <span>目标目录尚不存在，迁移时将自动创建</span>
              )
            ) : (
              "正在检查目标目录…"
            )}
          </div>
        ) : null}

        <Notice tone="warn">
          这是对<strong>原平台数据</strong>的写操作：会搬迁该会话的目录 / 文件，并把平台数据库里记录的工作区路径改成新路径，
          迁移前会自动备份。迁移后原工具再次打开这条会话时，会显示并关联到新的工作目录。
        </Notice>
      </div>
    </Modal>
  );
}

/** 只读查看单条工具会话的对话内容：默认最新消息，向上滚动懒加载更早的消息。 */
function ToolSessionViewer({
  source,
  session,
  onClose,
}: {
  source: string;
  session: ToolSessionItem;
  onClose: () => void;
}) {
  const meta = [
    session.uid ? session.accountLabel : null,
    session.workspace ? `工作区 · ${session.workspace}` : null,
    session.messageCount > 0 ? `${session.messageCount} 条消息` : null,
    formatTime(session.lastMessageAt || session.createdAt),
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <Modal
      open
      onClose={onClose}
      title={
        <span className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 break-words">{session.title}</span>
          {session.type ? <Badge tone="neutral">{session.type}</Badge> : null}
          {session.model ? <Badge tone="neutral">{session.model}</Badge> : null}
        </span>
      }
      subtitle={meta}
      width={760}
      footer={
        <>
          <span className="mr-auto text-[11px]" style={{ color: "var(--muted)" }}>
            只读查看，不会修改会话内容
          </span>
          <Button variant="soft" onClick={onClose}>
            关闭
          </Button>
        </>
      }
    >
      <TranscriptViewer
        resetKey={`${source}:${session.id}`}
        load={(before) => api.toolSessionTranscript(source, session.id, before)}
        notFound={
          <Notice tone="info">
            本机没有找到这条会话的正文文件，可能已被清理或只保留了索引记录。
          </Notice>
        }
        empty={
          <Notice tone="info">
            这个会话里没有可显示的用户 / 助手消息（可能只有工具调用，或对话尚未开始）。
          </Notice>
        }
      />
    </Modal>
  );
}
