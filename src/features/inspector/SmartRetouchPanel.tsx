import { useCallback, useMemo } from "react";
import { AlertTriangle, CheckCircle2, SlidersHorizontal, Sparkles } from "lucide-react";
import { Button, Slider } from "../../design-system/primitives";
import { AIService, toUserError } from "../../services";
import { selectActiveParams, useEditorStore } from "../../state/editorStore";
import {
  ONE_CLICK_MODES,
  applyBodySlim,
  applyFaceSlim,
  applyOneClickPlan,
  bodySlimStrength,
  buildOneClickPlan,
  faceSlimStrength,
  guardOneClickShapes,
  toAppliedPlan,
  tonalAnchors,
  type OneClickMode,
} from "../../state/slim";
import type { DetectedFace, PhotoAsset } from "../../types";

function toNormalizedFace(face: DetectedFace, w: number, h: number): DetectedFace {
  const sw = Math.max(1, w);
  const sh = Math.max(1, h);
  return {
    ...face,
    x: face.x / sw,
    y: face.y / sh,
    width: face.width / sw,
    height: face.height / sh,
    landmarks: face.landmarks.map((p) => ({ x: p.x / sw, y: p.y / sh })),
  };
}

interface SmartRetouchPanelProps {
  photo: PhotoAsset | null;
  onSwitchToPro: () => void;
}

