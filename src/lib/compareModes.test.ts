import { describe, expect, it } from "vitest";
import { compareActionLabel, nextCompareMode } from "./compareModes";

describe("compareModes", () => {
  it("cycles off → split → difference → off", () => {
    expect(nextCompareMode("off")).toBe("split");
    expect(nextCompareMode("split")).toBe("difference");
    expect(nextCompareMode("difference")).toBe("off");
  });

  it("labels the next action", () => {
    expect(compareActionLabel("off")).toBe("分屏对比");
    expect(compareActionLabel("split")).toBe("差异对比");
    expect(compareActionLabel("difference")).toBe("关闭对比");
  });
});
