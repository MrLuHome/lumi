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
    }),
  );
}

describe("左侧功能分组（核心引擎优先）", () => {
  it("普通界面只保留精修两个入口", () => {
    const html = render("oneclick", "edit");
    for (const label of ["精修", "一键精修", "手动调整"]) {
      expect(html).toContain(label);
    }
    // 批量处理只在「文件」菜单，不占左侧主入口。
    expect(html).not.toContain("批量处理");
    expect(html).not.toContain("基础能力");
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

  it("批量工作区时左侧栏没有高亮项（批量入口只在文件菜单）", () => {
    const html = render("oneclick", "batch");
    expect(html).not.toContain('aria-pressed="true"');
  });
});
