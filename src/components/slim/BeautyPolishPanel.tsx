import { useCallback, useMemo } from "react";
import { AlertTriangle, Brush, Sparkles, Sun } from "lucide-react";
import type { PhotoAsset } from "../../types";
import { selectActiveParams, selectEffectUrl, useEditorStore } from "../../state/editorStore";
import {
  RELIGHT_MODES,
  type EditParams,
  type RelightModeKind,
} from "../../state/params";
import { Slider } from "../ui/Slider";
import { OriginalViewControls } from "../OriginalViewControls";

const RELIGHT_LABELS: Record<RelightModeKind, string> = {
  natural: "自然光",
  dramatic: "戏剧光",
  soft: "柔光",
  backlight: "逆光",
};

function relightSummary(mode: RelightModeKind, amount: number): string {
  const hint = RELIGHT_MODES.find((item) => item.key === mode)?.hint ?? "";
  if (amount <= 0.001) return `${hint}（强度为 0，暂不生效）`;
  return hint;
}

/**
 * 人像美化面板（阶段 3）。
 *
 * 三个能力都走统一渲染管线，参数随项目保存、可撤销：
 * - 中性灰磨皮：低频匀化 + 高频保留，仍然要求真实皮肤蒙版；
 * - 牙齿美白：需要真实牙齿识别（闭口/侧脸会跳过并说明原因，不伪造）；
 * - 四种补光：自然 / 戏剧 / 柔光 / 逆光，统一保护高光，逆光额外保护皮肤。
 */
export function BeautyPolishPanel({ photo }: { photo: PhotoAsset | null }) {
  const params = useEditorStore(selectActiveParams);
  const updateParams = useEditorStore((state) => state.updateParams);
  const renderStatus = useEditorStore((state) => state.renderStatus);
  const renderProgress = useEditorStore((state) => state.renderProgress);
  const renderError = useEditorStore((state) => state.renderError);
  const renderWarnings = useEditorStore((state) => state.renderWarnings);
  const effectUrl = useEditorStore(selectEffectUrl);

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

  if (!photo) {
    return (
      <aside className="slim-panel">
        <div className="slim-empty">导入照片后可使用人像美化。</div>
      </aside>
    );
  }

  const previewUrl = effectUrl ?? photo.previewUrl;

  return (
    <aside className="slim-panel beauty-polish-panel">
      <header className="slim-panel-head">
        <div className="slim-title">
          <Sparkles size={15} />
          <span>人像美化</span>
        </div>
        <span className="slim-subtitle">中性灰磨皮 · 牙齿美白 · 四种补光</span>
      </header>

      <div className="beauty-polish-preview">
        <img src={previewUrl} alt="人像美化预览" draggable={false} />
      </div>

      <OriginalViewControls compact />

      <section className="slim-section">
        <div className="beauty-polish-card">
          <div className="beauty-polish-card-head">
            <Brush size={13} />
            <span>中性灰磨皮</span>
            <strong>{Math.round(params.neutralGray)}</strong>
          </div>
          <Slider
            label="强度"
            value={params.neutralGray}
            min={0}
            max={100}
            step={1}
            bipolar={false}
            defaultValue={0}
            suffix="%"
            onChange={(value) =>
              set((current) => ({ ...current, neutralGray: value }), "中性灰磨皮强度")
            }
          />
          <p className="beauty-polish-hint">
            只匀化低频明暗，高频纹理保留；需要真实的皮肤选区，没检测到人脸时不会执行。
          </p>
        </div>

        <div className="beauty-polish-card">
          <div className="beauty-polish-card-head">
            <Sparkles size={13} />
            <span>牙齿美白</span>
            <strong>{Math.round(params.teethWhiten)}</strong>
          </div>
          <Slider
            label="强度"
            value={params.teethWhiten}
            min={0}
            max={100}
            step={1}
            bipolar={false}
            defaultValue={0}
            suffix="%"
            onChange={(value) =>
              set((current) => ({ ...current, teethWhiten: value }), "牙齿美白强度")
            }
          />
          <p className="beauty-polish-hint">
            先做真实牙齿识别（几何 + 颜色 + 连通结构），闭口、侧脸或没有露牙时会跳过并给出原因。
          </p>
        </div>

        <div className="beauty-polish-card">
          <div className="beauty-polish-card-head">
            <Sun size={13} />
            <span>补光</span>
            <strong>{relightSummary(params.relightMode, params.relightAmount)}</strong>
          </div>
          <div className="beauty-polish-modes">
            {RELIGHT_MODES.map((mode) => (
              <button
                key={mode.key}
                type="button"
                className={`beauty-polish-mode ${
                  params.relightMode === mode.key ? "is-active" : ""
                }`}
                onClick={() =>
                  set((current) => ({ ...current, relightMode: mode.key }), `补光：${mode.label}`)
                }
                title={mode.hint}
              >
                {RELIGHT_LABELS[mode.key]}
              </button>
            ))}
          </div>
          <Slider
            label="补光强度"
            value={params.relightAmount}
            min={0}
            max={100}
            step={1}
            bipolar={false}
            defaultValue={0}
            suffix="%"
            onChange={(value) =>
              set((current) => ({ ...current, relightAmount: value }), "补光强度")
            }
          />
          <p className="beauty-polish-hint">
            统一保护高光（不溢出）；逆光模式会额外保护皮肤，不会把主体一起提亮。
          </p>
        </div>
      </section>

      <div className="repair-status">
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

      {renderWarnings.some((warning) => warning.includes("牙齿")) ? (
        <div className="slim-notice is-warning">
          <AlertTriangle size={13} />
          <span>牙齿美白没有执行（原因见上方提示）；这属于真实识别结果，不会对整张嘴做美白。</span>
        </div>
      ) : null}
    </aside>
  );
}
