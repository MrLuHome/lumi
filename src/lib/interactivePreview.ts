/**
 * 交互式预览的取舍逻辑（纯函数，便于单测）。
 *
 * 场景：拖动滑杆时参数会连续变化，每次都用 1800px 全质量渲染会让预览卡顿；
 * 但一旦松手，用户需要一张全质量的图来核对结果。因此：
 *
 * - 空闲（上一张图已渲染完）→ 全质量渲染；
 * - 已有渲染在途（连续拖动中）→ 先用低分辨率交互图顶一下，并安排一次
 *   「松手后的全质量补渲染」；
 * - 补渲染（`settleFull` 强制）→ 无论是否有在途请求都走全质量，避免
 *   「低质量图永远不升级」的死循环。
 *
 * 这里的决策只决定长边与是否补渲染，不涉及蒙版/参数语义。
 */
export type PreviewQuality = "interactive" | "full";

export interface PreviewDecision {
  quality: PreviewQuality;
  /** 交互图渲染完成后是否应安排一次全质量补渲染。 */
  scheduleSettleAfterRender: boolean;
}

export function decidePreviewQuality(args: {
  /** 当前是否已有渲染请求在途（连续拖动通常为 true）。 */
  inFlight: boolean;
  /** 本次是否为「补渲染」：低质量图完成后强制走全质量。 */
  settleFull: boolean;
}): PreviewDecision {
  if (args.inFlight && !args.settleFull) {
    return { quality: "interactive", scheduleSettleAfterRender: true };
  }
  return { quality: "full", scheduleSettleAfterRender: false };
}
