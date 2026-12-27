import type { ReactNode } from "react";
import { Button, Modal, Spinner } from "./ui";

/**
 * 通用确认弹窗：统一「取消 / 确认（可危险）/ 处理中…」按钮与忙碌时的关闭保护。
 * 业务正文（Notice / 段落）由调用方作为 children 传入。
 */
export function ConfirmDialog({
  open,
  title,
  busy,
  confirmLabel,
  busyLabel = "处理中…",
  variant = "danger",
  width = 440,
  onCancel,
  onConfirm,
  children,
}: {
  open: boolean;
  title: ReactNode;
  busy: boolean;
  confirmLabel: string;
  busyLabel?: string;
  variant?: "primary" | "danger";
  width?: number;
  onCancel: () => void;
  onConfirm: () => void;
  children: ReactNode;
}) {
  return (
    <Modal
      open={open}
      onClose={() => {
        if (!busy) onCancel();
      }}
      title={title}
      width={width}
      dismissible={!busy}
      footer={
        <>
          <Button variant="soft" onClick={onCancel} disabled={busy}>
            取消
          </Button>
          <Button variant={variant} onClick={onConfirm} disabled={busy}>
            {busy ? <Spinner size={14} /> : null}
            {busy ? busyLabel : confirmLabel}
          </Button>
        </>
      }
    >
      {children}
    </Modal>
  );
}
