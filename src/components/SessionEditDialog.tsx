import { useState, type ReactNode } from "react";
import { errText } from "@/lib/format";
import { Button, Field, Modal, Notice, Spinner, Switch, inputStyle } from "./ui";

export interface SessionEditPayload<E> {
  /** 已去掉首尾空白的标题（空字符串表示恢复默认标题）。 */
  title: string;
  pin: boolean;
  extra: E;
  titleChanged: boolean;
  pinChanged: boolean;
}

/**
 * 会话编辑弹窗（重命名 + 置顶 + 可选的平台自定义字段，如 WorkBuddy 的所属空间 / 任务分组）。
 *
 * 三个会话管理页共用同一套标题输入、置顶开关与保存逻辑；平台差异通过 `renderExtra` /
 * `note` / `onSave` 注入，不写平台分支。
 */
export function SessionEditDialog<E>({
  rawTitle,
  customTitle,
  pinned,
  subtitle,
  titleMaxLength,
  note,
  initialExtra,
  renderExtra,
  isExtraChanged,
  onSave,
  onClose,
  onSaved,
  savedMessage,
}: {
  /** 会话默认标题（输入框留空时的回退标题）。 */
  rawTitle: string;
  customTitle: string | null;
  pinned: boolean;
  subtitle: string;
  titleMaxLength?: number;
  /** 置顶开关下方的说明（平台差异提示）。 */
  note?: ReactNode;
  initialExtra: E;
  renderExtra?: (args: {
    extra: E;
    setExtra: (next: E) => void;
    disabled: boolean;
  }) => ReactNode;
  isExtraChanged?: (extra: E) => boolean;
  /** 保存：只有发生变化的字段才由调用方写进 patch 并调用平台接口。 */
  onSave: (next: SessionEditPayload<E>) => Promise<void>;
  onClose: () => void;
  onSaved: (msg: string) => void;
  /** 保存成功后的提示文案；不传时使用默认的「会话已更新」。 */
  savedMessage?: (next: SessionEditPayload<E>) => string;
}) {
  const [title, setTitle] = useState(customTitle ?? "");
  const [pin, setPin] = useState(pinned);
  const [extra, setExtra] = useState<E>(initialExtra);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function save() {
    const nextTitle = title.trim();
    const titleChanged = nextTitle !== (customTitle ?? "");
    const pinChanged = pin !== pinned;
    const extraChanged = isExtraChanged ? isExtraChanged(extra) : false;
    if (!titleChanged && !pinChanged && !extraChanged) {
      onClose();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const next: SessionEditPayload<E> = { title: nextTitle, pin, extra, titleChanged, pinChanged };
      await onSave(next);
      onSaved(savedMessage ? savedMessage(next) : "会话已更新");
    } catch (e) {
      setError(errText(e));
      setBusy(false);
    }
  }

  return (
    <Modal
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title="编辑会话"
      subtitle={subtitle}
      width={460}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onClose} disabled={busy}>
            取消
          </Button>
          <Button onClick={() => void save()} disabled={busy}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? "保存中…" : "保存"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3.5">
        {error ? <Notice tone="danger">{error}</Notice> : null}
        <Field label="会话标题" hint={`留空则使用默认标题「${rawTitle || "未命名会话"}」`}>
          <input
            style={inputStyle}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={rawTitle || "未命名会话"}
            autoFocus
            autoComplete="off"
            maxLength={titleMaxLength}
          />
        </Field>
        {renderExtra ? renderExtra({ extra, setExtra, disabled: busy }) : null}
        <div
          className="flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5"
          style={{ borderColor: "var(--border)", background: "var(--panel-2)" }}
        >
          <div>
            <div className="text-[12.5px] font-medium">置顶会话</div>
            <div className="text-[11.5px]" style={{ color: "var(--muted)" }}>
              置顶后会排在会话列表最前面
            </div>
          </div>
          <Switch checked={pin} onChange={setPin} disabled={busy} />
        </div>
        {note}
      </div>
    </Modal>
  );
}
