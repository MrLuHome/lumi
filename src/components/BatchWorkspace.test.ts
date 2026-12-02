import { describe, expect, it, vi } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { PhotoAsset } from "../types";

/** 可注入的假 store（SSR 静态渲染只读状态，不触发 effect）。 */
const fake = vi.hoisted(() => {
  const photo = (id: string, width: number, height: number, fileSize: number): PhotoAsset => ({
    id,
    path: `/photos/${id}.jpg`,
    fileName: `${id}.jpg`,
    format: "JPEG",
    bitDepth: 8,
    width,
    height,
    fileSize,
    hasAlpha: false,
    thumbUrl: "data:image/jpeg;base64,thumb",
    previewUrl: "data:image/jpeg;base64,preview",
    previewWidth: 1800,
    previewHeight: 1350,
  });
  const noop = () => {};
  const make = (photos: PhotoAsset[]) => ({
    photos,
    params: {},
    activeId: null as string | null,
    batchSelection: photos.map((p) => p.id),
    batchSnapshot: null,
    batchOutputDir: "",
    batchNaming: "{name}-lumi",
    batchStartIndex: 1,
    batchConflict: "skip",
    batchSettings: { format: "jpeg", quality: 92 },
    presets: [],
    rawByPhoto: {},
    setActive: noop,
    applyExternalParams: noop,
    notify: noop,
    setBatchSelection: noop,
    toggleBatchSelection: noop,
    setBatchSnapshot: noop,
    setBatchOutputDir: noop,
    setBatchNaming: noop,
    setBatchStartIndex: noop,
    setBatchConflict: noop,
    setBatchSettings: noop,
  });
  return { make, photo };
});

const store = { current: fake.make([]) };

vi.mock("../state/editorStore", () => ({
  useEditorStore: (selector: (state: unknown) => unknown) => selector(store.current),
}));

// 必须在 mock 之后导入
import { BatchWorkspace } from "./BatchWorkspace";

function render(photos: PhotoAsset[]): string {
  store.current = fake.make(photos);
  return renderToStaticMarkup(createElement(BatchWorkspace));
}

/**
 * 批量工作区冒烟：开始导出前必须看得到本批张数/源大小/总像素；
 * 大图（≥约 33.5MP）还要显示内存提示。用假 store + 静态渲染验证展示逻辑，
 * 真实批量执行由 Rust 集成测试覆盖。
 */
describe("批量工作区预检摘要", () => {
  it("显示张数、源大小、总像素与大图内存提示", () => {
    const html = render([
      fake.photo("a", 7300, 5480, 20 * 1024 * 1024),
      fake.photo("b", 3000, 2000, 3 * 1024 * 1024),
    ]);
    expect(html).toContain("开始导出 2 张");
    expect(html).toContain("源 23.0 MB");
    expect(html).toContain("合计 46.0MP");
    expect(html).toContain("其中 1 张约 40.0MP+");
    expect(html).toContain("峰值内存");
  });

  it("只有小图时不出现内存提示", () => {
    const html = render([fake.photo("c", 4000, 3000, 4 * 1024 * 1024)]);
    expect(html).toContain("源 4.0 MB");
    expect(html).not.toContain("峰值内存");
  });

  it("没有选中照片时不显示摘要", () => {
    store.current = fake.make([]);
    const html = renderToStaticMarkup(createElement(BatchWorkspace));
    expect(html).not.toContain("batch-estimate");
  });
});
