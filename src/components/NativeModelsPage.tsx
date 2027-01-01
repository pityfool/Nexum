import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  type ModelTestResult,
  type NativeModelDraft,
  type NativeModelItem,
  type NativeModelsPayload,
} from "@/lib/api";
import { errText, shortPath } from "@/lib/format";
import { Badge, Button, Card, Field, Mono, Modal, Notice, Spinner, TextButton, inputStyle } from "./ui";
import { PlusIcon, TrashIcon } from "./icons";

type TestState = { kind: "pending" } | { kind: "ok" | "error"; text: string };

interface FormState {
  id: string;
  name: string;
  provider: string;
  url: string;
  apiKey: string;
  clearApiKey: boolean;
  protocol: string;
}

function emptyForm(defaultProvider = ""): FormState {
  return {
    id: "",
    name: "",
    provider: defaultProvider,
    url: "",
    apiKey: "",
    clearApiKey: false,
    protocol: "",
  };
}

function formFromModel(m: NativeModelItem): FormState {
  return {
    id: m.id,
    name: m.name,
    provider: m.provider,
    url: m.url,
    apiKey: "",
    clearApiKey: false,
    protocol: m.protocol,
  };
}

/** 全平台原生模型管理：直接读写各 CLI / Agent 自己的配置文件。 */
export function NativeModelsPage({ platform, productName }: { platform: string; productName: string }) {
  const [data, setData] = useState<NativeModelsPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [batchBusy, setBatchBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [backup, setBackup] = useState<string | null>(null);
  const [tests, setTests] = useState<Record<string, TestState>>({});
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false);

  const [editOpen, setEditOpen] = useState(false);
  const [editing, setEditing] = useState<NativeModelItem | null>(null);
  const [form, setForm] = useState<FormState>(emptyForm());
  const [formError, setFormError] = useState<string | null>(null);

  const seq = useRef(0);

  const reload = useCallback(async () => {
    const my = ++seq.current;
    setLoading(true);
    setError(null);
    setData(null);
    try {
      const r = await api.nativePlatformModelsList(platform);
      if (my !== seq.current) return;
      setData(r);
      setSelected((prev) => new Set([...prev].filter((id) => r.models.some((m) => m.id === id))));
    } catch (e) {
      if (my !== seq.current) return;
      setError(errText(e));
      setData(null);
    } finally {
      if (my === seq.current) setLoading(false);
    }
  }, [platform]);

  useEffect(() => {
    setHint(null);
    setBackup(null);
    setTests({});
    setEditOpen(false);
    setBatchDeleteOpen(false);
    setSelected(new Set());
    void reload();
  }, [reload]);

  const models = useMemo(() => data?.models ?? [], [data]);
  const selectedModels = useMemo(() => models.filter((m) => selected.has(m.id)), [models, selected]);
  const allSelected = models.length > 0 && selected.size === models.length;

  function applyMutation(res: {
    message: string;
    backup: string | null;
    payload: NativeModelsPayload;
  }) {
    seq.current += 1;
    setData(res.payload);
    setSelected(new Set());
    setBatchDeleteOpen(false);
    setHint(res.message);
    setError(null);
    setBackup(res.backup);
  }

  function toggleSelected(id: string) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function toggleSelectAll() {
    setSelected(allSelected ? new Set() : new Set(models.map((m) => m.id)));
  }

  function openCreate() {
    setEditing(null);
    setForm(emptyForm());
    setFormError(null);
    setEditOpen(true);
  }

  function openEdit(m: NativeModelItem) {
    setEditing(m);
    setForm(formFromModel(m));
    setFormError(null);
    setEditOpen(true);
  }

  function buildDraft(): NativeModelDraft | { error: string } {
    const id = form.id.trim();
    if (!id) return { error: "模型标识不能为空" };
    if (form.provider.trim() && !id.includes("/") && id !== form.provider.trim()) {
      return { error: "模型标识应为「提供方/模型 ID」格式" };
    }
    if (form.url.trim() && !/^https?:\/\//i.test(form.url.trim())) {
      return { error: "接口地址仅支持 HTTP 或 HTTPS" };
    }
    const draft: NativeModelDraft = {
      id,
      name: form.name.trim(),
      provider: form.provider.trim(),
      url: form.url.trim(),
      protocol: form.protocol.trim(),
    };
    if (form.clearApiKey) draft.clearApiKey = true;
    else if (form.apiKey.trim()) draft.apiKey = form.apiKey.trim();
    return draft;
  }

  async function saveModel() {
    const built = buildDraft();
    if ("error" in built) {
      setFormError(built.error);
      return;
    }
    setBusy(true);
    setFormError(null);
    try {
      const res = await api.nativePlatformModelsSave(platform, built, editing?.id ?? null);
      applyMutation(res);
      setEditOpen(false);
    } catch (e) {
      setFormError(errText(e));
    } finally {
      setBusy(false);
    }
  }

  async function batchDeleteModels() {
    if (selectedModels.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const res = await api.nativePlatformModelsBatchDelete(
        platform,
        selectedModels.map((m) => m.id)
      );
      applyMutation(res);
    } catch (e) {
      setError(errText(e));
      setBatchDeleteOpen(false);
    } finally {
      setBusy(false);
    }
  }

  async function testModel(m: NativeModelItem) {
    setTests((t) => ({ ...t, [m.id]: { kind: "pending" } }));
    try {
      const r: ModelTestResult = await api.nativePlatformModelsTest(platform, m.id, m.url, m.protocol);
      const text = `连通正常 · ${r.latencyMs} ms${r.reply ? ` · 回复：${r.reply}` : ""}${
        r.note ? ` · ${r.note}` : ""
      }`;
      setTests((t) => ({ ...t, [m.id]: { kind: "ok", text } }));
    } catch (e) {
      setTests((t) => ({ ...t, [m.id]: { kind: "error", text: errText(e) } }));
    }
  }

  async function batchTestModels() {
    const chosen = selectedModels.filter((m) => m.url);
    if (chosen.length === 0) {
      setError("所选模型均未设置接口地址，无法测试");
      return;
    }
    setBatchBusy(true);
    setError(null);
    for (const m of chosen) {
      await testModel(m);
    }
    setBatchBusy(false);
    setHint(`已测试 ${chosen.length} 个模型，结果见各模型卡片`);
  }

  return (
    <div className="flex flex-col gap-3.5">
      <Card className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            {models.length > 0 ? (
              <label className="flex cursor-pointer items-center gap-1.5 text-[11.5px]">
                <input type="checkbox" checked={allSelected} onChange={toggleSelectAll} />
                全选
              </label>
            ) : null}
            {selectedModels.length > 0 ? (
              <Badge tone="accent">已选 {selectedModels.length} 个</Badge>
            ) : null}
            <Badge tone="neutral">共 {data?.count ?? 0} 个模型</Badge>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {selectedModels.length > 0 ? (
              <>
                <TextButton onClick={toggleSelectAll}>
                  {allSelected ? "取消全选" : "全选"}
                </TextButton>
                <Button
                  variant="soft"
                  size="sm"
                  onClick={() => void batchTestModels()}
                  disabled={batchBusy}
                >
                  {batchBusy ? <Spinner size={13} /> : null}
                  {batchBusy ? "测试中…" : `批量测试连接（${selectedModels.length}）`}
                </Button>
                <Button variant="soft" size="sm" onClick={() => setBatchDeleteOpen(true)}>
                  <TrashIcon size={13} />
                  批量删除（{selectedModels.length}）
                </Button>
              </>
            ) : null}
            <TextButton onClick={() => void reload()} disabled={loading}>
              刷新
            </TextButton>
            <Button size="sm" onClick={openCreate}>
              <PlusIcon size={13} />
              新增模型
            </Button>
          </div>
        </div>
        <div className="flex flex-col gap-1 text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
          <span>
            原生配置文件：<span className="font-mono break-all">{data ? shortPath(data.file) : "…"}</span>
          </span>
          <span>
            {data?.note || `直接读写 ${productName} 的模型配置；写入前按「操作前自动备份」开关自动备份。`}
          </span>
        </div>
      </Card>

      {error ? <Notice tone="danger">{error}</Notice> : null}
      {hint ? (
        <Notice tone="ok">
          <div className="flex flex-wrap items-center gap-2">
            <span>{hint}</span>
            {backup ? (
              <TextButton tone="accent" onClick={() => void api.openBackupPath(backup)}>
                打开备份目录
              </TextButton>
            ) : null}
          </div>
        </Notice>
      ) : null}

      {loading && !data ? (
        <Card className="flex items-center justify-center gap-2 py-10 text-[12.5px]">
          <Spinner size={16} />
          正在读取原生配置…
        </Card>
      ) : null}

      {data && models.length === 0 ? (
        <Card className="flex flex-col items-center gap-2 py-10 text-center">
          <div className="text-[13px] font-semibold">还没有可管理的模型配置</div>
          <p className="max-w-[440px] text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
            点击「新增模型」直接写入 {productName} 的原生配置文件。
            {data.singleEndpoint ? "该平台原生仅支持一个生效端点。" : ""}
          </p>
          <Button size="sm" onClick={openCreate}>
            <PlusIcon size={13} />
            新增模型
          </Button>
        </Card>
      ) : null}

      {models.map((m) => {
        const test = tests[m.id];
        return (
          <Card key={m.id} className="flex flex-col gap-2.5">
            <div className="flex items-start gap-2">
              <input
                type="checkbox"
                className="mt-1"
                checked={selected.has(m.id)}
                onChange={() => toggleSelected(m.id)}
                aria-label={`选择模型 ${m.name}`}
              />
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="truncate text-[13px] font-semibold">{m.name}</span>
                  <Mono>{m.id}</Mono>
                  {m.provider ? <Badge tone="neutral">{m.provider}</Badge> : null}
                  {m.protocol ? <Badge tone="accent">{m.protocol}</Badge> : null}
                </div>
                <div className="mt-1 break-all font-mono text-[11px]" style={{ color: "var(--muted)" }}>
                  {m.url || "（未设置接口地址）"}
                </div>
              </div>
            </div>

            <div
              className="flex flex-wrap items-center justify-between gap-2 border-t pt-2"
              style={{ borderColor: "var(--border)" }}
            >
              <div className="flex items-center gap-1.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
                <span>密钥：</span>
                {m.hasApiKey ? <Mono>{m.apiKeyMasked}</Mono> : <span>未设置</span>}
              </div>
              <div className="flex items-center gap-1.5">
                <TextButton
                  onClick={() => void testModel(m)}
                  disabled={test?.kind === "pending" || !m.url}
                >
                  {test?.kind === "pending" ? "测试中…" : "测试连接"}
                </TextButton>
                <TextButton tone="accent" onClick={() => openEdit(m)}>
                  编辑
                </TextButton>
                <TextButton
                  tone="danger"
                  onClick={() => {
                    setSelected(new Set([m.id]));
                    setBatchDeleteOpen(true);
                  }}
                >
                  删除
                </TextButton>
              </div>
            </div>

            {test && test.kind !== "pending" ? (
              <Notice tone={test.kind === "ok" ? "ok" : "danger"}>{test.text}</Notice>
            ) : null}
          </Card>
        );
      })}

      <Modal
        open={batchDeleteOpen}
        onClose={() => !busy && setBatchDeleteOpen(false)}
        title={`批量删除 ${selectedModels.length} 个模型`}
        subtitle="仅删除所选模型配置，写前会按备份开关自动备份。"
        dismissible={!busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setBatchDeleteOpen(false)} disabled={busy}>
              取消
            </Button>
            <Button variant="danger" onClick={() => void batchDeleteModels()} disabled={busy}>
              {busy ? <Spinner size={13} /> : null}
              确认批量删除
            </Button>
          </>
        }
      >
        <div className="flex max-h-64 flex-col gap-1.5 overflow-auto">
          {selectedModels.map((m) => (
            <div key={m.id} className="truncate text-[12px]">
              {m.name} · <Mono>{m.id}</Mono>
            </div>
          ))}
        </div>
      </Modal>

      <Modal
        open={editOpen}
        onClose={() => !busy && setEditOpen(false)}
        title={editing ? `编辑模型 · ${editing.name}` : "新增模型"}
        subtitle={`直接写入 ${productName} 的原生模型配置；写前自动备份。`}
        width={560}
        dismissible={!busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setEditOpen(false)} disabled={busy}>
              取消
            </Button>
            <Button onClick={() => void saveModel()} disabled={busy}>
              {busy ? <Spinner size={13} /> : null}
              保存模型
            </Button>
          </>
        }
      >
        <div className="flex flex-col gap-3">
          {formError ? <Notice tone="danger">{formError}</Notice> : null}
          <div className="grid grid-cols-2 gap-3">
            <Field label="模型标识" hint="多提供方平台使用「提供方/模型 ID」格式">
              <input
                value={form.id}
                onChange={(e) => setForm((f) => ({ ...f, id: e.target.value }))}
                placeholder="relay/model-id"
                style={inputStyle}
                autoFocus
              />
            </Field>
            <Field label="显示名称">
              <input
                value={form.name}
                onChange={(e) => setForm((f) => ({ ...f, name: e.target.value }))}
                style={inputStyle}
              />
            </Field>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <Field label="提供方">
              <input
                value={form.provider}
                onChange={(e) => setForm((f) => ({ ...f, provider: e.target.value }))}
                style={inputStyle}
              />
            </Field>
            <Field label="协议 / 类型">
              <input
                value={form.protocol}
                onChange={(e) => setForm((f) => ({ ...f, protocol: e.target.value }))}
                placeholder="openai-completions"
                style={inputStyle}
              />
            </Field>
          </div>
          <Field label="接口地址" hint="原生配置文件中的 baseUrl / base_url，留空表示不修改">
            <input
              value={form.url}
              onChange={(e) => setForm((f) => ({ ...f, url: e.target.value }))}
              placeholder="https://relay.example.com/v1"
              style={inputStyle}
            />
          </Field>
          <Field
            label="密钥 / 环境变量名"
            hint={
              editing?.hasApiKey && !form.clearApiKey
                ? `已保存：${editing.apiKeyMasked}（留空保持不变）`
                : "按平台要求填写真实密钥或环境变量名；部分平台仅支持环境变量名"
            }
          >
            <div className="flex items-center gap-2">
              <input
                type="password"
                value={form.apiKey}
                onChange={(e) => setForm((f) => ({ ...f, apiKey: e.target.value, clearApiKey: false }))}
                style={{ ...inputStyle, flex: 1 }}
                disabled={form.clearApiKey}
                autoComplete="off"
              />
              {editing?.hasApiKey ? (
                <TextButton
                  tone={form.clearApiKey ? "accent" : "danger"}
                  onClick={() => setForm((f) => ({ ...f, clearApiKey: !f.clearApiKey, apiKey: "" }))}
                >
                  {form.clearApiKey ? "保留原密钥" : "清空密钥"}
                </TextButton>
              ) : null}
            </div>
          </Field>
        </div>
      </Modal>
    </div>
  );
}
