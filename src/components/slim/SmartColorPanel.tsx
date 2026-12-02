import { useRef, useState } from "react";
import { AlertTriangle, Palette, RotateCcw, Sparkles } from "lucide-react";
import type { PhotoAsset } from "../../types";
import {
  HSL_CHANNELS,
  type AdjustmentKey,
  type EditParams,
  type HslKey,
} from "../../state/params";
import { selectEffectUrl, useEditorStore } from "../../state/editorStore";
import { importColorReference, suggestColorAdjustments } from "../../lib/backend";
import { isDesktopRuntime } from "../../lib/platform";
import { Slider } from "../ui/Slider";

interface ToneSlider {
  key: AdjustmentKey;
  label: string;
  min: number;
  max: number;
  bipolar: boolean;
  hint: string;
}

const TONE_GROUPS: { title: string; sliders: ToneSlider[] }[] = [
  {
    title: "影调",
    sliders: [
      { key: "highlights", label: "高光", min: -100, max: 100, bipolar: true, hint: "压暗或提亮亮部" },
      { key: "shadows", label: "阴影", min: -100, max: 100, bipolar: true, hint: "提亮或压暗暗部" },
      { key: "whites", label: "白场", min: -100, max: 100, bipolar: true, hint: "白色位置与明亮度" },
      { key: "blacks", label: "黑场", min: -100, max: 100, bipolar: true, hint: "黑色位置与暗部密度" },
    ],
  },
  {
    title: "色彩",
    sliders: [
      { key: "vibrance", label: "自然饱和度", min: -100, max: 100, bipolar: true, hint: "只提升偏淡的颜色" },
      { key: "saturation", label: "饱和度", min: -100, max: 100, bipolar: true, hint: "整体色彩浓度" },
    ],
  },
  {
    title: "细节",
    sliders: [
      { key: "clarity", label: "清晰度", min: 0, max: 100, bipolar: false, hint: "大半径局部对比" },
      { key: "sharpness", label: "锐化", min: 0, max: 100, bipolar: false, hint: "边缘锐度" },
      { key: "grain", label: "颗粒", min: 0, max: 100, bipolar: false, hint: "添加胶片颗粒" },
      { key: "vignette", label: "暗角", min: 0, max: 100, bipolar: false, hint: "压暗四角" },
    ],
  },
];

const COLOR_KEYS: AdjustmentKey[] = [
  "highlights",
  "shadows",
  "whites",
  "blacks",
  "vibrance",
  "saturation",
  "clarity",
  "sharpness",
  "grain",
  "vignette",
];

function neutralHslChannel() {
  return { hue: 0, saturation: 0, luminance: 0 };
}

