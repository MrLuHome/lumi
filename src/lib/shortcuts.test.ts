import { describe, expect, it } from "vitest";
import {
  isActivatableShape,
  isTypingShape,
  keyTargetShape,
  spaceHoldsOriginal,
} from "./shortcuts";

/**
 * 快捷键的纯判定：不依赖 DOM，因此能覆盖「焦点在什么控件上」的全部分支。
 * 这些分支一旦退化，用户会看到「按了没反应」或「打字时照片突然变回原图」。
 */
describe("空格 = 按住看原图", () => {
  it("画布空白处按空格：交给我们处理（并阻止页面滚动）", () => {
    expect(spaceHoldsOriginal({ tagName: "DIV" }, { mod: false })).toBe(true);
    expect(spaceHoldsOriginal({ tagName: "MAIN" }, { mod: false })).toBe(true);
    expect(spaceHoldsOriginal({}, { mod: false })).toBe(true);
    expect(spaceHoldsOriginal(null, { mod: false })).toBe(true);
    expect(spaceHoldsOriginal(undefined, { mod: false })).toBe(true);
  });

  it("输入框里按空格仍然是打空格，不抢", () => {
    expect(isTypingShape({ tagName: "INPUT" })).toBe(true);
    expect(isTypingShape({ tagName: "TEXTAREA" })).toBe(true);
    expect(isTypingShape({ tagName: "DIV", contentEditable: true })).toBe(true);

    expect(spaceHoldsOriginal({ tagName: "INPUT" }, { mod: false })).toBe(false);
    expect(spaceHoldsOriginal({ tagName: "TEXTAREA" }, { mod: false })).toBe(false);
    expect(spaceHoldsOriginal({ tagName: "DIV", contentEditable: true }, { mod: false })).toBe(
      false,
    );
  });

  it("焦点在按钮上时空格是「按下按钮」，不抢", () => {
    expect(isActivatableShape({ tagName: "BUTTON" })).toBe(true);
    expect(isActivatableShape({ tagName: "DIV", role: "button" })).toBe(true);
    expect(isActivatableShape({ tagName: "A" })).toBe(true);
    expect(isActivatableShape({ tagName: "SELECT" })).toBe(true);

    expect(spaceHoldsOriginal({ tagName: "BUTTON" }, { mod: false })).toBe(false);
    // 图库条目是 role=button 的 div，空格不能变成看原图。
    expect(spaceHoldsOriginal({ tagName: "DIV", role: "button" }, { mod: false })).toBe(false);
  });

  it("⌘/⌃ + 空格是系统快捷键（如 Spotlight），不抢", () => {
    expect(spaceHoldsOriginal({ tagName: "DIV" }, { mod: true })).toBe(false);
  });

  it("标签名大小写不影响判定", () => {
    expect(isTypingShape({ tagName: "input" })).toBe(true);
    expect(isActivatableShape({ tagName: "button" })).toBe(true);
  });

  it("能从真实事件目标读出判定信息（含 role=button 的 div）", () => {
    const railItem = {
      tagName: "div",
      isContentEditable: false,
      getAttribute: (name: string) => (name === "role" ? "button" : null),
    };
    const shape = keyTargetShape(railItem as unknown as EventTarget);
    expect(shape.tagName).toBe("DIV");
    expect(shape.role).toBe("button");
    expect(spaceHoldsOriginal(shape, { mod: false })).toBe(false);

    const slider = { tagName: "input", isContentEditable: false };
    expect(spaceHoldsOriginal(keyTargetShape(slider as unknown as EventTarget), { mod: false })).toBe(
      false,
    );

    // 非 DOM 目标（window/document 之外的奇怪对象）不应崩，按画布空白处理。
    expect(spaceHoldsOriginal(keyTargetShape(null), { mod: false })).toBe(true);
    expect(spaceHoldsOriginal(keyTargetShape({} as EventTarget), { mod: false })).toBe(true);
  });
});
