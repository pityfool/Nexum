import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  type AgentAccountActionResult,
  type AgentAccountItem,
  type AgentAccountsPayload,
  type ProbeResult,
} from "@/lib/api";
import { createAgentAccountAdapter } from "@/lib/adapters/agentAccountAdapter";
import type { AccountRow } from "@/lib/adapters/types";
import { credentialNotice, credentialStatusText, probeLine, probeTone } from "@/lib/credential";
import { supportsOAuth2Login } from "@/lib/platformManifest";
import { bytesText, errText, formatTime, shortPath } from "@/lib/format";
import { useFeedback } from "@/lib/hooks";
import { AccountsView, type AccountsViewHelpers } from "./AccountsView";
import { OAuth2LoginDialog } from "./OAuth2LoginDialog";
import { CaptureIcon, GlobeIcon, RefreshIcon, TrashIcon } from "./icons";
import { Badge, Button, Card, Field, Modal, Notice, OptionCard, Spinner, TextButton, inputStyle } from "./ui";

/**
 * 某个 AI 工具应用的「账号管理」：把本机当前登录 / 配置捕获为账号档案，一键切换（切换前自动备份）、
 * 重命名 / 备注、用当前状态更新快照、删除档案。与 WorkBuddy 账号页共用同一套账号卡布局。
 */
