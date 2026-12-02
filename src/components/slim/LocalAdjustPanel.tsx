import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Brush, Eraser, Layers, Trash2, Undo2 } from "lucide-react";
import type { PhotoAsset } from "../../types";
import {
  LOCAL_ADJUST_FIELDS,
  LOCAL_MASK_KINDS,
  defaultLocalAdjustLayer,
  localAdjustLayerIsActive,
  type LocalAdjustLayer,
  type LocalAdjustValues,
  type LocalMaskKind,
  type MaskPoint,
} from "../../state/params";
import { selectEffectUrl, useEditorStore } from "../../state/editorStore";
import { isDesktopRuntime } from "../../lib/platform";
import { Slider } from "../ui/Slider";

interface MaskStrokeDraft {
  erase: boolean;
  radius: number;
  points: MaskPoint[];
}

function kindLabel(kind: LocalMaskKind): string {
  return LOCAL_MASK_KINDS.find((item) => item.key === kind)?.label ?? "局部";
}

function cloneLayer(layer: LocalAdjustLayer): LocalAdjustLayer {
  return {
    ...layer,
    strokes: layer.strokes.map((stroke) => ({
      ...stroke,
      points: stroke.points.map((point) => ({ ...point })),
    })),
    linear: { ...layer.linear },
    radial: { ...layer.radial },
    adjustments: { ...layer.adjustments },
  };
}

/**
 * 局部调色面板（阶段 5）：画笔 / 线性 / 径向 / 主体 / 背景。
 *
 * 真实链路：面板收集一个图层（蒙版类型 + 选区 + 七项调色参数）→ 写入
 * `EditParams.localAdjustLayers` → Rust 统一管线在「暗角」之后执行
 * LocalAdjustEngine，预览与导出共用同一份归一化选区。
 * 主体/背景需要本地手动主体蒙版：没有时后端会如实跳过并返回原因。
 */
