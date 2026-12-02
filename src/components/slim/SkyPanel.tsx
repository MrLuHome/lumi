import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Cloud, ImagePlus, ScanSearch, Upload } from "lucide-react";
import type { PhotoAsset, SkyMaskPreview } from "../../types";
import { importSkyImage, previewSkyMask } from "../../lib/backend";
import { isDesktopRuntime } from "../../lib/platform";
import { selectActiveParams, selectEffectUrl, useEditorStore } from "../../state/editorStore";
import {
  SKY_PRESETS,
  type EditParams,
  type SkyPresetKind,
} from "../../state/params";
import { Slider } from "../ui/Slider";
import { AdvancedSection } from "./AdvancedSection";
import { OriginalViewControls } from "../OriginalViewControls";

const PRESET_KEYS: SkyPresetKind[] = ["sunset", "blue", "overcast", "golden", "night", "storm"];

/** 预设的示意色卡（只用于 UI 预览，渲染由后端渐变生成）。 */
const PRESET_SWATCH: Record<string, string> = {
  sunset: "linear-gradient(180deg,#2a336b 0%,#8a6ad0 45%,#f2853f 100%)",
  blue: "linear-gradient(180deg,#2a61b8 0%,#6fb6e8 70%,#b9dcf2 100%)",
  overcast: "linear-gradient(180deg,#a9adb3 0%,#d8dadd 70%,#eceeef 100%)",
  golden: "linear-gradient(180deg,#5b7fbf 0%,#f0c56a 60%,#f7e1a8 100%)",
  night: "linear-gradient(180deg,#070d24 0%,#14244f 70%,#2c3a63 100%)",
  storm: "linear-gradient(180deg,#1f2329 0%,#4c5259 65%,#70767c 100%)",
};

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(new Error("读取素材失败"));
    reader.readAsDataURL(file);
  });
}

/**
 * 光影与天空面板（阶段 4）。
 *
 * 诚实说明：仓库没有可用的自动天空识别，当前天空选区是「亮部/浅色区域」
 * 的辅助方案，不是 AI 分割。报告与 UI 都会明确标注这一点；复杂边缘（树枝/发丝）
 * 可能不完美。自定义天空素材由后端解码后保存为本地文件，参数里只存路径。
 */
