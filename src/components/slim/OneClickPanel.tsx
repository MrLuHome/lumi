import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Columns2, RefreshCw, Sparkles, Undo2 } from "lucide-react";
import type { DetectedFace, PhotoAsset } from "../../types";
import {
  selectCanUndo,
  useEditorStore,
} from "../../state/editorStore";
import {
  ONE_CLICK_MODES,
  applyOneClickPlan,
  buildOneClickPlan,
  guardOneClickShapes,
  itemsFromParams,
  toAppliedPlan,
  tonalAnchors,
  tonalDeltas,
  type OneClickMode,
  type OneClickPlan,
} from "../../state/slim";
import { Slider } from "../ui/Slider";
import { OriginalViewControls } from "../OriginalViewControls";
import { ensureBeauty, ensureFaces, ensureGlobalReport, plainMessage } from "./analysis";
import { planBodyShape, planFaceShape } from "../../lib/backend";

/** 把像素坐标的 DetectedFace 转成归一化 0..1 的 FaceFrame，供 `plan_face_shape` 使用。 */
export function toNormalizedFace(
  face: DetectedFace,
  imageWidth: number,
  imageHeight: number,
): DetectedFace {
  const w = Math.max(1, imageWidth);
  const h = Math.max(1, imageHeight);
  return {
    ...face,
    x: face.x / w,
    y: face.y / h,
    width: face.width / w,
    height: face.height / h,
    landmarks: face.landmarks.map((point) => ({ x: point.x / w, y: point.y / h })),
  };
}

/** 一键精修未执行/降级提示（纯 props 驱动，便于 SSR 单测直测）。 */
export function OneClickNotices({
  notices,
  missingSubjectMask,
  onPaintSubjectMask,
}: {
  notices: string[];
  missingSubjectMask: boolean;
  onPaintSubjectMask: () => void;
}) {
  if (notices.length === 0) return null;
  return (
    <div className="slim-notice is-warning">
      <div>
        {notices.map((text) => (
          <div key={text}>{plainMessage(text)}</div>
        ))}
        {missingSubjectMask ? (
          <button type="button" className="mini-btn" onClick={onPaintSubjectMask}>
            去涂人物选区
          </button>
        ) : null}
      </div>
    </div>
  );
}

/**
 * 一键精修面板。
 *
 * 真实链路（零新增 Rust 命令）：
 *   detect_faces（预热，必须有）→ analyze_beauty（①②③④）→ analyze_retouch(standard)（⑤⑥）
 *   → buildOneClickPlan（TS 合成）→ applyExternalParams（一条撤销记录）
 *
 * 三档与整体强度只在这里乘一次，参数仍然是普通可编辑参数，⌘Z 可撤销。
 */