/** 智能调色面板（阶段 5）：专业影调/色彩参数 + 统计式智能建议。 */
export function SmartColorPanel({ photo }: { photo: PhotoAsset | null }) {
  const effectUrl = useEditorStore(selectEffectUrl);
  const params = useEditorStore((state) => (state.activeId ? state.params[state.activeId] : null));
  const updateParam = useEditorStore((state) => state.updateParam);
  const updateParams = useEditorStore((state) => state.updateParams);
  const updateHsl = useEditorStore((state) => state.updateHsl);
  const renderStatus = useEditorStore((state) => state.renderStatus);
  const renderError = useEditorStore((state) => state.renderError);
  const desktop = isDesktopRuntime();

  const [hslChannel, setHslChannel] = useState<HslKey>("orange");
  const [suggesting, setSuggesting] = useState(false);
  const [suggestionNotes, setSuggestionNotes] = useState<string[]>([]);
  const [suggestionError, setSuggestionError] = useState<string | null>(null);
  const [matchBusy, setMatchBusy] = useState(false);
  const [matchMessage, setMatchMessage] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  if (!params) return null;

  const channel = params.hsl[hslChannel];

  const applySuggestion = async () => {
    if (!photo || !desktop) return;
    setSuggesting(true);
    setSuggestionError(null);
    try {
      const suggestion = await suggestColorAdjustments(photo.path);
      updateParams(
        (current: EditParams) => ({
          ...current,
          exposure: suggestion.exposure,
          contrast: suggestion.contrast,
          highlights: suggestion.highlights,
          shadows: suggestion.shadows,
          whites: suggestion.whites,
          blacks: suggestion.blacks,
          vibrance: suggestion.vibrance,
          saturation: suggestion.saturation,
          temperature: suggestion.temperature,
          tint: suggestion.tint,
        }),
        "智能调色建议",
      );
      setSuggestionNotes(suggestion.notes);
    } catch (error) {
      setSuggestionError(error instanceof Error ? error.message : String(error));
    } finally {
      setSuggesting(false);
    }
  };

  const resetColor = () => {
    updateParams(
      (current: EditParams) => {
        const next = { ...current };
        for (const key of COLOR_KEYS) {
          (next as Record<string, unknown>)[key] = 0;
        }
        next.hsl = {
          red: neutralHslChannel(),
          orange: neutralHslChannel(),
          yellow: neutralHslChannel(),
          green: neutralHslChannel(),
          aqua: neutralHslChannel(),
          blue: neutralHslChannel(),
          purple: neutralHslChannel(),
          magenta: neutralHslChannel(),
        };
        return next;
      },
      "重置调色参数",
    );
    setSuggestionNotes([]);
  };

  const pickReference = async (file: File | null) => {
    if (!file) return;
    setMatchBusy(true);
    setMatchMessage(null);
    try {
      const dataUrl = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result ?? ""));
        reader.onerror = () => reject(new Error("读取参考图失败"));
        reader.readAsDataURL(file);
      });
      const path = await importColorReference(dataUrl);
      updateParams(
        (current: EditParams) => ({
          ...current,
          colorMatch: { ...current.colorMatch, enabled: true, referencePath: path },
        }),
        "AI 追色参考图",
      );
      setMatchMessage(`已载入参考图：${file.name}`);
    } catch (error) {
      setMatchMessage(error instanceof Error ? error.message : String(error));
    } finally {
      setMatchBusy(false);
      if (fileInputRef.current) fileInputRef.current.value = "";
    }
  };

  const updateColorMatch = (patch: Partial<EditParams["colorMatch"]>, label: string) => {
    updateParams(
      (current: EditParams) => ({ ...current, colorMatch: { ...current.colorMatch, ...patch } }),
      label,
    );
  };

  return (
    <section className="slim-panel">
      <header className="slim-panel-head">
        <div className="slim-title">
          <Palette size={15} />
          <span>智能调色</span>
        </div>
        <div className="slim-inline-actions">
          <button
            type="button"
            className="repair-tool"
            onClick={applySuggestion}
            disabled={!photo || !desktop || suggesting}
            title="基于直方图与色彩统计给出建议（不是 AI 模型）"
          >
            <Sparkles size={13} /> {suggesting ? "分析中…" : "智能建议"}
          </button>
          <button type="button" className="repair-tool" onClick={resetColor} title="重置影调/色彩/HSL">
            <RotateCcw size={13} /> 重置
          </button>
        </div>
      </header>

      <div className="repair-surface">
        <img src={effectUrl ?? photo?.previewUrl ?? ""} alt="调色预览" draggable={false} />
      </div>

      {!desktop ? (
        <div className="slim-notice is-warning">
          <AlertTriangle size={13} />
          <span>浏览器预览模式不执行本地管线；参数会保存，桌面端可看到实际效果。</span>
        </div>
      ) : null}

      {suggestionError ? <div className="repair-error">{suggestionError}</div> : null}
      {suggestionNotes.length > 0 ? (
        <ul className="repair-warnings">
          {suggestionNotes.map((note, index) => (
            <li key={`${index}-${note}`}>{note}</li>
          ))}
        </ul>
      ) : null}

      {TONE_GROUPS.map((group) => (
        <div key={group.title} className="smart-color-group">
          <div className="smart-color-title">{group.title}</div>
          {group.sliders.map((slider) => (
            <Slider
              key={slider.key}
              label={slider.label}
              value={params[slider.key]}
              min={slider.min}
              max={slider.max}
              step={1}
              bipolar={slider.bipolar}
              defaultValue={0}
              onChange={(value) => updateParam(slider.key, value)}
            />
          ))}
        </div>
      ))}

      <div className="smart-color-group">
        <div className="smart-color-title">AI 追色 2.0</div>
        <p className="slim-subtitle">
          用一张参考图的色温与影调，把当前照片的 LAB 统计分布对齐到参考图；高光与肤色自动降权保护。
        </p>
        <input
          ref={fileInputRef}
          type="file"
          accept="image/*"
          style={{ display: "none" }}
          onChange={(event) => void pickReference(event.target.files?.[0] ?? null)}
        />
        <div className="slim-inline-actions">
          <button
            type="button"
            className="repair-tool"
            disabled={!desktop || matchBusy}
            onClick={() => fileInputRef.current?.click()}
          >
            <Sparkles size={13} /> {matchBusy ? "导入中…" : params.colorMatch.referencePath ? "更换参考图" : "选择参考图"}
          </button>
          <button
            type="button"
            className={`repair-tool ${params.colorMatch.enabled ? "is-active" : ""}`}
            disabled={!params.colorMatch.referencePath}
            onClick={() =>
              updateColorMatch({ enabled: !params.colorMatch.enabled }, "AI 追色开关")
            }
          >
            {params.colorMatch.enabled ? "已启用" : "已停用"}
          </button>
        </div>
        {matchMessage ? <div className="repair-status">{matchMessage}</div> : null}
        <Slider
          label="色彩匹配强度"
          value={params.colorMatch.strength}
          min={0}
          max={100}
          step={1}
          defaultValue={60}
          onChange={(value) => updateColorMatch({ strength: value }, "追色强度")}
        />
        <Slider
          label="光影迁移"
          value={params.colorMatch.lightTransfer}
          min={0}
          max={100}
          step={1}
          defaultValue={50}
          onChange={(value) => updateColorMatch({ lightTransfer: value }, "光影迁移")}
        />
        <label className="repair-checkbox">
          <input
            type="checkbox"
            checked={params.colorMatch.protectSkin}
            onChange={(event) =>
              updateColorMatch({ protectSkin: event.target.checked }, "肤色保护")
            }
          />
          保护肤色（避免整脸偏色）
        </label>
        <label className="repair-checkbox">
          <input
            type="checkbox"
            checked={params.colorMatch.protectHighlights}
            onChange={(event) =>
              updateColorMatch({ protectHighlights: event.target.checked }, "高光保护")
            }
          />
          保护高光（避免亮部溢出）
        </label>
      </div>

      <div className="smart-color-group">
        <div className="smart-color-title">HSL 分色</div>
        <div className="repair-features">
          {HSL_CHANNELS.map((item) => (
            <button
              key={item.key}
              type="button"
              className={`repair-feature ${hslChannel === item.key ? "is-active" : ""}`}
              onClick={() => setHslChannel(item.key)}
              style={{ borderColor: item.color }}
            >
              {item.label}
            </button>
          ))}
        </div>
        <Slider
          label="色相"
          value={channel.hue}
          min={-30}
          max={30}
          step={1}
          bipolar
          defaultValue={0}
          onChange={(value) => updateHsl(hslChannel, "hue", value)}
        />
        <Slider
          label="饱和度"
          value={channel.saturation}
          min={-100}
          max={100}
          step={1}
          bipolar
          defaultValue={0}
          onChange={(value) => updateHsl(hslChannel, "saturation", value)}
        />
        <Slider
          label="明度"
          value={channel.luminance}
          min={-100}
          max={100}
          step={1}
          bipolar
          defaultValue={0}
          onChange={(value) => updateHsl(hslChannel, "luminance", value)}
        />
      </div>

      {renderStatus === "rendering" ? <div className="repair-status">正在渲染…</div> : null}
      {renderError ? <div className="repair-error">{renderError}</div> : null}
    </section>
  );
}
