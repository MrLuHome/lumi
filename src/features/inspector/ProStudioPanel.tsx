import { useEffect, useState } from "react";
import { Sparkles, UserCheck, Wand2 } from "lucide-react";
import {
  Accordion,
  Button,
  SegmentedControl,
  Slider,
  Toggle,
} from "../../design-system/primitives";
import { AIService, StudioService, toUserError } from "../../services";
import {
  selectActiveBodyAdjust,
  selectActiveFaces,
  selectActiveParams,
  useEditorStore,
} from "../../state/editorStore";
import { defaultBodyShape } from "../../state/params";
import type {
  BodyCapability,
  PhotoAsset,
  ReshapeCapability,
  RetouchPreset,
} from "../../types";

type ProTab = "skin" | "face" | "body" | "color";

export function ProStudioPanel({ photo }: { photo: PhotoAsset | null }) {
  const [tab, setTab] = useState<ProTab>("skin");
  const [reshapeCap, setReshapeCap] = useState<ReshapeCapability | null>(null);
  const [bodyCap, setBodyCap] = useState<BodyCapability | null>(null);
  const [presets, setPresets] = useState<RetouchPreset[]>([]);
  const [selectedFaceId, setSelectedFaceId] = useState<number | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);

  const params = useEditorStore(selectActiveParams);
  const detection = useEditorStore(selectActiveFaces);
  const faces = detection?.faces ?? [];
  const activeBody = useEditorStore(selectActiveBodyAdjust);
  const bodySubjectId = useEditorStore((s) => s.bodySubjectId);

  const updateParams = useEditorStore((s) => s.updateParams);
  const updateFaceBeauty = useEditorStore((s) => s.updateFaceBeauty);
  const setFaceEnabled = useEditorStore((s) => s.setFaceEnabled);
  const updateFaceShape = useEditorStore((s) => s.updateFaceShape);
  const updateBodyShape = useEditorStore((s) => s.updateBodyShape);
  const updateBody = useEditorStore((s) => s.updateBody);
  const applyExternalParams = useEditorStore((s) => s.applyExternalParams);
  const setFaces = useEditorStore((s) => s.setFaces);
  const notify = useEditorStore((s) => s.notify);

  useEffect(() => {
    void AIService.reshapeCapability().then(setReshapeCap).catch(() => {});
    void AIService.bodyCapability().then(setBodyCap).catch(() => {});
    void StudioService.listPresets()
      .then((res) => setPresets(res.presets ?? []))
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (faces.length > 0 && !faces.some((f) => f.id === selectedFaceId)) {
      setSelectedFaceId(faces[0]!.id);
    }
  }, [faces, selectedFaceId]);

  if (!photo) {
    return (
      <div className="lumi-panel-pad">
        <div className="lumi-info-card">导入人像照片后，即可在专业精修模式中微调各项参数。</div>
      </div>
    );
  }

  const activeFace = faces.find((f) => f.id === selectedFaceId) ?? faces[0] ?? null;
  const activeBeauty = activeFace
    ? params.faces.find((b) => b.faceUuid === activeFace.uuid || b.faceId === activeFace.id)
    : undefined;
  const activeReshape = activeFace
    ? params.reshape.find((r) => r.faceUuid === activeFace.uuid || r.faceId === activeFace.id)
    : undefined;
  const bodyShape = activeBody?.shape ?? defaultBodyShape();

  const ensureDetectedFaces = async () => {
    setBusyAction("detect");
    try {
      const res = await AIService.detectFaces(photo.path);
      setFaces(photo.id, res);
      notify("success", `已识别 ${res.faces.length} 张人脸`);
    } catch (err) {
      notify("error", toUserError(err));
    } finally {
      setBusyAction(null);
    }
  };

  const handleAutoColor = async () => {
    setBusyAction("color");
    try {
      const suggestion = await StudioService.suggestColor(photo.path);
      updateParams(
        (p) => ({
          ...p,
          exposure: suggestion.exposure,
          contrast: suggestion.contrast,
          highlights: suggestion.highlights,
          shadows: suggestion.shadows,
          temperature: suggestion.temperature,
          tint: suggestion.tint,
          vibrance: suggestion.vibrance,
          saturation: suggestion.saturation,
        }),
        "AI 建议调色",
      );
      notify("success", "已应用 AI 建议影调与色彩");
    } catch (err) {
      notify("error", toUserError(err));
    } finally {
      setBusyAction(null);
    }
  };

  const handleAutoWb = async () => {
    setBusyAction("wb");
    try {
      const wb = await StudioService.autoWhiteBalance(photo.path);
      updateParams(
        (p) => ({ ...p, temperature: wb.temperature, tint: wb.tint }),
        "自动白平衡",
      );
      notify("success", "已应用自动白平衡");
    } catch (err) {
      notify("error", toUserError(err));
    } finally {
      setBusyAction(null);
    }
  };

  const handlePickLut = async () => {
    try {
      const lut = await StudioService.pickLut();
      if (lut) {
        updateParams(
          (p) => ({ ...p, lut: { path: lut.path, name: lut.name, strength: 60 } }),
          "加载 LUT",
        );
        notify("success", `已加载 LUT：${lut.name}`);
      }
    } catch (err) {
      notify("error", toUserError(err));
    }
  };

  const handleAutoBody = async () => {
    setBusyAction("body");
    try {
      const plan = await AIService.planBodyShape(
        photo.path,
        params.subjectMask,
        bodySubjectId,
        "refined",
        75,
      );
      if (plan.skipped) {
        notify("info", plan.notes[0] || "未检测到足够清晰的人物轮廓，可手动微调身材参数");
      } else if (plan.aiReport?.status === "traditionalFallback") {
        updateBody(
          (entry) => ({ ...entry, enabled: true, shape: plan.shape }),
          "轮廓美体（传统回退）",
        );
        notify("info", plan.aiReport.fallbackReason || "Pose 模型未就绪，已按人物轮廓执行");
      } else {
        updateBody(
          (entry) => ({ ...entry, enabled: true, shape: plan.shape }),
          "AI 智能美体",
        );
        const ms = plan.aiReport?.inferenceMs ? ` (${plan.aiReport.inferenceMs}ms)` : "";
        notify("success", `已应用 MediaPipe Pose AI 身材塑形${ms}`);
      }
    } catch (err) {
      notify("error", toUserError(err));
    } finally {
      setBusyAction(null);
    }
  };

  const supportedSet = new Set(reshapeCap?.supported ?? []);
  const isReshapeSupported = (key: string) =>
    supportedSet.size === 0 || supportedSet.has(key);

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%", minHeight: 0 }}>
      <div className="lumi-pro-tabs">
        <SegmentedControl<ProTab>
          fullWidth
          ariaLabel="专业精修模块"
          value={tab}
          onChange={setTab}
          options={[
            { value: "skin", label: "皮肤" },
            { value: "face", label: "面部" },
            { value: "body", label: "身材" },
            { value: "color", label: "色彩" },
          ]}
        />
      </div>

      <div className="lumi-inspector-scroll">
        {tab === "skin" ? (
          <div>
            <div className="lumi-panel-pad" style={{ paddingBottom: 10 }}>
              {faces.length === 0 ? (
                <div className="lumi-info-card">
                  <span>尚未检测到人脸。点击下方按钮识别人物面部区域。</span>
                  <Button
                    variant="secondary"
                    size="sm"
                    loading={busyAction === "detect"}
                    onClick={() => void ensureDetectedFaces()}
                  >
                    <UserCheck size={13} />
                    <span>识别人脸</span>
                  </Button>
                </div>
              ) : (
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                  <div className="lumi-face-chips">
                    {faces.map((f, idx) => (
                      <button
                        key={f.id}
                        type="button"
                        className={`lumi-chip ${activeFace?.id === f.id ? "is-active" : ""}`}
                        onClick={() => setSelectedFaceId(f.id)}
                      >
                        人脸 {idx + 1}
                      </button>
                    ))}
                  </div>
                  {activeFace ? (
                    <Toggle
                      checked={activeBeauty?.enabled ?? true}
                      ariaLabel="启用当前人脸美肤"
                      onChange={(checked) => setFaceEnabled(activeFace.id, checked)}
                    />
                  ) : null}
                </div>
              )}
            </div>

            {activeFace && activeBeauty ? (
              <>
                <Accordion title="AI 肤质重塑" badge="RetouchONNX" defaultOpen>
                  <Slider
                    label="AI 磨皮"
                    value={activeBeauty.beauty.skinSmooth}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "skinSmooth", v)}
                  />
                  <Slider
                    label="肌理保留"
                    value={activeBeauty.beauty.texture}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "texture", v)}
                  />
                  <Slider
                    label="细节清晰度"
                    value={activeBeauty.beauty.detail}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "detail", v)}
                  />
                  <Slider
                    label="中性灰匀化"
                    value={params.neutralGray}
                    onChange={(v) =>
                      updateParams((p) => ({ ...p, neutralGray: v }), "中性灰磨皮", "neutralGray")
                    }
                  />
                </Accordion>

                <Accordion title="AI 瑕疵修复" badge="Heal v4" defaultOpen>
                  <Slider
                    label="AI 祛痘祛斑"
                    value={activeBeauty.beauty.blemish}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "blemish", v)}
                  />
                  <Slider
                    label="色斑淡化"
                    value={activeBeauty.beauty.spots}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "spots", v)}
                  />
                  <Slider
                    label="黑头清理"
                    value={activeBeauty.beauty.blackheads}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "blackheads", v)}
                  />
                </Accordion>

                <Accordion title="肤色均匀与纹路">
                  <Slider
                    label="肤色均匀"
                    value={activeBeauty.beauty.toneEven}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "toneEven", v)}
                  />
                  <Slider
                    label="提亮肤色"
                    value={activeBeauty.beauty.whitening}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "whitening", v)}
                  />
                  <Slider
                    label="去泛红"
                    value={activeBeauty.beauty.redness}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "redness", v)}
                  />
                  <Slider
                    label="去暗沉"
                    value={activeBeauty.beauty.dullness}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "dullness", v)}
                  />
                  <Slider
                    label="淡化黑眼圈"
                    value={activeBeauty.beauty.darkCircles}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "darkCircles", v)}
                  />
                  <Slider
                    label="淡化眼纹"
                    value={activeBeauty.beauty.eyeLines}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "eyeLines", v)}
                  />
                  <Slider
                    label="淡化抬头纹"
                    value={activeBeauty.beauty.foreheadLines}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "foreheadLines", v)}
                  />
                  <Slider
                    label="淡化法令纹"
                    value={activeBeauty.beauty.nasolabial}
                    onChange={(v) => updateFaceBeauty(activeFace.id, "nasolabial", v)}
                  />
                </Accordion>

                <Accordion title="牙齿与补光">
                  <Slider
                    label="牙齿美白"
                    value={params.teethWhiten}
                    onChange={(v) =>
                      updateParams((p) => ({ ...p, teethWhiten: v }), "牙齿美白", "teethWhiten")
                    }
                  />
                  <Slider
                    label="人像补光"
                    value={params.relightAmount}
                    onChange={(v) =>
                      updateParams((p) => ({ ...p, relightAmount: v }), "人像补光", "relight")
                    }
                  />
                </Accordion>
              </>
            ) : null}
          </div>
        ) : null}

        {tab === "face" ? (
          <div>
            {!activeFace || !activeReshape ? (
              <div className="lumi-panel-pad">
                <div className="lumi-info-card">
                  <span>需先识别人脸轮廓后才能调整面部塑形。</span>
                  <Button
                    variant="secondary"
                    size="sm"
                    loading={busyAction === "detect"}
                    onClick={() => void ensureDetectedFaces()}
                  >
                    <UserCheck size={13} />
                    <span>识别人脸</span>
                  </Button>
                </div>
              </div>
            ) : (
              <>
                <Accordion title="面部轮廓塑形" defaultOpen>
                  {isReshapeSupported("face.slim") ? (
                    <Slider
                      label="瘦脸"
                      min={-100}
                      max={100}
                      value={activeReshape.face.slim}
                      onChange={(v) => updateFaceShape(activeFace.id, "slim", v)}
                    />
                  ) : null}
                  {isReshapeSupported("face.jaw") ? (
                    <Slider
                      label="下颌线"
                      min={-100}
                      max={100}
                      value={activeReshape.face.jaw}
                      onChange={(v) => updateFaceShape(activeFace.id, "jaw", v)}
                    />
                  ) : null}
                  {isReshapeSupported("face.cheekbone") ? (
                    <Slider
                      label="颧骨"
                      min={-100}
                      max={100}
                      value={activeReshape.face.cheekbone}
                      onChange={(v) => updateFaceShape(activeFace.id, "cheekbone", v)}
                    />
                  ) : null}
                  {isReshapeSupported("face.width") ? (
                    <Slider
                      label="脸宽"
                      min={-100}
                      max={100}
                      value={activeReshape.face.width}
                      onChange={(v) => updateFaceShape(activeFace.id, "width", v)}
                    />
                  ) : null}
                  {isReshapeSupported("face.length") ? (
                    <Slider
                      label="脸长"
                      min={-100}
                      max={100}
                      value={activeReshape.face.length}
                      onChange={(v) => updateFaceShape(activeFace.id, "length", v)}
                    />
                  ) : null}
                  {isReshapeSupported("face.balance") ? (
                    <Slider
                      label="左右对称辅助"
                      min={-100}
                      max={100}
                      value={activeReshape.face.balance}
                      onChange={(v) => updateFaceShape(activeFace.id, "balance", v)}
                    />
                  ) : null}
                </Accordion>

                <Accordion title="单侧精修">
                  {isReshapeSupported("face.left") ? (
                    <Slider
                      label="左侧脸型"
                      min={-100}
                      max={100}
                      value={activeReshape.face.left}
                      onChange={(v) => updateFaceShape(activeFace.id, "left", v)}
                    />
                  ) : null}
                  {isReshapeSupported("face.right") ? (
                    <Slider
                      label="右侧脸型"
                      min={-100}
                      max={100}
                      value={activeReshape.face.right}
                      onChange={(v) => updateFaceShape(activeFace.id, "right", v)}
                    />
                  ) : null}
                </Accordion>

                {reshapeCap?.note ? (
                  <div className="lumi-panel-pad">
                    <div className="lumi-info-card" style={{ fontSize: 11 }}>
                      {reshapeCap.note}
                    </div>
                  </div>
                ) : null}
              </>
            )}
          </div>
        ) : null}

        {tab === "body" ? (
          <div>
            <div className="lumi-panel-pad" style={{ paddingBottom: 10 }}>
              <Button
                variant="secondary"
                size="md"
                loading={busyAction === "body"}
                onClick={() => void handleAutoBody()}
              >
                <Sparkles size={14} />
                <span>AI 智能美体分析</span>
              </Button>
              {bodyCap?.note ? (
                <div className="lumi-info-card" style={{ fontSize: 11 }}>
                  {bodyCap.note}
                </div>
              ) : null}
            </div>

            <Accordion title="身材比例与轮廓" defaultOpen>
              <Slider
                label="腰部收紧"
                min={-100}
                max={100}
                value={bodyShape.waist}
                onChange={(v) => updateBodyShape("waist", v)}
              />
              <Slider
                label="肩部优化"
                min={-100}
                max={100}
                value={bodyShape.shoulders}
                onChange={(v) => updateBodyShape("shoulders", v)}
              />
              <Slider
                label="手臂修饰"
                min={-100}
                max={100}
                value={bodyShape.arms}
                onChange={(v) => updateBodyShape("arms", v)}
              />
              <Slider
                label="臀部轮廓"
                min={-100}
                max={100}
                value={bodyShape.hips}
                onChange={(v) => updateBodyShape("hips", v)}
              />
              <Slider
                label="大腿修饰"
                min={-100}
                max={100}
                value={bodyShape.thighs}
                onChange={(v) => updateBodyShape("thighs", v)}
              />
              <Slider
                label="小腿修饰"
                min={-100}
                max={100}
                value={bodyShape.calves}
                onChange={(v) => updateBodyShape("calves", v)}
              />
              <Slider
                label="腿部拉长"
                min={-100}
                max={100}
                value={bodyShape.legs}
                onChange={(v) => updateBodyShape("legs", v)}
              />
            </Accordion>
          </div>
        ) : null}

        {tab === "color" ? (
          <div>
            <div className="lumi-panel-pad" style={{ paddingBottom: 10 }}>
              <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                <Button
                  variant="secondary"
                  size="sm"
                  loading={busyAction === "color"}
                  onClick={() => void handleAutoColor()}
                >
                  <Wand2 size={13} />
                  <span>AI 建议调色</span>
                </Button>
                <Button
                  variant="secondary"
                  size="sm"
                  loading={busyAction === "wb"}
                  onClick={() => void handleAutoWb()}
                >
                  <span>自动白平衡</span>
                </Button>
              </div>
            </div>

            <Accordion title="基础影调" defaultOpen>
              <Slider
                label="曝光"
                min={-100}
                max={100}
                value={params.exposure}
                onChange={(v) => updateParams((p) => ({ ...p, exposure: v }), "曝光", "exposure")}
              />
              <Slider
                label="对比度"
                min={-100}
                max={100}
                value={params.contrast}
                onChange={(v) => updateParams((p) => ({ ...p, contrast: v }), "对比度", "contrast")}
              />
              <Slider
                label="高光"
                min={-100}
                max={100}
                value={params.highlights}
                onChange={(v) => updateParams((p) => ({ ...p, highlights: v }), "高光", "highlights")}
              />
              <Slider
                label="阴影"
                min={-100}
                max={100}
                value={params.shadows}
                onChange={(v) => updateParams((p) => ({ ...p, shadows: v }), "阴影", "shadows")}
              />
              <Slider
                label="白色"
                min={-100}
                max={100}
                value={params.whites}
                onChange={(v) => updateParams((p) => ({ ...p, whites: v }), "白色", "whites")}
              />
              <Slider
                label="黑色"
                min={-100}
                max={100}
                value={params.blacks}
                onChange={(v) => updateParams((p) => ({ ...p, blacks: v }), "黑色", "blacks")}
              />
            </Accordion>

            <Accordion title="色彩与氛围">
              <Slider
                label="色温"
                min={-100}
                max={100}
                value={params.temperature}
                onChange={(v) => updateParams((p) => ({ ...p, temperature: v }), "色温", "temperature")}
              />
              <Slider
                label="色调"
                min={-100}
                max={100}
                value={params.tint}
                onChange={(v) => updateParams((p) => ({ ...p, tint: v }), "色调", "tint")}
              />
              <Slider
                label="自然饱和度"
                min={-100}
                max={100}
                value={params.vibrance}
                onChange={(v) => updateParams((p) => ({ ...p, vibrance: v }), "自然饱和度", "vibrance")}
              />
              <Slider
                label="饱和度"
                min={-100}
                max={100}
                value={params.saturation}
                onChange={(v) => updateParams((p) => ({ ...p, saturation: v }), "饱和度", "saturation")}
              />
              <Slider
                label="清晰度"
                min={-100}
                max={100}
                value={params.clarity}
                onChange={(v) => updateParams((p) => ({ ...p, clarity: v }), "清晰度", "clarity")}
              />
              <Slider
                label="锐化"
                min={0}
                max={100}
                value={params.sharpness}
                onChange={(v) => updateParams((p) => ({ ...p, sharpness: v }), "锐化", "sharpness")}
              />
            </Accordion>

            <Accordion title="LUT 与影调预设">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                  {params.lut ? params.lut.name : "未加载 .cube LUT"}
                </span>
                <div style={{ display: "flex", gap: 6 }}>
                  <Button variant="secondary" size="sm" onClick={() => void handlePickLut()}>
                    选择 LUT
                  </Button>
                  {params.lut ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => updateParams((p) => ({ ...p, lut: null }), "清除 LUT")}
                    >
                      清除
                    </Button>
                  ) : null}
                </div>
              </div>
              {params.lut ? (
                <Slider
                  label="LUT 强度"
                  value={params.lut.strength}
                  onChange={(v) =>
                    updateParams(
                      (p) => ({ ...p, lut: p.lut ? { ...p.lut, strength: v } : null }),
                      "LUT 强度",
                      "lutStrength",
                    )
                  }
                />
              ) : null}

              {presets.length > 0 ? (
                <div className="lumi-face-chips" style={{ marginTop: 4 }}>
                  {presets.slice(0, 8).map((preset) => (
                    <button
                      key={preset.id}
                      type="button"
                      className="lumi-chip"
                      onClick={() => {
                        void StudioService.applyPreset(photo.path, params, preset.id, 80)
                          .then((res) => {
                            applyExternalParams(photo.id, res.params, `预设：${preset.name}`);
                            notify("success", `已应用预设「${preset.name}」`);
                          })
                          .catch((err) => notify("error", toUserError(err)));
                      }}
                    >
                      {preset.name}
                    </button>
                  ))}
                </div>
              ) : null}
            </Accordion>
          </div>
        ) : null}
      </div>
    </div>
  );
}
