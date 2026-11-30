import { describe, expect, it } from "vitest";
import { canRevertToBeforeRetouch, resolveOriginalView, type OriginalViewInput } from "./originalView";

/** 默认：有照片、已修、有基线、没按任何开关。 */
function input(overrides: Partial<OriginalViewInput> = {}): OriginalViewInput {
  return {
    hasPhoto: true,
    paramsNeutral: false,
    pinned: false,
    holdOriginal: false,
    retouchApplied: true,
    hasBaseline: true,
    ...overrides,
  };
}

describe("原图/修图结果 判定", () => {
  it("修图后默认显示结果，按钮文案是「查看原图」", () => {
    const view = resolveOriginalView(input());
    expect(view.enabled).toBe(true);
    expect(view.mode).toBe("result");
    expect(view.showingOriginal).toBe(false);
    expect(view.label).toBe("查看原图");
    expect(view.reason).toBeNull();
  });

  it("按钮锁定后显示原图，按钮文案翻转成「看修图结果」", () => {
    const view = resolveOriginalView(input({ pinned: true }));
    expect(view.mode).toBe("original");
    expect(view.showingOriginal).toBe(true);
    expect(view.label).toBe("看修图结果");
  });

  it("按住空格与按钮锁定是同一个「看原图」状态", () => {
    const byHold = resolveOriginalView(input({ holdOriginal: true }));
    const byPin = resolveOriginalView(input({ pinned: true }));
    expect(byHold.mode).toBe("original");
    expect(byHold.label).toBe(byPin.label);
    expect(byHold.showingOriginal).toBe(byPin.showingOriginal);
  });

  it("空格按住期间按钮文案仍然是「看修图结果」（两条入口状态一致）", () => {
    // 已锁定 + 再按住空格：仍然是原图，松手回到锁定状态，不出现中间态。
    const both = resolveOriginalView(input({ pinned: true, holdOriginal: true }));
    expect(both.mode).toBe("original");
    expect(both.showingOriginal).toBe(true);
  });

  it("没有照片时禁用并说明原因", () => {
    const view = resolveOriginalView(input({ hasPhoto: false }));
    expect(view.enabled).toBe(false);
    expect(view.reason).toContain("先打开一张照片");
    expect(view.showingOriginal).toBe(false);
  });

  it("尚未修改（参数全 0）时禁用，并明确说「还没有修图结果」", () => {
    const view = resolveOriginalView(
      input({ paramsNeutral: true, retouchApplied: false, hasBaseline: false }),
    );
    expect(view.enabled).toBe(false);
    expect(view.reason).toContain("还没有修图结果");
  });

  it("精修被跳过（有记录但参数没变）时给出更具体的原因", () => {
    const view = resolveOriginalView(
      input({ paramsNeutral: true, retouchApplied: true, hasBaseline: false }),
    );
    expect(view.enabled).toBe(false);
    expect(view.reason).toContain("没有改变任何参数");
  });

  it("参数归零时即使点过按钮也不显示原图（不存在「半开」状态）", () => {
    const view = resolveOriginalView(
      input({ paramsNeutral: true, pinned: true, retouchApplied: true }),
    );
    expect(view.mode).toBe("result");
    expect(view.enabled).toBe(false);
  });

  it("可还原判定：必须有照片且有基线", () => {
    expect(canRevertToBeforeRetouch(input())).toBe(true);
    expect(canRevertToBeforeRetouch(input({ hasBaseline: false }))).toBe(false);
    expect(canRevertToBeforeRetouch(input({ hasPhoto: false }))).toBe(false);
  });
});
