import { describe, expect, it } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import App from "../../App";
import { OneClickNotices, OneClickPanel, toNormalizedFace } from "./OneClickPanel";
import { ManualNotice, ManualPanel } from "./ManualPanel";
import { SubjectMaskPanel } from "../SubjectMaskPanel";
import { SkyPanel } from "./SkyPanel";
import { BeautyPolishPanel } from "./BeautyPolishPanel";
import { SmartColorPanel } from "./SmartColorPanel";
import { LocalAdjustPanel } from "./LocalAdjustPanel";
import { RepairPanel } from "./RepairPanel";
import { AdvancedSettings } from "./AdvancedSettings";
import { HistoryPanel } from "./HistoryPanel";
import { useEditorStore } from "../../state/editorStore";
import { plainMessage } from "./analysis";
import { DEFAULT_PARAMS } from "../../state/params";
import { ITEM_META, SIX_ITEM_ORDER } from "../../state/slim";
import type { PhotoAsset } from "../../types";

/**
 * 界面冒烟测试：两个入口必须能在「无照片 / 有照片」两种状态下渲染。
 * 用 `renderToStaticMarkup` 直接渲染组件树，任何元素/属性错误都会在这里炸出来。
 */

function photo(id = "slim"): PhotoAsset {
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

const BANNED = [
  "Provider",
  "LEVEL",
  "置信度",
  "语义分割",
  "关键点",
  "Tensor",
  "蒙版",
  "SHA256",
  "ONNX",
  "推理",
  "算法",
];

describe("双入口界面冒烟", () => {
  it("没有照片时两个入口给出可操作的引导，而不是空白", () => {
    const html = renderToStaticMarkup(createElement(App));
    expect(html).toContain("一键精修");
    expect(html).toContain("手动调整");
    expect(html).toContain("导入");
    // 产品精简：普通界面不再出现非核心入口。
    for (const hidden of ["AI 修复", "光影与天空", "局部调色", "智能调色", "滤镜预设", "主体选区", "历史记录"]) {
      expect(html).not.toContain(hidden);
    }
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("有照片时一键精修面板可渲染三档与整体强度", () => {
    useEditorStore.setState({ photos: [photo()], activeId: "slim", params: { slim: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(createElement(OneClickPanel, { photo: photo() }));
    expect(html).toContain("自然");
    expect(html).toContain("精致");
    expect(html).toContain("高级");
    expect(html).toContain("整体强度");
    expect(html).toContain("一键精修");
    expect(html).toContain("对比");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("有照片时主体选区面板可渲染，且不暴露技术术语", () => {
    useEditorStore.setState({ photos: [photo()], activeId: "slim", params: { slim: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(createElement(SubjectMaskPanel, { photo: photo() }));
    expect(html).toContain("主体选区（本地手动）");
    expect(html).toContain("添加前景");
    expect(html).toContain("画笔半径");
    expect(html).toContain("局部调色");
    expect(html).toContain("边缘处理（高级）");
    expect(html).toContain("<details");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("AI 修复面板显示笔刷范围提示，涂抹时能看到落点与大小", () => {
    useEditorStore.setState({ photos: [photo()], activeId: "slim", params: { slim: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(createElement(RepairPanel, { photo: photo() }));
    expect(html).toContain("画面中的白色圆圈就是笔刷作用范围");
    expect(html).toContain("画笔大小");
    expect(html).toContain("repair-canvas");
    for (const word of BANNED) expect(html).not.toContain(word);
  });


  it("人像美化面板渲染中性灰/牙齿/补光三组操作，且不暴露技术术语", () => {
    useEditorStore.setState({ photos: [photo()], activeId: "slim", params: { slim: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(createElement(BeautyPolishPanel, { photo: photo() }));
    expect(html).toContain("人像美化");
    expect(html).toContain("中性灰磨皮");
    expect(html).toContain("牙齿美白");
    expect(html).toContain("补光");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("智能调色面板渲染影调/追色/分色入口，且不暴露技术术语", () => {
    useEditorStore.setState({ photos: [photo()], activeId: "slim", params: { slim: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(createElement(SmartColorPanel, { photo: photo() }));
    expect(html).toContain("智能调色");
    expect(html).toContain("AI 追色 2.0");
    expect(html).toContain("HSL 分色");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("局部调色面板渲染画笔/线性/径向与主体/背景入口，且不暴露技术术语", () => {
    useEditorStore.setState({ photos: [photo()], activeId: "slim", params: { slim: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(createElement(LocalAdjustPanel, { photo: photo() }));
    expect(html).toContain("局部调色");
    expect(html).toContain("画笔");
    expect(html).toContain("线性");
    expect(html).toContain("径向");
    expect(html).toContain("主体");
    expect(html).toContain("背景");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("天空面板把专业参数收进可展开的高级设置", () => {
    useEditorStore.setState({ photos: [photo()], activeId: "slim", params: { slim: DEFAULT_PARAMS } });
    const html = renderToStaticMarkup(createElement(SkyPanel, { photo: photo() }));
    expect(html).toContain("天空预设");
    expect(html).toContain("替换强度");
    expect(html).toContain("高级设置");
    expect(html).toContain("地平线偏移");
    expect(html).toContain("<details");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("有照片时手动面板渲染六项，每项都有开关与滑块", () => {
    const html = renderToStaticMarkup(createElement(ManualPanel, { photo: photo() }));
    for (const id of SIX_ITEM_ORDER) {
      // 每项都有开关（role=switch）与滑块（range），且都用中文名做无障碍标签。
      expect(html).toContain(`role="switch" aria-checked="false" aria-label="${ITEM_META[id].label}"`);
      expect(html).toContain(`type="range"`);
    }
    // 没有检测结果时六项必须是禁用的，不能是可点的假按钮。
    expect(html).toContain("is-disabled");
    expect(html).toContain("磨皮美肤");
    expect(html).toContain("祛痘祛斑");
    expect(html).toContain("眼睛美化");
    expect(html).toContain("肤色提亮");
    expect(html).toContain("光影调整");
    expect(html).toContain("照片色调");
    expect(html).toContain("恢复默认");
    expect(html).toContain("高级设置");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("高级设置的旧调整清单会列出仍在生效的旧参数", () => {
    const legacy = {
      ...DEFAULT_PARAMS,
      reshape: [
        {
          faceId: 1,
          faceUuid: "uuid-1",
          enabled: true,
          face: { slim: 30, left: 0, right: 0, jaw: 0, cheekbone: 0, width: 0, length: 0, balance: 0 },
          eyes: { size: 0, left: 0, right: 0, width: 0, height: 0, distance: 0, corner: 0 },
          nose: { bridge: 0, alar: 0, tip: 0, height: 0, balance: 0 },
          mouth: { width: 0, upper: 0, lower: 0, corner: 0, symmetry: 0, size: 0 },
          chin: { length: 0, width: 0, point: 0, jawline: 0 },
          manual: { enabled: false, strokes: [] },
        },
      ],
    };
    useEditorStore.setState({ params: { slim: legacy } });
    const html = renderToStaticMarkup(
      createElement(AdvancedSettings, {
        photo: photo(),
        params: legacy,
        detection: null,
      }),
    );
    // 折叠态：只显示汇总，不泄漏工程词。
    expect(html).toContain("高级设置");
    expect(html).toContain("1 项旧调整在生效");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("分析失败时给出白话原因与「重试」，而不是静默的假滑块（D1）", () => {
    // 提示区是纯 props 组件：SSR 下 zustand 只会读到初始 state，所以这里直接喂 props。
    const html = renderToStaticMarkup(
      createElement(ManualNotice, {
        faceStatus: "ready",
        hasDetection: true,
        noFace: false,
        faceError: null,
        faceProgress: null,
        faceCount: 1,
        reportStatus: "error",
        reportError: "照片读不出来：文件不见了",
        reportReady: false,
        retrying: false,
        onRetry: () => undefined,
        onRetryFace: () => undefined,
      }),
    );
    expect(html).toContain("重试");
    expect(html).toContain("照片读不出来：文件不见了");
    expect(html).toContain("其余四项不受影响");
    // 失败态不能同时画「正在分析」。
    expect(html).not.toContain("正在看这张照片的光影和色调");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

  it("人脸检测失败也有「重试」入口，不是死路（D1 同类）", () => {
    const html = renderToStaticMarkup(
      createElement(ManualNotice, {
        faceStatus: "error",
        hasDetection: false,
        noFace: false,
        faceError: "找不到照片：/tmp/a.jpg",
        faceProgress: null,
        faceCount: 0,
        reportStatus: "idle",
        reportError: null,
        reportReady: false,
        retrying: false,
        onRetry: () => undefined,
        onRetryFace: () => undefined,
      }),
    );
    expect(html).toContain("重试");
    expect(html).toContain("找不到照片");
  });

  it("分析中的提示是真实进度，未分析时给一句白话说明（D1）", () => {
    const loading = renderToStaticMarkup(
      createElement(ManualNotice, {
        faceStatus: "ready",
        hasDetection: true,
        noFace: false,
        faceError: null,
        faceProgress: null,
        faceCount: 1,
        reportStatus: "loading",
        reportError: null,
        reportReady: false,
        retrying: false,
        onRetry: () => undefined,
        onRetryFace: () => undefined,
      }),
    );
    expect(loading).toContain("正在看这张照片的光影和色调");

    const idle = renderToStaticMarkup(
      createElement(ManualNotice, {
        faceStatus: "ready",
        hasDetection: true,
        noFace: false,
        faceError: null,
        faceProgress: null,
        faceCount: 1,
        reportStatus: "idle",
        reportError: null,
        reportReady: false,
        retrying: false,
        onRetry: () => undefined,
        onRetryFace: () => undefined,
      }),
    );
    expect(idle).toContain("会先看一遍这张照片");
  });

  it("后端错误里的工程词会被替换成白话，但真实原因仍然保留", () => {
    const raw = "人脸模型不可用：ONNX 推理失败，Provider level 3 置信度 0.2，用时 812 ms";
    const plain = plainMessage(raw);
    for (const word of BANNED) expect(plain).not.toContain(word);
    expect(plain).toContain("人脸");
    expect(plain.length).toBeGreaterThan(6);
  });

  it("一键精修遇到跳过或模型回退时，界面给出明确白话提示而不是静默失效", () => {
    const html = renderToStaticMarkup(
      createElement(OneClickNotices, {
        notices: [
          "人脸 #1：去瑕已跳过（检测到全脸密集小点）",
          "皮肤解析权重未通过准入检查；已回退到几何蒙版",
          "未绘制人物选区，本次未执行瘦身",
        ],
        missingSubjectMask: true,
        onPaintSubjectMask: () => undefined,
      }),
    );
    expect(html).toContain("去瑕已跳过");
    expect(html).toContain("已回退到几何选区");
    expect(html).toContain("去涂人物选区");
    for (const word of BANNED) expect(html).not.toContain(word);

    // 像素坐标检测到的人脸必须归一化到 0..1 再发给瘦脸计划。
    const norm = toNormalizedFace(
      {
        id: 1,
        uuid: "u",
        score: 0.9,
        x: 1000,
        y: 600,
        width: 500,
        height: 600,
        landmarks: [{ x: 1200, y: 900 }],
      },
      2000,
      3000,
    );
    expect(norm.x).toBeCloseTo(0.5);
    expect(norm.y).toBeCloseTo(0.2);
    expect(norm.landmarks[0]!.x).toBeCloseTo(0.6);
    expect(norm.landmarks[0]!.y).toBeCloseTo(0.3);
  });

  it("历史记录面板可渲染，且不暴露技术术语", () => {
    // 说明：SSR（renderToStaticMarkup）里 zustand 的 getServerSnapshot 返回创建时的
    // 初始快照，动态历史栈无法通过这条冒烟测试验证——跳转行为由
    // history.test.ts / editorStore.test.ts 的真实 store 用例覆盖。
    const html = renderToStaticMarkup(createElement(HistoryPanel, { photo: photo() }));
    expect(html).toContain("历史记录");
    expect(html).toContain("撤销");
    expect(html).toContain("重做");
    expect(html).toContain("还没有可回退的修改");
    for (const word of BANNED) expect(html).not.toContain(word);
  });

});
