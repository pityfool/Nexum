import { useCallback, useEffect, useMemo, useState } from "react";
import {
  api,
  type AgentAccountActionResult,
  type AgentAccountItem,
  type AgentAccountsPayload,
} from "@/lib/api";
import { formatTime } from "@/lib/format";
import { Avatar, Badge, Button, Card, Field, Modal, Notice, Spinner, TextButton, inputStyle } from "./ui";
import { CaptureIcon, MoreIcon, PlusIcon, RefreshIcon, TrashIcon } from "./icons";

function errText(e: unknown): string {
  return typeof e === "string" ? e : String(e);
}

function bytesText(n: number): string {
  if (!n) return "0 B";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

function shortPath(path: string): string {
  return path.replace(/^([A-Za-z]:)[\\/]Users[\\/][^\\/]+/, "$1/…");
}

/**
 * 某个 AI 工具应用的「账号管理」：把本机当前登录 / 配置捕获为账号档案，一键切换（切换前自动备份）、
 * 重命名 / 备注、用当前状态更新快照、删除档案。与 WorkBuddy 账号页的操作习惯保持一致。
 */
export function AgentAccountsPanel({ platformId }: { platformId: string }) {
  const [data, setData] = useState<AgentAccountsPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [lastBackup, setLastBackup] = useState<string | null>(null);
  const [filesOpen, setFilesOpen] = useState(false);

  // 捕获当前账号
  const [captureOpen, setCaptureOpen] = useState(false);
  const [capName, setCapName] = useState("");
  const [capNote, setCapNote] = useState("");
  const [capError, setCapError] = useState<string | null>(null);

  // 账号详情 / 编辑
  const [detailId, setDetailId] = useState<string | null>(null);
  const [editName, setEditName] = useState("");
  const [editNote, setEditNote] = useState("");
  const [editError, setEditError] = useState<string | null>(null);

  // 二次确认弹窗
  const [pendingSwitch, setPendingSwitch] = useState<AgentAccountItem | null>(null);
  const [pendingDelete, setPendingDelete] = useState<AgentAccountItem | null>(null);
  const [pendingRecapture, setPendingRecapture] = useState<AgentAccountItem | null>(null);

  const reload = useCallback(async () => {
    setLoading(true);
    try {
      const r = await api.agentAccountsList(platformId);
      setData(r);
      setError(null);
    } catch (e) {
      setError(errText(e));
      setData(null);
    } finally {
      setLoading(false);
    }
  }, [platformId]);

  useEffect(() => {
    setData(null);
    setHint(null);
    setError(null);
    setLastBackup(null);
    setCaptureOpen(false);
    setDetailId(null);
    setPendingSwitch(null);
    setPendingDelete(null);
    setPendingRecapture(null);
    setFilesOpen(false);
    void reload();
  }, [reload]);

  const accounts = useMemo(() => data?.accounts ?? [], [data]);
  const current = useMemo(
    () => accounts.find((a) => a.isCurrent) ?? null,
    [accounts]
  );
  const detail = useMemo(
    () => accounts.find((a) => a.id === detailId) ?? null,
    [accounts, detailId]
  );
  const liveEntries = useMemo(() => data?.entries ?? [], [data]);
  const existingEntries = useMemo(
    () => liveEntries.filter((e) => e.exists),
    [liveEntries]
  );
  const total = accounts.length;
  const canCapture = !!data?.hasLiveConfig;

  const apply = useCallback((res: AgentAccountActionResult) => {
    setData(res.payload);
    setHint(res.message);
    setError(null);
    setLastBackup(res.backup ?? null);
  }, []);

  function fail(e: unknown) {
    setError(errText(e));
    setHint(null);
  }

  function openCapture() {
    setCapName("");
    setCapNote("");
    setCapError(null);
    setCaptureOpen(true);
  }

  function openDetail(acc: AgentAccountItem) {
    setDetailId(acc.id);
    setEditName(acc.name);
    setEditNote(acc.note);
    setEditError(null);
  }

  async function doCapture() {
    if (!data) return;
    setBusy(true);
    setCapError(null);
    try {
      const res = await api.agentAccountCapture(platformId, capName.trim(), capNote.trim());
      apply(res);
      setCaptureOpen(false);
    } catch (e) {
      setCapError(errText(e));
    } finally {
      setBusy(false);
    }
  }

  async function doSwitch() {
    if (!pendingSwitch) return;
    setBusy(true);
    try {
      const res = await api.agentAccountSwitch(platformId, pendingSwitch.id);
      apply(res);
      setPendingSwitch(null);
    } catch (e) {
      fail(e);
      setPendingSwitch(null);
    } finally {
      setBusy(false);
    }
  }

  async function doSaveDetail() {
    if (!detail) return;
    setBusy(true);
    setEditError(null);
    try {
      const trimmed = editName.trim();
      if (!trimmed) {
        setEditError("账号名称不能为空");
        return;
      }
      const res = await api.agentAccountUpdate(platformId, detail.id, {
        name: trimmed,
        note: editNote.trim(),
      });
      apply(res);
    } catch (e) {
      setEditError(errText(e));
    } finally {
      setBusy(false);
    }
  }

  async function doRecapture() {
    if (!pendingRecapture) return;
    setBusy(true);
    try {
      const res = await api.agentAccountRecapture(platformId, pendingRecapture.id);
      apply(res);
      setPendingRecapture(null);
    } catch (e) {
      fail(e);
      setPendingRecapture(null);
    } finally {
      setBusy(false);
    }
  }

  async function doRemove() {
    if (!pendingDelete) return;
    setBusy(true);
    try {
      const res = await api.agentAccountRemove(platformId, pendingDelete.id);
      apply(res);
      if (detailId === pendingDelete.id) setDetailId(null);
      setPendingDelete(null);
    } catch (e) {
      fail(e);
      setPendingDelete(null);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <Card className="flex flex-col gap-4">
        {/* 标题 + 操作 */}
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <h2 className="text-[14px] font-semibold">我的账号</h2>
            <Badge tone="neutral">{total} 个</Badge>
            <span className="hidden text-[11.5px] sm:inline" style={{ color: "var(--muted)" }}>
              · 凭据仅保存在本机，不会上传
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              size="md"
              onClick={openCapture}
              disabled={busy || loading || !canCapture}
              title={canCapture ? undefined : "未检测到本机账号文件，请先登录或配置该工具"}
            >
              <PlusIcon size={15} />
              捕获当前账号
            </Button>
            <button
              type="button"
              onClick={() => void reload()}
              disabled={busy || loading}
              title="刷新"
              aria-label="刷新"
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg border transition-colors disabled:opacity-40"
              style={{ borderColor: "var(--border)", color: "var(--muted)", background: "var(--panel-2)" }}
            >
              <RefreshIcon size={15} className={loading ? "animate-spin" : undefined} />
            </button>
          </div>
        </div>

        {/* 本机当前状态概览 */}
        {data ? (
          <div
            className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11.5px]"
            style={{ color: "var(--muted)" }}
          >
            <span className="inline-flex items-center gap-1.5">
              本机当前状态：
              <span style={{ color: current ? "var(--text)" : "var(--muted)" }}>
                {current
                  ? current.name
                  : data.hasLiveConfig
                  ? "尚未保存为账号"
                  : "未检测到账号文件"}
              </span>
            </span>
            {current ? (
              <Badge tone="ok" dot>
                当前使用
              </Badge>
            ) : null}
            {data.hasLiveConfig && !current ? (
              <span>· 可点「捕获当前账号」另存，或在账号详情里用「用当前状态更新」</span>
            ) : null}
          </div>
        ) : null}

        {/* 还没有账号 */}
        {!loading && data && total === 0 ? (
          <div
            className="flex flex-col items-center gap-2 rounded-2xl border border-dashed px-4 py-10 text-center"
            style={{ borderColor: "var(--border)" }}
          >
            <div
              className="flex h-12 w-12 items-center justify-center rounded-2xl text-white"
              style={{ background: "var(--brand-grad)", opacity: 0.9 }}
            >
              <CaptureIcon size={22} />
            </div>
            <p className="mt-1 text-[13.5px] font-medium">还没有保存这个工具的账号</p>
            <p className="max-w-[440px] text-[12px] leading-relaxed" style={{ color: "var(--muted)" }}>
              {canCapture
                ? "把本机已登录或配置好的状态捕获为账号档案，之后即可一键切换；切换前会自动备份当前配置。"
                : "还没有检测到本机账号文件。请先在本机登录或配置该工具，再回来点「捕获当前账号」。"}
            </p>
            <div className="mt-2">
              <Button size="sm" onClick={openCapture} disabled={busy || !canCapture}>
                <PlusIcon size={14} />
                捕获当前账号
              </Button>
            </div>
          </div>
        ) : null}

        {loading && !data ? (
          <div className="flex items-center justify-center gap-2 py-10 text-[12px]" style={{ color: "var(--muted)" }}>
            <Spinner size={16} />
            正在读取账号信息…
          </div>
        ) : null}

        {/* 账号列表 */}
        {accounts.length > 0 ? (
          <div className="flex flex-col gap-2">
            {accounts.map((a) => (
              <div
                key={a.id}
                className="flex items-center gap-3 rounded-2xl border px-3.5 py-3 transition-all"
                style={{
                  borderColor: a.isCurrent ? "var(--brand-border)" : "var(--border)",
                  background: a.isCurrent ? "var(--brand-soft)" : "var(--panel-2)",
                }}
              >
                <button
                  type="button"
                  className="flex min-w-0 flex-1 items-center gap-3 text-left"
                  onClick={() => openDetail(a)}
                  title="查看账号详情"
                >
                  <Avatar label={a.name} size={38} active={a.isCurrent} />
                  <span className="min-w-0 flex-1">
                    <span className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-[13.5px] font-medium">{a.name}</span>
                      {a.isCurrent ? (
                        <Badge tone="ok" dot>
                          当前使用
                        </Badge>
                      ) : null}
                    </span>
                    <span
                      className="mt-1 flex flex-wrap items-center gap-x-1.5 truncate text-[11.5px]"
                      style={{ color: "var(--muted)" }}
                    >
                      <span className="truncate">
                        {a.summary || `${a.files.length} 个配置文件`}
                      </span>
                      {a.note ? <span className="shrink-0">· {a.note}</span> : null}
                      <span className="shrink-0">
                        · {a.files.length} 个文件
                        {a.updatedAt ? ` · 更新于 ${formatTime(a.updatedAt)}` : ""}
                      </span>
                    </span>
                  </span>
                </button>

                <div className="flex shrink-0 items-center gap-1">
                  {a.isCurrent ? null : (
                    <Button
                      size="sm"
                      variant="soft"
                      onClick={() => setPendingSwitch(a)}
                      disabled={busy}
                    >
                      切换
                    </Button>
                  )}
                  <button
                    type="button"
                    className="flex h-8 w-8 items-center justify-center rounded-lg transition-colors hover:bg-[var(--panel)]"
                    style={{ color: "var(--muted)" }}
                    title="账号详情"
                    onClick={() => openDetail(a)}
                  >
                    <MoreIcon size={17} />
                  </button>
                </div>
              </div>
            ))}
          </div>
        ) : null}

        {/* 操作结果 */}
        {hint ? (
          <Notice tone="ok">
            <div className="flex flex-wrap items-center gap-2">
              <span className="min-w-0 flex-1">{hint}</span>
              {lastBackup ? (
                <span className="shrink-0">
                  <TextButton tone="accent" onClick={() => void api.openBackupPath(lastBackup)}>
                    打开备份目录
                  </TextButton>
                </span>
              ) : null}
            </div>
          </Notice>
        ) : null}
        {error ? <Notice tone="danger">{error}</Notice> : null}
      </Card>

      {/* 本机账号文件与说明 */}
      {data ? (
        <Card className="flex flex-col gap-3">
          <div className="flex items-center justify-between gap-2">
            <div className="text-[13px] font-semibold">本机账号文件</div>
            <TextButton onClick={() => setFilesOpen((v) => !v)}>
              {filesOpen ? "收起" : `展开（${existingEntries.length} / ${liveEntries.length} 个存在）`}
            </TextButton>
          </div>
          {filesOpen ? (
            <>
              <div className="flex flex-col gap-1.5">
                {liveEntries.map((e) => (
                  <div key={e.key} className="flex items-start justify-between gap-3 text-[11.5px]">
                    <span
                      className="min-w-0 break-all font-mono"
                      style={{ color: e.exists ? "var(--text)" : "var(--muted)" }}
                    >
                      {shortPath(e.path)}
                    </span>
                    <Badge tone={e.exists ? "ok" : "neutral"}>{e.exists ? "存在" : "未生成"}</Badge>
                  </div>
                ))}
              </div>
              <div
                className="text-[11px] leading-relaxed"
                style={{ color: "var(--muted)" }}
              >
                状态文件：<span className="font-mono break-all">{shortPath(data.stateFile)}</span>
                <br />
                快照目录：<span className="font-mono break-all">{shortPath(data.snapshotRoot)}</span>
              </div>
            </>
          ) : null}
          {data.notes.length > 0 ? (
            <div
              className="flex flex-col gap-1.5 border-t pt-3 text-[11.5px] leading-relaxed"
              style={{ borderColor: "var(--border)", color: "var(--muted)" }}
            >
              {data.notes.map((n, i) => (
                <div key={i} className="flex gap-1.5">
                  <span className="shrink-0">·</span>
                  <span className="min-w-0 break-words">{n}</span>
                </div>
              ))}
            </div>
          ) : null}
        </Card>
      ) : null}

      {/* ============ 捕获当前账号 ============ */}
      <Modal
        open={captureOpen}
        onClose={() => !busy && setCaptureOpen(false)}
        title="捕获当前账号"
        subtitle="把本机此刻的账号配置保存为可切换的账号档案"
        width={500}
        dismissible={!busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setCaptureOpen(false)} disabled={busy}>
              取消
            </Button>
            <Button onClick={() => void doCapture()} disabled={busy || existingEntries.length === 0}>
              {busy ? <Spinner size={13} /> : <CaptureIcon size={14} />}
              捕获并保存
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-3">
          {capError ? <Notice tone="danger">{capError}</Notice> : null}
          <Field
            label="账号名称"
            hint="留空会自动使用识别到的邮箱 / 登录名；没有则命名为「账号 N」"
          >
            <input
              value={capName}
              onChange={(e) => setCapName(e.target.value)}
              placeholder="例如：公司中转 / 个人订阅 / 主账号"
              style={inputStyle}
              maxLength={60}
              autoFocus
            />
          </Field>
          <Field label="备注（可选）">
            <input
              value={capNote}
              onChange={(e) => setCapNote(e.target.value)}
              placeholder="例如：套餐、用途、到期时间"
              style={inputStyle}
              maxLength={120}
            />
          </Field>
          <div
            className="rounded-xl border p-3"
            style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
          >
            <div className="text-[12px] font-medium">
              将保存以下本机文件（{existingEntries.length} 个）
            </div>
            <div className="mt-2 flex flex-col gap-1.5">
              {existingEntries.map((e) => (
                <div key={e.key} className="break-all font-mono text-[11px]" style={{ color: "var(--muted)" }}>
                  {shortPath(e.path)}
                </div>
              ))}
            </div>
            <div className="mt-2 text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
              文件内容按原样保存到本机 ~/.nexum 下的账号快照目录，不上传、不联网；列表里只显示脱敏摘要。
            </div>
          </div>
        </div>
      </Modal>

      {/* ============ 切换账号确认 ============ */}
      <Modal
        open={!!pendingSwitch}
        onClose={() => !busy && setPendingSwitch(null)}
        title="切换账号"
        subtitle={pendingSwitch ? `切换到「${pendingSwitch.name}」` : undefined}
        width={520}
        dismissible={!busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setPendingSwitch(null)} disabled={busy}>
              取消
            </Button>
            <Button onClick={() => void doSwitch()} disabled={busy}>
              {busy ? <Spinner size={13} /> : null}
              确认切换
            </Button>
          </>
        }
      >
        {pendingSwitch ? (
          <div className="flex flex-col gap-3">
            <Notice tone="warn">
              切换会先备份本机当前账号文件，再整体写回该档案保存的配置文件；不会改动会话记录。若该工具正在运行，切换后请重启工具。
            </Notice>
            <div className="flex flex-col gap-1 text-[12px]">
              <div className="flex items-start justify-between gap-3">
                <span style={{ color: "var(--muted)" }}>账号</span>
                <span className="text-right font-medium">{pendingSwitch.name}</span>
              </div>
              {pendingSwitch.summary ? (
                <div className="flex items-start justify-between gap-3">
                  <span style={{ color: "var(--muted)" }}>摘要</span>
                  <span className="text-right break-all">{pendingSwitch.summary}</span>
                </div>
              ) : null}
              {pendingSwitch.note ? (
                <div className="flex items-start justify-between gap-3">
                  <span style={{ color: "var(--muted)" }}>备注</span>
                  <span className="text-right break-all">{pendingSwitch.note}</span>
                </div>
              ) : null}
              <div className="flex items-start justify-between gap-3">
                <span style={{ color: "var(--muted)" }}>保存时间</span>
                <span className="text-right">{formatTime(pendingSwitch.updatedAt)}</span>
              </div>
            </div>
            <div
              className="rounded-xl border p-3"
              style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
            >
              <div className="text-[12px] font-medium">将写回的文件（{pendingSwitch.files.length} 个）</div>
              <div className="mt-2 flex flex-col gap-1.5">
                {pendingSwitch.files.map((f) => (
                  <div key={f.key} className="flex items-start justify-between gap-3 text-[11.5px]">
                    <span className="min-w-0 break-all font-mono">{shortPath(f.path)}</span>
                    <span className="shrink-0" style={{ color: "var(--muted)" }}>
                      {bytesText(f.size)}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          </div>
        ) : null}
      </Modal>

      {/* ============ 账号详情 / 编辑 ============ */}
      <Modal
        open={!!detail}
        onClose={() => !busy && setDetailId(null)}
        title="账号详情"
        subtitle={detail ? detail.id : undefined}
        width={540}
        dismissible={!busy}
        footer={
          detail ? (
            <>
              <span className="mr-auto">
                <Button
                  variant="ghost"
                  onClick={() => setPendingDelete(detail)}
                  disabled={busy}
                  title="删除账号档案"
                >
                  <TrashIcon size={14} />
                  删除
                </Button>
              </span>
              <Button
                variant="soft"
                onClick={() => setPendingRecapture(detail)}
                disabled={busy || !canCapture}
                title={canCapture ? "用本机当前登录 / 配置覆盖这个账号的快照" : "未检测到本机账号文件"}
              >
                用当前状态更新
              </Button>
              <Button onClick={() => void doSaveDetail()} disabled={busy}>
                {busy ? <Spinner size={13} /> : null}
                保存修改
              </Button>
            </>
          ) : null
        }
      >
        {detail ? (
          <div className="flex flex-col gap-3">
            {editError ? <Notice tone="danger">{editError}</Notice> : null}
            {detail.isCurrent ? (
              <Notice tone="ok">本机当前登录 / 配置与该账号快照完全一致。</Notice>
            ) : (
              <Notice tone="info">
                本机当前状态与该账号快照不一致；切换到该账号会写回下面的配置文件（写回前自动备份当前文件）。
              </Notice>
            )}
            <Field label="账号名称">
              <input
                value={editName}
                onChange={(e) => setEditName(e.target.value)}
                style={inputStyle}
                maxLength={60}
              />
            </Field>
            <Field label="备注">
              <input
                value={editNote}
                onChange={(e) => setEditNote(e.target.value)}
                placeholder="例如：套餐、用途、到期时间"
                style={inputStyle}
                maxLength={120}
              />
            </Field>
            <div className="flex flex-col gap-1 text-[12px]">
              {detail.summary ? (
                <div className="flex items-start justify-between gap-3">
                  <span style={{ color: "var(--muted)" }}>摘要</span>
                  <span className="text-right break-all">{detail.summary}</span>
                </div>
              ) : null}
              <div className="flex items-start justify-between gap-3">
                <span style={{ color: "var(--muted)" }}>捕获时间</span>
                <span className="text-right">{formatTime(detail.createdAt)}</span>
              </div>
              <div className="flex items-start justify-between gap-3">
                <span style={{ color: "var(--muted)" }}>最近更新</span>
                <span className="text-right">{formatTime(detail.updatedAt)}</span>
              </div>
            </div>
            <div
              className="rounded-xl border p-3"
              style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
            >
              <div className="text-[12px] font-medium">快照内文件（{detail.files.length} 个）</div>
              <div className="mt-2 flex flex-col gap-1.5">
                {detail.files.map((f) => (
                  <div key={f.key} className="flex items-start justify-between gap-3 text-[11.5px]">
                    <span className="min-w-0 break-all font-mono">{shortPath(f.path)}</span>
                    <span className="shrink-0" style={{ color: "var(--muted)" }}>
                      {bytesText(f.size)}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          </div>
        ) : null}
      </Modal>

      {/* ============ 用当前状态更新快照确认 ============ */}
      <Modal
        open={!!pendingRecapture}
        onClose={() => !busy && setPendingRecapture(null)}
        title="用当前状态更新快照"
        subtitle={pendingRecapture ? `更新账号「${pendingRecapture.name}」` : undefined}
        width={460}
        dismissible={!busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setPendingRecapture(null)} disabled={busy}>
              取消
            </Button>
            <Button onClick={() => void doRecapture()} disabled={busy}>
              {busy ? <Spinner size={13} /> : <RefreshIcon size={14} />}
              更新快照
            </Button>
          </>
        }
      >
        <Notice tone="warn">
          将用本机此刻的账号文件覆盖该账号之前保存的快照（名称与备注保留，旧快照不可恢复）。适用于本机令牌刷新或配置调整之后。
        </Notice>
      </Modal>

      {/* ============ 删除账号确认 ============ */}
      <Modal
        open={!!pendingDelete}
        onClose={() => !busy && setPendingDelete(null)}
        title="删除账号档案"
        subtitle={pendingDelete ? `删除「${pendingDelete.name}」` : undefined}
        width={440}
        dismissible={!busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setPendingDelete(null)} disabled={busy}>
              取消
            </Button>
            <Button variant="danger" onClick={() => void doRemove()} disabled={busy}>
              {busy ? <Spinner size={13} /> : null}
              确认删除
            </Button>
          </>
        }
      >
        <Notice tone="warn">
          只会删除 Nexum 保存的这份账号快照，不会改动本机当前的登录 / 配置文件；删除后该档案不可恢复。
        </Notice>
      </Modal>
    </>
  );
}
