import { GripVertical } from "lucide-react";

interface CompareOverlayProps {
  originalUrl: string;
  compareSplit: number;
  onStartSplitDrag: () => void;
}

export function CompareOverlay({
  originalUrl,
  compareSplit,
  onStartSplitDrag,
}: CompareOverlayProps) {
  return (
    <>
      <div
        className="lumi-split-layer"
        style={{ clipPath: `inset(0 ${(1 - compareSplit) * 100}% 0 0)` }}
      >
        <img className="lumi-canvas-img" src={originalUrl} alt="原图对比" draggable={false} />
      </div>
      <span className="lumi-canvas-tag" style={{ left: 10 }}>
        原图
      </span>
      <span className="lumi-canvas-tag" style={{ right: 10 }}>
        成片
      </span>
      <div
        className="lumi-split-handle"
        style={{ left: `${compareSplit * 100}%` }}
        onPointerDown={(e) => {
          e.stopPropagation();
          onStartSplitDrag();
        }}
      >
        <div className="lumi-split-knob">
          <GripVertical size={13} />
        </div>
      </div>
    </>
  );
}
