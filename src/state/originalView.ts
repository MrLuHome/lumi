/**
 * 「查看原图 / 修图结果」的**纯判定**逻辑。
 *
 * 抽出来的理由：这个开关同时被「按钮点击」和「按住空格」两条路径驱动，
 * 还要在 1:1、任意缩放、分屏对比下保持一致。判定写成纯函数，
 * 才能把这些组合逐一单测，而不是只能靠手工点。
 */

/** 当前画面实际显示什么。 */
export type OriginalViewMode = "original" | "result";

export interface OriginalViewInput {
  /** 当前是否打开了照片。 */
  hasPhoto: boolean;
  /** 当前参数是否等于「什么都没改」。 */
  paramsNeutral: boolean;
  /** 表格里的「锁定看原图」是否打开（按钮点出来的持久状态）。 */
  pinned: boolean;
  /** 是否正按住空格（临时状态）。 */
  holdOriginal: boolean;
  /** 是否已经做过一键精修（`oneClick.applied` 属于当前照片）。 */
  retouchApplied: boolean;
  /** 是否存有「精修前」的参数快照（决定能否一键还原）。 */
  hasBaseline: boolean;
}

export interface OriginalViewState {
  /** 按钮是否可用。 */
  enabled: boolean;
  /** 不可用时的白话原因；可用时为 null。 */
  reason: string | null;
  /** 当前显示的是原图还是修图结果。 */
  mode: OriginalViewMode;
  /** 按钮上应显示的文案（动作，而不是状态）。 */
  label: string;
  /** 是否处于「看原图」状态（含按住空格）。 */
  showingOriginal: boolean;
}

/** 可以一键还原到精修前。 */
export function canRevertToBeforeRetouch(input: OriginalViewInput): boolean {
  return input.hasPhoto && input.hasBaseline;
}

/** 没有任何修改时的原因文案：区分「还没修」和「修了但没改动」。 */
function unavailableReason(input: OriginalViewInput): string {
  if (!input.hasPhoto) return "先打开一张照片";
  if (input.retouchApplied) {
    return "这次精修没有改变任何参数（可能被跳过），没有可对比的结果";
  }
  return "还没有修图结果：先点「一键精修」或手动调整一项";
}

export function resolveOriginalView(input: OriginalViewInput): OriginalViewState {
  const key = [
    input.hasPhoto,
    input.paramsNeutral,
    input.pinned,
    input.holdOriginal,
    input.retouchApplied,
    input.hasBaseline,
  ].join("|");
  // ⚠️ 必须返回**引用稳定**的对象：这个函数会被当成 zustand selector 调用，
  // 每次返回新对象会让 useSyncExternalStore 认为快照一直在变，
  // 触发无限重渲染（表现为启动后整页黑屏 / getSnapshot should be cached 警告）。
  if (cachedView && cachedKey === key) return cachedView;
  const view = computeOriginalView(input);
  cachedKey = key;
  cachedView = view;
  return view;
}

/** 供测试重置缓存（生产代码不需要调用）。 */
export function resetOriginalViewCache(): void {
  cachedKey = "";
  cachedView = null;
}

let cachedKey = "";
let cachedView: OriginalViewState | null = null;

function computeOriginalView(input: OriginalViewInput): OriginalViewState {
  const showingOriginal = input.pinned || input.holdOriginal;
  const mode: OriginalViewMode = showingOriginal ? "original" : "result";

  // 参数归零时原图与结果本来是同一张图：切换没有意义，按钮必须禁用并说明原因，
  // 否则用户点了「查看原图」却看不到任何变化，会以为功能坏了。
  if (!input.hasPhoto || input.paramsNeutral) {
    return {
      enabled: false,
      reason: unavailableReason(input),
      mode: "result",
      label: "查看原图",
      showingOriginal: false,
    };
  }

  return {
    enabled: true,
    reason: null,
    mode,
    label: showingOriginal ? "看修图结果" : "查看原图",
    showingOriginal,
  };
}

/**
 * 精修写入参数后应该把锁定状态复位：
 * 否则用户点过「查看原图」、再点一次「一键精修」，画面会停在新结果之外，
 * 看起来像「精修没生效」。
 */
export const RELEASE_ORIGINAL_VIEW_ON_RETOUCH = true;
