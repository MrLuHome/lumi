import { useEffect, type ReactNode } from "react";
import { X } from "lucide-react";
import { Button } from "./Button";

export interface ModalProps {
  open: boolean;
  title: string;
  maxWidth?: number;
  onClose: () => void;
  children: ReactNode;
}

export function Modal({ open, title, maxWidth = 760, onClose, children }: ModalProps) {
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      className="ds-modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={title}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="ds-modal" style={{ maxWidth }}>
        <header className="ds-modal-header">
          <h2 className="ds-modal-title" style={{ margin: 0 }}>
            {title}
          </h2>
          <Button variant="ghost" size="icon" onClick={onClose} aria-label="关闭">
            <X size={15} />
          </Button>
        </header>
        <div className="ds-modal-body">{children}</div>
      </div>
    </div>
  );
}
