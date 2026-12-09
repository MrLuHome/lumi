import { Columns2, Eye, Layers, Maximize2, Square, ZoomIn, ZoomOut } from "lucide-react";
import type { ReactNode } from "react";
import { Button } from "../../design-system/primitives";
import type { CompareMode } from "../../lib/compareModes";

interface CanvasControlsProps {
  zoom: number;
  compareMode: CompareMode;
  showingOriginal: boolean;
  originalPinned: boolean;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onResetView: () => void;
  onZoomTo100: () => void;
  onCompareModeChange: (mode: CompareMode) => void;
  onHoldOriginal: (hold: boolean) => void;
  onToggleOriginalPin: () => void;
}

const COMPARE_OPTIONS: { id: CompareMode; label: string; icon: ReactNode }[] = [
  { id: "off", label: "成片", icon: <Square size={12} /> },
  { id: "split", label: "分屏", icon: <Columns2 size={12} /> },
  { id: "difference", label: "差异", icon: <Layers size={12} /> },
];

export function CanvasControls({
  zoom,
  compareMode,
  showingOriginal,
  originalPinned,
  onZoomIn,
  onZoomOut,
  onResetView,
  onZoomTo100,
  onCompareModeChange,
  onHoldOriginal,
  onToggleOriginalPin,
}: CanvasControlsProps) {
  return (
    <div className="lumi-canvas-hud" role="toolbar" aria-label="画布控制">
      <div className="lumi-hud-group">
        <Button variant="ghost" size="icon" onClick={onZoomOut} title="缩小" aria-label="缩小">
          <ZoomOut size={14} />
        </Button>
        <span className="lumi-hud-zoom tabular-nums">{Math.round(zoom * 100)}%</span>
        <Button variant="ghost" size="icon" onClick={onZoomIn} title="放大" aria-label="放大">
          <ZoomIn size={14} />
        </Button>
        <Button variant="ghost" size="sm" onClick={onResetView} title="适合窗口">
          <Maximize2 size={12} />
          <span>适应</span>
        </Button>
        <Button variant="ghost" size="sm" onClick={onZoomTo100} title="100% 像素检视">
          <span>1:1</span>
        </Button>
      </div>

      <span className="lumi-divider-v" aria-hidden="true" />

      <div className="lumi-hud-group">
        {COMPARE_OPTIONS.map((m) => (
          <Button
            key={m.id}
            variant="ghost"
            size="sm"
            active={compareMode === m.id}
            onClick={() => onCompareModeChange(m.id)}
          >
            {m.icon}
            <span>{m.label}</span>
          </Button>
        ))}
      </div>

      <span className="lumi-divider-v" aria-hidden="true" />

      <Button
        variant="ghost"
        size="sm"
        active={showingOriginal}
        onPointerDown={() => onHoldOriginal(true)}
        onPointerUp={() => onHoldOriginal(false)}
        onPointerLeave={() => onHoldOriginal(false)}
        onClick={onToggleOriginalPin}
        title="按住或点击对比原图 (空格键)"
      >
        <Eye size={13} />
        <span>{originalPinned ? "锁定原图" : "对比原图"}</span>
      </Button>
    </div>
  );
}