export function SmartRetouchPanel({ photo, onSwitchToPro }: SmartRetouchPanelProps) {
  const oneClick = useEditorStore((s) => s.oneClick);
  const params = useEditorStore(selectActiveParams);
  const detection = useEditorStore((s) => (photo ? s.faces[photo.id] : undefined));
  const faceStatus = useEditorStore((s) => s.faceStatus);
  const skinModel = useEditorStore((s) => s.skinModel);
  const setOneClickMode = useEditorStore((s) => s.setOneClickMode);
  const setOneClickStrength = useEditorStore((s) => s.setOneClickStrength);
  const setOneClickStatus = useEditorStore((s) => s.setOneClickStatus);
  const setOneClickError = useEditorStore((s) => s.setOneClickError);
  const setOneClickApplied = useEditorStore((s) => s.setOneClickApplied);
  const setFaces = useEditorStore((s) => s.setFaces);
  const setFaceStatus = useEditorStore((s) => s.setFaceStatus);
  const setBeautyAnalysis = useEditorStore((s) => s.setBeautyAnalysis);
  const setSkinModel = useEditorStore((s) => s.setSkinModel);
  const setSlimReport = useEditorStore((s) => s.setSlimReport);
  const applyExternalParams = useEditorStore((s) => s.applyExternalParams);
  const updateParams = useEditorStore((s) => s.updateParams);
  const updateFaceBeauty = useEditorStore((s) => s.updateFaceBeauty);
  const notify = useEditorStore((s) => s.notify);

  const faceCount = detection?.faces.length ?? 0;
  const primaryFace = detection?.faces[0];
  const currentBeauty = useMemo(() => {
    if (!primaryFace) return null;
    return params.faces.find(
      (b) => b.faceUuid === primaryFace.uuid || b.faceId === primaryFace.id,
    );
  }, [params.faces, primaryFace]);

  const runSmartRetouch = useCallback(
    async (modeOverride?: OneClickMode, strengthOverride?: number) => {
      if (!photo) return;
      const mode = modeOverride ?? oneClick.mode;
      const strength = strengthOverride ?? oneClick.strength;
      const modeMeta = ONE_CLICK_MODES.find((m) => m.id === mode) ?? ONE_CLICK_MODES[0]!;

      setOneClickStatus("analyzing");
      setOneClickError(null);

      try {
        let det = useEditorStore.getState().faces[photo.id];
        if (!det) {
          setFaceStatus("loading");
          det = await AIService.detectFaces(photo.path);
          setFaces(photo.id, det);
          setFaceStatus("ready");
        }

        const currentParams = selectActiveParams(useEditorStore.getState());
        const [beautyRes, retouchRes] = await Promise.all([
          det.faces.length > 0 ? AIService.analyzeBeauty(photo.path) : Promise.resolve(null),
          AIService.analyzeRetouch(photo.path, currentParams, "standard"),
        ]);

        if (beautyRes) {
          setBeautyAnalysis(photo.id, beautyRes);
          setSkinModel(beautyRes.skinModel);
        }
        const anchors = tonalAnchors(retouchRes.report);
        setSlimReport(photo.id, retouchRes.report, anchors, retouchRes.elapsedMs);

        const facePlans = await Promise.all(
          det.faces.map((face) =>
            AIService.planFaceShape(
              toNormalizedFace(face, photo.width, photo.height),
              photo.width,
              photo.height,
              mode,
              strength,
            ).catch(() => null),
          ),
        );

        const bodySubjectId = useEditorStore.getState().bodySubjectId;
        const bodyPlan =
          currentParams.subjectMask.strokes.length > 0
            ? await AIService.planBodyShape(
                photo.path,
                currentParams.subjectMask,
                bodySubjectId,
                mode,
                strength,
              ).catch(() => null)
            : null;

        const rawPlan = buildOneClickPlan({
          photoId: photo.id,
          mode,
          overall: strength,
          beauty: beautyRes,
          report: retouchRes.report,
          current: currentParams,
          applied: useEditorStore.getState().oneClick.applied,
          anchors,
          detection: det,
        });

        const validFacePlans = facePlans
          .filter((p): p is NonNullable<typeof p> => p !== null && !p.skipped)
          .map((p) => ({ faceId: p.faceId, faceUuid: p.faceUuid, face: p.face }));

        const guardedShapes = guardOneClickShapes(
          currentParams,
          {
            reshape: validFacePlans.length > 0 ? validFacePlans : undefined,
            body:
              bodyPlan && !bodyPlan.skipped
                ? [{ subjectId: bodyPlan.subjectId, shape: bodyPlan.shape }]
                : undefined,
          },
          useEditorStore.getState().oneClick.applied,
        );

        const finalPlan = {
          ...rawPlan,
          reshape: guardedShapes.reshape,
          body: guardedShapes.body,
        };

        const nextParams = applyOneClickPlan(currentParams, finalPlan);
        applyExternalParams(photo.id, nextParams, `智能精修（${modeMeta.label}）`);
        setOneClickApplied(toAppliedPlan(finalPlan, photo.id, mode, strength));
        setOneClickStatus("ready");
        notify("success", `已完成「${modeMeta.label}」智能精修`);
      } catch (err) {
        const msg = toUserError(err);
        setOneClickStatus("error");
        setOneClickError(msg);
        notify("error", msg);
      }
    },
    [
      applyExternalParams,
      notify,
      oneClick.mode,
      oneClick.strength,
      photo,
      setBeautyAnalysis,
      setFaceStatus,
      setFaces,
      setOneClickApplied,
      setOneClickError,
      setOneClickStatus,
      setSkinModel,
      setSlimReport,
    ],
  );

  const handleStrengthChange = useCallback(
    (nextStrength: number) => {
      setOneClickStrength(nextStrength);
    },
    [setOneClickStrength],
  );

  const handleStrengthCommit = useCallback(
    (nextStrength: number) => {
      if (oneClick.status === "ready" && photo) {
        void runSmartRetouch(oneClick.mode, nextStrength);
      }
    },
    [oneClick.mode, oneClick.status, photo, runSmartRetouch],
  );

  if (!photo) {
    return (
      <div className="lumi-panel-pad">
        <div className="lumi-info-card">导入人像照片后，即可使用 AI 一键智能精修。</div>
      </div>
    );
  }

  const isBusy = oneClick.status === "analyzing" || oneClick.status === "applying";
  const skinClearLevel = currentBeauty
    ? Math.round((currentBeauty.beauty.skinSmooth + currentBeauty.beauty.blemish) / 2)
    : 0;
  const contourLevel = primaryFace ? faceSlimStrength(params) : bodySlimStrength(params);

  return (
    <div className="lumi-panel-pad">
      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <span className="lumi-section-label">精修风格</span>
        <div className="lumi-style-grid">
          {ONE_CLICK_MODES.map((meta) => {
            const active = oneClick.mode === meta.id;
            return (
              <button
                key={meta.id}
                type="button"
                className={`lumi-style-card ${active ? "is-active" : ""}`}
                onClick={() => {
                  setOneClickMode(meta.id);
                  if (oneClick.status === "ready") {
                    void runSmartRetouch(meta.id, oneClick.strength);
                  }
                }}
              >
                <span className="lumi-style-card-title">{meta.label}</span>
                <span className="lumi-style-card-desc">{meta.hint}</span>
              </button>
            );
          })}
        </div>
      </div>

      <Button
        variant="primary"
        size="lg"
        loading={isBusy}
        onClick={() => void runSmartRetouch()}
      >
        <Sparkles size={15} />
        <span>
          {isBusy
            ? "AI 正在分析精修…"
            : oneClick.status === "ready"
              ? "重新智能分析"
              : "一键智能精修"}
        </span>
      </Button>

      <div className="lumi-info-card" style={{ gap: 12 }}>
        <Slider
          label="整体精修强度"
          value={oneClick.strength}
          min={0}
          max={100}
          step={1}
          defaultValue={75}
          unit="%"
          onChange={handleStrengthChange}
          onCommit={handleStrengthCommit}
        />
      </div>

      <div className="lumi-info-card" style={{ gap: 12 }}>
        <span className="lumi-section-label">快捷平衡</span>
        <Slider
          label="皮肤净透"
          value={skinClearLevel}
          min={0}
          max={100}
          defaultValue={0}
          disabled={!primaryFace}
          title={!primaryFace ? "需先检测到人脸" : "联动磨皮与瑕疵修复"}
          onChange={(v) => {
            if (!primaryFace) return;
            updateFaceBeauty(primaryFace.id, "skinSmooth", v);
            updateFaceBeauty(primaryFace.id, "blemish", Math.round(v * 0.85));
            updateFaceBeauty(primaryFace.id, "toneEven", Math.round(v * 0.65));
          }}
        />
        <Slider
          label="轮廓修饰"
          value={contourLevel}
          min={0}
          max={100}
          defaultValue={0}
          disabled={!primaryFace && params.subjectMask.strokes.length === 0}
          onChange={(v) => {
            let next = params;
            if (primaryFace && detection) {
              next = applyFaceSlim(next, v, detection.faces);
            }
            if (next.subjectMask.strokes.length > 0) {
              next = applyBodySlim(next, v);
            }
            applyExternalParams(photo.id, next, "快捷轮廓修饰");
          }}
        />
        <Slider
          label="光影通透"
          value={params.exposure}
          min={-50}
          max={50}
          defaultValue={0}
          onChange={(v) => updateParams((p) => ({ ...p, exposure: v }), "光影通透", "exposure")}
        />
      </div>

      {oneClick.error ? (
        <div className="lumi-info-card is-error">
          <div style={{ display: "flex", alignItems: "center", gap: 6, fontWeight: 600 }}>
            <AlertTriangle size={13} />
            <span>分析遇到问题</span>
          </div>
          <span>{oneClick.error}</span>
        </div>
      ) : (
        <div className="lumi-info-card">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 6,
              color: "var(--text-primary)",
              fontWeight: 500,
            }}
          >
            <CheckCircle2
              size={13}
              style={{ color: faceCount > 0 ? "var(--success)" : "var(--text-muted)" }}
            />
            <span>
              {faceStatus === "loading"
                ? "正在识别人脸与肤质…"
                : faceCount > 0
                  ? `已识别 ${faceCount} 张人脸 · AI 皮肤与轮廓引擎就绪`
                  : "点击「一键智能精修」自动分析人像"}
            </span>
          </div>
          {skinModel ? (
            <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
              {skinModel.available
                ? `AI 模型已就绪：${skinModel.method}`
                : `AI 皮肤模型不可用（${skinModel.reason || "回退几何方案"}）`}
            </span>
          ) : null}
        </div>
      )}

      <Button
        variant="ghost"
        size="md"
        onClick={onSwitchToPro}
        style={{ justifyContent: "space-between" }}
      >
        <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
          <SlidersHorizontal size={13} />
          <span>需要精细微调？进入专业精修</span>
        </span>
        <span style={{ color: "var(--text-muted)" }}>→</span>
      </Button>
    </div>
  );
}
