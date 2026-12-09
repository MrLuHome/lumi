import { useEffect, useRef } from "react";
import { DIFFERENCE_GAIN, type CompareMode } from "../../lib/compareModes";
import type { PhotoAsset } from "../../types";

interface CanvasImageLayerProps {
  photo: PhotoAsset;
  originalUrl: string;
  activeUrl: string;
  effectUrl: string | null;
  compareMode: CompareMode;
  showingOriginal: boolean;
  width: number;
  height: number;
}

export function CanvasImageLayer({
  photo,
  originalUrl,
  activeUrl,
  effectUrl,
  compareMode,
  showingOriginal,
  width,
  height,
}: CanvasImageLayerProps) {
  const diffCanvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    if (compareMode !== "difference" || !effectUrl || showingOriginal) return;
    const canvas = diffCanvasRef.current;
    if (!canvas) return;
    const w = Math.max(1, photo.previewWidth || width);
    const h = Math.max(1, photo.previewHeight || height);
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
  }, [compareMode, effectUrl, height, originalUrl, photo, showingOriginal, width]);

  if (compareMode === "difference" && !showingOriginal && effectUrl) {
    return (
      <canvas
        ref={diffCanvasRef}
        className="lumi-canvas-img"
        style={{ width: "100%", height: "100%" }}
      />
    );
  }

  return <img className="lumi-canvas-img" src={activeUrl} alt="人像预览" draggable={false} />;
}
