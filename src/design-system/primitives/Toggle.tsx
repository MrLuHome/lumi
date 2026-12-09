export interface ToggleProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  ariaLabel?: string;
}

export function Toggle({ checked, onChange, disabled = false, ariaLabel }: ToggleProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      className={`ds-toggle ${checked ? "is-checked" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span className="ds-toggle-thumb" />
    </button>
  );
}
