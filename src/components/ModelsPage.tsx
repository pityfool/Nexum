import { useCallback, useEffect, useMemo, useState } from "react";
import {
  api,
  type ModelTarget,
  type ModelTestResult,
  type UpstreamModelList,
  type Variant,
  type WorkbuddyModelItem,
  type WorkbuddyModelsPayload,
} from "@/lib/api";
import { errText, shortPath } from "@/lib/format";
import {
  Badge,
  Button,
  Card,
  Field,
  Mono,
  Modal,
  Notice,
  Segmented,
  Spinner,
  Switch,
  TextButton,
  inputStyle,
  smallSelect,
} from "./ui";
import { GlobeIcon, PlusIcon, TrashIcon } from "./icons";

const EFFORTS = ["low", "medium", "high"] as const;

interface FormState {
  id: string;
  name: string;
  vendor: string;
  url: string;
  apiMode: "chat" | "responses";
  useCustomProtocol: boolean;
  apiKey: string;
  clearApiKey: boolean;
  supportsToolCall: boolean;
  supportsImages: boolean;
  supportsReasoning: boolean;
  onlyReasoning: boolean;
  maxInputTokens: string;
  maxOutputTokens: string;
  temperature: string;
  defaultEffort: string;
  supportedEfforts: string[];
  canDisableThinking: boolean;
}

function emptyForm(): FormState {
  return {
    id: "",
    name: "",
    vendor: "Custom",
    url: "",
    apiMode: "chat",
    useCustomProtocol: false,
    apiKey: "",
    clearApiKey: false,
    supportsToolCall: true,
    supportsImages: false,
    supportsReasoning: false,
    onlyReasoning: false,
    maxInputTokens: "",
    maxOutputTokens: "",
    temperature: "",
    defaultEffort: "",
    supportedEfforts: [],
    canDisableThinking: true,
  };
}

function formFromModel(m: WorkbuddyModelItem): FormState {
  const r = (m.reasoning ?? {}) as Record<string, unknown>;
  return {
    id: m.id,
    name: m.name,
    vendor: m.vendor || "Custom",
    url: m.url,
    apiMode: m.api === "openai-responses" ? "responses" : "chat",
    useCustomProtocol: m.useCustomProtocol,
    apiKey: "",
    clearApiKey: false,
    supportsToolCall: m.supportsToolCall,
    supportsImages: m.supportsImages,
    supportsReasoning: m.supportsReasoning,
    onlyReasoning: m.onlyReasoning,
    maxInputTokens: m.maxInputTokens != null ? String(m.maxInputTokens) : "",
    maxOutputTokens: m.maxOutputTokens != null ? String(m.maxOutputTokens) : "",
    temperature: m.temperature != null ? String(m.temperature) : "",
    defaultEffort: typeof r.defaultEffort === "string" ? r.defaultEffort : "",
    supportedEfforts: Array.isArray(r.supportedEfforts)
      ? r.supportedEfforts.filter((x): x is string => typeof x === "string")
      : [],
    canDisableThinking: r.canDisableThinking !== false,
  };
}

