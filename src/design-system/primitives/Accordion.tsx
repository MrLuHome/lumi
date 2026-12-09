import { useState, type ReactNode } from "react";
import { ChevronDown } from "lucide-react";

export interface AccordionProps {
  title: string;
  badge?: string;
  defaultOpen?: boolean;
  open?: boolean;
  onToggle?: (open: boolean) => void;
  extra?: ReactNode;
  children: ReactNode;
}

export function Accordion({
  title,
  badge,
  defaultOpen = false,
  open: controlledOpen,
  onToggle,
  extra,
  children,
}: AccordionProps) {
  const [internalOpen, setInternalOpen] = useState(defaultOpen);
  const isOpen = controlledOpen ?? internalOpen;

  const handleToggle = () => {
    const next = !isOpen;
    if (controlledOpen === undefined) setInternalOpen(next);
    onToggle?.(next);
  };

  return (
    <section className="ds-accordion">
      <button
        type="button"
        className="ds-accordion-trigger"
        aria-expanded={isOpen}
        onClick={handleToggle}
      >
        <span className="ds-accordion-title">
          <span>{title}</span>
          {badge ? <span className="ds-accordion-badge">{badge}</span> : null}
        </span>
        <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
          {extra}
          <ChevronDown
            size={14}
            style={{
              color: "var(--text-muted)",
              transform: isOpen ? "rotate(180deg)" : "rotate(0deg)",
              transition: "transform 160ms var(--ease-out)",
            }}
          />
        </span>
      </button>
      {isOpen ? <div className="ds-accordion-body">{children}</div> : null}
    </section>
  );
}
