import { describe, expect, it } from "vitest";
import {
  canRedo,
  canUndo,
  createHistory,
  jumpHistory,
  pushHistory,
  redoHistory,
  undoHistory,
} from "./history";

describe("撤销 / 重做栈", () => {
  it("空栈撤销与重做都返回 null", () => {
    const stack = createHistory<number>();
    expect(canUndo(stack)).toBe(false);
    expect(canRedo(stack)).toBe(false);
    expect(undoHistory(stack, 1)).toBeNull();
    expect(redoHistory(stack, 1)).toBeNull();
  });

  it("撤销回到变更前状态，重做回到最新状态", () => {
    const stack = pushHistory(createHistory<number>(), 0, "曝光");
    const undone = undoHistory(stack, 10);
    expect(undone?.state).toBe(0);
    expect(undone?.label).toBe("曝光");
    expect(canUndo(undone?.history)).toBe(false);
    expect(canRedo(undone?.history)).toBe(true);

    const redone = redoHistory(undone?.history, 0);
    expect(redone?.state).toBe(10);
    expect(canRedo(redone?.history)).toBe(false);
  });

  it("新的变更会清空重做栈", () => {
    const stack = pushHistory(createHistory<number>(), 0, "曝光");
    const undone = undoHistory(stack, 10);
    const next = pushHistory(undone?.history, 0, "对比度");
    expect(next.future).toHaveLength(0);
    expect(next.past).toHaveLength(1);
    expect(next.past[0]?.label).toBe("对比度");
  });

  it("超出上限时丢弃最早记录", () => {
    const limit = 3;
    let stack = createHistory<number>(limit);
    for (let index = 0; index < 6; index += 1) {
      stack = pushHistory(stack, index, `步骤 ${index}`);
    }
    expect(stack.past).toHaveLength(limit);
    expect(stack.past[0]?.state).toBe(3);
    expect(stack.past[limit - 1]?.state).toBe(5);
  });

  it("多步撤销顺序正确", () => {
    let stack = createHistory<string>();
    stack = pushHistory(stack, "a", "第一步");
    stack = pushHistory(stack, "b", "第二步");

    const first = undoHistory(stack, "c");
    expect(first?.state).toBe("b");
    const second = undoHistory(first?.history, "b");
    expect(second?.state).toBe("a");
    expect(canUndo(second?.history)).toBe(false);
  });
});

describe("历史跳转", () => {
  it("跳转到初始状态后仍可逐步重做回最新状态", () => {
    let stack = createHistory<number>();
    // 0 -> 10 -> 20 -> 30（每一步记录的是「修改前」的状态）
    stack = pushHistory(stack, 0, "曝光");
    stack = pushHistory(stack, 10, "对比度");
    stack = pushHistory(stack, 20, "饱和");
    expect(stack.past.map((entry) => entry.state)).toEqual([0, 10, 20]);

    const jumped = jumpHistory(stack, 30, 0);
    expect(jumped?.state).toBe(0);
    expect(canUndo(jumped?.history)).toBe(false);
    expect(canRedo(jumped?.history)).toBe(true);
    expect(jumped?.history.future).toHaveLength(3);

    const first = redoHistory(jumped?.history, 0);
    expect(first?.state).toBe(10);
    const second = redoHistory(first?.history, 10);
    expect(second?.state).toBe(20);
    const third = redoHistory(second?.history, 20);
    expect(third?.state).toBe(30);
    expect(canRedo(third?.history)).toBe(false);
  });

  it("跳到中间步骤时保留之后的步骤可重做", () => {
    let stack = createHistory<number>();
    stack = pushHistory(stack, 0, "曝光");
    stack = pushHistory(stack, 10, "对比度");
    stack = pushHistory(stack, 20, "饱和");

    const jumped = jumpHistory(stack, 30, 1);
    expect(jumped?.state).toBe(10);
    expect(jumped?.history.past).toHaveLength(1);
    expect(jumped?.history.future.map((entry) => entry.state)).toEqual([20, 30]);

    const redone = redoHistory(jumped?.history, 10);
    expect(redone?.state).toBe(20);
    expect(redone?.history.past.map((entry) => entry.state)).toEqual([0, 10]);
  });

  it("越界 / 非法索引 / 空栈返回 null", () => {
    const stack = pushHistory(createHistory<number>(), 0, "曝光");
    expect(jumpHistory(stack, 10, -1)).toBeNull();
    expect(jumpHistory(stack, 10, 1)).toBeNull();
    expect(jumpHistory(stack, 10, 0.5)).toBeNull();
    expect(jumpHistory(undefined, 10, 0)).toBeNull();
  });
});
