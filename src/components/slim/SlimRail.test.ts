import { describe, expect, it } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { SlimRail } from "./SlimRail";
import type { SlimEntry } from "../../state/editorStore";
import type { Workspace } from "../../types";

function render(entry: SlimEntry, workspace: Workspace): string {
  return renderToStaticMarkup(
    createElement(SlimRail, {
      entry,
      workspace,
      onEntry: () => {},
      onLegacyWorkspace: () => {},
    }),
  );
}

describe("左侧功能分组（核心引擎优先）", () => {
  it("普通界面只保留精修两个入口与批量基础能力", () => {
    const html = render("oneclick", "edit");
    for (const label of ["精修", "一键精修", "手动调整", "基础能力", "批量处理"]) {
      expect(html).toContain(label);
    }
    // 精简：非核心入口不得出现在普通界面。
    for (const hidden of [
      "AI 修复",
      "人像美化",
      "光影与天空",
      "色彩与滤镜",
      "局部调色",
      "智能调色",
      "滤镜预设",
      "主体选区",
      "历史记录",
    ]) {
      expect(html).not.toContain(hidden);
    }
  });

  it("当前入口高亮且唯一", () => {
    const html = render("manual", "edit");
    expect(html).toContain("手动调整");
    expect(html).toContain('aria-pressed="true"');
    // 只有一个按钮处于按下状态。
    expect(html.match(/aria-pressed="true"/g)?.length).toBe(1);
  });

  it("批量工作区时批量入口高亮，修图入口不再高亮", () => {
    const html = render("oneclick", "batch");
    const pressed = [...html.matchAll(/aria-pressed="(true|false)"/g)].map((match) => match[1]);
    expect(pressed.filter((value) => value === "true").length).toBe(1);
  });
});
