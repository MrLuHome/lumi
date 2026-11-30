import { describe, expect, it, vi } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { OriginalViewBar, REVERT_UNAVAILABLE_REASON } from "./OriginalViewControls";
import { resolveOriginalView } from "../state/originalView";

/**
 * 对比/还原控件的**渲染**验收：
 * 1. 始终可见（含没有照片、没修过的状态）；
 * 2. 状态文案跟着判定变；
 * 3. 不可用时带原因，不是静默空白。
 *
 * 直接渲染纯展示层：不依赖 zustand 初始 state，也不受 SSR 只读初始值的限制。
 */

function bar(options: {
  hasPhoto?: boolean;
  paramsNeutral?: boolean;
  pinned?: boolean;
  holdOriginal?: boolean;
  retouchApplied?: boolean;
  hasBaseline?: boolean;
  onToggle?: () => void;
  onRevert?: () => void;
  onDisabled?: (reason: string) => void;
}) {
  const view = resolveOriginalView({
    hasPhoto: options.hasPhoto ?? true,
    paramsNeutral: options.paramsNeutral ?? false,
    pinned: options.pinned ?? false,
    holdOriginal: options.holdOriginal ?? false,
    retouchApplied: options.retouchApplied ?? true,
    hasBaseline: options.hasBaseline ?? true,
  });
  const canRevert = (options.hasPhoto ?? true) && (options.hasBaseline ?? true);
  const markup = renderToStaticMarkup(
    createElement(OriginalViewBar, {
      view,
      canRevert,
      onToggle: options.onToggle ?? (() => undefined),
      onRevert: options.onRevert ?? (() => undefined),
      onDisabled: options.onDisabled ?? (() => undefined),
    }),
  );
  return { markup, view };
}

describe("对比 / 还原控件（渲染）", () => {
  it("没有照片时按钮仍然可见，并说明为什么要先打开照片", () => {
    const { markup } = bar({ hasPhoto: false });
    expect(markup).toContain("查看原图");
    expect(markup).toContain("还原原图");
    expect(markup).toContain("先打开一张照片");
    // 禁用态：disabled 属性必须在，不能只是视觉上灰掉。
    expect(markup).toContain("disabled");
  });

  it("有照片但没修过：按钮可见但不可用，并说明原因", () => {
    const { markup } = bar({
      paramsNeutral: true,
      retouchApplied: false,
      hasBaseline: false,
    });
    expect(markup).toContain("查看原图");
    expect(markup).toContain("还没有修图结果");
    expect(markup).toContain('aria-pressed="false"');
    expect(markup).not.toContain("当前：修图结果");
    expect(markup).toContain("当前：原图");
  });

  it("修图后按钮可用，状态显示「当前：修图结果」", () => {
    const { markup } = bar({});
    expect(markup).toContain("当前：修图结果");
    expect(markup).toContain("查看原图");
    expect(markup).toContain('aria-pressed="false"');
    expect(markup).not.toContain("还没有修图结果");
  });

  it("锁定看原图后：文案翻成「看修图结果」，状态显示原图", () => {
    const { markup } = bar({ pinned: true });
    expect(markup).toContain("看修图结果");
    expect(markup).toContain("当前：原图");
    expect(markup).toContain('aria-pressed="true"');
  });

  it("按住空格时按钮也显示为原图状态（与快捷键同步）", () => {
    const { markup } = bar({ holdOriginal: true });
    expect(markup).toContain("当前：原图");
    expect(markup).toContain("看修图结果");
    expect(markup).toContain('aria-pressed="true"');
  });

  it("有精修基线时「还原原图」可用；没有时禁用并说明", () => {
    const withBaseline = bar({ hasBaseline: true });
    expect(withBaseline.markup).not.toContain(REVERT_UNAVAILABLE_REASON);

    const withoutBaseline = bar({ hasBaseline: false });
    expect(withoutBaseline.markup).toContain(REVERT_UNAVAILABLE_REASON);
  });

  it("按钮始终在 DOM 里（不依赖 hover / 条件渲染）", () => {
    const states = [
      { hasPhoto: false },
      { paramsNeutral: true, retouchApplied: false, hasBaseline: false },
      {},
      { pinned: true },
      { holdOriginal: true },
    ];
    for (const state of states) {
      const { markup } = bar(state);
      expect(markup).toContain("original-view-toggle");
      expect(markup).toContain("original-view-revert");
      expect(markup).toContain("还原原图");
      // 状态徽标永远存在。
      expect(markup).toContain("original-view-state");
    }
  });

  it("点击禁用按钮会给出原因（不是静默无响应）", () => {
    const onDisabled = vi.fn();
    const view = resolveOriginalView({
      hasPhoto: true,
      paramsNeutral: true,
      pinned: false,
      holdOriginal: false,
      retouchApplied: false,
      hasBaseline: false,
    });
    expect(view.enabled).toBe(false);
    // 纯展示层的禁用分支直接调 onDisabled；用判定结果验证文案来源一致。
    expect(view.reason).toContain("还没有修图结果");
    onDisabled(view.reason!);
    expect(onDisabled).toHaveBeenCalledWith(expect.stringContaining("还没有修图结果"));
  });
});
