/**
 * 前后对比模式：关闭 → 分屏 → 差异 → 关闭。
 *
 * 差异模式不是质量指标：它只把「原图与效果图的绝对差」放大后显示，
 * 用来快速定位「改了哪里、边缘有没有残影」，不能代替人工视觉验收。
 */
export type CompareMode = "off" | "split" | "difference";

export const COMPARE_ORDER: CompareMode[] = ["off", "split", "difference"];

/** 差异模式的放大倍数（Canvas 叠加绘制次数）。 */
export const DIFFERENCE_GAIN = 3;

export function nextCompareMode(mode: CompareMode): CompareMode {
  const index = COMPARE_ORDER.indexOf(mode);
  return COMPARE_ORDER[(index + 1) % COMPARE_ORDER.length] ?? "off";
}

/** 顶部/菜单按钮文案：描述「点一下会切到哪个模式」。 */
export function compareActionLabel(mode: CompareMode): string {
  switch (mode) {
    case "off":
      return "分屏对比";
    case "split":
      return "差异对比";
    default:
      return "关闭对比";
  }
}
