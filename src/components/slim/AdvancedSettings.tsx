import { useState } from "react";
import { ChevronDown, Eraser, Paintbrush, Sparkles, Trash2, Undo2, Wrench } from "lucide-react";
import type { ExportFormat, FaceDetectionResult, PhotoAsset } from "../../types";
import type { EditParams } from "../../state/params";
import { findFaceBeauty } from "../../state/params";
import { useEditorStore } from "../../state/editorStore";
import { auditBrushwork, auditLegacyAdjustments } from "../../state/slim";
import { Slider } from "../ui/Slider";
import { Switch } from "../ui/Switch";

interface AdvancedSettingsProps {
  photo: PhotoAsset;
  params: EditParams;
  detection: FaceDetectionResult | null;
}

/**
 * 高级设置（默认收起）。
 *
 * 这里只放「不能用六项表达、但确实需要出口」的东西：
 * 逐人脸开关、修复画笔、旧调整清理、导出设置。
 * 旧调整清理是本轮兼容性的关键：塑形/身材/背景/HSL/曲线/滤镜仍然参与渲染，
 * 新界面看不到它们，必须在这里能被发现并清除。
 */
export function AdvancedSettings({ photo, params, detection }: AdvancedSettingsProps) {
  const [open, setOpen] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);
  // 手绘内容默认**不清**（D5）：只有用户显式勾选才一起清掉。
  const [withBrushwork, setWithBrushwork] = useState(false);

  const brushMode = useEditorStore((state) => state.brushMode);
  const brushRadius = useEditorStore((state) => state.brushRadius);
  const setBrushMode = useEditorStore((state) => state.setBrushMode);
  const setBrushRadius = useEditorStore((state) => state.setBrushRadius);
  const subjectBrush = useEditorStore((state) => state.subjectBrush);
  const setSubjectBrush = useEditorStore((state) => state.setSubjectBrush);
  const subjectBrushRadius = useEditorStore((state) => state.subjectBrushRadius);
  const setSubjectBrushRadius = useEditorStore((state) => state.setSubjectBrushRadius);
  const undoSubjectMaskStroke = useEditorStore((state) => state.undoSubjectMaskStroke);
  const clearSubjectMask = useEditorStore((state) => state.clearSubjectMask);
  const setFaceEnabled = useEditorStore((state) => state.setFaceEnabled);
  const undoMaskStroke = useEditorStore((state) => state.undoMaskStroke);
  const clearMaskStrokes = useEditorStore((state) => state.clearMaskStrokes);
  const undoRepairPoint = useEditorStore((state) => state.undoRepairPoint);
  const clearRepairPoints = useEditorStore((state) => state.clearRepairPoints);
  const exportSettings = useEditorStore((state) => state.exportSettings);
  const setExportSettings = useEditorStore((state) => state.setExportSettings);
  const clearLegacy = useEditorStore((state) => state.clearLegacyAdjustments);
  const notify = useEditorStore((state) => state.notify);

  const legacy = auditLegacyAdjustments(params);
  const brushwork = auditBrushwork(params);
  const faces = detection?.faces ?? [];
  const legacyTotal = legacy.reduce((sum, item) => sum + item.count, 0);
  const brushworkTotal = brushwork.strokes + brushwork.repairPoints;

  return (
    <section className={`advanced ${open ? "is-open" : ""}`}>
      <button
        type="button"
        className="advanced-toggle"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
      >
        <ChevronDown size={12} className="chev" />
        <span>高级设置</span>
        <span className="advanced-meta">
          {legacy.length > 0 ? `${legacy.length} 项旧调整在生效` : "一般用不到"}
        </span>
      </button>

      {open ? (
        <div className="advanced-body">
          {faces.length >= 2 ? (
            <div className="advanced-block">
              <div className="section-title">分别调整每个人</div>
              <p className="hint-text">关掉某个人，六项改动就不会落在他身上。</p>
              {faces.map((face, index) => {
                const entry = findFaceBeauty(params, face.id);
                return (
                  <div className="advanced-row" key={face.uuid || face.id}>
                    <Switch
                      checked={entry ? entry.enabled : true}
                      label={`人物 ${index + 1}`}
                      onChange={(enabled) => setFaceEnabled(face.id, enabled)}
                    />
                    <span className="advanced-label">人物 {index + 1}</span>
                  </div>
                );
              })}
            </div>
          ) : null}

          <div className="advanced-block">
            <div className="section-title">人物选区（瘦身用）</div>
            <p className="hint-text">
              涂抹人物身体轮廓；瘦身、背景处理都只作用在这块选区内，背景不会跟着弯。
            </p>
            <div className="advanced-buttons">
              <button
                type="button"
                className={`btn ${subjectBrush === "paint" ? "btn-active" : ""}`}
                onClick={() => setSubjectBrush(subjectBrush === "paint" ? "off" : "paint")}
              >
                <Paintbrush size={13} />
                涂人物
              </button>
              <button
                type="button"
                className={`btn ${subjectBrush === "erase" ? "btn-active" : ""}`}
                onClick={() => setSubjectBrush(subjectBrush === "erase" ? "off" : "erase")}
              >
                <Eraser size={13} />
                擦掉
              </button>
              <button
                type="button"
                className="mini-btn"
                disabled={params.subjectMask.strokes.length === 0}
                onClick={() => undoSubjectMaskStroke()}
              >
                <Undo2 size={11} />
                撤销一笔
              </button>
              <button
                type="button"
                className="mini-btn"
                disabled={params.subjectMask.strokes.length === 0}
                onClick={() => clearSubjectMask()}
              >
                <Trash2 size={11} />
                清掉选区（{params.subjectMask.strokes.length}）
              </button>
            </div>
            <Slider
              label="选区笔刷大小"
              value={Math.round(subjectBrushRadius * 1000) / 10}
              min={0.4}
              max={30}
              step={0.1}
              bipolar={false}
              defaultValue={4}
              suffix="%"
              onChange={(value) => setSubjectBrushRadius(value / 100)}
            />
            <p className="param-hint">
              {params.subjectMask.strokes.length > 0
                ? `已有 ${params.subjectMask.strokes.length} 笔选区，瘦身可以用了。`
                : "还没有选区：瘦身滑块会保持禁用，避免出现「拉了没反应」。"}
            </p>
          </div>

          <div className="advanced-block">
            <div className="section-title">点掉小瑕疵</div>
            <p className="hint-text">画笔涂过的位置会额外处理一遍；点选只修你点的那个点。</p>
            <div className="advanced-buttons">
              <button
                type="button"
                className={`btn ${brushMode === "paint" ? "btn-active" : ""}`}
                onClick={() => setBrushMode(brushMode === "paint" ? "off" : "paint")}
              >
                <Paintbrush size={13} />
                画笔
              </button>
              <button
                type="button"
                className={`btn ${brushMode === "erase" ? "btn-active" : ""}`}
                onClick={() => setBrushMode(brushMode === "erase" ? "off" : "erase")}
              >
                <Eraser size={13} />
                橡皮
              </button>
              <button
                type="button"
                className={`btn ${brushMode === "repair" ? "btn-active" : ""}`}
                onClick={() => setBrushMode(brushMode === "repair" ? "off" : "repair")}
              >
                <Wrench size={13} />
                点选修复
              </button>
            </div>
            <Slider
              label="笔刷大小"
              value={Math.round(brushRadius * 1000) / 10}
              min={0.4}
              max={20}
              step={0.1}
              bipolar={false}
              defaultValue={3}
              suffix="%"
              onChange={(value) => setBrushRadius(value / 100)}
            />
            <div className="advanced-buttons">
              <button
                type="button"
                className="mini-btn"
                disabled={params.manualMask.strokes.length === 0}
                onClick={() => undoMaskStroke()}
              >
                <Undo2 size={11} />
                撤销一笔
              </button>
              <button
                type="button"
                className="mini-btn"
                disabled={params.manualMask.strokes.length === 0}
                onClick={() => clearMaskStrokes()}
              >
                <Trash2 size={11} />
                清掉笔触（{params.manualMask.strokes.length}）
              </button>
              <button
                type="button"
                className="mini-btn"
                disabled={params.repairPoints.length === 0}
                onClick={() => undoRepairPoint()}
              >
                撤销一个点
              </button>
              <button
                type="button"
                className="mini-btn"
                disabled={params.repairPoints.length === 0}
                onClick={() => clearRepairPoints()}
              >
                清掉点选（{params.repairPoints.length}）
              </button>
            </div>
          </div>

          <div className="advanced-block">
            <div className="section-title">旧调整清理</div>
            {legacy.length === 0 ? (
              <p className="hint-text">
                没有旧调整在生效，画面就是你现在看到的设置。
                {brushworkTotal > 0
                  ? `你手绘的 ${brushworkTotal} 处内容属于你自己的编辑，不在这里清理。`
                  : ""}
              </p>
            ) : (
              <>
                <p className="hint-text">
                  还有 {legacy.length} 项旧调整在生效（共 {legacyTotal} 处），它们在这一版界面里看不到，
                  但依然会影响照片：
                </p>
                <ul className="advanced-legacy">
                  {legacy.map((item) => (
                    <li key={item.id}>
                      <span>{item.label}</span>
                      <em>{item.count} 处</em>
                    </li>
                  ))}
                </ul>
                {brushworkTotal > 0 ? (
                  <label className="advanced-check">
                    <input
                      type="checkbox"
                      checked={withBrushwork}
                      onChange={(event) => setWithBrushwork(event.target.checked)}
                    />
                    <span>
                      同时清除手绘内容（笔触 {brushwork.strokes} 段、点选修复{' '}
                      {brushwork.repairPoints} 个，共 {brushworkTotal} 处）
                    </span>
                  </label>
                ) : null}
                {confirmClear ? (
                  <div className="advanced-buttons">
                    <button
                      type="button"
                      className="btn btn-accent"
                      onClick={() => {
                        clearLegacy(withBrushwork);
                        setConfirmClear(false);
                        setWithBrushwork(false);
                        notify(
                          "success",
                          withBrushwork
                            ? "旧调整与手绘内容已清除，⌘Z 可撤销"
                            : "旧调整已清除（手绘内容保留），⌘Z 可撤销",
                        );
                      }}
                    >
                      确认清除
                    </button>
                    <button type="button" className="btn" onClick={() => setConfirmClear(false)}>
                      再想想
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="btn"
                    onClick={() => setConfirmClear(true)}
                  >
                    <Sparkles size={13} />
                    全部清除
                  </button>
                )}
              </>
            )}
          </div>

          <div className="advanced-block">
            <div className="section-title">导出</div>
            <div className="export-row">
              <label className="export-label" htmlFor="slim-export-format">
                格式
              </label>
              <select
                id="slim-export-format"
                className="export-select"
                value={exportSettings.format}
                onChange={(event) =>
                  setExportSettings({
                    ...exportSettings,
                    format: event.target.value as ExportFormat,
                  })
                }
              >
                <option value="jpeg">JPEG</option>
                <option value="png">PNG</option>
                <option value="webp">WebP</option>
              </select>
            </div>
            {exportSettings.format !== "png" ? (
              <Slider
                label="质量"
                value={exportSettings.quality}
                min={60}
                max={100}
                bipolar={false}
                defaultValue={92}
                suffix="%"
                onChange={(quality) => setExportSettings({ ...exportSettings, quality })}
              />
            ) : (
              <p className="param-hint">PNG 无压缩损失；16-bit 原图会保留高位深。</p>
            )}
            <p className="param-hint">
              {photo.fileName} · 导出始终用原始分辨率，原图文件不会被覆盖。
            </p>
          </div>
        </div>
      ) : null}
    </section>
  );
}
