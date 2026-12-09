import { useCallback, useRef, useState } from "react";

export interface SliderProps {
  label: string;
  value: number;
  min?: number;
  max?: number;
  step?: number;
  defaultValue?: number;
  unit?: string;
  disabled?: boolean;
  title?: string;
  formatValue?: (value: number) => string;
  onChange: (value: number) => void;
  onCommit?: (value: number) => void;
}

function clamp(v: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, v));
}

function snap(v: number, step: number, min: number): number {
  const steps = Math.round((v - min) / step);
  const raw = min + steps * step;
  return Number(raw.toFixed(4));
}

export function Slider({
  label,
  value,
  min = 0,
  max = 100,
  step = 1,
  defaultValue = 0,
  unit = "",
  disabled = false,
  title,
  formatValue,
  onChange,
  onCommit,
}: SliderProps) {
  const trackRef = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);

  const safeValue = clamp(Number.isFinite(value) ? value : defaultValue, min, max);
  const span = Math.max(1e-6, max - min);
  const percent = ((safeValue - min) / span) * 100;
  const isBipolar = min < 0 && max > 0;
  const originPercent = isBipolar ? ((0 - min) / span) * 100 : 0;
  const modified = Math.abs(safeValue - defaultValue) > step * 0.25;

  const fillLeft = isBipolar ? Math.min(originPercent, percent) : 0;
  const fillWidth = isBipolar ? Math.abs(percent - originPercent) : percent;

  const valueFromClientX = useCallback(
    (clientX: number): number => {
      const rect = trackRef.current?.getBoundingClientRect();
      if (!rect || rect.width <= 0) return safeValue;
      const ratio = clamp((clientX - rect.left) / rect.width, 0, 1);
      return clamp(snap(min + ratio * span, step, min), min, max);
    },
    [max, min, safeValue, span, step],
  );

  const handlePointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (disabled || e.button !== 0) return;
      e.currentTarget.setPointerCapture(e.pointerId);
      setDragging(true);
      const next = valueFromClientX(e.clientX);
      onChange(next);
    },
    [disabled, onChange, valueFromClientX],
  );

  const handlePointerMove = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (!dragging || disabled) return;
      const next = valueFromClientX(e.clientX);
      if (next !== safeValue) {
        onChange(next);
      }
    },
    [disabled, dragging, onChange, safeValue, valueFromClientX],
  );

  const handlePointerUp = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (!dragging) return;
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
      setDragging(false);
      const next = valueFromClientX(e.clientX);
      onCommit?.(next);
    },
    [dragging, onCommit, valueFromClientX],
  );

  const handleReset = useCallback(() => {
    if (disabled) return;
    onChange(defaultValue);
    onCommit?.(defaultValue);
  }, [defaultValue, disabled, onChange, onCommit]);

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLDivElement>) => {
      if (disabled) return;
      const delta = e.shiftKey ? step * 10 : step;
      if (e.key === "ArrowRight" || e.key === "ArrowUp") {
        e.preventDefault();
        const next = clamp(snap(safeValue + delta, step, min), min, max);
        onChange(next);
        onCommit?.(next);
      } else if (e.key === "ArrowLeft" || e.key === "ArrowDown") {
        e.preventDefault();
        const next = clamp(snap(safeValue - delta, step, min), min, max);
        onChange(next);
        onCommit?.(next);
      } else if (e.key === "Home" || e.key === "Backspace") {
        e.preventDefault();
        handleReset();
      }
    },
    [disabled, handleReset, max, min, onChange, onCommit, safeValue, step],
  );

  const displayText = formatValue
    ? formatValue(safeValue)
    : `${isBipolar && safeValue > 0 ? "+" : ""}${Math.round(safeValue * 10) / 10}${unit}`;

  return (
    <div
      className={`ds-slider ${modified ? "is-modified" : ""} ${disabled ? "is-disabled" : ""}`}
      title={title}
    >
      <div className="ds-slider-header">
        <span className="ds-slider-label">
          {modified ? <span className="ds-slider-dot" aria-hidden="true" /> : null}
          {label}
        </span>
        <button
          type="button"
          className="ds-slider-value"
          onClick={handleReset}
          title={modified ? "点击复位默认值" : undefined}
          tabIndex={-1}
        >
          {displayText}
        </button>
      </div>
      <div
        ref={trackRef}
        className={`ds-slider-track-wrap ${dragging ? "is-dragging" : ""}`}
        role="slider"
        tabIndex={disabled ? -1 : 0}
        aria-label={label}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={safeValue}
        aria-disabled={disabled || undefined}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
        onDoubleClick={handleReset}
        onKeyDown={handleKeyDown}
      >
        <div className="ds-slider-track">
          {isBipolar ? (
            <span className="ds-slider-origin" style={{ left: `${originPercent}%` }} />
          ) : null}
          <span
            className="ds-slider-fill"
            style={{ left: `${fillLeft}%`, width: `${fillWidth}%` }}
          />
          <span className="ds-slider-thumb" style={{ left: `${percent}%` }} />
        </div>
      </div>
    </div>
  );
}