export function SkyPanel({ photo }: { photo: PhotoAsset | null }) {
  const params = useEditorStore(selectActiveParams);
  const updateParams = useEditorStore((state) => state.updateParams);
  const renderStatus = useEditorStore((state) => state.renderStatus);
  const renderProgress = useEditorStore((state) => state.renderProgress);
  const renderError = useEditorStore((state) => state.renderError);
  const renderWarnings = useEditorStore((state) => state.renderWarnings);
  const effectUrl = useEditorStore(selectEffectUrl);
  const fileInput = useRef<HTMLInputElement | null>(null);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [showMask, setShowMask] = useState(false);
  const [maskPreview, setMaskPreview] = useState<SkyMaskPreview | null>(null);
  const [maskLoading, setMaskLoading] = useState(false);
  const [maskError, setMaskError] = useState<string | null>(null);

  const set = useCallback(
    (updater: (current: EditParams) => EditParams, label: string) => {
      updateParams(updater, label);
    },
    [updateParams],
  );

  const progressText = useMemo(() => {
    if (renderStatus === "rendering" && renderProgress) {
      return `${renderProgress.stage} ${Math.round(renderProgress.progress * 100)}%`;
    }
    if (renderStatus === "error") return "渲染失败";
    if (renderStatus === "ready") return "已应用";
    return "等待参数";
  }, [renderStatus, renderProgress]);

  const skyWarnings = renderWarnings.filter(
    (warning) =>
      warning.includes("天空") ||
      warning.includes("自定义") ||
      warning.includes("AI") ||
      warning.includes("边缘"),
  );

  const choosePreset = (preset: SkyPresetKind) => {
    set(
      (current) => ({
        ...current,
        sky: { ...current.sky, enabled: true, preset },
      }),
      `天空预设：${preset}`,
    );
  };

  const importCustom = async (file: File | null) => {
    if (!file) return;
    setImporting(true);
    setImportError(null);
    try {
      const dataUrl = await readFileAsDataUrl(file);
      const path = await importSkyImage(dataUrl);
      set(
        (current) => ({
          ...current,
          sky: { ...current.sky, enabled: true, preset: "custom", customImage: path },
        }),
        "导入自定义天空素材",
      );
    } catch (error) {
      setImportError(error instanceof Error ? error.message : String(error));
    } finally {
      setImporting(false);
    }
  };

  if (!photo) {
    return (
      <aside className="slim-panel">
        <div className="slim-empty">导入照片后可使用天空替换。</div>
      </aside>
    );
  }

  const previewUrl = effectUrl ?? photo.previewUrl;
  const active = params.sky.enabled && params.sky.preset !== "original";

  // 「查看选区」：真实调用后端 detect_sky，把候选蒙版与地平线画出来。
  const loadMaskPreview = useCallback(async () => {
    if (!photo || !isDesktopRuntime()) {
      setMaskError("浏览器模式不支持选区预览，请在桌面端使用");
      return;
    }
    setMaskLoading(true);
    setMaskError(null);
    try {
      const preview = await previewSkyMask(photo.path);
      setMaskPreview(preview);
    } catch (error) {
      setMaskError(error instanceof Error ? error.message : String(error));
    } finally {
      setMaskLoading(false);
    }
  }, [photo]);

  useEffect(() => {
    if (!showMask) return;
    void loadMaskPreview();
  }, [showMask, loadMaskPreview]);

  const toggleMask = () => {
    setShowMask((current) => !current);
  };

  return (
    <aside className="slim-panel sky-panel">
      <header className="slim-panel-head">
        <div className="slim-title">
          <Cloud size={15} />
          <span>光影与天空</span>
        </div>
        <span className="slim-subtitle">六种天空预设 · 自定义素材 · 环境光融合</span>
      </header>

      <div className="sky-preview">
        <img
          src={showMask && maskPreview ? maskPreview.url : previewUrl}
          alt={showMask ? "天空选区预览" : "天空替换预览"}
          draggable={false}
        />
      </div>

      <div className="sky-mask-bar">
        <button
          type="button"
          className={`sky-mask-toggle${showMask ? " is-active" : ""}`}
          onClick={toggleMask}
          disabled={maskLoading}
        >
          <ScanSearch size={13} />
          <span>{maskLoading ? "分析选区…" : showMask ? "隐藏选区" : "查看选区"}</span>
        </button>
        {showMask && maskPreview ? (
          <span className="sky-mask-caption">
            候选 {Math.round(maskPreview.skyRatio * 100)}% · 地平线 y={maskPreview.horizonY} ·{" "}
            {maskPreview.mode === "occluded" ? "强遮挡辅助" : "亮部候选"}
          </span>
        ) : null}
      </div>
      {showMask && maskPreview && maskPreview.warnings.length > 0 ? (
        <p className="sky-hint">{maskPreview.warnings.join("；")}</p>
      ) : null}
      {maskError ? <p className="sky-error">{maskError}</p> : null}

      <OriginalViewControls compact />

      <div className="sky-notice is-warning">
        <AlertTriangle size={12} />
        <span>
          当前没有可用的自动天空识别：选区按「亮部/浅色区域」辅助判断，不是 AI 识别。
          树枝、发丝、建筑边缘可能不完美，替换强度请从低往高试。
        </span>
      </div>

      <section className="slim-section">
        <div className="sky-presets">
          {PRESET_KEYS.map((key) => {
            const meta = SKY_PRESETS.find((item) => item.key === key);
            return (
              <button
                key={key}
                type="button"
                className={`sky-preset ${params.sky.enabled && params.sky.preset === key ? "is-active" : ""}`}
                onClick={() => choosePreset(key)}
                title={meta?.hint}
              >
                <span className="sky-preset-swatch" style={{ background: PRESET_SWATCH[key] }} />
                <span className="sky-preset-label">{meta?.label ?? key}</span>
              </button>
            );
          })}
          <button
            type="button"
            className={`sky-preset ${params.sky.preset === "custom" ? "is-active" : ""}`}
            onClick={() => fileInput.current?.click()}
            disabled={importing}
          >
            <span
              className="sky-preset-swatch is-custom"
              style={
                params.sky.customImage
                  ? { backgroundImage: `url(${JSON.stringify(params.sky.customImage)})` }
                  : undefined
              }
            >
              <ImagePlus size={14} />
            </span>
            <span className="sky-preset-label">{importing ? "导入中" : "自定义"}</span>
          </button>
          <input
            ref={fileInput}
            type="file"
            accept="image/*"
            hidden
            onChange={(event) => void importCustom(event.target.files?.[0] ?? null)}
          />
        </div>
        {params.sky.preset === "custom" && !params.sky.customImage ? (
          <p className="sky-hint">还没选择自定义天空素材，渲染时会自动回退到「日落」渐变。</p>
        ) : null}
        {importError ? <p className="sky-error">{importError}</p> : null}
        {!isDesktopRuntime() ? (
          <p className="sky-hint">浏览器模式不支持导入本地天空素材，请在桌面端使用。</p>
        ) : null}

        <Slider
          label="替换强度"
          value={params.sky.strength}
          min={0}
          max={100}
          step={1}
          bipolar={false}
          defaultValue={100}
          suffix="%"
          onChange={(value) =>
            set((current) => ({ ...current, sky: { ...current.sky, strength: value } }), "天空替换强度")
          }
        />
        <AdvancedSection>
        <Slider
          label="地平线偏移"
          value={params.sky.horizonOffset * 100}
          min={-25}
          max={25}
          step={1}
          bipolar
          defaultValue={0}
          suffix="%"
          onChange={(value) =>
            set(
              (current) => ({ ...current, sky: { ...current.sky, horizonOffset: value / 100 } }),
              "地平线偏移",
            )
          }
        />
        <Slider
          label="边缘羽化"
          value={params.sky.featherPx}
          min={0}
          max={32}
          step={1}
          bipolar={false}
          defaultValue={3}
          suffix="px"
          onChange={(value) =>
            set((current) => ({ ...current, sky: { ...current.sky, featherPx: value } }), "天空边缘羽化")
          }
        />
        <Slider
          label="环境光协调"
          value={params.sky.lightHarmonize}
          min={0}
          max={100}
          step={1}
          bipolar={false}
          defaultValue={0}
          suffix="%"
          onChange={(value) =>
            set((current) => ({ ...current, sky: { ...current.sky, lightHarmonize: value } }), "环境光协调")
          }
        />
          <p className="sky-hint">
            环境光协调会把非天空区域轻微染上天空色，高光与肤色会被保护；默认 0 表示不改动主体光照。
          </p>
        </AdvancedSection>

        <div className="sky-actions">
          <button type="button" className="sky-apply" onClick={() => fileInput.current?.click()}>
            <Upload size={13} />
            自定义素材
          </button>
          <button
            type="button"
            className="sky-reset"
            onClick={() =>
              set(
                (current) => ({ ...current, sky: { ...current.sky, enabled: false, preset: "original" } }),
                "关闭天空替换",
              )
            }
          >
            还原原天空
          </button>
        </div>
        <p className="sky-status">
          {active ? `${progressText}` : "未启用天空替换"}
          {renderError ? ` · ${renderError}` : ""}
        </p>
        {skyWarnings.length > 0 ? (
          <ul className="sky-warnings">
            {skyWarnings.map((warning) => (
              <li key={warning}>
                <AlertTriangle size={11} />
                <span>{warning}</span>
              </li>
            ))}
          </ul>
        ) : null}
      </section>
    </aside>
  );
}
