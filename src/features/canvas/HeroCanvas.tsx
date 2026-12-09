import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Columns2,
  Eye,
  FolderOpen,
  GripVertical,
  ImagePlus,
  Layers,
  Maximize2,
  Square,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { Button } from "../../design-system/primitives";
import { useOriginalView } from "../../hooks/useOriginalView";
import { DIFFERENCE_GAIN, type CompareMode } from "../../lib/compareModes";
import { useEditorStore } from "../../state/editorStore";
import type { PhotoAsset } from "../../types";

interface HeroCanvasProps {
  photo: PhotoAsset | null;
  effectUrl: string | null;
  dragOver: boolean;
  onImport: () => void;
  onOpenProject: () => void;
}

export function HeroCanvas({
  photo,
  effectUrl,
  dragOver,
  onImport,
  onOpenProject,
}: HeroCanvasProps) {
  const viewportRef = useRef<HTMLDivElement>(null);
  const diffCanvasRef = useRef<HTMLCanvasElement>(null);
  const splitDragRef = useRef(false);
  const panDragRef = useRef<{ startX: number; startY: number; origX: number; origY: number } | null>(
    null,
  );

  const [stageSize, setStageSize] = useState({ width: 960, height: 640 });

  const zoom = useEditorStore((s) => s.zoom);
  const pan = useEditorStore((s) => s.pan);
  const compareMode = useEditorStore((s) => s.compareMode);
  const compareSplit = useEditorStore((s) => s.compareSplit);
  const originalPinned = useEditorStore((s) => s.originalPinned);
  const renderProgress = useEditorStore((s) => s.renderProgress);
  const faceStatus = useEditorStore((s) => s.faceStatus);
  const faceProgress = useEditorStore((s) => s.faceProgress);
  const oneClickStatus = useEditorStore((s) => s.oneClick.status);
  const beautyProgress = useEditorStore((s) => s.beautyProgress);

  const setZoom = useEditorStore((s) => s.setZoom);
  const setPan = useEditorStore((s) => s.setPan);
  const setViewport = useEditorStore((s) => s.setViewport);
  const setCompareMode = useEditorStore((s) => s.setCompareMode);
  const setCompareSplit = useEditorStore((s) => s.setCompareSplit);
  const setHoldOriginal = useEditorStore((s) => s.setHoldOriginal);
  const setOriginalPinned = useEditorStore((s) => s.setOriginalPinned);

  const originalView = useOriginalView();

  const resetView = useCallback(() => {
    setZoom(1);
    setPan({ x: 0, y: 0 });
  }, [setPan, setZoom]);

  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        setStageSize({ width: rect.width, height: rect.height });
        setViewport({ width: rect.width, height: rect.height });
      }
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(el);
    return () => observer.disconnect();
  }, [setViewport]);

  const fittedSize = useMemo(() => {
    if (!photo) return { width: 0, height: 0 };
    const iw = Math.max(1, photo.previewWidth || photo.width);
    const ih = Math.max(1, photo.previewHeight || photo.height);
    const maxW = Math.max(120, stageSize.width - 56);
    const maxH = Math.max(120, stageSize.height - 96);
    const scale = Math.min(maxW / iw, maxH / ih);
    return {
      width: Math.round(iw * scale),
      height: Math.round(ih * scale),
    };
  }, [photo, stageSize.height, stageSize.width]);

  const originalUrl = photo?.previewUrl ?? "";
  const renderedUrl = effectUrl || originalUrl;
  const activeUrl = originalView.showingOriginal ? originalUrl : renderedUrl;

  useEffect(() => {
    if (compareMode !== "difference" || !photo || !effectUrl || originalView.showingOriginal) {
      return;
    }
    const canvas = diffCanvasRef.current;
    if (!canvas) return;
    const w = Math.max(1, photo.previewWidth || fittedSize.width);
    const h = Math.max(1, photo.previewHeight || fittedSize.height);
    let disposed = false;
    const origImg = new Image();
    const effImg = new Image();
    let loaded = 0;

    const draw = () => {
      loaded += 1;
      if (loaded < 2 || disposed) return;
      canvas.width = w;
      canvas.height = h;
      const off = document.createElement("canvas");
      off.width = w;
      off.height = h;
      const offCtx = off.getContext("2d");
      const ctx = canvas.getContext("2d");
      if (!offCtx || !ctx) return;
      offCtx.drawImage(origImg, 0, 0, w, h);
      offCtx.globalCompositeOperation = "difference";
      offCtx.drawImage(effImg, 0, 0, w, h);
      ctx.globalCompositeOperation = "source-over";
      ctx.drawImage(off, 0, 0);
      ctx.globalCompositeOperation = "lighter";
      for (let i = 1; i < DIFFERENCE_GAIN; i += 1) {
        ctx.drawImage(off, 0, 0);
      }
      ctx.globalCompositeOperation = "source-over";
    };

    origImg.onload = draw;
    effImg.onload = draw;
    origImg.src = originalUrl;
    effImg.src = effectUrl;
    return () => {
      disposed = true;
      origImg.onload = null;
      effImg.onload = null;
    };
  }, [compareMode, effectUrl, fittedSize.height, fittedSize.width, originalUrl, originalView.showingOriginal, photo]);

  const handleWheel = useCallback(
    (e: React.WheelEvent<HTMLDivElement>) => {
      if (!photo) return;
      e.preventDefault();
      const factor = e.deltaY < 0 ? 1.09 : 0.92;
      setZoom(zoom * factor);
    },
    [photo, setZoom, zoom],
  );

  const handlePointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (!photo || e.button !== 0 || splitDragRef.current) return;
      e.currentTarget.setPointerCapture(e.pointerId);
      panDragRef.current = {
        startX: e.clientX,
        startY: e.clientY,
        origX: pan.x,
        origY: pan.y,
      };
    },
    [pan.x, pan.y, photo],
  );

  const handlePointerMove = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (splitDragRef.current) {
        const frame = e.currentTarget.querySelector(".lumi-canvas-frame");
        if (frame) {
          const rect = frame.getBoundingClientRect();
          if (rect.width > 0) {
            const ratio = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
            setCompareSplit(ratio);
          }
        }
        return;
      }
      if (!panDragRef.current) return;
      const dx = e.clientX - panDragRef.current.startX;
      const dy = e.clientY - panDragRef.current.startY;
      setPan({
        x: panDragRef.current.origX + dx,
        y: panDragRef.current.origY + dy,
      });
    },
    [setCompareSplit, setPan],
  );

  const handlePointerUp = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    splitDragRef.current = false;
    panDragRef.current = null;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
  }, []);

  const zoomTo100 = useCallback(() => {
    if (!photo || fittedSize.width <= 0) return;
    const actualW = photo.width || photo.previewWidth;
    const ratio = actualW / fittedSize.width;
    setZoom(Math.min(4, Math.max(0.2, ratio)));
    setPan({ x: 0, y: 0 });
  }, [fittedSize.width, photo, setPan, setZoom]);

  const statusPillText = useMemo(() => {
    if (oneClickStatus === "analyzing" || oneClickStatus === "applying") {
      const pct = beautyProgress ? ` ${Math.round(beautyProgress.progress * 100)}%` : "";
      return `AI 正在分析并生成精修方案${pct}…`;
    }
    if (faceStatus === "loading") {
      const pct = faceProgress ? ` ${Math.round(faceProgress.progress * 100)}%` : "";
      return `正在识别人脸特征${pct}…`;
    }
    if (renderProgress) {
      const stage = renderProgress.stage || "正在渲染预览";
      const pct = ` ${Math.round(renderProgress.progress * 100)}%`;
      return `${stage}${pct}`;
    }
    return null;
  }, [beautyProgress, faceProgress, faceStatus, oneClickStatus, renderProgress]);

  if (!photo) {
    return (
      <main className={`lumi-canvas-stage ${dragOver ? "is-drag-over" : ""}`}>
        <div className="lumi-empty-hero">
          <div className="lumi-empty-icon">
            <ImagePlus size={24} />
          </div>
          <h1 className="lumi-empty-title">开始您的 AI 人像精修</h1>
          <p className="lumi-empty-desc">
            将人像照片拖拽至此处，或点击下方按钮导入。支持 JPG、PNG、WebP、TIFF 与主流相机 RAW 格式。
          </p>
          <div style={{ display: "flex", gap: 10, marginTop: 4 }}>
            <Button variant="primary" size="lg" onClick={onImport}>
              <ImagePlus size={15} />
              <span>导入照片</span>
            </Button>
            <Button variant="secondary" size="lg" onClick={onOpenProject}>
              <FolderOpen size={15} />
              <span>打开项目</span>
            </Button>
          </div>
        </div>
      </main>
    );
  }

  return (
    <main className={`lumi-canvas-stage ${dragOver ? "is-drag-over" : ""}`}>
      {statusPillText ? (
        <div className="lumi-canvas-status-pill" role="status">
          <span className="lumi-spinner" aria-hidden="true" />
          <span>{statusPillText}</span>
        </div>
      ) : null}

      <div
        ref={viewportRef}
        className="lumi-canvas-viewport"
        onWheel={handleWheel}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
        onDoubleClick={resetView}
      >
        <div
          className="lumi-canvas-frame"
          style={{
            width: fittedSize.width,
            height: fittedSize.height,
            transform: `translate3d(${pan.x}px, ${pan.y}px, 0) scale(${zoom})`,
          }}
        >
          {compareMode === "difference" && !originalView.showingOriginal && effectUrl ? (
            <canvas
              ref={diffCanvasRef}
              className="lumi-canvas-img"
              style={{ width: "100%", height: "100%" }}
            />
          ) : (
            <img className="lumi-canvas-img" src={activeUrl} alt="人像预览" draggable={false} />
          )}

          {compareMode === "split" && !originalView.showingOriginal && effectUrl ? (
            <>
              <div
                className="lumi-split-layer"
                style={{ clipPath: `inset(0 ${(1 - compareSplit) * 100}% 0 0)` }}
              >
                <img
                  className="lumi-canvas-img"
                  src={originalUrl}
                  alt="原图对比"
                  draggable={false}
                />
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
                  splitDragRef.current = true;
                }}
              >
                <div className="lumi-split-knob">
                  <GripVertical size={13} />
                </div>
              </div>
            </>
          ) : null}

          {originalView.showingOriginal ? (
            <span className="lumi-canvas-tag" style={{ left: 10 }}>
              原图预览
            </span>
          ) : null}
        </div>
      </div>

      {/* Floating Bottom HUD */}
      <div className="lumi-canvas-hud" role="toolbar" aria-label="画布控制">
        <div className="lumi-hud-group">
          <Button
            variant="ghost"
            size="icon"
            onClick={() => setZoom(zoom * 0.85)}
            title="缩小"
            aria-label="缩小"
          >
            <ZoomOut size={14} />
          </Button>
          <span className="lumi-hud-zoom tabular-nums">{Math.round(zoom * 100)}%</span>
          <Button
            variant="ghost"
            size="icon"
            onClick={() => setZoom(zoom * 1.18)}
            title="放大"
            aria-label="放大"
          >
            <ZoomIn size={14} />
          </Button>
          <Button variant="ghost" size="sm" onClick={resetView} title="适合窗口">
            <Maximize2 size={12} />
            <span>适应</span>
          </Button>
          <Button variant="ghost" size="sm" onClick={zoomTo100} title="100% 像素检视">
            <span>1:1</span>
          </Button>
        </div>

        <span className="lumi-divider-v" aria-hidden="true" />

        <div className="lumi-hud-group">
          {(
            [
              { id: "off", label: "成片", icon: <Square size={12} /> },
              { id: "split", label: "分屏", icon: <Columns2 size={12} /> },
              { id: "difference", label: "差异", icon: <Layers size={12} /> },
            ] as { id: CompareMode; label: string; icon: React.ReactNode }[]
          ).map((m) => (
            <Button
              key={m.id}
              variant="ghost"
              size="sm"
              active={compareMode === m.id}
              onClick={() => setCompareMode(m.id)}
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
          active={originalView.showingOriginal}
          onPointerDown={() => setHoldOriginal(true)}
          onPointerUp={() => setHoldOriginal(false)}
          onPointerLeave={() => setHoldOriginal(false)}
          onClick={() => setOriginalPinned(!originalPinned)}
          title="按住或点击对比原图 (空格键)"
        >
          <Eye size={13} />
          <span>{originalPinned ? "锁定原图" : "对比原图"}</span>
        </Button>
      </div>
    </main>
  );
}
