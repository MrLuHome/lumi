import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Brush, Eraser, Layers, RefreshCw, Sparkles, Trash2, Undo2 } from "lucide-react";
import type { PhotoAsset, RepairCapability } from "../../types";
import {
  REPAIR_FEATURES,
  type MaskPoint,
  type RepairFeatureKind,
  type RepairLayer,
  type RepairMethodKind,
} from "../../state/params";
import { selectEffectUrl, useEditorStore } from "../../state/editorStore";
import { repairCapabilities } from "../../lib/backend";
import { isDesktopRuntime } from "../../lib/platform";
import { Slider } from "../ui/Slider";

const METHOD_LABELS: Record<RepairMethodKind, string> = {
  auto: "自动选择方法",
  patch: "补丁合成（重复纹理更自然）",
  fill: "扩散填充（小面积更稳）",
};

function cloneStrokes(strokes: MaskStrokeDraft[]): MaskStrokeDraft[] {
  return strokes.map((stroke) => ({ ...stroke, points: stroke.points.map((point) => ({ ...point })) }));
}

/** 草稿笔触：与最终 MaskStroke 结构一致，单独命名便于区分。 */
interface MaskStrokeDraft {
  erase: boolean;
  radius: number;
  points: MaskPoint[];
}

function featureLabel(feature: RepairFeatureKind): string {
  return REPAIR_FEATURES.find((item) => item.key === feature)?.label ?? "修复";
}

/**
 * AI 修复面板（阶段 2）：去路人 / 祛纹身 / 去胡渣 / 消除穿帮。
 *
 * 真实链路：画笔选区 → `EditParams.repairLayers` → Rust 统一管线中的 Inpainting
 * Engine（Patch/Fill）→ 预览与导出共用同一份归一化选区。没有可用的自动检测
 * 模型时，面板如实显示「自动识别不可用」并走手动选区，不伪造 AI 检测。
 */
