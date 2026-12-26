import {
  api,
  type CodebuddyCliStatus,
  type CodebuddyIdeStatus,
  type VscodeExtStatus,
} from "./api";
import { TOOL_PLATFORM_KEYS as MANIFEST_TOOL_KEYS } from "./platformManifest";

/**
 * 工具平台（CodeBuddy IDE / CodeBuddy CLI / VS Code CodeBuddy 插件）状态的前端缓存。
 *
 * - 模块级缓存：切换平台或重新进入「账号切换」页时先用缓存渲染，再后台静默刷新，
 *   不再每次切平台都整块显示「正在读取 … 状态…」。
 * - 同一平台并发调用会复用同一个请求（应用启动预取 + 页面挂载刷新不会重复触发）。
 * - 刷新失败保留旧数据，由调用方决定如何提示错误。
 */
export type ToolPlatformKey = "codebuddy-ide" | "codebuddy-cli" | "vscode-codebuddy";

export interface ToolStatusMap {
  "codebuddy-ide": CodebuddyIdeStatus;
  "codebuddy-cli": CodebuddyCliStatus;
  "vscode-codebuddy": VscodeExtStatus;
}

// 三个 CodeBuddy 平台 id 由平台清单统一提供（与后端注册表对齐）。
export const TOOL_PLATFORM_KEYS: ToolPlatformKey[] =
  MANIFEST_TOOL_KEYS as ToolPlatformKey[];

const data: Partial<ToolStatusMap> = {};
const pending: Partial<Record<ToolPlatformKey, boolean>> = {};
const listeners = new Set<() => void>();
const inflight = new Map<ToolPlatformKey, Promise<void>>();
let version = 0;

function emit() {
  version += 1;
  for (const listener of listeners) listener();
}

export function subscribeToolStatus(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function toolStatusVersion(): number {
  return version;
}

export function getToolStatus<K extends ToolPlatformKey>(id: K): ToolStatusMap[K] | undefined {
  return data[id];
}

export function isToolStatusPending(id: ToolPlatformKey): boolean {
  return !!pending[id];
}

async function fetchInto(id: ToolPlatformKey): Promise<void> {
  if (id === "codebuddy-ide") {
    data["codebuddy-ide"] = await api.codebuddyIdeStatus();
  } else if (id === "codebuddy-cli") {
    data["codebuddy-cli"] = await api.codebuddyCliStatus();
  } else {
    data["vscode-codebuddy"] = await api.vscodeExtStatus();
  }
}

/** 刷新某个工具平台的状态；并发调用复用同一个请求。失败时抛出，但保留旧数据。 */
export function refreshToolStatus(id: ToolPlatformKey): Promise<void> {
  const existing = inflight.get(id);
  if (existing) return existing;
  pending[id] = true;
  emit();
  const task = fetchInto(id).finally(() => {
    inflight.delete(id);
    pending[id] = false;
    emit();
  });
  inflight.set(id, task);
  return task;
}

/** 应用启动后在后台预取三个工具平台的状态，首次进入时即可直接展示。 */
export function prefetchToolStatuses(): void {
  for (const id of TOOL_PLATFORM_KEYS) {
    void refreshToolStatus(id).catch(() => {});
  }
}
