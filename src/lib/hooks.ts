import { useCallback, useMemo, useState } from "react";
import { errText } from "@/lib/format";

/**
 * 页面通用的「成功提示 / 错误提示」状态：
 * - `ok(text)` 写入成功提示并清掉错误；
 * - `fail(e)` 把异常转成错误提示并清掉成功提示。
 */
export function useFeedback() {
  const [error, setError] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);

  const ok = useCallback((text: string) => {
    setHint(text);
    setError(null);
  }, []);

  const fail = useCallback((e: unknown) => {
    setError(errText(e));
    setHint(null);
  }, []);

  const clear = useCallback(() => {
    setError(null);
    setHint(null);
  }, []);

  return { error, hint, ok, fail, clear, setError, setHint };
}

/**
 * 列表多选状态：`toggleAll(ids)` 在当前可见 id 上做全选 / 取消全选，
 * `toggleOne(id)` 切换单条，`clear()` 清空选择。
 */
export function useSelection() {
  const [selected, setSelected] = useState<Set<string>>(() => new Set());

  const clear = useCallback(() => setSelected(new Set()), []);

  const toggleOne = useCallback((id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  const toggleAll = useCallback((ids: string[]) => {
    setSelected((prev) => {
      const next = new Set(prev);
      const allChecked = ids.length > 0 && ids.every((id) => prev.has(id));
      for (const id of ids) {
        if (allChecked) next.delete(id);
        else next.add(id);
      }
      return next;
    });
  }, []);

  const ids = useMemo(() => [...selected], [selected]);

  return {
    selected,
    ids,
    has: (id: string) => selected.has(id),
    toggleOne,
    toggleAll,
    clear,
  };
}