export function RepairPanel({ photo }: { photo: PhotoAsset | null }) {
  const effectUrl = useEditorStore(selectEffectUrl);
  const params = useEditorStore((state) => (state.activeId ? state.params[state.activeId] : null));
  const updateParams = useEditorStore((state) => state.updateParams);
  const renderStatus = useEditorStore((state) => state.renderStatus);
  const renderProgress = useEditorStore((state) => state.renderProgress);
  const renderWarnings = useEditorStore((state) => state.renderWarnings);
  const renderError = useEditorStore((state) => state.renderError);
  const desktop = isDesktopRuntime();

  const [capabilities, setCapabilities] = useState<RepairCapability[]>([]);
  const [feature, setFeature] = useState<RepairFeatureKind>("passerby");
  const [method, setMethod] = useState<RepairMethodKind>("auto");
  const [strength, setStrength] = useState(100);
  const [featherPx, setFeatherPx] = useState(2);
  const [invert, setInvert] = useState(false);
  const [brushPx, setBrushPx] = useState(26);
  const [erasing, setErasing] = useState(false);
  const [draft, setDraft] = useState<MaskStrokeDraft[]>([]);
  const [painting, setPainting] = useState(false);
  /** 悬停点（归一化）：用于画「笔刷范围圈」，让用户随时看到笔刷大小与落点。 */
  const [cursor, setCursor] = useState<MaskPoint | null>(null);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const surfaceRef = useRef<HTMLDivElement | null>(null);
  const activeStroke = useRef<MaskStrokeDraft | null>(null);
  const nextLayerId = useRef(1);

  // 能力表：从 Rust 读取真实状态（自动检测不可用时给出原因）。
  useEffect(() => {
    let disposed = false;
    repairCapabilities()
      .then((items) => {
        if (!disposed) setCapabilities(items);
      })
      .catch(() => {
        if (!disposed) setCapabilities([]);
      });
    return () => {
      disposed = true;
    };
  }, []);

  const activeCapability = capabilities.find((item) => item.feature === feature);

  /** 重绘草稿笔触到覆盖画布。 */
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
    const scale = width;
    const all = activeStroke.current
      ? [...draft, activeStroke.current]
      : draft;
    for (const stroke of all) {
      if (stroke.points.length === 0) continue;
      context.beginPath();
      if (stroke.erase) {
        context.globalCompositeOperation = "destination-out";
        context.strokeStyle = "rgba(0,0,0,1)";
        context.fillStyle = "rgba(0,0,0,1)";
      } else {
        context.globalCompositeOperation = "source-over";
        context.strokeStyle = "rgba(255, 92, 92, 0.55)";
        context.fillStyle = "rgba(255, 92, 92, 0.55)";
      }
      context.lineWidth = Math.max(1, stroke.radius * scale * 2);
      context.lineCap = "round";
      context.lineJoin = "round";
      const first = stroke.points[0];
      if (!first) continue;
      const rest = stroke.points.slice(1);
      context.arc(first.x * width, first.y * height, context.lineWidth / 2, 0, Math.PI * 2);
      context.fill();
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
    // 笔刷范围圈：外圈深色描边 + 内圈浅色描边 + 十字落点，任何背景下都看得清。
    if (cursor) {
      const cx = cursor.x * width;
      const cy = cursor.y * height;
      const radius = Math.max(2, brushPx);
      context.beginPath();
      context.arc(cx, cy, radius, 0, Math.PI * 2);
      context.strokeStyle = "rgba(0, 0, 0, 0.72)";
      context.lineWidth = 3;
      context.stroke();
      context.beginPath();
      context.arc(cx, cy, radius, 0, Math.PI * 2);
      context.strokeStyle = erasing ? "rgba(255, 138, 128, 0.95)" : "rgba(255, 255, 255, 0.95)";
      context.lineWidth = 1.4;
      context.stroke();
      context.beginPath();
      context.moveTo(cx - 4, cy);
      context.lineTo(cx + 4, cy);
      context.moveTo(cx, cy - 4);
      context.lineTo(cx, cy + 4);
      context.strokeStyle = "rgba(0, 0, 0, 0.7)";
      context.lineWidth = 2.6;
      context.stroke();
      context.beginPath();
      context.moveTo(cx - 4, cy);
      context.lineTo(cx + 4, cy);
      context.moveTo(cx, cy - 4);
      context.lineTo(cx, cy + 4);
      context.strokeStyle = "rgba(255, 255, 255, 0.92)";
      context.lineWidth = 1;
      context.stroke();
    }
  }, [draft, cursor, brushPx, erasing]);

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
    if (!photo) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    const rect = event.currentTarget.getBoundingClientRect();
    const point = normalizedPoint(event);
    activeStroke.current = {
      erase: erasing,
      radius: Math.max(0.004, Math.min(0.25, brushPx / Math.max(1, rect.width))),
      points: [point],
    };
    setPainting(true);
    paintOverlay();
  };

  const moveStroke = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const point = normalizedPoint(event);
    setCursor(point);
    const stroke = activeStroke.current;
    if (!stroke) return;
    const last = stroke.points[stroke.points.length - 1];
    if (last && Math.hypot(point.x - last.x, point.y - last.y) < 0.002) return;
    stroke.points.push(point);
    paintOverlay();
  };

  const endStroke = () => {
    const stroke = activeStroke.current;
    activeStroke.current = null;
    setPainting(false);
    if (stroke && stroke.points.length > 0) {
      // 单点笔触补一个点，让后端画笔在点上也能生效。
      const only = stroke.points[0];
      if (stroke.points.length === 1 && only) stroke.points.push({ ...only });
      setDraft((current) => [...current, stroke]);
    } else {
      paintOverlay();
    }
  };

  const undoDraftStroke = () => {
    setDraft((current) => current.slice(0, -1));
  };

  const clearDraft = () => {
    setDraft([]);
  };

  const applyRepair = () => {
    if (!params || draft.length === 0) return;
    const layer: RepairLayer = {
      id: Date.now() + nextLayerId.current++,
      feature,
      method,
      enabled: true,
      strokes: cloneStrokes(draft),
      points: [],
      invert,
      strength: strength / 100,
      featherPx,
    };
    updateParams(
      (current) => ({
        ...current,
        repairLayers: [...current.repairLayers, layer],
      }),
      `AI 修复：${featureLabel(feature)}`,
    );
    setDraft([]);
  };

  const removeLayer = (layerId: number) => {
    if (!params) return;
    updateParams(
      (current) => ({
        ...current,
        repairLayers: current.repairLayers.filter((layer) => layer.id !== layerId),
      }),
      "删除 AI 修复图层",
    );
  };

  const toggleLayer = (layerId: number) => {
    if (!params) return;
    updateParams(
      (current) => ({
        ...current,
        repairLayers: current.repairLayers.map((layer) =>
          layer.id === layerId ? { ...layer, enabled: !layer.enabled } : layer,
        ),
      }),
      "切换 AI 修复图层",
    );
  };

  if (!photo) {
    return (
      <aside className="slim-panel">
        <div className="slim-empty">导入照片后可使用 AI 修复。</div>
      </aside>
    );
  }

  const layers = params?.repairLayers ?? [];
  const progressText =
    renderStatus === "rendering" && renderProgress
      ? `${renderProgress.stage} ${Math.round(renderProgress.progress * 100)}%`
      : renderStatus === "error"
        ? "渲染失败"
        : renderStatus === "ready"
          ? "已应用"
          : "等待参数";

  return (
    <aside className="slim-panel repair-panel">
      <header className="slim-panel-head">
        <div className="slim-title">
          <Layers size={15} />
          <span>AI 修复</span>
        </div>
        <span className="slim-subtitle">{layers.length} 个已应用图层</span>
      </header>

      <div className="repair-features">
        {REPAIR_FEATURES.map((item) => (
          <button
            key={item.key}
            type="button"
            className={`repair-feature ${feature === item.key ? "is-active" : ""}`}
            onClick={() => {
              setFeature(item.key);
              setDraft([]);
            }}
            title={item.hint}
          >
            {item.label}
          </button>
        ))}
      </div>

      {activeCapability && !activeCapability.autoDetect ? (
        <div className="slim-notice is-warning">
          <AlertTriangle size={13} />
          <span>
            自动识别暂不可用：{activeCapability.autoReason ?? "缺少可用模型"}。请在上方画面中手动涂抹
            要修复的区域（支持画笔和橡皮擦）。
          </span>
        </div>
      ) : null}

      {!desktop ? (
        <div className="slim-notice is-warning">
          <AlertTriangle size={13} />
          <span>浏览器预览模式不执行本地管线；修复参数会保存，桌面端可看到实际效果。</span>
        </div>
      ) : null}

      <div className="repair-surface" ref={surfaceRef}>
        <img src={effectUrl ?? photo.previewUrl} alt="修复预览" draggable={false} />
        <canvas
          ref={canvasRef}
          className={`repair-canvas ${painting ? "is-painting" : ""}`}
          onPointerDown={beginStroke}
          onPointerMove={moveStroke}
          onPointerUp={endStroke}
          onPointerCancel={endStroke}
          onPointerLeave={() => setCursor(null)}
        />
        <div className="repair-badge">
          <Brush size={12} />
          涂抹要修复的区域（红色为选区）
        </div>
      </div>

      <p className="repair-brush-hint">
        画面中的白色圆圈就是笔刷作用范围（屏幕半径约 {brushPx}px），移动鼠标即可看到落点。
      </p>

      <div className="repair-tools">
        <button
          type="button"
          className={`repair-tool ${!erasing ? "is-active" : ""}`}
          onClick={() => setErasing(false)}
          title="画笔"
        >
          <Brush size={13} /> 画笔
        </button>
        <button
          type="button"
          className={`repair-tool ${erasing ? "is-active" : ""}`}
          onClick={() => setErasing(true)}
          title="橡皮擦"
        >
          <Eraser size={13} /> 橡皮擦
        </button>
        <button type="button" className="repair-tool" onClick={undoDraftStroke} disabled={draft.length === 0}>
          <Undo2 size={13} /> 撤销笔触
        </button>
        <button type="button" className="repair-tool" onClick={clearDraft} disabled={draft.length === 0}>
          <Trash2 size={13} /> 清空
        </button>
      </div>

      <Slider
        label="画笔大小"
        value={brushPx}
        min={4}
        max={90}
        step={1}
        bipolar={false}
        defaultValue={26}
        suffix="px"
        onChange={setBrushPx}
      />
      <Slider
        label="修复强度"
        value={strength}
        min={0}
        max={100}
        step={1}
        bipolar={false}
        defaultValue={100}
        suffix="%"
        onChange={setStrength}
      />
      <Slider
        label="边缘羽化"
        value={featherPx}
        min={0}
        max={16}
        step={1}
        bipolar={false}
        defaultValue={2}
        suffix="px"
        onChange={setFeatherPx}
      />

      <label className="repair-select">
        <span>修复方法</span>
        <select value={method} onChange={(event) => setMethod(event.target.value as RepairMethodKind)}>
          {(Object.keys(METHOD_LABELS) as RepairMethodKind[]).map((key) => (
            <option key={key} value={key}>
              {METHOD_LABELS[key]}
            </option>
          ))}
        </select>
      </label>

      <label className="repair-checkbox">
        <input type="checkbox" checked={invert} onChange={(event) => setInvert(event.target.checked)} />
        反选（保留涂抹区域）
      </label>

      <div className="repair-actions">
        <button
          type="button"
          className="repair-apply"
          onClick={applyRepair}
          disabled={draft.length === 0}
        >
          <Sparkles size={13} />
          应用修复（{draft.length} 笔）
        </button>
      </div>

      <div className="repair-status">
        <RefreshCw size={12} className={renderStatus === "rendering" ? "spin" : ""} />
        <span>{progressText}</span>
        {renderError ? <span className="repair-error">{renderError}</span> : null}
      </div>

      {renderWarnings.length > 0 ? (
        <div className="repair-warnings">
          {renderWarnings.slice(-4).map((warning) => (
            <div key={warning}>{warning}</div>
          ))}
        </div>
      ) : null}

      {layers.length > 0 ? (
        <div className="repair-layers">
          <div className="repair-layers-title">已应用图层</div>
          {layers.map((layer) => (
            <div key={layer.id} className={`repair-layer ${layer.enabled ? "" : "is-disabled"}`}>
              <input
                type="checkbox"
                checked={layer.enabled}
                onChange={() => toggleLayer(layer.id)}
                title={layer.enabled ? "临时关闭" : "重新启用"}
              />
              <span className="repair-layer-name">{featureLabel(layer.feature)}</span>
              <span className="repair-layer-meta">
                {layer.strokes.length} 笔 · {METHOD_LABELS[layer.method].split("（")[0]}
              </span>
              <button type="button" onClick={() => removeLayer(layer.id)} title="删除该图层">
                <Trash2 size={12} />
              </button>
            </div>
          ))}
        </div>
      ) : null}
    </aside>
  );
}
