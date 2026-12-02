import { useEffect, useRef, useState } from "react";
import { renderPreview, cancelRender, subscribeRenderProgress } from "../lib/backend";
import { isDesktopRuntime } from "../lib/platform";
import { isNeutral, paramsKey } from "../state/params";
import { isRawPath } from "../state/project";
import { decidePreviewQuality } from "../lib/interactivePreview";
import { DEFAULT_RAW_PARAMS } from "../types";
import {
  DETAIL_ZOOM_THRESHOLD,
  selectActiveParams,
  useEditorStore,
} from "../state/editorStore";

/** 高清预览请求的最大边：屏幕放大到 100% 以上时使用。 */
const DETAIL_MAX_EDGE = 3200;

/** 拖动滑杆时的交互预览最大边：比全质量小，优先保证反馈速度。 */
const INTERACTIVE_MAX_EDGE = 1200;

/** 交互图渲染完成后，延迟多久补一次全质量渲染（避免松手瞬间还在抖）。 */
const INTERACTIVE_SETTLE_MS = 280;

/**
 * 参数变化 → 防抖调用 Rust 管线 → 写回渲染结果。
 *
 * - 参数归零且适应窗口时直接复用原图，不触发后端；
 * - 缩放超过 100% 时请求 3200px 高清预览；
 * - 每次请求带唯一 requestId，只接受最新结果，旧请求在后端取消；
 * - 浏览器预览模式下不发请求（界面仍可完整操作）。
 */
export function usePreviewRenderer(): void {
  const photo = useEditorStore((state) =>
    state.photos.find((item) => item.id === state.activeId),
  );
  const params = useEditorStore(selectActiveParams);
  const rawParams = useEditorStore(
    (state) => state.rawByPhoto[state.activeId ?? ""] ?? DEFAULT_RAW_PARAMS,
  );
  const zoom = useEditorStore((state) => state.zoom);
  const desktop = isDesktopRuntime();
  const requestSeq = useRef(0);
  const activeRequest = useRef(0);
  /** 在途渲染数：>0 说明用户还在连续调整，本次用低分辨率交互图。 */
  const inflightCount = useRef(0);
  /** 下一次渲染强制走全质量（交互图之后的补渲染）。 */
  const settleFull = useRef(false);
  const settleTimer = useRef<number | null>(null);
  const [settleTick, setSettleTick] = useState(0);

  useEffect(() => {
    if (!desktop) return;
    let dispose: (() => void) | undefined;
    subscribeRenderProgress((progress) => {
      if (progress.requestId === activeRequest.current) {
        useEditorStore.getState().setRenderProgress(progress);
      }
    }).then((unlisten) => {
      dispose = unlisten;
    });
    return () => dispose?.();
  }, [desktop]);

  useEffect(() => {
    if (!photo) return;
    const store = useEditorStore.getState();
    const key = paramsKey(params);

    if (!desktop) {
      store.setRenderStatus("idle");
      return;
    }

    const detail = zoom >= DETAIL_ZOOM_THRESHOLD;
    const decision = decidePreviewQuality({
      inFlight: inflightCount.current > 0,
      settleFull: settleFull.current,
    });
    settleFull.current = false;
    const interactive = !detail && decision.quality === "interactive";
    const maxEdge = detail
      ? DETAIL_MAX_EDGE
      : interactive
        ? INTERACTIVE_MAX_EDGE
        : undefined;
    const raw = isRawPath(photo.path);
    const rawKey = raw ? JSON.stringify(rawParams) : "";
    const cacheKey = `${key}|${maxEdge ?? "fit"}|${rawKey}`;

    if (!raw && isNeutral(params) && !detail) {
      store.markRendered(photo.id, photo.previewUrl, cacheKey, 0);
      return;
    }

    const cached = store.renderedPreviews[photo.id];
    if (cached?.key === cacheKey) return;

    requestSeq.current += 1;
    const requestId = requestSeq.current;
    activeRequest.current = requestId;
    let disposed = false;
    store.setRenderStatus("rendering");
    store.setRenderProgress({ requestId, stage: "排队", progress: 0 });

    const timer = window.setTimeout(async () => {
      inflightCount.current += 1;
      try {
        const result = await renderPreview(
          photo.path,
          params,
          requestId,
          maxEdge,
          raw ? rawParams : null,
        );
        if (disposed || requestId !== activeRequest.current) return;
        const current = useEditorStore.getState();
        if (current.activeId !== photo.id) return;
        const liveParams = current.params[photo.id];
        if (!liveParams || paramsKey(liveParams) !== key) return;
        if (raw && JSON.stringify(current.rawByPhoto[photo.id] ?? DEFAULT_RAW_PARAMS) !== rawKey) {
          return;
        }
        current.markRendered(photo.id, result.previewUrl, cacheKey, result.elapsedMs, {
          warnings: result.warnings,
          reshape: result.reshape,
          faces: result.faces,
          body: result.body,
          background: result.background,
          mask: result.mask,
        });
        if (decision.scheduleSettleAfterRender && !disposed) {
          // 松手后补一张全质量图：只安排一次，参数再变则由新的 effect 接管。
          settleTimer.current = window.setTimeout(() => {
            settleTimer.current = null;
            settleFull.current = true;
            setSettleTick((tick) => tick + 1);
          }, INTERACTIVE_SETTLE_MS);
        }
      } catch (error) {
        if (disposed || requestId !== activeRequest.current) return;
        const current = useEditorStore.getState();
        if (current.activeId !== photo.id) return;
        current.setRenderError(error instanceof Error ? error.message : String(error));
      } finally {
        inflightCount.current = Math.max(0, inflightCount.current - 1);
      }
    }, 70);

    return () => {
      disposed = true;
      window.clearTimeout(timer);
      if (settleTimer.current !== null) {
        window.clearTimeout(settleTimer.current);
        settleTimer.current = null;
      }
      // 后端只会保留最新任务，这里显式取消可避免排队中的旧任务浪费 CPU。
      void cancelRender(requestId);
    };
  }, [photo, params, zoom, desktop, rawParams, settleTick]);
}
