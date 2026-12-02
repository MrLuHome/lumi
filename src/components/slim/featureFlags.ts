/**
 * 精简版的功能开关。
 *
 * 产品要求：主界面只保留「一键精修」「手动调整」两个入口；
 * 旧面板代码**不删**，只用这里控制可达性，便于回滚与老用户找回能力。
 */

/**
 * 「文件」菜单里保留的基础能力入口。
 *
 * 产品精简（核心引擎优先）：普通界面只保留导入 / 一键精修 / 手动调整（磨皮、
 * 瘦脸、瘦身、基础调整）/ 对比 / 导出；批量、RAW、模型状态属于基础能力，
 * 放在「文件」菜单里，不占主界面入口。
 */
export const LEGACY_MENU_ITEMS: { workspace: "batch" | "raw" | "models"; label: string }[] = [
  { workspace: "batch", label: "批量处理…" },
  { workspace: "raw", label: "RAW 显影…" },
  { workspace: "models", label: "模型状态…" },
];

/**
 * 开发者调试图层（人脸框 / 关键点 / ID 文字 / 网格 / 身体锚点）。
 * 正常预览与导出默认关闭；仅 DEV 或显式 `VITE_DEBUG_OVERLAYS=1` 时可开启。
 * 导出走 Rust 管线，本开关只影响 DOM/SVG 叠加层。
 */
export const DEBUG_OVERLAYS_ENABLED: boolean = (() => {
  try {
    if (import.meta.env.VITE_DEBUG_OVERLAYS === "1") return true;
    if (typeof localStorage !== "undefined" && localStorage.getItem("lumi.debugOverlays") === "1") {
      return true;
    }
  } catch {
    // 忽略隐私模式等存储错误
  }
  return Boolean(import.meta.env.DEV);
})();