export function LocalAdjustPanel({ photo }: { photo: PhotoAsset | null }) {
  const effectUrl = useEditorStore(selectEffectUrl);
  const params = useEditorStore((state) => (state.activeId ? state.params[state.activeId] : null));
  const updateParams = useEditorStore((state) => state.updateParams);
  const renderStatus = useEditorStore((state) => state.renderStatus);
  const renderWarnings = useEditorStore((state) => state.renderWarnings);
  const renderError = useEditorStore((state) => state.renderError);
  const desktop = isDesktopRuntime();

  const layers = params?.localAdjustLayers ?? [];
  const [editing, setEditing] = useState<LocalAdjustLayer>(() => defaultLocalAdjustLayer(Date.now(), "brush"));
  const [activeStroke, setActiveStroke] = useState<MaskStrokeDraft | null>(null);
  const [painting, setPainting] = useState(false);
  const [brushPx, setBrushPx] = useState(30);
  const [erasing, setErasing] = useState(false);
  const nextIdRef = useRef(1);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const surfaceRef = useRef<HTMLDivElement | null>(null);
  const activeStrokeRef = useRef<MaskStrokeDraft | null>(null);

  const active = localAdjustLayerIsActive(editing);

  const setField = <K extends keyof LocalAdjustValues>(key: K, value: number) => {
    setEditing((current) => ({ ...current, adjustments: { ...current.adjustments, [key]: value } }));
  };

  const paintOverlay = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    if (width <= 0 || height <= 0) return;
    canvas.width = Math.round(width);
    canvas.height = Math.round(height);
    const context = canvas.getContext("2d");
    if (!context) return;
    context.clearRect(0, 0, canvas.width, canvas.height);
    if (editing.kind !== "brush") {
      context.globalCompositeOperation = "source-over";
      return;
    }
    const all: MaskStrokeDraft[] = activeStroke
      ? [...editing.strokes, activeStroke]
      : editing.strokes;
    for (const stroke of all) {
      if (stroke.points.length === 0) continue;
      context.beginPath();
      if (stroke.erase) {
        context.globalCompositeOperation = "destination-out";
        context.strokeStyle = "rgba(0,0,0,1)";
        context.fillStyle = "rgba(0,0,0,1)";
      } else {
        context.globalCompositeOperation = "source-over";
        context.strokeStyle = "rgba(120, 200, 255, 0.55)";
        context.fillStyle = "rgba(120, 200, 255, 0.55)";
      }
      context.lineWidth = Math.max(1, stroke.radius * width * 2);
      context.lineCap = "round";
      context.lineJoin = "round";
      const first = stroke.points[0];
      if (!first) continue;
      context.arc(first.x * width, first.y * height, context.lineWidth / 2, 0, Math.PI * 2);
      context.fill();
      const rest = stroke.points.slice(1);
      if (rest.length > 0) {
        context.beginPath();
        context.moveTo(first.x * width, first.y * height);
        for (const point of rest) {
          context.lineTo(point.x * width, point.y * height);
        }
        context.stroke();
      }
    }
    context.globalCompositeOperation = "source-over";
  }, [editing, activeStroke]);

  useEffect(() => {
    paintOverlay();
  }, [paintOverlay]);

  useEffect(() => {
    const surface = surfaceRef.current;
    if (!surface) return;
    const observer = new ResizeObserver(() => paintOverlay());
    observer.observe(surface);
    return () => observer.disconnect();
  }, [paintOverlay]);

  const normalizedPoint = useCallback((event: React.PointerEvent<HTMLCanvasElement>): MaskPoint => {
    const rect = event.currentTarget.getBoundingClientRect();
    return {
      x: Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width)),
      y: Math.min(1, Math.max(0, (event.clientY - rect.top) / rect.height)),
    };
  }, []);

  const beginStroke = (event: React.PointerEvent<HTMLCanvasElement>) => {
    if (!photo || editing.kind !== "brush") return;
    event.currentTarget.setPointerCapture(event.pointerId);
    const rect = event.currentTarget.getBoundingClientRect();
    const draft: MaskStrokeDraft = {
      erase: erasing,
      radius: Math.max(0.004, Math.min(0.25, brushPx / Math.max(1, rect.width))),
      points: [normalizedPoint(event)],
    };
    activeStrokeRef.current = draft;
    setActiveStroke(draft);
    setPainting(true);
  };

  const moveStroke = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const draft = activeStrokeRef.current;
    if (!draft) return;
    const point = normalizedPoint(event);
    const last = draft.points[draft.points.length - 1];
    if (last && Math.hypot(point.x - last.x, point.y - last.y) < 0.002) return;
    draft.points.push(point);
    setActiveStroke({ ...draft, points: [...draft.points] });
  };

  const endStroke = () => {
    const draft = activeStrokeRef.current;
    activeStrokeRef.current = null;
    setActiveStroke(null);
    setPainting(false);
    if (!draft) return;
    if (draft.points.length === 1) {
      const only = draft.points[0];
      if (only) draft.points.push({ ...only });
    }
    setEditing((current) => ({
      ...current,
      strokes: [...current.strokes, { ...draft, points: [...draft.points] }],
    }));
  };

  const undoStroke = () => {
    setEditing((current) => ({ ...current, strokes: current.strokes.slice(0, -1) }));
  };

  const startNew = (kind: LocalMaskKind) => {
    setEditing(defaultLocalAdjustLayer(Date.now() + nextIdRef.current++, kind));
  };

  const applyLayer = () => {
    if (!params) return;
    const layer: LocalAdjustLayer = { ...cloneLayer(editing), id: editing.id || Date.now() };
    layer.id = layer.id || Date.now() + nextIdRef.current++;
    updateParams(
      (current) => {
        const existing = current.localAdjustLayers.some((entry) => entry.id === layer.id);
        return {
          ...current,
          localAdjustLayers: existing
            ? current.localAdjustLayers.map((entry) => (entry.id === layer.id ? layer : entry))
            : [...current.localAdjustLayers, layer],
        };
      },
      `局部调色：${kindLabel(layer.kind)}`,
    );
    setEditing(defaultLocalAdjustLayer(Date.now() + nextIdRef.current++, layer.kind));
  };

  const removeLayer = (layerId: number) => {
    updateParams(
      (current) => ({
        ...current,
        localAdjustLayers: current.localAdjustLayers.filter((layer) => layer.id !== layerId),
      }),
      "删除局部调色图层",
    );
  };

  const toggleLayer = (layerId: number) => {
    updateParams(
      (current) => ({
        ...current,
        localAdjustLayers: current.localAdjustLayers.map((layer) =>
          layer.id === layerId ? { ...layer, enabled: !layer.enabled } : layer,
        ),
      }),
      "切换局部调色图层",
    );
  };

  const editLayer = (layerId: number) => {
    const found = layers.find((layer) => layer.id === layerId);
    if (found) setEditing(cloneLayer(found));
  };

  return (
    <section className="slim-panel">
      <header className="slim-panel-head">
        <div className="slim-title">
          <Layers size={15} />
          <span>局部调色</span>
        </div>
        <span className="slim-subtitle">{layers.length} 个已应用图层</span>
      </header>

      <div className="repair-features">
        {LOCAL_MASK_KINDS.map((item) => (
          <button
            key={item.key}
            type="button"
            className={`repair-feature ${editing.kind === item.key ? "is-active" : ""}`}
            onClick={() => startNew(item.key)}
            title={item.hint}
          >
            {item.label}
          </button>
        ))}
      </div>

      <div className="slim-notice">
        <span>{LOCAL_MASK_KINDS.find((item) => item.key === editing.kind)?.hint}</span>
      </div>

      {!desktop ? (
        <div className="slim-notice is-warning">
          <AlertTriangle size={13} />
          <span>浏览器预览模式不执行本地管线；参数会保存，桌面端可看到实际效果。</span>
        </div>
      ) : null}

      {editing.kind === "brush" ? (
        <>
          <div className="repair-surface" ref={surfaceRef}>
            <img src={effectUrl ?? photo?.previewUrl ?? ""} alt="局部调色预览" draggable={false} />
            <canvas
              ref={canvasRef}
              className={`repair-canvas ${painting ? "is-painting" : ""}`}
              onPointerDown={beginStroke}
              onPointerMove={moveStroke}
              onPointerUp={endStroke}
              onPointerCancel={endStroke}
            />
            <div className="repair-badge">
              <Brush size={12} />
              涂抹要调整的区域（蓝色为选区）
            </div>
          </div>
          <div className="repair-tools">
            <button type="button" className={`repair-tool ${!erasing ? "is-active" : ""}`} onClick={() => setErasing(false)}>
              <Brush size={13} /> 画笔
            </button>
            <button type="button" className={`repair-tool ${erasing ? "is-active" : ""}`} onClick={() => setErasing(true)}>
              <Eraser size={13} /> 橡皮擦
            </button>
            <button type="button" className="repair-tool" onClick={undoStroke} disabled={editing.strokes.length === 0}>
              <Undo2 size={13} /> 撤销笔触
            </button>
            <button type="button" className="repair-tool" onClick={() => setEditing((current) => ({ ...current, strokes: [] }))} disabled={editing.strokes.length === 0}>
              <Trash2 size={13} /> 清空
            </button>
          </div>
          <Slider label="画笔大小" value={brushPx} min={4} max={90} step={1} bipolar={false} defaultValue={30} suffix="px" onChange={setBrushPx} />
        </>
      ) : null}

      {editing.kind === "linear" ? (
        <div className="local-mask-grid">
          <Slider label="起点 X" value={Math.round(editing.linear.x1 * 100)} min={0} max={100} step={1} bipolar={false} defaultValue={15} suffix="%" onChange={(v) => setEditing((c) => ({ ...c, linear: { ...c.linear, x1: v / 100 } }))} />
          <Slider label="起点 Y" value={Math.round(editing.linear.y1 * 100)} min={0} max={100} step={1} bipolar={false} defaultValue={0} suffix="%" onChange={(v) => setEditing((c) => ({ ...c, linear: { ...c.linear, y1: v / 100 } }))} />
          <Slider label="终点 X" value={Math.round(editing.linear.x2 * 100)} min={0} max={100} step={1} bipolar={false} defaultValue={85} suffix="%" onChange={(v) => setEditing((c) => ({ ...c, linear: { ...c.linear, x2: v / 100 } }))} />
          <Slider label="终点 Y" value={Math.round(editing.linear.y2 * 100)} min={0} max={100} step={1} bipolar={false} defaultValue={0} suffix="%" onChange={(v) => setEditing((c) => ({ ...c, linear: { ...c.linear, y2: v / 100 } }))} />
        </div>
      ) : null}

      {editing.kind === "radial" ? (
        <div className="local-mask-grid">
          <Slider label="中心 X" value={Math.round(editing.radial.cx * 100)} min={0} max={100} step={1} bipolar={false} defaultValue={50} suffix="%" onChange={(v) => setEditing((c) => ({ ...c, radial: { ...c.radial, cx: v / 100 } }))} />
          <Slider label="中心 Y" value={Math.round(editing.radial.cy * 100)} min={0} max={100} step={1} bipolar={false} defaultValue={50} suffix="%" onChange={(v) => setEditing((c) => ({ ...c, radial: { ...c.radial, cy: v / 100 } }))} />
          <Slider label="半径 X" value={Math.round(editing.radial.rx * 100)} min={1} max={100} step={1} bipolar={false} defaultValue={30} suffix="%" onChange={(v) => setEditing((c) => ({ ...c, radial: { ...c.radial, rx: v / 100 } }))} />
          <Slider label="半径 Y" value={Math.round(editing.radial.ry * 100)} min={1} max={100} step={1} bipolar={false} defaultValue={30} suffix="%" onChange={(v) => setEditing((c) => ({ ...c, radial: { ...c.radial, ry: v / 100 } }))} />
          <Slider label="旋转" value={Math.round((editing.radial.rotation * 180) / Math.PI)} min={-180} max={180} step={1} bipolar={true} defaultValue={0} suffix="°" onChange={(v) => setEditing((c) => ({ ...c, radial: { ...c.radial, rotation: (v * Math.PI) / 180 } }))} />
        </div>
      ) : null}

      {LOCAL_ADJUST_FIELDS.map((field) => (
        <Slider
          key={field.key}
          label={field.label}
          value={editing.adjustments[field.key]}
          min={-100}
          max={100}
          step={1}
          bipolar
          defaultValue={0}
          onChange={(value) => setField(field.key, value)}
        />
      ))}

      <Slider label="羽化" value={editing.featherPx} min={0} max={64} step={1} bipolar={false} defaultValue={6} suffix="px" onChange={(v) => setEditing((current) => ({ ...current, featherPx: v }))} />
      <Slider label="不透明度" value={Math.round(editing.opacity * 100)} min={0} max={100} step={1} bipolar={false} defaultValue={100} suffix="%" onChange={(v) => setEditing((current) => ({ ...current, opacity: v / 100 }))} />

      <label className="repair-checkbox">
        <input type="checkbox" checked={editing.invert} onChange={(event) => setEditing((current) => ({ ...current, invert: event.target.checked }))} />
        反选选区
      </label>

      <div className="repair-actions">
        <button type="button" className="repair-apply" onClick={applyLayer} disabled={!active}>
          {layers.some((layer) => layer.id === editing.id) ? "更新图层" : "应用到图像"}
        </button>
      </div>

      {(!active) ? (
        <div className="slim-notice">
          <span>
            {editing.kind === "brush" && editing.strokes.length === 0
              ? "先在画面上涂抹区域，再调整参数"
              : "调整任意参数后即可应用"}
          </span>
        </div>
      ) : null}

      {renderStatus === "rendering" ? <div className="repair-status">正在渲染…</div> : null}
      {renderError ? <div className="repair-error">{renderError}</div> : null}
      {renderWarnings.length > 0 ? (
        <ul className="repair-warnings">
          {renderWarnings.map((warning, index) => (
            <li key={`${index}-${warning}`}>{warning}</li>
          ))}
        </ul>
      ) : null}

      {layers.length > 0 ? (
        <div className="repair-layers">
          <div className="repair-layers-title">已应用图层</div>
          {layers.map((layer) => (
            <div key={layer.id} className={`repair-layer ${layer.enabled ? "" : "is-disabled"}`}>
              <button type="button" className="repair-layer-name" onClick={() => editLayer(layer.id)} title="点击编辑">
                {kindLabel(layer.kind)} · {localAdjustLayerIsActive(layer) ? "已生效" : "未生效"}
              </button>
              <button type="button" className="repair-tool" onClick={() => toggleLayer(layer.id)}>
                {layer.enabled ? "停用" : "启用"}
              </button>
              <button type="button" className="repair-tool" onClick={() => removeLayer(layer.id)}>
                <Trash2 size={12} />
              </button>
            </div>
          ))}
        </div>
      ) : null}
    </section>
  );
}