export function AgentAccountsPanel({ platformId }: { platformId: string }) {
  const fb = useFeedback();
  const { ok, fail, clear, setError } = fb;
  const [data, setData] = useState<AgentAccountsPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [lastBackup, setLastBackup] = useState<string | null>(null);
  const [filesOpen, setFilesOpen] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const [oauth2Open, setOauth2Open] = useState(false);
  // 仅已完成 OAuth 2.0 登录（内置公开客户端 + 原生凭据写回）的平台展示入口
  const oauth2Available = supportsOAuth2Login(platformId);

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
  // 行内「刷新 Token」的最近一次联网校验结果（按账号 id）
  const [probeResults, setProbeResults] = useState<Record<string, ProbeResult>>({});

  // 二次确认弹窗
  const [pendingSwitch, setPendingSwitch] = useState<AgentAccountItem | null>(null);
  const [pendingDelete, setPendingDelete] = useState<AgentAccountItem | null>(null);
  const [pendingRecapture, setPendingRecapture] = useState<AgentAccountItem | null>(null);

  const seq = useRef(0);

  const reload = useCallback(async () => {
    const my = ++seq.current;
    setLoading(true);
    try {
      const r = await api.agentAccountsList(platformId);
      if (my !== seq.current) return;
      setData(r);
      setError(null);
    } catch (e) {
      if (my !== seq.current) return;
      fail(e);
      setData(null);
    } finally {
      if (my === seq.current) setLoading(false);
    }
  }, [platformId, fail, setError]);

  useEffect(() => {
    setData(null);
    clear();
    setLastBackup(null);
    setCaptureOpen(false);
    setDetailId(null);
    setPendingSwitch(null);
    setPendingDelete(null);
    setPendingRecapture(null);
    setFilesOpen(false);
    setAddOpen(false);
    setOauth2Open(false);
    setProbeResults({});
    void reload();
  }, [reload, clear]);

  // 账号数据变化（捕获 / 切换 / 更新快照 / 删除）后，旧的联网校验结果不再可信。
  useEffect(() => {
    setProbeResults((prev) => (Object.keys(prev).length > 0 ? {} : prev));
  }, [data]);

  const adapter = useMemo(
    () => createAgentAccountAdapter(data, { oauth2: oauth2Available, probeResults }),
    [data, oauth2Available, probeResults]
  );

  const accounts = useMemo(() => data?.accounts ?? [], [data]);
  const detail = useMemo(() => accounts.find((a) => a.id === detailId) ?? null, [accounts, detailId]);
  const detailCredentialNotice = detail ? credentialNotice(detail.credential) : null;
  const switchCredentialNotice = pendingSwitch ? credentialNotice(pendingSwitch.credential) : null;
  const liveEntries = useMemo(() => data?.entries ?? [], [data]);
  const existingEntries = useMemo(() => liveEntries.filter((e) => e.exists), [liveEntries]);
  const canCapture = !!data?.hasLiveConfig;

  const apply = useCallback(
    (res: AgentAccountActionResult) => {
      setData(res.payload);
      ok(res.message);
      setLastBackup(res.backup ?? null);
    },
    [ok]
  );

  function openCapture() {
    setCapName("");
    setCapNote("");
    setCapError(null);
    setCaptureOpen(true);
  }

  // 与 WorkBuddy 一致：支持 OAuth 2.0 登录的平台先打开「添加账号」方式选择，
  // 由用户选 OAuth 2.0 登录或捕获当前账号；其余平台保持直接打开捕获弹窗。
  function openAdd() {
    if (oauth2Available) {
      setAddOpen(true);
      return;
    }
    openCapture();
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
      setAddOpen(false);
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

  /** 列表行内「刷新 Token」：向平台官方接口重新校验该账号快照里的令牌是否仍有效。 */
  async function doRefreshToken(row: AccountRow<AgentAccountItem>, h: AccountsViewHelpers) {
    try {
      if (data?.probeSupported) {
        const res = await api.agentAccountProbe(platformId, row.raw.id);
        setProbeResults((prev) => ({ ...prev, [row.raw.id]: res }));
        h.notify(probeTone(res), `${row.name}：${probeLine(res)}`);
      } else {
        // 该平台没有内置校验端点：重新读取快照按本机时间判断一次。
        await reload();
        h.notify("info", `${row.name}：该平台不支持联网校验，已按本机时间重新检查凭据状态`);
      }
    } catch (e) {
      h.notify("danger", errText(e));
    }
  }

  return (
    <AccountsView
      adapter={adapter}
      busy={busy}
      loading={loading}
      feedback={fb}
      onPrimaryAction={openAdd}
      onSecondaryAction={(key) => {
        if (key === "refresh") void reload();
      }}
      onSwitch={(row) => setPendingSwitch(row.raw)}
      onOpenDetail={(row) => openDetail(row.raw)}
      onRefreshToken={(row, h) => void doRefreshToken(row, h)}
      hintAction={
        lastBackup ? (
          <TextButton tone="accent" onClick={() => void api.openBackupPath(lastBackup)}>
            打开备份目录
          </TextButton>
        ) : null
      }
      renderAfter={() =>
        data ? (
          /* 本机账号文件与说明 */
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
                <div className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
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
        ) : null
      }
      renderExtra={() => (
        <>
          {/* ============ 添加账号（方式选择，与 WorkBuddy 同一入口模式） ============ */}
          {oauth2Available ? (
            <Modal
              open={addOpen && !oauth2Open && !captureOpen}
              onClose={() => setAddOpen(false)}
              title="添加账号"
              subtitle="选择一种方式，把账号加入本机账号库"
              width={488}
              dismissible={!busy}
            >
              <div className="flex flex-col gap-2.5">
                <OptionCard
                  icon={<GlobeIcon size={20} />}
                  title="OAuth 2.0 登录"
                  desc="打开浏览器完成标准授权码 + PKCE 登录，自动写回凭据并保存账号"
                  badge={<Badge tone="accent">推荐</Badge>}
                  onClick={() => setOauth2Open(true)}
                />
                <OptionCard
                  icon={<CaptureIcon size={20} />}
                  title="捕获当前账号"
                  desc="把本机此刻的账号配置保存为可切换的账号档案"
                  disabled={existingEntries.length === 0}
                  disabledReason="未检测到本机账号文件，请先登录或配置该工具"
                  onClick={openCapture}
                />
              </div>
            </Modal>
          ) : null}

          {oauth2Available ? (
            <OAuth2LoginDialog
              open={oauth2Open}
              platform={platformId}
              onClose={() => setOauth2Open(false)}
              onDone={() => {
                setAddOpen(false);
                void reload();
              }}
            />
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
                    <div
                      key={e.key}
                      className="break-all font-mono text-[11px]"
                      style={{ color: "var(--muted)" }}
                    >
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
                    <span style={{ color: "var(--muted)" }}>凭据状态</span>
                    <span className="text-right">{credentialStatusText(pendingSwitch.credential)}</span>
                  </div>
                  <div className="flex items-start justify-between gap-3">
                    <span style={{ color: "var(--muted)" }}>保存时间</span>
                    <span className="text-right">{formatTime(pendingSwitch.updatedAt)}</span>
                  </div>
                </div>
                {switchCredentialNotice ? (
                  <Notice tone={switchCredentialNotice.tone}>
                    {switchCredentialNotice.text}重新登录后点「用当前状态更新」即可刷新该账号快照。
                  </Notice>
                ) : null}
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
            subtitle={detail ? detail.summary || `${detail.files.length} 个配置文件` : undefined}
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
                {detailCredentialNotice ? (
                  <Notice tone={detailCredentialNotice.tone}>
                    {detailCredentialNotice.text}重新登录后点「用当前状态更新」即可刷新该账号快照。
                  </Notice>
                ) : null}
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
                    <span style={{ color: "var(--muted)" }}>凭据状态</span>
                    <span className="text-right">{credentialStatusText(detail.credential)}</span>
                  </div>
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
      )}
    />
  );
}
