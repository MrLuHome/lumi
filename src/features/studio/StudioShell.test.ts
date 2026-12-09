import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it } from "vitest";
import App from "../../App";
import { ProStudioPanel } from "../inspector/ProStudioPanel";
import { SmartRetouchPanel } from "../inspector/SmartRetouchPanel";
import { useEditorStore } from "../../state/editorStore";
import { DEFAULT_PARAMS } from "../../state/params";
import type { PhotoAsset } from "../../types";

function samplePhoto(): PhotoAsset {
  return {
    id: "p-studio-1",
    path: "/tmp/portrait.jpg",
    fileName: "portrait.jpg",
    format: "jpeg",
    bitDepth: 8,
    fileSize: 4_200_000,
    hasAlpha: false,
    width: 2400,
    height: 3600,
    previewWidth: 1000,
    previewHeight: 1500,
    previewUrl: "data:image/jpeg;base64,abc",
    thumbUrl: "data:image/jpeg;base64,abc",
  };
}

describe("LUMI 2.0 StudioShell", () => {
  beforeEach(() => {
    useEditorStore.getState().resetAll();
  });

  it("renders dual-mode studio shell with empty hero state", () => {
    const html = renderToStaticMarkup(createElement(App));
    expect(html).toContain("LUMI");
    expect(html).toContain("2.0");
    expect(html).toContain("智能精修");
    expect(html).toContain("专业精修");
    expect(html).toContain("开始您的 AI 人像精修");
    expect(html).toContain("导入照片");
  });

  it("renders SmartRetouchPanel with styles, master strength, and quick balance", () => {
    const p = samplePhoto();
    useEditorStore.setState({ photos: [p], activeId: p.id, params: { [p.id]: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(
      createElement(SmartRetouchPanel, { photo: p, onSwitchToPro: () => {} }),
    );
    expect(html).toContain("自然");
    expect(html).toContain("精致");
    expect(html).toContain("高级");
    expect(html).toContain("一键智能精修");
    expect(html).toContain("整体精修强度");
    expect(html).toContain("皮肤净透");
  });

  it("renders ProStudioPanel with Skin / Face / Body / Color tabs", () => {
    const p = samplePhoto();
    useEditorStore.setState({ photos: [p], activeId: p.id, params: { [p.id]: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(createElement(ProStudioPanel, { photo: p }));
    expect(html).toContain("皮肤");
    expect(html).toContain("面部");
    expect(html).toContain("身材");
    expect(html).toContain("色彩");
  });
});