/** 与后端同口径的地址归一，用于表单里实时预览实际请求地址。 */
function normalizeChatUrl(raw: string): string {
  const t = raw.trim();
  const idx = t.search(/[?#]/);
  const baseRaw = idx >= 0 ? t.slice(0, idx) : t;
  const suffix = idx >= 0 ? t.slice(idx) : "";
  let base = baseRaw.replace(/\/+$/, "");
  while (base.endsWith("/chat/completions")) {
    base = base.slice(0, -"/chat/completions".length).replace(/\/+$/, "");
  }
  return `${base}/chat/completions${suffix}`;
}

function ToggleRow({
  label,
  hint,
  checked,
  onChange,
  disabled,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <div
      className="flex items-start justify-between gap-3 rounded-xl border px-3 py-2"
      style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
    >
      <div className="min-w-0">
        <div className="text-[12.5px] font-medium">{label}</div>
        {hint ? (
          <div className="mt-0.5 text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
            {hint}
          </div>
        ) : null}
      </div>
      <Switch checked={checked} onChange={onChange} disabled={disabled} />
    </div>
  );
}

type TestState = { kind: "pending" } | { kind: "ok" | "error"; text: string };

export function ModelsPage({ platform = "workbuddy" }: { platform?: "workbuddy" | "vscode-codebuddy" }) {
  const [variant, setVariant] = useState<Variant>("cn");
  const target: ModelTarget = platform === "vscode-codebuddy" ? "vscode-codebuddy" : `workbuddy-${variant}`;
  const productName = platform === "vscode-codebuddy" ? "VS Code CodeBuddy 插件" : "WorkBuddy";
  const [data, setData] = useState<WorkbuddyModelsPayload | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [backup, setBackup] = useState<string | null>(null);
  const [tests, setTests] = useState<Record<string, TestState>>({});

  // 新增 / 编辑弹窗
  const [editOpen, setEditOpen] = useState(false);
  const [editing, setEditing] = useState<WorkbuddyModelItem | null>(null);
  const [form, setForm] = useState<FormState>(emptyForm);
  const [formError, setFormError] = useState<string | null>(null);

  // 删除确认（单选 / 批量共用）
  const [deleteTarget, setDeleteTarget] = useState<WorkbuddyModelItem | null>(null);
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [batchBusy, setBatchBusy] = useState(false);

  // 从上游拉取
  const [importOpen, setImportOpen] = useState(false);
  const [impUrl, setImpUrl] = useState("");
  const [impKeyMode, setImpKeyMode] = useState<"existing" | "custom" | "none">("none");
  const [impKeyFrom, setImpKeyFrom] = useState("");
  const [impKey, setImpKey] = useState("");
  const [impLoading, setImpLoading] = useState(false);
  const [impAdding, setImpAdding] = useState(false);
  const [impError, setImpError] = useState<string | null>(null);
  const [impResult, setImpResult] = useState<UpstreamModelList | null>(null);
  const [impQuery, setImpQuery] = useState("");
  const [impSelected, setImpSelected] = useState<Set<string>>(new Set());

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setData(null);
    setError(null);
    setHint(null);
    setBackup(null);
    setTests({});
    setEditOpen(false);
    setImportOpen(false);
    setDeleteTarget(null);
    setBatchDeleteOpen(false);
    setSelected(new Set());
    api
      .platformModelsList(target)
      .then((r) => {
        if (alive) setData(r);
      })
      .catch((e) => {
        if (alive) {
          setError(errText(e));
          setData(null);
        }
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [target]);

  const reload = useCallback(async () => {
    try {
      const r = await api.platformModelsList(target);
      setData(r);
      setSelected((prev) => new Set([...prev].filter((id) => r.models.some((m) => m.id === id))));
    } catch (e) {
      setError(errText(e));
    }
  }, [target]);

  function applyMutation(res: {
    message: string;
    backup: string | null;
    payload: WorkbuddyModelsPayload;
  }) {
    setData(res.payload);
    setSelected(new Set());
    setBatchDeleteOpen(false);
    setHint(res.message);
    setError(null);
    setBackup(res.backup);
  }

  const models = useMemo(() => data?.models ?? [], [data]);
  const selectedModels = useMemo(
    () => models.filter((m) => selected.has(m.id)),
    [models, selected]
  );
  const allSelected = models.length > 0 && selectedModels.length === models.length;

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
  const keyedModels = useMemo(() => models.filter((m) => m.hasApiKey), [models]);
  const existingIds = useMemo(() => new Set(models.map((m) => m.id)), [models]);

  const patchForm = (patch: Partial<FormState>) => setForm((f) => ({ ...f, ...patch }));

  function openCreate() {
    setEditing(null);
    setForm(emptyForm());
    setFormError(null);
    setEditOpen(true);
  }

  function openEdit(m: WorkbuddyModelItem) {
    setEditing(m);
    setForm(formFromModel(m));
    setFormError(null);
    setEditOpen(true);
  }

  function buildPayload():
    | { model: Record<string, unknown> }
    | { error: string } {
    const id = form.id.trim();
    if (!id) return { error: "模型 ID 不能为空" };
    if (/\s/.test(id)) return { error: "模型 ID 不能包含空白字符" };
    const url = form.url.trim();
    if (!url) return { error: "接口地址不能为空" };
    if (!/^https?:\/\//i.test(url)) return { error: "接口地址仅支持 HTTP 或 HTTPS" };

    const parsePositiveInt = (label: string, raw: string): { value: number | null } | { error: string } => {
      const t = raw.trim();
      if (!t) return { value: null };
      const n = Number(t);
      if (!Number.isInteger(n) || n <= 0) return { error: `${label} 应为正整数` };
      return { value: n };
    };
    const maxIn = parsePositiveInt("最大输入 Tokens", form.maxInputTokens);
    if ("error" in maxIn) return { error: maxIn.error };
    const maxOut = parsePositiveInt("最大输出 Tokens", form.maxOutputTokens);
    if ("error" in maxOut) return { error: maxOut.error };

    let temperature: number | null = null;
    if (form.temperature.trim()) {
      const n = Number(form.temperature.trim());
      if (!Number.isFinite(n) || n < 0 || n > 2) {
        return { error: "temperature 应在 0 到 2 之间" };
      }
      temperature = n;
    }

    const model: Record<string, unknown> = {
      id,
      name: form.name.trim(),
      vendor: form.vendor.trim(),
      url,
      api: form.apiMode === "responses" ? "openai-responses" : "",
      useCustomProtocol: form.useCustomProtocol,
      supportsToolCall: form.supportsToolCall,
      supportsImages: form.supportsImages,
      supportsReasoning: form.supportsReasoning,
      onlyReasoning: form.supportsReasoning && form.onlyReasoning,
      maxInputTokens: maxIn.value,
      maxOutputTokens: maxOut.value,
      temperature,
      reasoning: form.supportsReasoning
        ? {
            defaultEffort: form.defaultEffort,
            supportedEfforts: form.supportedEfforts,
            canDisableThinking: form.canDisableThinking,
          }
        : null,
    };
    // API Key 语义：清空 → 传空串；填了新值 → 覆盖；编辑时留空 → 不传该键（后端保留原值）
    if (form.clearApiKey) model.apiKey = "";
    else if (form.apiKey.trim()) model.apiKey = form.apiKey.trim();
    else if (!editing) model.apiKey = "";
    return { model };
  }

  async function saveModel() {
    const built = buildPayload();
    if ("error" in built) {
      setFormError(built.error);
      return;
    }
    setBusy(true);
    setFormError(null);
    try {
      const res = await api.platformModelsSave(target, built.model, editing?.id ?? null);
      applyMutation(res);
      setEditOpen(false);
    } catch (e) {
      setFormError(errText(e));
    } finally {
      setBusy(false);
    }
  }

  async function deleteModel() {
    if (!deleteTarget) return;
    setBusy(true);
    try {
      const res = await api.platformModelsDelete(target, deleteTarget.id);
      applyMutation(res);
      setDeleteTarget(null);
    } catch (e) {
      setError(errText(e));
      setDeleteTarget(null);
    } finally {
      setBusy(false);
    }
  }

  async function batchDeleteModels() {
    if (selectedModels.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const res = await api.platformModelsBatchDelete(
        target,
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

  async function testModel(m: WorkbuddyModelItem) {
    setTests((t) => ({ ...t, [m.id]: { kind: "pending" } }));
    try {
      const r: ModelTestResult = await api.platformModelsTest(
        target,
        m.url,
        m.id,
        m.useCustomProtocol,
        m.api,
        null,
        m.hasApiKey ? m.id : null
      );
      const text =
        r.mode === "responses-probe"
          ? `${r.note} · ${r.latencyMs} ms`
          : `连通正常 · ${r.latencyMs} ms${r.reply ? ` · 回复：${r.reply}` : ""}${
              r.note ? ` · ${r.note}` : ""
            }`;
      setTests((t) => ({ ...t, [m.id]: { kind: "ok", text } }));
    } catch (e) {
      setTests((t) => ({ ...t, [m.id]: { kind: "error", text: errText(e) } }));
    }
  }

  function openImport() {
    const withKey = models.filter((m) => m.hasApiKey);
    const first = models.find((m) => !m.local) ?? models[0] ?? null;
    setImpUrl(first?.url ?? "");
    setImpKeyMode(withKey.length > 0 ? "existing" : "none");
    setImpKeyFrom(withKey[0]?.id ?? "");
    setImpKey("");
    setImpError(null);
    setImpResult(null);
    setImpQuery("");
    setImpSelected(new Set());
    setImportOpen(true);
  }

  async function fetchUpstream() {
    const url = impUrl.trim();
    if (!url) {
      setImpError("请填写上游接口地址");
      return;
    }
    let apiKey: string | null = null;
    let apiKeyFrom: string | null = null;
    if (impKeyMode === "custom") {
      if (!impKey.trim()) {
        setImpError("请填写 API Key");
        return;
      }
      apiKey = impKey.trim();
    } else if (impKeyMode === "existing") {
      if (!impKeyFrom) {
        setImpError("请选择要复用 API Key 的已有模型");
        return;
      }
      apiKeyFrom = impKeyFrom;
    }
    setImpLoading(true);
    setImpError(null);
    try {
      const r = await api.platformModelsFetchUpstream(target, url, apiKey, apiKeyFrom);
      setImpResult(r);
      setImpSelected(new Set());
    } catch (e) {
      setImpError(errText(e));
      setImpResult(null);
    } finally {
      setImpLoading(false);
    }
  }

  async function batchAdd() {
    if (!impResult) return;
    const chosen = impResult.models.filter((m) => impSelected.has(m.id));
    if (chosen.length === 0) {
      setImpError("请先勾选要添加的模型");
      return;
    }
    const template: Record<string, unknown> = {
      url: impUrl.trim(),
      vendor: "Custom",
      api: "",
      useCustomProtocol: false,
      supportsToolCall: true,
      supportsImages: false,
      supportsReasoning: false,
    };
    let apiKeyFrom: string | null = null;
    if (impKeyMode === "custom") template.apiKey = impKey.trim();
    else if (impKeyMode === "existing") apiKeyFrom = impKeyFrom;
    setImpAdding(true);
    setImpError(null);
    try {
      const res = await api.platformModelsBatchAdd(
        target,
        chosen.map((m) => ({ id: m.id })),
        template,
        apiKeyFrom
      );
      applyMutation(res);
      setImportOpen(false);
    } catch (e) {
      setImpError(errText(e));
    } finally {
      setImpAdding(false);
    }
  }

  const filteredUpstream = useMemo(() => {
    const list = impResult?.models ?? [];
    const q = impQuery.trim().toLowerCase();
    return q ? list.filter((m) => m.id.toLowerCase().includes(q)) : list;
  }, [impResult, impQuery]);

  const allFilteredSelected =
    filteredUpstream.length > 0 && filteredUpstream.every((m) => impSelected.has(m.id));

  function toggleImport(id: string) {
    setImpSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function toggleImportAll() {
    setImpSelected((prev) => {
      const next = new Set(prev);
      if (allFilteredSelected) filteredUpstream.forEach((m) => next.delete(m.id));
      else filteredUpstream.forEach((m) => next.add(m.id));
      return next;
    });
  }

  const resolvedPreview = form.url.trim()
    ? form.useCustomProtocol
      ? form.url.trim()
      : normalizeChatUrl(form.url)
    : "";

  return (
    <div className="flex flex-col gap-3.5">
      <Card className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            {platform === "workbuddy" ? (
              <Segmented
                value={variant}
                options={[
                  { value: "cn", label: "国内版" },
                  { value: "ai", label: "国际版" },
                ]}
                onChange={(v) => setVariant(v)}
              />
            ) : null}
            {models.length > 0 ? (
              <label className="flex cursor-pointer items-center gap-1.5 text-[11.5px]">
                <input type="checkbox" checked={allSelected} onChange={toggleSelectAll} />
                全选
              </label>
            ) : null}
            {selectedModels.length > 0 ? <Badge tone="accent">已选 {selectedModels.length} 个</Badge> : null}
            <Badge tone="neutral">共 {data?.count ?? 0} 个模型</Badge>
            {data && data.localCount > 0 ? (
              <Badge tone="neutral">本地模型 {data.localCount}</Badge>
            ) : null}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {selectedModels.length > 0 ? (
              <>
                <TextButton onClick={toggleSelectAll}>{allSelected ? "取消全选" : "全选"}</TextButton>
                <Button
                  variant="soft"
                  size="sm"
                  onClick={() => void batchTestModels()}
                  disabled={batchBusy}
                >
                  {batchBusy ? <Spinner size={13} /> : null}
                  {batchBusy ? "测试中…" : `批量测试连接（${selectedModels.length}）`}
                </Button>
                <Button
                  variant="soft"
                  size="sm"
                  onClick={() => setBatchDeleteOpen(true)}
                  disabled={batchBusy || busy}
                >
                  <TrashIcon size={13} />
                  批量删除（{selectedModels.length}）
                </Button>
              </>
            ) : null}
            <TextButton onClick={() => void reload()} disabled={loading}>
              刷新
            </TextButton>
            <Button variant="soft" size="sm" onClick={openImport}>
              <GlobeIcon size={13} />
              从上游拉取
            </Button>
            <Button size="sm" onClick={openCreate}>
              <PlusIcon size={13} />
              新增模型
            </Button>
          </div>
        </div>
        <div className="flex flex-col gap-1 text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
          <span>
            配置文件：
            <span className="font-mono break-all">{data ? shortPath(data.file) : "…"}</span>
            （与 {productName}「设置 → 模型 → 自定义模型」读写同一份 models.json）
          </span>
          <span>
            模型按 OpenAI 兼容协议接入上游中转站：填写接口地址（未开启自定义协议时自动补全
            /chat/completions）与 API Key，即可在 {productName} 模型列表中选择使用；写入前按「操作前自动备份」开关备份原文件，修改后请重启
            {productName} 生效。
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
          正在读取 models.json…
        </Card>
      ) : null}

      {data && models.length === 0 ? (
        <Card className="flex flex-col items-center gap-2 py-10 text-center">
          <div className="text-[13px] font-semibold">还没有自定义模型</div>
          <p className="max-w-[440px] text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
            可以手动「新增模型」，或点「从上游拉取」填入中转站地址与 API Key 后批量导入可用模型。
            保存后会写入{platform === "workbuddy" ? "当前档位的" : ""} models.json，在 {productName} 里即可选用。
          </p>
          <div className="mt-1 flex items-center gap-2">
            <Button size="sm" variant="soft" onClick={openImport}>
              <GlobeIcon size={13} />
              从上游拉取
            </Button>
            <Button size="sm" onClick={openCreate}>
              <PlusIcon size={13} />
              新增模型
            </Button>
          </div>
        </Card>
      ) : null}

      {models.map((m) => {
        const test = tests[m.id];
        return (
          <Card key={m.id} className="flex flex-col gap-2.5">
            <div className="flex items-start justify-between gap-3">
              <div className="flex min-w-0 items-start gap-2">
                <input
                  type="checkbox"
                  className="mt-1"
                  checked={selected.has(m.id)}
                  onChange={() => toggleSelected(m.id)}
                  aria-label={`选择模型 ${m.name}`}
                />
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="truncate text-[13px] font-semibold">{m.name}</span>
                  <Mono>{m.id}</Mono>
                  {m.local ? <Badge tone="warn">本地模型</Badge> : null}
                  <Badge tone={m.vendor && m.vendor !== "Custom" ? "accent" : "neutral"}>
                    {m.vendor || "Custom"}
                  </Badge>
                  {m.api === "openai-responses" ? <Badge tone="accent">Responses API</Badge> : null}
                </div>
                <div className="mt-1 break-all font-mono text-[11px]" style={{ color: "var(--muted)" }}>
                  {m.resolvedUrl || "（未设置接口地址）"}
                </div>
                {m.url && m.resolvedUrl !== m.url ? (
                  <div className="mt-0.5 break-all text-[10.5px]" style={{ color: "var(--muted)" }}>
                    填写地址：<span className="font-mono">{m.url}</span>（已自动补全 /chat/completions）
                  </div>
                ) : m.useCustomProtocol && m.url ? (
                  <div className="mt-0.5 text-[10.5px]" style={{ color: "var(--muted)" }}>
                    自定义协议：地址原样使用
                  </div>
                ) : null}
              </div>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              <Badge tone={m.supportsToolCall ? "ok" : "neutral"}>
                {m.supportsToolCall ? "支持工具调用" : "不支持工具调用"}
              </Badge>
              <Badge tone={m.supportsImages ? "ok" : "neutral"}>
                {m.supportsImages ? "支持图片" : "不支持图片"}
              </Badge>
              {m.supportsReasoning ? (
                <Badge tone="accent">{m.onlyReasoning ? "仅推理模式" : "支持推理"}</Badge>
              ) : null}
              {m.maxInputTokens != null ? (
                <Badge tone="neutral">输入上限 {m.maxInputTokens}</Badge>
              ) : null}
              {m.maxOutputTokens != null ? (
                <Badge tone="neutral">输出上限 {m.maxOutputTokens}</Badge>
              ) : null}
              {m.temperature != null ? (
                <Badge tone="neutral">temperature {m.temperature}</Badge>
              ) : null}
            </div>

            <div
              className="flex flex-wrap items-center justify-between gap-2 border-t pt-2"
              style={{ borderColor: "var(--border)" }}
            >
              <div className="flex items-center gap-1.5 text-[11.5px]" style={{ color: "var(--muted)" }}>
                <span>API Key：</span>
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
                <TextButton tone="danger" onClick={() => setDeleteTarget(m)}>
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
        subtitle="仅删除所选模型配置，不影响其它模型；写前会按备份开关自动备份。"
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
            <div key={m.id} className="flex items-center justify-between gap-3 text-[12px]">
              <span className="truncate">{m.name}</span>
              {m.local ? <Badge tone="warn">本地模型</Badge> : null}
            </div>
          ))}
        </div>
      </Modal>

      {/* ============ 新增 / 编辑模型 ============ */}
      <Modal
        open={editOpen}
        onClose={() => !busy && setEditOpen(false)}
        title={editing ? `编辑模型 · ${editing.name}` : "新增模型"}
        subtitle="完整配置一个上游中转站模型：接口地址、协议、密钥、能力与上下文参数"
        width={620}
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
        <div className="flex flex-col gap-3.5">
          {formError ? <Notice tone="danger">{formError}</Notice> : null}

          <div className="grid grid-cols-2 gap-3">
            <Field label="模型 ID" hint="发送给上游的 model 字段，例如 deepseek-v4.1-flash">
              <input
                value={form.id}
                onChange={(e) => patchForm({ id: e.target.value })}
                placeholder="deepseek-v4.1-flash"
                style={inputStyle}
                autoFocus
              />
            </Field>
            <Field label="显示名称" hint="留空则与模型 ID 相同">
              <input
                value={form.name}
                onChange={(e) => patchForm({ name: e.target.value })}
                placeholder="例如 DeepSeek V4.1"
                style={inputStyle}
              />
            </Field>
          </div>

          <Field
            label="接口地址"
            hint={
              resolvedPreview
                ? `实际请求地址：${resolvedPreview}`
                : "中转站 OpenAI 兼容地址，例如 https://relay.example.com/v1；未开启自定义协议时自动补全 /chat/completions"
            }
          >
            <input
              value={form.url}
              onChange={(e) => patchForm({ url: e.target.value })}
              placeholder="https://relay.example.com/v1"
              style={inputStyle}
            />
          </Field>

          <div className="grid grid-cols-2 gap-3">
            <Field label="厂商标记" hint="模型列表里分组显示用，中转站一般填 Custom">
              <input
                value={form.vendor}
                onChange={(e) => patchForm({ vendor: e.target.value })}
                placeholder="Custom"
                style={inputStyle}
              />
            </Field>
            <Field label="接口协议" hint="标准中转站选 Chat Completions；OpenAI 新 Responses 协议选另一项">
              <select
                value={form.apiMode}
                onChange={(e) => patchForm({ apiMode: e.target.value as FormState["apiMode"] })}
                style={smallSelect}
              >
                <option value="chat">Chat Completions（/chat/completions）</option>
                <option value="responses">Responses API（openai-responses）</option>
              </select>
            </Field>
          </div>

          <Field
            label="API Key"
            hint={
              editing?.hasApiKey && !form.clearApiKey
                ? `已保存：${editing.apiKeyMasked}（留空保持不变，填写即覆盖）`
                : "中转站颁发的密钥；无鉴权的中转站可留空"
            }
          >
            <div className="flex items-center gap-2">
              <input
                type="password"
                value={form.apiKey}
                onChange={(e) => patchForm({ apiKey: e.target.value, clearApiKey: false })}
                placeholder={editing?.hasApiKey ? "留空保持不变" : "sk-..."}
                style={{ ...inputStyle, flex: 1 }}
                disabled={form.clearApiKey}
                autoComplete="off"
              />
              {editing?.hasApiKey ? (
                <TextButton
                  tone={form.clearApiKey ? "accent" : "danger"}
                  onClick={() => patchForm({ clearApiKey: !form.clearApiKey, apiKey: "" })}
                >
                  {form.clearApiKey ? "取消清除" : "清除已保存的 Key"}
                </TextButton>
              ) : null}
            </div>
          </Field>

          {form.clearApiKey ? (
            <Notice tone="warn">保存后将移除该模型已保存的 API Key（原文件写入前会先备份）。</Notice>
          ) : null}

          <ToggleRow
            label="自定义协议（useCustomProtocol）"
            hint="开启后接口地址原样发送，不自动补全 /chat/completions；仅在非标准端点时需要"
            checked={form.useCustomProtocol}
            onChange={(v) => patchForm({ useCustomProtocol: v })}
          />

          <div className="flex flex-col gap-2">
            <div className="text-[12.5px] font-medium">模型能力</div>
            <div className="grid grid-cols-2 gap-2">
              <ToggleRow
                label="工具调用"
                checked={form.supportsToolCall}
                onChange={(v) => patchForm({ supportsToolCall: v })}
              />
              <ToggleRow
                label="图片输入"
                checked={form.supportsImages}
                onChange={(v) => patchForm({ supportsImages: v })}
              />
            </div>
            <ToggleRow
              label="深度思考 / 推理"
              hint="开启后可配置推理档位与是否允许关闭思考"
              checked={form.supportsReasoning}
              onChange={(v) => patchForm({ supportsReasoning: v, ...(v ? {} : { onlyReasoning: false }) })}
            />
            {form.supportsReasoning ? (
              <div
                className="flex flex-col gap-3 rounded-xl border p-3"
                style={{ borderColor: "var(--border)", background: "var(--panel)" }}
              >
                <ToggleRow
                  label="仅推理模式（onlyReasoning）"
                  hint="模型只输出推理过程 / 不支持普通对话时开启"
                  checked={form.onlyReasoning}
                  onChange={(v) => patchForm({ onlyReasoning: v })}
                />
                <div className="grid grid-cols-2 gap-3">
                  <Field label="默认推理档位">
                    <select
                      value={form.defaultEffort}
                      onChange={(e) => patchForm({ defaultEffort: e.target.value })}
                      style={smallSelect}
                    >
                      <option value="">不指定</option>
                      {EFFORTS.map((e) => (
                        <option key={e} value={e}>
                          {e}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <Field label="允许的推理档位">
                    <div className="flex items-center gap-3 py-1.5 text-[12px]">
                      {EFFORTS.map((e) => {
                        const on = form.supportedEfforts.includes(e);
                        return (
                          <label key={e} className="inline-flex cursor-pointer items-center gap-1.5">
                            <input
                              type="checkbox"
                              checked={on}
                              onChange={() =>
                                patchForm({
                                  supportedEfforts: on
                                    ? form.supportedEfforts.filter((x) => x !== e)
                                    : EFFORTS.filter((x) => x === e || form.supportedEfforts.includes(x)),
                                })
                              }
                              style={{ accentColor: "var(--accent)" }}
                            />
                            {e}
                          </label>
                        );
                      })}
                    </div>
                  </Field>
                </div>
                <ToggleRow
                  label="允许关闭思考"
                  hint="关闭后始终开启深度思考（canDisableThinking = false）"
                  checked={form.canDisableThinking}
                  onChange={(v) => patchForm({ canDisableThinking: v })}
                />
              </div>
            ) : null}
          </div>

          <div className="flex flex-col gap-2">
            <div className="text-[12.5px] font-medium">高级参数（可选）</div>
            <div className="grid grid-cols-3 gap-3">
              <Field label="最大输入 Tokens">
                <input
                  value={form.maxInputTokens}
                  onChange={(e) => patchForm({ maxInputTokens: e.target.value })}
                  placeholder="如 128000"
                  inputMode="numeric"
                  style={inputStyle}
                />
              </Field>
              <Field label="最大输出 Tokens">
                <input
                  value={form.maxOutputTokens}
                  onChange={(e) => patchForm({ maxOutputTokens: e.target.value })}
                  placeholder="如 8192"
                  inputMode="numeric"
                  style={inputStyle}
                />
              </Field>
              <Field label="temperature">
                <input
                  value={form.temperature}
                  onChange={(e) => patchForm({ temperature: e.target.value })}
                  placeholder="0 ~ 2"
                  inputMode="decimal"
                  style={inputStyle}
                />
              </Field>
            </div>
            {editing?.local ? (
              <Notice tone="info">
                本地模型（local）除上面这些字段外的路径信息（modelPath / mmProjPath 等）会原样保留，不受编辑影响。
              </Notice>
            ) : null}
          </div>
        </div>
      </Modal>

      {/* ============ 从上游拉取模型 ============ */}
      <Modal
        open={importOpen}
        onClose={() => !impLoading && !impAdding && setImportOpen(false)}
        title="从上游拉取模型"
        subtitle="请求中转站的模型列表接口（GET &lt;base&gt;/models），勾选后批量添加到当前模型配置"
        width={580}
        dismissible={!impLoading && !impAdding}
        footer={
          <>
            <Button
              variant="ghost"
              onClick={() => setImportOpen(false)}
              disabled={impLoading || impAdding}
            >
              取消
            </Button>
            {impResult ? (
              <Button onClick={() => void batchAdd()} disabled={impAdding || impSelected.size === 0}>
                {impAdding ? <Spinner size={13} /> : null}
                添加所选（{impSelected.size}）
              </Button>
            ) : (
              <Button onClick={() => void fetchUpstream()} disabled={impLoading}>
                {impLoading ? <Spinner size={13} /> : null}
                拉取模型列表
              </Button>
            )}
          </>
        }
      >
        <div className="flex flex-col gap-3">
          {impError ? <Notice tone="danger">{impError}</Notice> : null}
          <Field label="上游接口地址" hint="填 base（如 https://relay.example.com/v1）或完整 /chat/completions 地址均可">
            <input
              value={impUrl}
              onChange={(e) => {
                setImpUrl(e.target.value);
                setImpResult(null);
              }}
              placeholder="https://relay.example.com/v1"
              style={inputStyle}
              autoFocus
            />
          </Field>

          <Field label="API Key 来源">
            <select
              value={impKeyMode}
              onChange={(e) => setImpKeyMode(e.target.value as "existing" | "custom" | "none")}
              style={smallSelect}
            >
              {keyedModels.length > 0 ? (
                <option value="existing">复用已有模型的 API Key</option>
              ) : null}
              <option value="custom">手动输入 API Key</option>
              <option value="none">不使用 API Key</option>
            </select>
          </Field>

          {impKeyMode === "existing" ? (
            <Field label="复用哪个模型的密钥">
              <select
                value={impKeyFrom}
                onChange={(e) => setImpKeyFrom(e.target.value)}
                style={smallSelect}
              >
                {keyedModels.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.name}（{m.apiKeyMasked}）
                  </option>
                ))}
              </select>
            </Field>
          ) : null}

          {impKeyMode === "custom" ? (
            <Field label="API Key">
              <input
                type="password"
                value={impKey}
                onChange={(e) => setImpKey(e.target.value)}
                placeholder="sk-..."
                style={inputStyle}
                autoComplete="off"
              />
            </Field>
          ) : null}

          {impResult ? (
            <div className="flex flex-col gap-2">
              <div className="text-[11.5px] leading-relaxed" style={{ color: "var(--muted)" }}>
                模型列表地址：<span className="font-mono break-all">{impResult.modelsUrl}</span> · 共{" "}
                {impResult.count} 个 · {impResult.latencyMs} ms
              </div>
              {impResult.count === 0 ? (
                <Notice tone="warn">上游返回了空列表，请确认地址与 API Key 是否正确。</Notice>
              ) : (
                <>
                  <div className="flex items-center gap-2">
                    <input
                      value={impQuery}
                      onChange={(e) => setImpQuery(e.target.value)}
                      placeholder="搜索模型 ID 过滤…"
                      style={{ ...inputStyle, flex: 1 }}
                    />
                    <TextButton onClick={toggleImportAll}>
                      {allFilteredSelected ? "取消全选" : "全选当前"}
                    </TextButton>
                  </div>
                  <div
                    className="flex max-h-[260px] flex-col gap-1 overflow-y-auto rounded-xl border p-1.5"
                    style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
                  >
                    {filteredUpstream.length === 0 ? (
                      <div className="px-2 py-3 text-center text-[11.5px]" style={{ color: "var(--muted)" }}>
                        没有匹配的模型
                      </div>
                    ) : (
                      filteredUpstream.map((m) => {
                        const exists = existingIds.has(m.id);
                        const on = impSelected.has(m.id);
                        return (
                          <label
                            key={m.id}
                            className="flex cursor-pointer items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-[12px] hover:bg-[var(--panel)]"
                            style={{ opacity: exists ? 0.55 : 1 }}
                          >
                            <span className="inline-flex min-w-0 items-center gap-2">
                              <input
                                type="checkbox"
                                checked={on}
                                onChange={() => toggleImport(m.id)}
                                style={{ accentColor: "var(--accent)" }}
                              />
                              <span className="truncate font-mono">{m.id}</span>
                              {m.ownedBy ? (
                                <span className="truncate text-[10.5px]" style={{ color: "var(--muted)" }}>
                                  {m.ownedBy}
                                </span>
                              ) : null}
                            </span>
                            {exists ? <Badge tone="neutral">已存在</Badge> : null}
                          </label>
                        );
                      })
                    )}
                  </div>
                  <div className="text-[11px] leading-relaxed" style={{ color: "var(--muted)" }}>
                    新模型默认按「支持工具调用、无图片 / 推理、Chat Completions」写入；添加后可在列表里逐个编辑能力、上下文与
                    thinking 参数。已存在的模型 ID 会自动跳过。
                  </div>
                </>
              )}
            </div>
          ) : null}
        </div>
      </Modal>

      {/* ============ 删除确认 ============ */}
      <Modal
        open={!!deleteTarget}
        onClose={() => !busy && setDeleteTarget(null)}
        title="删除自定义模型"
        subtitle={deleteTarget ? `从 models.json 移除「${deleteTarget.name}」` : undefined}
        width={450}
        dismissible={!busy}
        footer={
          <>
            <Button variant="ghost" onClick={() => setDeleteTarget(null)} disabled={busy}>
              取消
            </Button>
            <Button variant="danger" onClick={() => void deleteModel()} disabled={busy}>
              {busy ? <Spinner size={13} /> : <TrashIcon size={14} />}
              确认删除
            </Button>
          </>
        }
      >
        {deleteTarget ? (
          <div className="flex flex-col gap-3">
            <Notice tone="warn">
              只会从 models.json 里移除这一条模型配置（写入前会按「操作前自动备份」开关备份原文件），不会删除上游中转站上的任何模型。
            </Notice>
            <div className="flex flex-col gap-1 text-[12px]">
              <div className="flex items-start justify-between gap-3">
                <span style={{ color: "var(--muted)" }}>模型</span>
                <span className="text-right font-medium break-all">{deleteTarget.name}</span>
              </div>
              <div className="flex items-start justify-between gap-3">
                <span style={{ color: "var(--muted)" }}>模型 ID</span>
                <span className="text-right font-mono break-all">{deleteTarget.id}</span>
              </div>
              <div className="flex items-start justify-between gap-3">
                <span style={{ color: "var(--muted)" }}>接口地址</span>
                <span className="text-right font-mono break-all">{deleteTarget.resolvedUrl || "—"}</span>
              </div>
            </div>
          </div>
        ) : null}
      </Modal>
    </div>
  );
}
