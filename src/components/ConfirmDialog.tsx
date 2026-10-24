import { useEffect, type ReactNode } from "react";
import { AlertTriangle, X } from "lucide-react";

export function ConfirmDialog({
  open,
  title,
  description,
  confirmLabel = "Confirm",
  cancelLabel = "Cancel",
  danger = false,
  accent = false,
  icon,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: string;
  description: ReactNode;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
  accent?: boolean;
  icon?: ReactNode;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  useEffect(() => {
    if (!open) return;
    const handler = (event: KeyboardEvent) => {
      if (event.key === "Escape") onCancel();
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [open, onCancel]);

  if (!open) return null;

  return (
    <div className="modal-backdrop" onMouseDown={onCancel}>
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="confirm-title"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="modal-head">
          <div className={`modal-icon ${danger ? "danger" : accent ? "accent" : ""}`}>
            {icon ?? <AlertTriangle size={20} />}
          </div>
          <div>
            <h2 id="confirm-title">{title}</h2>
            <div className="modal-copy">{description}</div>
          </div>
          <button className="icon-button ghost" onClick={onCancel} aria-label="Close">
            <X size={17} />
          </button>
        </div>
        <div className="modal-actions">
          <button className="button secondary" onClick={onCancel}>
            {cancelLabel}
          </button>
          <button
            className={`button ${danger ? "danger" : "primary"}`}
            onClick={onConfirm}
          >
            {confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