export function OneClickPanel({ photo }: { photo: PhotoAsset | null }) {
  const oneClick = useEditorStore((state) => state.oneClick);
  const detection = useEditorStore((state) => (photo ? state.faces[photo.id] : undefined));
  const slimReport = useEditorStore((state) => (photo ? state.slimReports[photo.id] : undefined));
  const faceStatus = useEditorStore((state) => state.faceStatus);
  const faceProgress = useEditorStore((state) => state.faceProgress);
  const beautyProgress = useEditorStore((state) => state.beautyProgress);
  const beautyError = useEditorStore((state) => state.beautyError);
  const faceError = useEditorStore((state) => state.faceError);
  const renderWarnings = useEditorStore((state) => state.renderWarnings);
  const faceRetouchReports = useEditorStore((state) => state.faceRetouchReports);
  const skinModel = useEditorStore((state) => state.skinModel);
  const canUndo = useEditorStore(selectCanUndo);
  const setOneClickMode = useEditorStore((state) => state.setOneClickMode);
  const setOneClickStrength = useEditorStore((state) => state.setOneClickStrength);
  const setOneClickStatus = useEditorStore((state) => state.setOneClickStatus);
  const setOneClickError = useEditorStore((state) => state.setOneClickError);
  const setOneClickApplied = useEditorStore((state) => state.setOneClickApplied);
  const setSkinModel = useEditorStore((state) => state.setSkinModel);
  const setSlimItems = useEditorStore((state) => state.setSlimItems);
  const setSlimEntry = useEditorStore((state) => state.setSlimEntry);
  const setSubjectBrush = useEditorStore((state) => state.setSubjectBrush);
  const captureRetouchBaseline = useEditorStore((state) => state.captureRetouchBaseline);
  const setOriginalPinned = useEditorStore((state) => state.setOriginalPinned);
  const applyExternalParams = useEditorStore((state) => state.applyExternalParams);
  const toggleCompare = useEditorStore((state) => state.toggleCompare);
  const compareMode = useEditorStore((state) => state.compareMode);
  const undo = useEditorStore((state) => state.undo);
  const notify = useEditorStore((state) => state.notify);

  const [pendingPlan, setPendingPlan] = useState<OneClickPlan | null>(null);
  const [appliedNote, setAppliedNote] = useState<string | null>(null);
  const [skipNotices, setSkipNotices] = useState<string[]>([]);
  const [missingSubjectMask, setMissingSubjectMask] = useState(false);
  const strengthTimerRef = useRef<number | null>(null);

  // 进入入口即后台预热检测：没有 faces 就没有美肤，六项会全变假按钮。
  useEffect(() => {
    if (!photo) return;
    if (detection || faceStatus === "loading") return;
    void ensureFaces(photo).catch(() => undefined);
  }, [photo, detection, faceStatus]);

  // 切换照片时清理本面板展示的上一张照片的跳过提示与待确认计划。
  useEffect(() => {
    setPendingPlan(null);
    setAppliedNote(null);
    setSkipNotices([]);
    setMissingSubjectMask(false);
    if (strengthTimerRef.current !== null) {
      window.clearTimeout(strengthTimerRef.current);
      strengthTimerRef.current = null;
    }
  }, [photo?.id]);

  const faceCount = detection?.faces.length ?? 0;
  const busy = oneClick.status === "analyzing";
  const hasReport = Boolean(slimReport?.report);
  const applied = oneClick.applied && oneClick.applied.photoId === photo?.id ? oneClick.applied : null;

  const hint = useMemo(
    () => ONE_CLICK_MODES.find((item) => item.id === oneClick.mode)?.hint ?? "",
    [oneClick.mode],
  );

  const commit = useCallback(
    (plan: OneClickPlan, mode: OneClickMode, overall: number) => {
      if (!photo) return;
      const state = useEditorStore.getState();
      const current = state.params[photo.id];
      if (!current) return;
      const modeLabel = ONE_CLICK_MODES.find((item) => item.id === mode)?.label ?? "自然";
      const next = applyOneClickPlan(current, plan);
      // 只在「首次精修」时记录快照：重复精修不应把原图基线覆盖成上一版结果。
      if (!useEditorStore.getState().retouchBaseline[photo.id]) {
        captureRetouchBaseline(photo.id, current);
      }
      applyExternalParams(photo.id, next, `一键精修·${modeLabel}`);
      // 精修刚写入结果：无论之前是否停在「看原图」，都要把画面切回结果，
      // 否则用户会以为「点了精修没反应」。
      setOriginalPinned(false);
      setOneClickApplied(toAppliedPlan(plan, photo.id, mode, overall));
      const anchors = state.slimReports[photo.id]?.anchors ?? {};
      const deltas = tonalDeltas(state.slimReports[photo.id]?.report ?? null);
      setSlimItems(itemsFromParams(next, { anchors, deltas }));
      setPendingPlan(null);
      setAppliedNote(
        plan.kept > 0
          ? `修好了，保留了 ${plan.kept} 项你的手动修改。可以对比看看，不满意就点「撤销」或「重新精修」。`
          : "修好了，可以左右对比看看。不满意可以点「重新精修」或「撤销」。",
      );
      notify("success", `已应用「${modeLabel}」档精修，⌘Z 可撤销`);
      setOneClickStatus("ready");
      setOneClickError(null);
    },
    [
      photo,
      applyExternalParams,
      captureRetouchBaseline,
      setOriginalPinned,
      setOneClickApplied,
      setSlimItems,
      setOneClickStatus,
      setOneClickError,
      notify,
    ],
  );

  const run = useCallback(
    async (force: boolean, override?: { mode?: OneClickMode; strength?: number }) => {
      if (!photo || useEditorStore.getState().oneClick.status === "analyzing") return;
      setPendingPlan(null);
      setAppliedNote(null);
      setSkipNotices([]);
      setMissingSubjectMask(false);
      setOneClickError(null);
      setOneClickStatus("analyzing");
      try {
        // 1) 检测（不跑这一步，后面的美肤参数会被引擎静默跳过）
        const faces = await ensureFaces(photo);
        // 2) 逐人脸真实指标与建议
        const analysis = await ensureBeauty(photo, force);
        setSkinModel(analysis.skinModel);
        // 3) 整图光影 / 色调（mode 固定 standard）
        const report = await ensureGlobalReport(photo, force);
        const state = useEditorStore.getState();
        const current = state.params[photo.id];
        if (!current) return;
        const mode = override?.mode ?? state.oneClick.mode;
        const strength = override?.strength ?? state.oneClick.strength;
        const anchors = state.slimReports[photo.id]?.anchors ?? tonalAnchors(report);
        // `applied` 只对同一张照片有意义：换照片后应按「首次精修」处理（先确认）。
        const appliedPlan =
          state.oneClick.applied?.photoId === photo.id ? state.oneClick.applied : null;
        const plan = buildOneClickPlan({
          photoId: photo.id,
          mode,
          overall: strength,
          beauty: analysis,
          report,
          current,
          applied: appliedPlan,
          anchors,
          detection: faces,
        });

        const notices: string[] = [];
        if (analysis.skinModel && !analysis.skinModel.available) {
          notices.push(analysis.skinModel.reason);
        }
        for (const w of analysis.warnings) {
          if (!notices.includes(w)) notices.push(w);
        }

        // G14：瘦脸 / 瘦身计划（失败不阻断美肤，但必须如实提示未执行原因）。
        const reshapeWrites: NonNullable<typeof plan.reshape> = [];
        for (const face of faces.faces) {
          try {
            const normFace = toNormalizedFace(face, faces.imageWidth, faces.imageHeight);
            const facePlan = await planFaceShape(
              normFace,
              faces.imageWidth,
              faces.imageHeight,
              mode,
              strength,
            );
            if (!facePlan.skipped && (facePlan.face.slim !== 0 || facePlan.face.jaw !== 0)) {
              reshapeWrites.push({
                faceId: facePlan.faceId,
                faceUuid: facePlan.faceUuid || face.uuid,
                face: facePlan.face,
              });
            } else if (facePlan.skipped && strength > 0) {
              const reason = facePlan.notes[0] ?? "轮廓条件未满足";
              notices.push(`瘦脸未执行：${reason}`);
            }
          } catch (err) {
            notices.push(`瘦脸计划失败：${plainMessage(err)}`);
          }
        }
        let bodyWrites: NonNullable<typeof plan.body> = [];
        const subjectMask = current.subjectMask;
        // 画面构成：交给后端判断「自动瘦身」是否可信（近景/多人不自动瘦）。
        const faceCount = faces.faces.length;
        const maxFaceHeightRatio = faces.faces.reduce(
          (max, face) => Math.max(max, face.height / Math.max(1, faces.imageHeight)),
          0,
        );
        if (strength > 0) {
          try {
            // 没有手绘人物选区时，后端会回退到自动人物近似解析；
            // 是否真的能瘦由后端按画面判断，不再在前端一律拦下。
            const bodyPlan = await planBodyShape(
              photo.path,
              subjectMask,
              "subject-1",
              mode,
              strength,
              { faceCount, maxFaceHeightRatio },
            );
            if (!bodyPlan.skipped) {
              bodyWrites = [{ subjectId: bodyPlan.subjectId, shape: bodyPlan.shape }];
            } else if (bodyPlan.notes.length > 0) {
              notices.push(`瘦身未执行：${bodyPlan.notes.join("；")}`);
              if (bodyPlan.notes.some((note) => /蒙版|选区|人像/.test(note))) {
                setMissingSubjectMask(true);
              }
            }
          } catch (err) {
            notices.push(`瘦身计划失败：${plainMessage(err)}`);
          }
        }
        setSkipNotices(notices);

        // 用户可能已经到「手动调整」里改过瘦脸/瘦身：与美肤字段同一套规则，
        // 手改过的保留（kept），首次精修时非 0 的计入 conflicts 需要确认。
        const guarded = guardOneClickShapes(
          current,
          { reshape: reshapeWrites, body: bodyWrites },
          appliedPlan,
        );
        const fullPlan = {
          ...plan,
          reshape: guarded.reshape,
          body: guarded.body,
          kept: plan.kept + guarded.kept,
          conflicts: plan.conflicts + guarded.conflicts,
          needsConfirm: appliedPlan === null && plan.conflicts + guarded.conflicts > 0,
          fields: plan.fields + (guarded.reshape?.length ?? 0) + (guarded.body?.length ?? 0),
        };
        if (fullPlan.fields === 0) {
          setOneClickStatus("ready");
          setAppliedNote(
            fullPlan.kept > 0
              ? "已经是最新效果，你的手动修改都还在。"
              : "这张照片状态不错，没有需要修的地方。",
          );
          return;
        }
        if (fullPlan.needsConfirm) {
          setPendingPlan(fullPlan);
          setOneClickStatus("ready");
          return;
        }
        commit(fullPlan, mode, strength);
      } catch (error) {
        setOneClickStatus("error");
        setOneClickError(plainMessage(error));
      }
    },
    [photo, setOneClickError, setOneClickStatus, setSkinModel, commit],
  );

  const handleModeChange = useCallback(
    (nextMode: OneClickMode) => {
      setOneClickMode(nextMode);
      // 已经应用过一次后，换档位立即按新力度重算（面板底部提示的承诺）。
      if (applied && !busy) {
        void run(false, { mode: nextMode });
      }
    },
    [applied, busy, setOneClickMode, run],
  );

  const handleStrengthChange = useCallback(
    (value: number) => {
      setOneClickStrength(value);
      if (strengthTimerRef.current !== null) {
        window.clearTimeout(strengthTimerRef.current);
      }
      if (applied && !busy) {
        strengthTimerRef.current = window.setTimeout(() => {
          strengthTimerRef.current = null;
          void run(false, { strength: value });
        }, 200);
      }
    },
    [applied, busy, setOneClickStrength, run],
  );

  const handleUndo = useCallback(() => {
    undo();
    // 撤销后参数已经不等于记录值，清掉记录以便下一次精修先确认而不是静默覆盖。
    setOneClickApplied(null);
    setAppliedNote("已撤销上一步。");
  }, [undo, setOneClickApplied]);

  // 汇总所有「未执行 / 降级 / 警告」条目，保证界面不会静默失效。
  const allNotices = useMemo(() => {
    const list: string[] = [...skipNotices];
    for (const warning of renderWarnings) {
      const text = plainMessage(warning);
      if (text && !list.includes(text)) list.push(text);
    }
    if (skinModel && !skinModel.available && skinModel.reason) {
      const text = plainMessage(skinModel.reason);
      if (text && !list.includes(text)) list.push(text);
    }
    if (applied && faceRetouchReports.length > 0) {
      const totalFused = faceRetouchReports.reduce((sum, r) => sum + r.fusedPixels, 0);
      if (totalFused === 0 && faceCount > 0) {
        list.push("皮肤磨皮未写入有效像素（可能皮肤蒙版过小或未开启）");
      }
    }
    return list;
  }, [skipNotices, renderWarnings, skinModel, applied, faceRetouchReports, faceCount]);

  const errorText =
    oneClick.error ??
    beautyError ??
    faceError ??
    (slimReport?.status === "error" ? slimReport.error : null);
  const progress = beautyProgress ?? faceProgress;

  if (!photo) {
    return (
      <aside className="panel slim-panel">
        <div className="slim-head">
          <h2>一键精修</h2>
          <p className="slim-sub">照片只在这台电脑上处理，不会上传</p>
        </div>
        <div className="panel-empty">先拖一张照片进来，或者点上面的「导入」。</div>
      </aside>
    );
  }

  const noFace = detection !== undefined && faceCount === 0;

  return (
    <aside className="panel slim-panel">
      <div className="slim-head">
        <h2>一键精修</h2>
        <p className="slim-sub">照片只在这台电脑上处理，不会上传</p>
      </div>

      {/* 对比 / 还原：始终在面板顶部，不随滚动或条件消失。 */}
      <section className="slim-section slim-compare">
        <div className="section-title">对比原图</div>
        <OriginalViewControls />
      </section>

      <section className="slim-section">
        <div className="section-title">力度</div>
        <div className="segmented slim-modes">
          {ONE_CLICK_MODES.map((item) => (
            <button
              key={item.id}
              type="button"
              className={oneClick.mode === item.id ? "active" : ""}
              title={item.hint}
              disabled={busy}
              onClick={() => handleModeChange(item.id)}
            >
              {item.label}
            </button>
          ))}
        </div>
        <p className="hint-text">{hint}</p>
      </section>

      <section className="slim-section">
        <div className="section-title">
          整体强度
          <span className="section-meta">{Math.round(oneClick.strength)}</span>
        </div>
        <Slider
          label="整体强度"
          value={oneClick.strength}
          min={0}
          max={100}
          bipolar={false}
          defaultValue={100}
          disabled={busy}
          onChange={handleStrengthChange}
        />
        <p className="hint-text">往左是更轻，往右是更重。0 等于不开精修。</p>
      </section>

      {busy ? (
        <section className="slim-section slim-progress">
          <div className="slim-progress-text">
            {faceStatus === "loading" || !detection
              ? "正在找照片里的人脸…"
              : "正在看这张照片需要修哪里… 一般几秒钟"}
          </div>
          {progress ? (
            <div className="slim-bar">
              <div
                className="slim-bar-fill"
                style={{ width: `${Math.round(Math.max(0, Math.min(1, progress.progress)) * 100)}%` }}
              />
            </div>
          ) : (
            <div className="slim-bar is-indeterminate">
              <div className="slim-bar-fill" />
            </div>
          )}
        </section>
      ) : null}

      {noFace ? (
        <div className="slim-notice">
          这张照片里没找到人脸，一键精修只会调整光影和色调。换一张正面、清楚的照片可以修皮肤。
        </div>
      ) : null}

      {errorText && !busy ? (
        <div className="slim-error">
          <AlertTriangle size={13} />
          <span>
            刚才没成功：{plainMessage(errorText)}。点「一键精修」或「重新精修」再来一次。
          </span>
        </div>
      ) : null}

      {pendingPlan ? (
        <section className="slim-section slim-confirm">
          <p>
            重新精修会覆盖你已有的调整（{pendingPlan.conflicts} 处），继续吗？想保住的话先去「手动调整」里看一眼。
          </p>
          <div className="slim-actions">
            <button
              type="button"
              className="btn btn-accent"
              onClick={() => commit(pendingPlan, oneClick.mode, oneClick.strength)}
            >
              继续覆盖
            </button>
            <button type="button" className="btn" onClick={() => setPendingPlan(null)}>
              取消
            </button>
          </div>
        </section>
      ) : null}

      {appliedNote ? <div className="slim-note">{appliedNote}</div> : null}

      {!busy ? (
        <OneClickNotices
          notices={allNotices}
          missingSubjectMask={missingSubjectMask}
          onPaintSubjectMask={() => {
            setSlimEntry("manual");
            setSubjectBrush("paint");
          }}
        />
      ) : null}

      <div className="slim-actions">
        <button
          type="button"
          className="btn btn-accent slim-primary"
          disabled={busy}
          onClick={() => void run(false)}
        >
          <Sparkles size={15} />
          {busy ? "正在修…" : applied ? "应用当前设置" : "一键精修"}
        </button>
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={() => void run(true)}
          title="重新读一遍照片，按新的设置再修一次"
        >
          <RefreshCw size={14} />
          重新精修
        </button>
      </div>

      <div className="slim-actions">
        <button
          type="button"
          className={`btn ${compareMode === "split" ? "btn-active" : ""}`}
          onClick={toggleCompare}
          title="左右分屏看原图与效果"
        >
          <Columns2 size={14} />
          对比
        </button>
        <button type="button" className="btn" disabled={!canUndo} onClick={handleUndo}>
          <Undo2 size={14} />
          撤销
        </button>
      </div>

      <div className="slim-foot">
        <p className="hint-text">
          应用到全部 {faceCount > 0 ? `${faceCount} 张` : ""}人脸与整张照片；想单独调某一项，切到「手动调整」。
        </p>
        {hasReport ? (
          <p className="hint-text">已经看过这张照片的光影与色调，换档位会立刻按新力度重算。</p>
        ) : null}
      </div>
    </aside>
  );
}
