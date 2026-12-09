import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { FolderOpen, ImagePlus } from "lucide-react";
import { Button } from "../../design-system/primitives";
import { useOriginalView } from "../../hooks/useOriginalView";
import { useEditorStore } from "../../state/editorStore";
import type { PhotoAsset } from "../../types";
import { CanvasControls } from "./CanvasControls";
import { CanvasImageLayer } from "./CanvasImageLayer";
import { CompareOverlay } from "./CompareOverlay";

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
  const setZoom = useEditorStore((s) => s.setZoom);
  const setPan = useEditorStore((s) => s.setPan);
  const setViewport = useEditorStore((s) => s.setViewport);
  const setCompareMode = useEditorStore((s) => s.setCompareMode);
  const setCompareSplit = useEditorStore((s) => s.setCompareSplit);
  const setHoldOriginal = useEditorStore((s) => s.setHoldOriginal);
  const setOriginalPinned = useEditorStore((s) => s.setOriginalPinned);
  const renderProgress = useEditorStore((s) => s.renderProgress);
  const faceStatus = useEditorStore((s) => s.faceStatus);
  const faceProgress = useEditorStore((s) => s.faceProgress);
  const beautyProgress = useEditorStore((s) => s.beautyProgress);
  const oneClickStatus = useEditorStore((s) => s.oneClick.status);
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

  const handleWheel = useCallback(
    (e: React.WheelEvent<HTMLDivElement>) => {
      if (!photo) return;
      e.preventDefault();
      setZoom(zoom * (e.deltaY < 0 ? 1.09 : 0.92));
    },
    [photo, setZoom, zoom],
  );

  const handlePointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (!photo || e.button !== 0 || splitDragRef.current) return;
      e.currentTarget.setPointerCapture(e.pointerId);
      panDragRef.current = { startX: e.clientX, startY: e.clientY, origX: pan.x, origY: pan.y };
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
            setCompareSplit(Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width)));
          }
        }
        return;
      }
      if (!panDragRef.current) return;
      setPan({
        x: panDragRef.current.origX + (e.clientX - panDragRef.current.startX),
        y: panDragRef.current.origY + (e.clientY - panDragRef.current.startY),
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
    setZoom(Math.min(4, Math.max(0.2, actualW / fittedSize.width)));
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
      return `${renderProgress.stage || "正在渲染预览"} ${Math.round(renderProgress.progress * 100)}%`;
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
          <CanvasImageLayer
            photo={photo}
            originalUrl={originalUrl}
            activeUrl={activeUrl}
            effectUrl={effectUrl}
            compareMode={compareMode}
            showingOriginal={originalView.showingOriginal}
            width={fittedSize.width}
            height={fittedSize.height}
          />

          {compareMode === "split" && !originalView.showingOriginal && effectUrl ? (
            <CompareOverlay
              originalUrl={originalUrl}
              compareSplit={compareSplit}
              onStartSplitDrag={() => {
                splitDragRef.current = true;
              }}
            />
          ) : null}

          {originalView.showingOriginal ? (
            <span className="lumi-canvas-tag" style={{ left: 10 }}>
              原图预览
            </span>
          ) : null}
        </div>
      </div>

      <CanvasControls
        zoom={zoom}
        compareMode={compareMode}
        showingOriginal={originalView.showingOriginal}
        originalPinned={originalPinned}
        onZoomIn={() => setZoom(zoom * 1.18)}
        onZoomOut={() => setZoom(zoom * 0.85)}
        onResetView={resetView}
        onZoomTo100={zoomTo100}
        onCompareModeChange={setCompareMode}
        onHoldOriginal={setHoldOriginal}
        onToggleOriginalPin={() => setOriginalPinned(!originalPinned)}
      />
    </main>
  );
}
