import { describe, expect, it } from "vitest";
import {
  DETAIL_ZOOM_THRESHOLD,
  createEditorStore,
  selectEffectUrl,
  selectOriginalView,
} from "./editorStore";
import { DEFAULT_PARAMS } from "./params";
import { resolveOriginalView } from "./originalView";
import type { PhotoAsset } from "../types";

function makePhoto(id = "a"): PhotoAsset {
  return {
    id,
    path: `/photos/${id}.jpg`,
    fileName: `${id}.jpg`,
    format: "JPEG",
    bitDepth: 8,
    width: 4000,
    height: 3000,
    fileSize: 4_200_000,
    hasAlpha: false,
    thumbUrl: "data:image/jpeg;base64,thumb",
    previewUrl: "data:image/jpeg;base64,preview",
    previewWidth: 1800,
    previewHeight: 1350,
  };
}

type Store = ReturnType<typeof createEditorStore>;

function edited(store: Store) {
  store.getState().updateParam("exposure", 20);
}

describe("查看原图 / 还原原图", () => {
  it("未修图时按钮不可用，并给出原因（不是静默无响应）", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);

    const view = selectOriginalView(store.getState());
    expect(view.enabled).toBe(false);
    expect(view.reason).toContain("还没有修图结果");

    // 点按钮也不该翻转到原图（避免出现「以为切换了其实没变」）。
    store.getState().toggleOriginalView();
    expect(store.getState().originalPinned).toBe(false);
    expect(selectOriginalView(store.getState()).mode).toBe("result");
  });

  it("修图后按钮可用，点击在结果 / 原图之间来回切换", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);

    const enabled = selectOriginalView(store.getState());
    expect(enabled.enabled).toBe(true);
    expect(enabled.mode).toBe("result");
    expect(enabled.label).toBe("查看原图");

    store.getState().toggleOriginalView();
    expect(store.getState().originalPinned).toBe(true);
    const original = selectOriginalView(store.getState());
    expect(original.mode).toBe("original");
    expect(original.label).toBe("看修图结果");

    store.getState().toggleOriginalView();
    expect(selectOriginalView(store.getState()).mode).toBe("result");
  });

  it("按钮与空格状态同步：按住空格 = 看原图，松手回到按钮状态", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);

    // 按钮没锁定时按住空格：看原图。
    store.getState().setHoldOriginal(true);
    expect(selectOriginalView(store.getState()).showingOriginal).toBe(true);

    // 松手：回到结果。
    store.getState().setHoldOriginal(false);
    expect(selectOriginalView(store.getState()).showingOriginal).toBe(false);

    // 按钮锁定后松手仍然保持原图（空格的临时态不覆盖锁定态）。
    store.getState().toggleOriginalView();
    store.getState().setHoldOriginal(true);
    store.getState().setHoldOriginal(false);
    expect(selectOriginalView(store.getState()).showingOriginal).toBe(true);
  });

  it("1:1、任意缩放、适应性缩放之间切换都不会卡在中间态", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);

    // 适应窗口（< 100%）：结果生效。
    store.getState().fitToWindow();
    expect(selectEffectUrl(store.getState())).not.toBeNull();

    // 1:1：仍是结果。
    store.getState().setZoom(1);
    expect(store.getState().zoom).toBeGreaterThanOrEqual(DETAIL_ZOOM_THRESHOLD);
    expect(selectEffectUrl(store.getState())).not.toBeNull();

    // 切到原图：任何缩放下都只显示底图。
    store.getState().toggleOriginalView();
    for (const zoom of [0.3, 1, 2, 4]) {
      store.getState().setZoom(zoom);
      expect(selectEffectUrl(store.getState())).toBeNull();
      expect(selectOriginalView(store.getState()).mode).toBe("original");
    }

    // 切回结果：任何缩放下都恢复效果图。
    store.getState().toggleOriginalView();
    for (const zoom of [4, 2, 1, 0.3]) {
      store.getState().setZoom(zoom);
      expect(selectEffectUrl(store.getState())).not.toBeNull();
      expect(selectOriginalView(store.getState()).mode).toBe("result");
    }
  });

  it("按住空格时缩放不会让效果图漏出来（避免半原图半效果）", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);

    store.getState().setHoldOriginal(true);
    for (const zoom of [0.5, 1, 2]) {
      store.getState().setZoom(zoom);
      expect(selectEffectUrl(store.getState())).toBeNull();
    }
  });

  it("还原到精修前：参数回到基线，且这一步可撤销", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);

    const before = store.getState().params.a!;
    // 模拟 OneClickPanel 的 commit：先存快照，再写参数。
    store.getState().captureRetouchBaseline("a", before);
    store.getState().updateParam("exposure", 25);
    store.getState().updateParam("contrast", 10);
    expect(store.getState().params.a!.exposure).toBe(25);

    store.getState().revertToBeforeRetouch();
    const reverted = store.getState().params.a!;
    expect(reverted.exposure).toBe(before.exposure);
    expect(reverted.contrast).toBe(before.contrast);
    // 还原后应回到「看结果」的视角，不能停在原图。
    expect(store.getState().originalPinned).toBe(false);

    // 可再撤销回来（不破坏已有撤销栈语义）。
    store.getState().undo();
    expect(store.getState().params.a!.exposure).toBe(25);
  });

  it("重复精修不会把「精修前」基线覆盖成上一版结果", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);

    const original = store.getState().params.a!;
    store.getState().captureRetouchBaseline("a", original);
    store.getState().updateParam("exposure", 15);

    // 第二次精修：基线已存在，不应被覆盖（组件里做了同样的判断）。
    const second = store.getState().params.a!;
    if (!store.getState().retouchBaseline.a) {
      store.getState().captureRetouchBaseline("a", second);
    }
    store.getState().updateParam("exposure", 30);

    store.getState().revertToBeforeRetouch();
    expect(store.getState().params.a!.exposure).toBe(original.exposure);
  });

  it("没有基线时还原是 no-op 并提示，不会清空修图结果", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);

    store.getState().revertToBeforeRetouch();
    // 参数没被动过。
    expect(store.getState().params.a!.exposure).toBe(20);
    expect(store.getState().notice?.text).toContain("没有可还原的修图结果");
  });

  it("切换照片后按钮状态跟随当前照片，不残留上一张的原图视角", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto("a"), makePhoto("b")]);
    edited(store); // 只修 a
    store.getState().toggleOriginalView();
    expect(store.getState().originalPinned).toBe(true);

    store.getState().setActive("b");
    // b 没修过：按钮不可用（由 selectOriginalView 判定）。
    const viewB = selectOriginalView(store.getState());
    expect(viewB.enabled).toBe(false);
  });

  it("参数归零后按钮立刻变不可用（不会留下可点的死按钮）", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);
    expect(selectOriginalView(store.getState()).enabled).toBe(true);

    store.getState().resetAll();
    const view = selectOriginalView(store.getState());
    expect(view.enabled).toBe(false);
    // 参数归零时效果图 URL 回退到原图预览，但仍标记为「结果」视角，避免标签闪烁。
    expect(selectEffectUrl(store.getState())).toBe("data:image/jpeg;base64,preview");
    expect(selectOriginalView(store.getState()).mode).toBe("result");
  });

  it("还原不会影响其它照片的参数", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto("a"), makePhoto("b")]);
    store.getState().captureRetouchBaseline("a", store.getState().params.a!);
    store.getState().updateParam("exposure", 20);

    store.getState().setActive("b");
    store.getState().updateParam("contrast", 30);

    store.getState().setActive("a");
    store.getState().revertToBeforeRetouch();

    expect(store.getState().params.a!.exposure).toBe(0);
    expect(store.getState().params.b!.contrast).toBe(30);
  });

  it("撤销回到无修改时自动退出「看原图」，不会卡在原图", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);
    store.getState().toggleOriginalView();
    expect(store.getState().originalPinned).toBe(true);

    // 撤销掉唯一一次修改：参数归零，锁定必须自动清除。
    store.getState().undo();
    expect(store.getState().params.a!.exposure).toBe(0);
    expect(store.getState().originalPinned).toBe(false);
    expect(selectOriginalView(store.getState()).enabled).toBe(false);
  });

  it("重做回到修改后，按钮重新可用且默认看结果", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);
    store.getState().undo();
    store.getState().redo();

    const view = selectOriginalView(store.getState());
    expect(view.enabled).toBe(true);
    expect(view.mode).toBe("result");
  });

  it("切换照片会退出「看原图」锁定，新照片不会以别人的原图视角打开", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto("a"), makePhoto("b")]);
    edited(store);
    store.getState().toggleOriginalView();
    expect(store.getState().originalPinned).toBe(true);

    store.getState().setActive("b");
    expect(store.getState().originalPinned).toBe(false);
    expect(store.getState().holdOriginal).toBe(false);
  });

  it("关闭项目会清空对比锁定与精修基线，不串到下一个项目", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto("a")]);
    store.getState().captureRetouchBaseline("a", store.getState().params.a!);
    edited(store);
    store.getState().toggleOriginalView();

    store.getState().closeProject();
    expect(store.getState().originalPinned).toBe(false);
    expect(store.getState().retouchBaseline).toEqual({});
    expect(store.getState().oneClick.applied).toBeNull();
  });

  it("selector 返回引用稳定的对象（防止 zustand 无限重渲染导致黑屏）", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    edited(store);

    const first = selectOriginalView(store.getState());
    const second = selectOriginalView(store.getState());
    // 同一状态必须返回同一个引用：zustand v5 的 useSyncExternalStore 会逐帧比对，
    // 每次新建对象会让它认为快照一直在变 → 无限重渲染 → 启动黑屏。
    expect(second).toBe(first);
    // 连续多次也一样（不能只缓存两帧）。
    expect(selectOriginalView(store.getState())).toBe(first);

    // 状态真的变了才换引用，且值正确。
    store.getState().toggleOriginalView();
    const toggled = selectOriginalView(store.getState());
    expect(toggled).not.toBe(first);
    expect(toggled.mode).toBe("original");

    store.getState().toggleOriginalView();
    const back = selectOriginalView(store.getState());
    expect(back.mode).toBe("result");
  });

  it("resolveOriginalView 对相同输入返回同一引用、对不同输入返回新对象", () => {
    const base = {
      hasPhoto: true,
      paramsNeutral: false,
      pinned: false,
      holdOriginal: false,
      retouchApplied: true,
      hasBaseline: true,
    };
    const a = resolveOriginalView(base);
    expect(resolveOriginalView({ ...base })).toBe(a);

    const b = resolveOriginalView({ ...base, pinned: true });
    expect(b).not.toBe(a);
    expect(b.mode).toBe("original");
  });

  it("默认参数对象未被就地修改（还原不能污染 DEFAULT_PARAMS）", () => {
    const store = createEditorStore();
    store.getState().addPhotos([makePhoto()]);
    store.getState().captureRetouchBaseline("a", DEFAULT_PARAMS);
    store.getState().updateParam("exposure", 40);
    store.getState().revertToBeforeRetouch();
    expect(DEFAULT_PARAMS.exposure).toBe(0);
  });
});
