import { AlertTriangle, CheckCircle2, Info, X } from "lucide-react";

export interface ToastItem {
  id: number;
  kind: "info" | "success" | "error";
  text: string;
}

export function ToastHost({
  items,
  onDismiss,
}: {
  items: ToastItem[];
  onDismiss: (id: number) => void;
}) {
  if (items.length === 0) return null;

  return (
    <div className="ds-toast-stack" role="status" aria-live="polite">
      {items.map((item) => (
        <div key={item.id} className={`ds-toast ds-toast--${item.kind}`}>
          {item.kind === "success" ? (
            <CheckCircle2 size={14} style={{ color: "var(--success)", flexShrink: 0 }} />
          ) : item.kind === "error" ? (
            <AlertTriangle size={14} style={{ color: "var(--danger)", flexShrink: 0 }} />
          ) : (
            <Info size={14} style={{ color: "var(--info)", flexShrink: 0 }} />
          )}
          <span style={{ lineHeight: 1.35 }}>{item.text}</span>
          <button
            type="button"
            aria-label="关闭提示"
            onClick={() => onDismiss(item.id)}
            style={{ color: "var(--text-muted)", marginLeft: 4, display: "inline-flex" }}
          >
            <X size={13} />
          </button>
        </div>
      ))}
    </div>
  );
}
