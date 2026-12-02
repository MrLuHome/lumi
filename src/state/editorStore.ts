import { create } from "zustand";
import { loadBatchPrefs, saveBatchPrefs } from "./batchPrefs";
import type {
  AnalysisReport,
  BackgroundImageInfo,
  BackgroundReport,
  BatchSnapshot,
  BeautyAnalysis,
  BeautyParams,
  BeautyProgress,
  BodyCapability,
  BodyReport,
  ColorOutputSettings,
  ColorStatus,
  ComputeBackend,
  ConflictPolicy,
  EditParams,
  ExportSettings,
  FaceDetectionResult,
  FaceMatchEntry,
  FaceModelStatus,
  FaceProgress,
  FaceReshapeReport,
  FaceRestoreResult,
  FaceRetouchReport,
  GpuStatus,
  MaskPreview,
  MaskReport,
  MaskStroke,
  PhotoAsset,
  ProjectDoc,
  ProjectFaceRecord,
  ProjectPhoto,
  RawDevelopParams,
  RenderProgress,
  RetouchMode,
  RetouchPreset,
  SegmentationCapability,
  SkinModelStatus,
  SubjectMaskPreview,
  Workspace,
} from "../types";
import {
  DEFAULT_COLOR_SETTINGS,
  DEFAULT_RAW_PARAMS,
} from "../types";
import {
  BEAUTY_LABELS,
  DEFAULT_EXPORT,
  DEFAULT_PARAMS,
  PARAM_GROUPS,
  PARAM_LABELS,
  type BeautyKey,
  type AdjustmentKey,
  type BodyAnchor,
  type BodyShapeKey,
  type CurveChannel,
  type CurvePoint,
  type HslKey,
  type ManualMask,
  type FaceShapeKey,
  type SubjectMaskStroke,
  type SubjectMaskStrokeKind,
  type WarpMode,
  type WarpStroke,
  clampParams,
  cloneParams,
  defaultBackground,
  defaultBeauty,
  defaultBodyAnchor,
  defaultFaceBeauty,
  defaultFaceReshape,
  findBodyAdjust,
  findFaceBeauty,
  findFaceReshape,
  isNeutral,
  paramsEqual,
  withBodyAdjust,
  withFaceBeauty,
  withFaceReshape,
} from "./params";
import {
  createHistory,
  jumpHistory as jumpToHistoryStep,
  pushHistory,
  redoHistory,
  undoHistory,
  type HistoryStack,
} from "./history";
import {
  ITEM_META,
  clearLegacyAdjustments,
  defaultOneClick,
  defaultSixItems,
  itemsFromParams,
  tonalDeltas,
  writeSixItem,
  type AppliedPlan,
  type OneClickMode,
  type OneClickState,
  type SixItemId,
  type SixItemState,
} from "./slim";
import { buildProjectSnapshot, type ProjectMeta, type ProjectSnapshot } from "./project";
import { resolveOriginalView } from "./originalView";
import { devLog } from "../lib/diagnostics";

export const COALESCE_WINDOW_MS = 600;
export const ZOOM_MIN = 0.02;
export const ZOOM_MAX = 4;

/**
 * 缩放超过该比例时请求 3200px 高清预览。
 *
 * 必须是 `1.0`：`1:1`（实际像素）看到的就该是原始分辨率细节。
 * 旧值 1.05 会让「按 1 缩放 / 点 1:1」停在 1800px 缓存预览上，
 * 高清请求永远不触发，用户看到的是模糊图。
 */
export const DETAIL_ZOOM_THRESHOLD = 0.999;

/** 打开某项开关时的默认强度：0 强度看起来像「点了没反应」，所以给一个中间值。 */
export const DEFAULT_ITEM_STRENGTH = 60;

export type RenderStatus = "idle" | "rendering" | "ready" | "error";
import { nextCompareMode } from "../lib/compareModes";
import type { CompareMode as CompareModeValue } from "../lib/compareModes";

/** 对比模式：关闭 / 分屏 / 差异（差异图只放大显示原图与效果图的绝对差）。 */
export type CompareMode = CompareModeValue;
export type FaceStatus = "idle" | "loading" | "ready" | "error";
export type BeautyStatus = "idle" | "analyzing" | "ready" | "error";
export type MaskStatus = "idle" | "loading" | "ready" | "error";
export type BrushMode = "off" | "paint" | "erase" | "repair";

/** 精简版的两个入口。右栏只渲染当前入口，画布/图库/撤销栈完全不受影响。 */
export type SlimEntry =
  | "oneclick"
  | "manual"
  | "repair"
  | "beauty"
  | "subject"
  | "sky"
  | "local"
  | "color"
  | "presets"
  | "history";

/** 单张照片的整图分析缓存（⑤⑥ 的方向与幅度来源）。 */
export interface SlimReport {
  /**
   * 真实的整图分析结果。
   *
   * **分析中 / 分析失败时必须是 `null`**：早期版本用「空占位报告」兜底，
   * 导致 `report` 从「分析中」起就恒为真值，失败后滑块会一路静默 no-op
   * （验收缺陷 D1）。现在只有 `analyze_retouch` 真的返回时才写值。
   */
  report: AnalysisReport | null;
  /** 分析当时的参数值，作为「锚点 + 建议增量」的基准。 */
  anchors: Partial<Record<AdjustmentKey, number>>;
  status: MaskStatus;
  error: string | null;
  elapsedMs: number;
}

/** 项目加载状态机：只有 ready 允许编辑与保存。 */
export type ProjectLoadPhase = "idle" | "loading" | "restoring" | "ready" | "failed" | "closing";

export interface ProjectLoadError {
  code: string;
  message: string;
}

export interface ProjectLoadSession {
  requestId: number;
  projectPath: string;
  projectId: string;
  phase: ProjectLoadPhase;
  error: ProjectLoadError | null;
  missing: string[];
  warnings: string[];
}

export const IDLE_LOAD_SESSION: ProjectLoadSession = {
  requestId: 0,
  projectPath: "",
  projectId: "",
  phase: "idle",
  error: null,
  missing: [],
  warnings: [],
};


export interface Notice {
  id: number;
  kind: "info" | "success" | "error";
  text: string;
}

export interface RenderedPreview {
  url: string;
  key: string;
  elapsedMs: number;
}

type Point = { x: number; y: number };
type Size = { width: number; height: number };
type ParamUpdater = (current: EditParams) => EditParams;

export interface EditorState {
  photos: PhotoAsset[];
  activeId: string | null;
  params: Record<string, EditParams>;
  history: Record<string, HistoryStack<EditParams>>;
  lastEdit: { photoId: string; key: string; at: number } | null;
  clipboard: EditParams | null;
  exportSettings: ExportSettings;
  projectPath: string | null;
  /** ROUND 9：加载状态与 UI 状态严格分离。 */
  loadSession: ProjectLoadSession;
  /** 加载时的原始参数快照，仅用于恢复期按 UUID 合并，禁止被默认值污染。 */
  loadSnapshot: Record<string, EditParams> | null;
  /** 项目载入时保存的原始人脸记录与源图哈希，用于重开匹配。 */
  projectFaceRecords: Record<string, ProjectFaceRecord[]>;
  projectSourceHashes: Record<string, string>;
  /** 打开时磁盘上的照片原始记录：保存时用于保留蒙版、元数据与未知字段。 */
  rawProjectPhotos: Record<string, ProjectPhoto>;
  /** 打开时磁盘上的完整文档：保存时用于保留文档级未知字段与计算设置。 */
  rawDoc: ProjectDoc | null;
  /** 项目身份与保存代数。 */
  projectMeta: ProjectMeta;

  renderedPreviews: Record<string, RenderedPreview>;
  compareMode: CompareMode;
  compareSplit: number;
  holdOriginal: boolean;

  zoom: number;
  fitZoom: number;
  autoFit: boolean;
  pan: Point;
  viewport: Size;

  renderStatus: RenderStatus;
  renderElapsedMs: number | null;
  renderError: string | null;
  renderProgress: RenderProgress | null;

  faces: Record<string, FaceDetectionResult>;
  faceStatus: FaceStatus;
  faceProgress: FaceProgress | null;
  faceError: string | null;
  activeFace: number;
  showFaceOverlay: boolean;
  modelStatus: FaceModelStatus | null;
  /** 项目重开时需要用户确认的低置信人脸匹配。 */
  pendingFaceMatches: Record<string, FaceMatchEntry[]>;
  /** 本次检测中消失、但项目里仍保留的人脸记录。 */
  missingFaceRecords: Record<string, ProjectFaceRecord[]>;

  /** 手动变形工具；off 时画布恢复普通平移/画笔行为。 */
  warpTool: WarpMode | "off";
  warpRadius: number;
  warpStrength: number;
  warpFeather: number;
  showMesh: boolean;
  /** 当前渲染的塑形质量报告与警告。 */
  reshapeReports: FaceReshapeReport[];
  faceRetouchReports: FaceRetouchReport[];
  renderWarnings: string[];

  beautyAnalysis: Record<string, BeautyAnalysis>;
  beautyStatus: BeautyStatus;
  beautyProgress: BeautyProgress | null;
  beautyError: string | null;
  skinModel: SkinModelStatus | null;

  maskVisible: boolean;
  maskPreview: MaskPreview | null;
  maskStatus: MaskStatus;
  maskError: string | null;
  brushMode: BrushMode;
  /** 画笔半径，按图像宽度归一化。 */
  brushRadius: number;

  /** 第五轮：手动人物蒙版画笔；off 时画布恢复普通行为。 */
  subjectBrush: SubjectMaskStrokeKind | "off";
  subjectBrushRadius: number;
  subjectBrushHardness: number;
  subjectBrushStrength: number;
  /** 蒙版显示模式：红色遮罩 / 黑白 Alpha。 */
  subjectMaskView: "overlay" | "alpha";
  /** 是否在画布显示手动蒙版预览。 */
  showSubjectMask: boolean;
  /** 笔触写入全局蒙版还是当前人物独立蒙版。 */
  subjectMaskTarget: "global" | "subject";
  subjectMaskPreview: SubjectMaskPreview | null;
  subjectMaskStatus: MaskStatus;
  subjectMaskError: string | null;
  segmentationCapability: SegmentationCapability | null;

  /** 第五轮：身材调整工具与参数。 */
  bodyTool: WarpMode | "off";
  bodyRadius: number;
  bodyStrength: number;
  bodyFeather: number;
  bodyAnchorRadius: number;
  bodySubjectId: string;
  bodyCapability: BodyCapability | null;
  showBodyAnchors: boolean;
  bodyReports: BodyReport[];
  backgroundReport: BackgroundReport | null;
  maskReport: MaskReport | null;

  importing: boolean;
  exporting: boolean;
  dragActive: boolean;
  notice: Notice | null;

  /** 第六轮：工作区切换。 */
  workspace: Workspace;
  setWorkspace: (workspace: Workspace) => void;

  /** 第九轮：双入口精简界面（只影响右栏渲染，不改任何持久化结构）。 */
  slimEntry: SlimEntry;
  setSlimEntry: (entry: SlimEntry) => void;
  /** 六项开关状态；`strength` 是「记住的强度」，关闭时不清零，方便再打开。 */
  slimItems: Record<SixItemId, SixItemState>;
  setSlimItems: (items: Record<SixItemId, SixItemState>) => void;
  setSlimItemEnabled: (id: SixItemId, enabled: boolean) => void;
  applySlimItem: (id: SixItemId, strength: number) => void;
  resetSlimItem: (id: SixItemId) => void;
  /** 一键精修的界面状态；`applied` 只活在内存里，不进项目文件。 */
  oneClick: OneClickState;
  setOneClickMode: (mode: OneClickMode) => void;
  setOneClickStrength: (strength: number) => void;
  setOneClickStatus: (status: OneClickState["status"]) => void;
  setOneClickError: (message: string | null) => void;
  setOneClickApplied: (applied: AppliedPlan | null) => void;
  /** 整图分析缓存（⑤⑥ 的方向与幅度）。 */
  slimReports: Record<string, SlimReport>;
  setSlimReport: (
    photoId: string,
    report: AnalysisReport,
    anchors: Partial<Record<AdjustmentKey, number>>,
    elapsedMs: number,
  ) => void;
  setSlimReportStatus: (photoId: string, status: MaskStatus, message?: string | null) => void;
  /**
   * 旧调整清理：把新界面看不到、但仍在改像素的旧参数一次性归零。
   * 手绘笔触 / 点选修复点默认**不动**（D5），只有传 true 才一起清。
   */
  clearLegacyAdjustments: (includeBrushwork?: boolean) => void;

  /** 第七轮：Raster/RAW 来源、RAW 显影参数、色彩输出与计算后端。 */
  rawByPhoto: Record<string, RawDevelopParams>;
  rawStatus: Record<string, MaskStatus>;
  rawError: string | null;
  rawDirty: boolean;
  setRawParams: (photoId: string, patch: Partial<RawDevelopParams>) => void;
  setRawStatus: (photoId: string, status: MaskStatus) => void;
  setRawError: (message: string | null) => void;
  resetRawParams: (photoId: string) => void;
  colorSettings: ColorOutputSettings;
  /** 本次会话是否显式改过色彩/导出设置；未改时必须原样保留磁盘上每张照片的记录。 */
  colorDirty: boolean;
  exportDirty: boolean;
  colorStatus: ColorStatus | null;
  setColorSettings: (settings: ColorOutputSettings) => void;
  setColorStatus: (status: ColorStatus | null) => void;
  computePreference: ComputeBackend;
  setComputePreference: (preference: ComputeBackend) => void;
  gpuStatus: GpuStatus | null;
  setGpuStatus: (status: GpuStatus | null) => void;

  /** 智能精修分析：按照片保存最近一次真实报告。 */
  smartReports: Record<string, AnalysisReport>;
  smartStatus: MaskStatus;
  smartError: string | null;
  smartElapsedMs: number | null;
  smartMode: RetouchMode;
  setSmartMode: (mode: RetouchMode) => void;
  setSmartReport: (photoId: string, report: AnalysisReport, elapsedMs: number) => void;
  setSmartStatus: (status: MaskStatus) => void;
  setSmartError: (message: string | null) => void;

  /** 预设库。缩略图来自当前照片的真实渲染，不用占位图。 */
  presets: RetouchPreset[];
  presetStatus: MaskStatus;
  presetError: string | null;
  presetStrength: number;
  presetPreviews: Record<string, string>;
  presetPreviewStatus: MaskStatus;
  selectedPresetId: string | null;
  setPresets: (presets: RetouchPreset[]) => void;
  setPresetStatus: (status: MaskStatus) => void;
  setPresetError: (message: string | null) => void;
  setPresetStrength: (value: number) => void;
  setPresetPreviews: (previews: Record<string, string>) => void;
  setPresetPreviewStatus: (status: MaskStatus) => void;
  setSelectedPreset: (presetId: string | null) => void;

  /** 批量处理：选择、输出设置与任务快照。 */
  batchSelection: string[];
  batchSnapshot: BatchSnapshot | null;
  batchOutputDir: string;
  batchNaming: string;
  batchStartIndex: number;
  batchConflict: ConflictPolicy;
  batchSettings: ExportSettings;
  toggleBatchSelection: (photoId: string) => void;
  setBatchSelection: (ids: string[]) => void;
  setBatchSnapshot: (snapshot: BatchSnapshot | null) => void;
  setBatchOutputDir: (dir: string) => void;
  setBatchNaming: (naming: string) => void;
  setBatchStartIndex: (index: number) => void;
  setBatchConflict: (policy: ConflictPolicy) => void;
  setBatchSettings: (settings: ExportSettings) => void;

  /** 把后端返回的完整参数写回指定照片，并保留可撤销历史。 */
  applyExternalParams: (photoId: string, next: EditParams, label: string) => void;

  addPhotos: (items: PhotoAsset[]) => void;
  removePhoto: (id: string) => void;
  setActive: (id: string) => void;
  /** 兼容入口：构建快照后立即完成一次加载（无异步人脸恢复）。 */
  loadProject: (items: PhotoAsset[], project: ProjectDoc) => void;
  setProjectPath: (path: string | null) => void;

  /** ROUND 9：加载状态机。 */
  beginProjectLoad: (projectPath: string) => number;
  commitProjectSnapshot: (requestId: number, snapshot: ProjectSnapshot) => boolean;
  beginFaceRestore: (requestId: number) => void;
  finishProjectLoad: (requestId: number) => void;
  failProjectLoad: (requestId: number, code: string, message: string) => void;
  /**
   * 加载中途失败/取消时的退出动作。
   *
   * 与 `failProjectLoad` 的区别：它不把 phase 钉在 `failed`（那会让 `editable()`
   * 永远为 false，用户既不能编辑也不能保存）。项目里原本就有照片时回到 `ready`，
   * 图库为空时回到 `idle`，两种情况下界面都还能继续用。
   */
  abortProjectLoad: (requestId: number, code: string, message: string) => void;
  closeProject: () => void;
  /** 保存成功后回写项目身份与保存代数，供下一次并发检查使用。 */
  setProjectSaved: (meta: Partial<ProjectMeta>) => void;
  /** 首次整包保存后，把写盘结果当作后续增量保存的基线。 */
  setPersistenceBaseline: (doc: ProjectDoc) => void;
  /** 是否存在尚未保存到磁盘的修改；关闭窗口时用于二次确认。 */
  unsaved: boolean;
  setUnsaved: (dirty: boolean) => void;
  /** 项目恢复期只更新检测结果，不触碰 params.faces。 */
  setDetectedFaces: (photoId: string, result: FaceDetectionResult, requestId?: number) => void;

  updateParam: (key: keyof typeof PARAM_LABELS, value: number) => void;
  updateParams: (updater: ParamUpdater, label: string, coalesceKey?: string) => void;
  updateHsl: (channel: HslKey, field: "hue" | "saturation" | "luminance", value: number) => void;
  setCurve: (channel: CurveChannel, points: CurvePoint[]) => void;
  resetCurve: (channel: CurveChannel) => void;
  setLut: (lut: EditParams["lut"]) => void;
  setExportSettings: (settings: ExportSettings) => void;
  resetGroup: (groupId: string) => void;
  resetAll: () => void;
  copyParams: () => void;
  pasteParams: () => void;
  undo: () => void;
  redo: () => void;
  /** 跳到历史中的某一步（0 = 第一次修改前的初始参数）。 */
  jumpHistory: (photoId: string, index: number) => void;

  setCompareMode: (mode: CompareMode) => void;
  toggleCompare: () => void;
  setCompareSplit: (value: number) => void;
  setHoldOriginal: (value: boolean) => void;
  /**
   * 「查看原图」的**锁定**状态（按钮点出来的，不是按住空格）。
   * 与 `holdOriginal` 是两条独立路径，最终由 `resolveOriginalView` 合并。
   */
  originalPinned: boolean;
  toggleOriginalView: () => void;
  setOriginalPinned: (value: boolean) => void;
  /**
   * 精修前的参数快照（按 photoId）。用于「一键还原」。
   * 只活在内存里，不进项目文件。
   */
  retouchBaseline: Record<string, EditParams>;
  /** 精修写入参数时记录快照，供「还原」使用。 */
  captureRetouchBaseline: (photoId: string, before: EditParams) => void;
  clearRetouchBaseline: (photoId: string) => void;
  /** 一键还原到精修前：撤销栈里留一条记录，可再撤销回来。 */
  revertToBeforeRetouch: () => void;

  setViewport: (size: Size) => void;
  setFitZoom: (value: number) => void;
  setZoom: (value: number, anchor?: Point) => void;
  zoomStep: (direction: 1 | -1) => void;
  setPan: (pan: Point) => void;
  fitToWindow: () => void;
  actualPixels: () => void;

  markRendered: (
    photoId: string,
    url: string,
    key: string,
    elapsedMs: number,
    extra?: {
      warnings?: string[];
      reshape?: FaceReshapeReport[];
      faces?: FaceRetouchReport[];
      body?: BodyReport[];
      background?: BackgroundReport | null;
      mask?: MaskReport | null;
    },
  ) => void;
  setRenderStatus: (status: RenderStatus) => void;
  setRenderError: (message: string) => void;
  setRenderProgress: (progress: RenderProgress | null) => void;

  setFaces: (photoId: string, result: FaceDetectionResult) => void;
  setFaceStatus: (status: FaceStatus) => void;
  setFaceProgress: (progress: FaceProgress | null) => void;
  setFaceError: (message: string) => void;
  setActiveFace: (index: number) => void;
  setShowFaceOverlay: (value: boolean) => void;
  setModelStatus: (status: FaceModelStatus) => void;
  /** 项目重开后应用后端恢复结果：按 UUID 合并到加载快照，禁止默认值覆盖。 */
  applyFaceRestore: (photoId: string, result: FaceRestoreResult, requestId?: number) => void;
  /** 人工确认后，用后端返回的新人脸列表重新绑定 UUID。 */
  applyConfirmedFaces: (photoId: string, faces: FaceDetectionResult["faces"]) => void;
  /** Provider 切换后清空本地稠密关键点与门控，强制按新 Provider 重新分析。 */
  clearFaceAnalyses: (photoId: string) => void;

  setWarpTool: (tool: WarpMode | "off") => void;
  setWarpRadius: (radius: number) => void;
  setWarpStrength: (value: number) => void;
  setWarpFeather: (value: number) => void;
  setShowMesh: (value: boolean) => void;
  updateFaceShape: (faceId: number, key: FaceShapeKey, value: number) => void;
  /** LEVEL 3 五官轮廓参数；只有该人脸门控解锁后才应调用。 */
  updateFaceFeature: (
    faceId: number,
    group: "eyes" | "nose" | "mouth" | "chin",
    patch: Partial<Record<string, number>>,
  ) => void;
  appendWarpStroke: (faceId: number, stroke: WarpStroke) => void;
  undoWarpStroke: (faceId: number) => void;
  clearWarpStrokes: (faceId: number) => void;
  resetFaceReshape: (faceId: number) => void;
  resetAllReshape: () => void;
  copyFaceReshapeToOthers: (faceId: number) => void;

  setBeautyStatus: (status: BeautyStatus) => void;
  setBeautyProgress: (progress: BeautyProgress | null) => void;
  setBeautyError: (message: string) => void;
  setBeautyAnalysis: (photoId: string, analysis: BeautyAnalysis) => void;
  setSkinModel: (status: SkinModelStatus) => void;
  updateFaceBeauty: (faceId: number, key: BeautyKey, value: number) => void;
  setFaceEnabled: (faceId: number, enabled: boolean) => void;
  resetFaceBeauty: (faceId: number) => void;
  applyBeautySuggestion: (faceId: number, beauty: BeautyParams, label?: string) => void;
  copyFaceParamsToOthers: (faceId: number) => void;
  updateManualMask: (
    updater: (mask: ManualMask) => ManualMask,
    label: string,
    coalesceKey?: string,
  ) => void;
  appendMaskStroke: (stroke: MaskStroke) => void;
  undoMaskStroke: () => void;
  clearMaskStrokes: () => void;
  addRepairPoint: (x: number, y: number, radius: number) => void;
  undoRepairPoint: () => void;
  clearRepairPoints: () => void;
  setMaskVisible: (visible: boolean) => void;
  setMaskPreview: (preview: MaskPreview | null) => void;
  setMaskStatus: (status: MaskStatus) => void;
  setMaskError: (message: string) => void;
  setBrushMode: (mode: BrushMode) => void;
  setBrushRadius: (radius: number) => void;

  setSubjectBrush: (kind: SubjectMaskStrokeKind | "off") => void;
  setSubjectBrushRadius: (radius: number) => void;
  setSubjectBrushHardness: (value: number) => void;
  setSubjectBrushStrength: (value: number) => void;
  setSubjectMaskView: (view: "overlay" | "alpha") => void;
  setShowSubjectMask: (value: boolean) => void;
  setSubjectMaskTarget: (target: "global" | "subject") => void;
  updateSubjectMask: (
    updater: (mask: EditParams["subjectMask"]) => EditParams["subjectMask"],
    label: string,
    coalesceKey?: string,
  ) => void;
  appendSubjectMaskStroke: (stroke: SubjectMaskStroke) => void;
  undoSubjectMaskStroke: () => void;
  clearSubjectMask: () => void;
  setSubjectMaskEnabled: (enabled: boolean) => void;
  setSubjectMaskPreview: (preview: SubjectMaskPreview | null) => void;
  setSubjectMaskStatus: (status: MaskStatus) => void;
  setSubjectMaskError: (message: string) => void;
  setSegmentationCapability: (capability: SegmentationCapability) => void;

  setBodyTool: (tool: WarpMode | "off") => void;
  setBodyRadius: (radius: number) => void;
  setBodyStrength: (value: number) => void;
  setBodyFeather: (value: number) => void;
  setBodyAnchorRadius: (radius: number) => void;
  setBodySubjectId: (subjectId: string) => void;
  setBodyCapability: (capability: BodyCapability) => void;
  setShowBodyAnchors: (value: boolean) => void;
  updateBodyShape: (key: BodyShapeKey, value: number) => void;
  updateBody: (
    updater: (entry: EditParams["body"][number]) => EditParams["body"][number],
    label: string,
    coalesceKey?: string,
  ) => void;
  addBodyAnchor: (anchor: BodyAnchor) => void;
  addBodyAnchorPresets: (presets: { part: BodyAnchor["part"]; x: number; y: number }[]) => void;
  updateBodyAnchor: (index: number, patch: Partial<BodyAnchor>) => void;
  removeBodyAnchor: (index: number) => void;
  lockBodyAnchor: (index: number, locked: boolean) => void;
  clearBodyAnchors: () => void;
  appendBodyStroke: (stroke: WarpStroke) => void;
  undoBodyStroke: () => void;
  clearBodyStrokes: () => void;
  resetBodyAdjust: () => void;
  resetBackground: () => void;
  setBackgroundImage: (info: BackgroundImageInfo | null) => void;
  updateBackground: (
    updater: (background: EditParams["background"]) => EditParams["background"],
    label: string,
    coalesceKey?: string,
  ) => void;

  setImporting: (value: boolean) => void;
  setExporting: (value: boolean) => void;
  setDragActive: (value: boolean) => void;
  notify: (kind: Notice["kind"], text: string) => void;
  dismissNotice: (id: number) => void;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function clampPan(pan: Point, photo: PhotoAsset | undefined, zoom: number, viewport: Size): Point {
  if (!photo) return { x: 0, y: 0 };
  const slackX = Math.max(0, (photo.width * zoom - viewport.width) / 2 + 32);
  const slackY = Math.max(0, (photo.height * zoom - viewport.height) / 2 + 32);
  return {
    x: clamp(pan.x, -slackX, slackX),
    y: clamp(pan.y, -slackY, slackY),
  };
}

let noticeSeed = 0;

export function createEditorStore() {
  return create<EditorState>((set, get) => {
    const activePhoto = (): PhotoAsset | undefined => {
      const { photos, activeId } = get();
      return photos.find((photo) => photo.id === activeId);
    };

    /** 只有 ready 才允许改参数；loading/restoring/failed/closing 一律 no-op。 */
    const editable = (): boolean => get().loadSession.phase === "ready";

    const commit = (label: string, next: EditParams) => {
      if (!editable()) return;
      const state = get();
      const photoId = state.activeId;
      if (!photoId) return;
      const current = state.params[photoId] ?? DEFAULT_PARAMS;
      if (paramsEqual(current, next)) return;
      set({
        params: { ...state.params, [photoId]: next },
        history: {
          ...state.history,
          [photoId]: pushHistory(state.history[photoId], current, label),
        },
        lastEdit: null,
      });
    };

    const apply = (updater: ParamUpdater, label: string, coalesceKey?: string) => {
      if (!editable()) return;
      const state = get();
      const photoId = state.activeId;
      if (!photoId) return;
      const current = state.params[photoId] ?? DEFAULT_PARAMS;
      const next = clampParams(updater(cloneParams(current)));
      if (paramsEqual(current, next)) return;

      const now = Date.now();
      const last = state.lastEdit;
      const shouldStartEntry =
        !coalesceKey ||
        !last ||
        last.photoId !== photoId ||
        last.key !== coalesceKey ||
        now - last.at > COALESCE_WINDOW_MS;

      set({
        params: { ...state.params, [photoId]: next },
        history: shouldStartEntry
          ? {
              ...state.history,
              [photoId]: pushHistory(state.history[photoId], current, label, now),
            }
          : state.history,
        lastEdit: coalesceKey ? { photoId, key: coalesceKey, at: now } : null,
      });
    };

    return {
      photos: [],
      activeId: null,
      params: {},
      history: {},
      lastEdit: null,
      clipboard: null,
      exportSettings: DEFAULT_EXPORT,
      projectPath: null,
      loadSession: { ...IDLE_LOAD_SESSION },
      loadSnapshot: null,
      projectFaceRecords: {},
      projectSourceHashes: {},
      rawProjectPhotos: {},
      rawDoc: null,
      projectMeta: { projectUuid: "", revision: 0, createdAt: "", updatedAt: "" },
      unsaved: false,

      renderedPreviews: {},
      compareMode: "off",
      compareSplit: 0.5,
      holdOriginal: false,
      originalPinned: false,
      retouchBaseline: {},

      zoom: 0.6,
      fitZoom: 0.6,
      autoFit: true,
      pan: { x: 0, y: 0 },
      viewport: { width: 1200, height: 800 },

      renderStatus: "idle",
      renderElapsedMs: null,
      renderError: null,
      renderProgress: null,

      faces: {},
      faceStatus: "idle",
      faceProgress: null,
      faceError: null,
      activeFace: 0,
      // 正常预览永不默认显示人脸调试框；仅开发者开关可打开。
      showFaceOverlay: false,
      modelStatus: null,
      pendingFaceMatches: {},
      missingFaceRecords: {},

      warpTool: "off",
      warpRadius: 0.06,
      warpStrength: 60,
      warpFeather: 50,
      showMesh: false,
      reshapeReports: [],
      faceRetouchReports: [],
      renderWarnings: [],

      beautyAnalysis: {},
      beautyStatus: "idle",
      beautyProgress: null,
      beautyError: null,
      skinModel: null,

      maskVisible: false,
      maskPreview: null,
      maskStatus: "idle",
      maskError: null,
      brushMode: "off",
      brushRadius: 0.03,

      subjectBrush: "off",
      subjectBrushRadius: 0.04,
      subjectBrushHardness: 60,
      subjectBrushStrength: 100,
      subjectMaskView: "overlay",
      showSubjectMask: false,
      subjectMaskTarget: "global",
      subjectMaskPreview: null,
      subjectMaskStatus: "idle",
      subjectMaskError: null,
      segmentationCapability: null,

      bodyTool: "off",
      bodyRadius: 0.08,
      bodyStrength: 60,
      bodyFeather: 50,
      bodyAnchorRadius: 0.12,
      bodySubjectId: "subject-1",
      bodyCapability: null,
      showBodyAnchors: false,
      bodyReports: [],
      backgroundReport: null,
      maskReport: null,

      importing: false,
      exporting: false,
      dragActive: false,
      notice: null,

      workspace: "edit",
      setWorkspace: (workspace) => set({ workspace }),

      slimEntry: "oneclick",
      setSlimEntry: (slimEntry) => set({ slimEntry, workspace: "edit" }),
      slimItems: defaultSixItems(),
      setSlimItems: (slimItems) => set({ slimItems }),
      setSlimItemEnabled: (id, enabled) => {
        const current = get().slimItems[id];
        const target = enabled ? (current.strength > 0 ? current.strength : DEFAULT_ITEM_STRENGTH) : 0;
        // applySlimItem 内部会记住强度：关闭时写 0，但保留「下次打开用多大」。
        get().applySlimItem(id, target);
      },
      applySlimItem: (id, strength) => {
        const state = get();
        const photoId = state.activeId;
        if (!photoId) return;
        const slimReport = state.slimReports[photoId];
        const before = state.params[photoId] ?? DEFAULT_PARAMS;
        const next = writeSixItem(before, state.faces[photoId] ?? null, id, strength, {
          anchors: slimReport?.anchors ?? {},
          deltas: tonalDeltas(slimReport?.report ?? null),
        });
        const changed = !paramsEqual(before, next);
        if (!changed) {
          // 没有真正写入（典型场景：⑤⑥ 还没有分析结论，或不给建议）。
          // 这时**不更新记忆强度**，避免留下「开关像是开了、其实参数没动」的假状态。
          if (strength === 0) {
            set({
              slimItems: {
                ...state.slimItems,
                [id]: { enabled: false, strength: state.slimItems[id].strength },
              },
            });
          }
          return;
        }
        apply(() => next, `手动调整·${ITEM_META[id].label}`, `slim:${id}`);
        const items = get().slimItems;
        set({
          slimItems: {
            ...items,
            [id]: {
              enabled: strength > 0,
              strength: strength > 0 ? strength : items[id].strength,
            },
          },
        });
      },
      resetSlimItem: (id) => {
        get().applySlimItem(id, 0);
        set({ slimItems: { ...get().slimItems, [id]: { enabled: false, strength: 0 } } });
      },
      oneClick: defaultOneClick(),
      setOneClickMode: (mode) => set({ oneClick: { ...get().oneClick, mode } }),
      setOneClickStrength: (strength) =>
        set({ oneClick: { ...get().oneClick, strength: clamp(strength, 0, 100) } }),
      setOneClickStatus: (status) => set({ oneClick: { ...get().oneClick, status } }),
      setOneClickError: (message) =>
        set({
          oneClick: {
            ...get().oneClick,
            error: message,
            status: message ? "error" : get().oneClick.status,
          },
        }),
      setOneClickApplied: (applied) => set({ oneClick: { ...get().oneClick, applied } }),
      slimReports: {},
      setSlimReport: (photoId, report, anchors, elapsedMs) =>
        set((state) => ({
          slimReports: {
            ...state.slimReports,
            [photoId]: { report, anchors, status: "ready", error: null, elapsedMs },
          },
          // 一键精修写完后，六项滑块按真实参数同步，避免两处数字打架。
          slimItems: itemsFromParams(state.params[photoId] ?? DEFAULT_PARAMS, {
            anchors,
            deltas: tonalDeltas(report),
          }),
        })),
      setSlimReportStatus: (photoId, status, message) =>
        set((state) => {
          const previous = state.slimReports[photoId];
          return {
            slimReports: {
              ...state.slimReports,
              [photoId]: {
                // 不再虚构占位报告：没有真实结论时一律 null，
                // 界面据此判断「未分析 / 失败」，从而能真的重试。
                report: previous?.report ?? null,
                anchors: previous?.anchors ?? {},
                status,
                error: message ?? null,
                elapsedMs: previous?.elapsedMs ?? 0,
              },
            },
          };
        }),
      clearLegacyAdjustments: (includeBrushwork = false) => {
        apply(
          (current) => clearLegacyAdjustments(current, { includeBrushwork }),
          includeBrushwork ? "清除旧调整与手绘内容" : "清除旧调整",
        );
      },

      rawByPhoto: {},
      rawStatus: {},
      rawError: null,
      rawDirty: false,
      setRawParams: (photoId, patch) =>
        set((state) => ({
          rawByPhoto: {
            ...state.rawByPhoto,
            [photoId]: { ...(state.rawByPhoto[photoId] ?? DEFAULT_RAW_PARAMS), ...patch },
          },
          rawDirty: true,
        })),
      setRawStatus: (photoId, status) =>
        set((state) => ({ rawStatus: { ...state.rawStatus, [photoId]: status } })),
      setRawError: (rawError) => set({ rawError }),
      resetRawParams: (photoId) =>
        set((state) => {
          const next = { ...state.rawByPhoto };
          delete next[photoId];
          return { rawByPhoto: next, rawDirty: false, rawError: null };
        }),
      colorSettings: DEFAULT_COLOR_SETTINGS,
      colorDirty: false,
      exportDirty: false,
      colorStatus: null,
      setColorSettings: (colorSettings) => set({ colorSettings, colorDirty: true }),
      setColorStatus: (colorStatus) => set({ colorStatus }),
      computePreference: "auto",
      setComputePreference: (computePreference) => set({ computePreference }),
      gpuStatus: null,
      setGpuStatus: (gpuStatus) => set({ gpuStatus }),

      smartReports: {},
      smartStatus: "idle",
      smartError: null,
      smartElapsedMs: null,
      smartMode: "natural",
      setSmartMode: (smartMode) => set({ smartMode }),
      setSmartReport: (photoId, report, elapsedMs) =>
        set((state) => ({
          smartReports: { ...state.smartReports, [photoId]: report },
          smartElapsedMs: elapsedMs,
          smartStatus: "ready",
          smartError: null,
        })),
      setSmartStatus: (smartStatus) => set({ smartStatus }),
      setSmartError: (smartError) => set({ smartError, smartStatus: smartError ? "error" : "idle" }),

      presets: [],
      presetStatus: "idle",
      presetError: null,
      presetStrength: 100,
      presetPreviews: {},
      presetPreviewStatus: "idle",
      selectedPresetId: null,
      setPresets: (presets) => set({ presets, presetStatus: "ready", presetError: null }),
      setPresetStatus: (presetStatus) => set({ presetStatus }),
      setPresetError: (presetError) =>
        set({ presetError, presetStatus: presetError ? "error" : "idle" }),
      setPresetStrength: (presetStrength) =>
        set({ presetStrength: Math.min(100, Math.max(0, presetStrength)) }),
      setPresetPreviews: (presetPreviews) => set({ presetPreviews }),
      setPresetPreviewStatus: (presetPreviewStatus) => set({ presetPreviewStatus }),
      setSelectedPreset: (selectedPresetId) => set({ selectedPresetId }),

      batchSelection: [],
      batchSnapshot: null,
      batchOutputDir: initialBatchPrefs.outputDir,
      batchNaming: initialBatchPrefs.naming,
      batchStartIndex: initialBatchPrefs.startIndex,
      batchConflict: initialBatchPrefs.conflict,
      batchSettings: initialBatchPrefs.settings,
      toggleBatchSelection: (photoId) =>
        set((state) => ({
          batchSelection: state.batchSelection.includes(photoId)
            ? state.batchSelection.filter((id) => id !== photoId)
            : [...state.batchSelection, photoId],
        })),
      setBatchSelection: (batchSelection) => set({ batchSelection }),
      setBatchSnapshot: (batchSnapshot) => set({ batchSnapshot }),
      setBatchOutputDir: (batchOutputDir) => {
        set({ batchOutputDir });
        persistBatchPrefs(get());
      },
      setBatchNaming: (batchNaming) => {
        set({ batchNaming });
        persistBatchPrefs(get());
      },
      setBatchStartIndex: (batchStartIndex) => {
        set({ batchStartIndex: Math.max(1, Math.round(batchStartIndex || 1)) });
        persistBatchPrefs(get());
      },
      setBatchConflict: (batchConflict) => {
        set({ batchConflict });
        persistBatchPrefs(get());
      },
      setBatchSettings: (batchSettings) => {
        set({ batchSettings });
        persistBatchPrefs(get());
      },
      applyExternalParams: (photoId, next, label) => {
        if (!editable()) return;
        const state = get();
        const current = state.params[photoId];
        if (!current) return;
        const clamped = clampParams(cloneParams(next));
        if (paramsEqual(current, clamped)) return;
        set({
          params: { ...state.params, [photoId]: clamped },
          history: {
            ...state.history,
            [photoId]: pushHistory(state.history[photoId], current, label, Date.now()),
          },
          lastEdit: null,
        });
      },

      addPhotos: (items) => {
        if (items.length === 0) return;
        const state = get();
        const known = new Set(state.photos.map((photo) => photo.id));
        const fresh = items.filter((item) => !known.has(item.id));
        const firstFresh = fresh[0];
        if (!firstFresh) return;

        const params = { ...state.params };
        const history = { ...state.history };
        for (const photo of fresh) {
          params[photo.id] = DEFAULT_PARAMS;
          history[photo.id] = createHistory<EditParams>();
        }

        const hadActive = Boolean(state.activeId);
        set({
          photos: [...state.photos, ...fresh],
          params,
          history,
          activeId: state.activeId ?? firstFresh.id,
          loadSession: { ...IDLE_LOAD_SESSION, phase: "ready" },
          loadSnapshot: null,
          autoFit: hadActive ? state.autoFit : true,
          pan: hadActive ? state.pan : { x: 0, y: 0 },
          faceStatus: "idle",
          beautyStatus: "idle",
          beautyError: null,
          maskPreview: null,
          maskVisible: false,
          brushMode: "off",
        });
      },

      removePhoto: (id) => {
        const state = get();
        const index = state.photos.findIndex((photo) => photo.id === id);
        if (index === -1) return;
        const photos = state.photos.filter((photo) => photo.id !== id);
        const params = { ...state.params };
        const history = { ...state.history };
        const renderedPreviews = { ...state.renderedPreviews };
        const faces = { ...state.faces };
        const beautyAnalysis = { ...state.beautyAnalysis };
        const slimReports = { ...state.slimReports };
        delete params[id];
        delete history[id];
        delete renderedPreviews[id];
        delete faces[id];
        delete beautyAnalysis[id];
        delete slimReports[id];

        let activeId = state.activeId;
        if (activeId === id) {
          const fallback = photos[index] ?? photos[index - 1] ?? null;
          activeId = fallback ? fallback.id : null;
        }

        // 浏览器模式导入的照片用 blob: 预览地址，移除时必须释放，否则整页生命周期内泄漏。
        const removed = state.photos[index];
        for (const url of [removed?.thumbUrl, removed?.previewUrl]) {
          if (url?.startsWith("blob:")) URL.revokeObjectURL(url);
        }

        set({
          photos,
          params,
          history,
          renderedPreviews,
          faces,
          beautyAnalysis,
          slimReports,
          activeId,
          autoFit: true,
          pan: { x: 0, y: 0 },
          lastEdit: null,
          // 图库清空且没有项目文件时，没有任何东西会被保存：不该继续显示「未保存」，
          // 否则顶栏保存按钮被禁用、关窗却还弹确认框（用户无法处理）。
          ...(photos.length === 0 && !state.projectPath ? { unsaved: false } : {}),
        });
      },

      setActive: (id) => {
        const state = get();
        if (state.activeId === id || !state.photos.some((photo) => photo.id === id)) return;
        // 切换照片时，若本次会话尚未改过色彩/导出设置，就显示该照片自己的记录；
        // 保存时未改动的照片会继续原样保留磁盘数据。
        const raw = state.rawProjectPhotos[id];
        const syncColor = !state.colorDirty && raw?.color?.output;
        const syncExport = !state.exportDirty;
        set({
          ...(syncColor ? { colorSettings: raw!.color!.output } : {}),
          ...(syncExport
            ? { exportSettings: raw?.export ?? state.rawDoc?.export ?? state.exportSettings }
            : {}),
          activeId: id,
          autoFit: true,
          pan: { x: 0, y: 0 },
          lastEdit: null,
          renderError: null,
          faceStatus: state.faces[id] ? "ready" : "idle",
          faceError: null,
          activeFace: 0,
          maskPreview: null,
          maskError: null,
          maskVisible: false,
          brushMode: "off",
          beautyStatus: state.beautyAnalysis[id] ? "ready" : "idle",
          beautyError: null,
          beautyProgress: null,
          // 上一张照片残留的临时状态：面板报错、选区预览、正在拖动的画笔。
          // 不清的话切到新照片会看到「上一张的报错」，画笔还会继续画在别人的图上。
          oneClick: {
            ...state.oneClick,
            status: state.oneClick.status === "error" ? "idle" : state.oneClick.status,
            error: null,
          },
          // 换照片必须回到「看结果」：否则新照片会以别人的原图视角打开，
          // 看起来像「切换后修图效果丢了」。
          originalPinned: false,
          holdOriginal: false,
          renderWarnings: [],
          reshapeReports: [],
          faceRetouchReports: [],
          bodyReports: [],
          subjectMaskPreview: null,
          subjectMaskStatus: "idle",
          subjectMaskError: null,
          warpTool: "off",
          bodyTool: "off",
          subjectBrush: "off",
          showSubjectMask: false,
          showBodyAnchors: false,
        });
      },

      loadProject: (items, project) => {
        if (items.length === 0) return;
        const requestId = get().beginProjectLoad("");
        const snapshot = buildProjectSnapshot(items, project, "");
        get().commitProjectSnapshot(requestId, snapshot);
        get().finishProjectLoad(requestId);
      },

      setProjectPath: (path) => set({ projectPath: path }),

      setProjectSaved: (meta) => {
        const state = get();
        set({ projectMeta: { ...state.projectMeta, ...meta } });
      },

      setPersistenceBaseline: (doc) => {
        const state = get();
        const rawPhotos: Record<string, (typeof doc.photos)[number]> = {};
        for (const photo of state.photos) {
          const entry = doc.photos.find((candidate) => candidate.path === photo.path);
          if (entry) rawPhotos[photo.id] = entry;
        }
        set({ rawDoc: doc, rawProjectPhotos: rawPhotos });
      },

      setUnsaved: (dirty) => set({ unsaved: dirty }),

      beginProjectLoad: (projectPath) => {
        const requestId = get().loadSession.requestId + 1;
        set({
          loadSession: {
            requestId,
            projectPath,
            projectId: "",
            phase: "loading",
            error: null,
            missing: [],
            warnings: [],
          },
        });
        return requestId;
      },

      commitProjectSnapshot: (requestId, snapshot) => {
        const state = get();
        if (state.loadSession.requestId !== requestId) return false;
        if (snapshot.fatal) {
          devLog("load_failed", { requestId, code: "project-invalid" });
          set({
            loadSession: {
              ...state.loadSession,
              projectId: snapshot.projectId,
              phase: "failed",
              error: { code: "project-invalid", message: snapshot.fatal },
              missing: snapshot.missing,
              warnings: snapshot.warnings,
            },
          });
          return false;
        }
        const history: Record<string, HistoryStack<EditParams>> = {};
        for (const item of snapshot.photos) history[item.id] = createHistory<EditParams>();
        set({
          photos: snapshot.photos,
          params: snapshot.params,
          history,
          activeId: snapshot.activeId || null,
          exportSettings: snapshot.exportSettings,
          rawByPhoto: snapshot.rawByPhoto,
          rawStatus: {},
          rawError: null,
          rawDirty: false,
          ...(snapshot.color ? { colorSettings: snapshot.color } : {}),
          colorDirty: false,
          exportDirty: false,
          computePreference: snapshot.computePreference,
          projectFaceRecords: snapshot.projectFaceRecords,
          projectSourceHashes: snapshot.projectSourceHashes,
          rawProjectPhotos: snapshot.rawPhotos,
          rawDoc: snapshot.rawDoc,
          projectMeta: snapshot.projectMeta,
          // 恢复期以快照为唯一事实来源；任何合并都不得写入默认参数。
          loadSnapshot: snapshot.params,
          loadSession: {
            ...state.loadSession,
            projectId: snapshot.projectId,
            phase: "restoring",
            error: null,
            missing: snapshot.missing,
            warnings: snapshot.warnings,
          },
          renderedPreviews: {},
          faces: {},
          faceStatus: "idle",
          faceError: null,
          pendingFaceMatches: {},
          missingFaceRecords: {},
          renderError: null,
          autoFit: true,
          pan: { x: 0, y: 0 },
          lastEdit: null,
          beautyAnalysis: {},
          beautyStatus: "idle",
          beautyError: null,
          beautyProgress: null,
          slimReports: {},
          slimItems: defaultSixItems(),
          oneClick: defaultOneClick(),
          // 打开项目 = 换了一整批照片：对比锁定与精修基线都不属于新项目。
          originalPinned: false,
          holdOriginal: false,
          retouchBaseline: {},
          maskVisible: false,
          maskPreview: null,
          maskStatus: "idle",
          maskError: null,
          brushMode: "off",
          // 刚从磁盘恢复的项目没有未保存修改。
          unsaved: false,
        });
        devLog("params_restored", {
          requestId,
          photos: snapshot.photos.length,
          missing: snapshot.missing.length,
          warnings: snapshot.warnings.length,
        });
        return true;
      },

      beginFaceRestore: (requestId) => {
        const state = get();
        if (state.loadSession.requestId !== requestId) return;
        if (state.loadSession.phase === "failed" || state.loadSession.phase === "closing") return;
        set({ loadSession: { ...state.loadSession, phase: "restoring" } });
      },

      finishProjectLoad: (requestId) => {
        const state = get();
        if (state.loadSession.requestId !== requestId) return;
        if (state.loadSession.phase === "failed") return;
        set({
          loadSnapshot: null,
          loadSession: { ...state.loadSession, phase: "ready", error: null },
        });
      },

      failProjectLoad: (requestId, code, message) => {
        const state = get();
        if (state.loadSession.requestId !== requestId) return;
        set({
          loadSession: {
            ...state.loadSession,
            phase: "failed",
            error: { code, message },
          },
        });
      },

      abortProjectLoad: (requestId, code, message) => {
        const state = get();
        if (state.loadSession.requestId !== requestId) return;
        // 已有可编辑内容就回到 ready，否则回 idle：两种情况都不能停在
        // loading/restoring/failed，否则后续编辑与保存会被静默丢弃。
        const usable = state.photos.length > 0;
        set({
          loadSnapshot: null,
          loadSession: {
            ...state.loadSession,
            phase: usable ? "ready" : "idle",
            error: { code, message },
          },
        });
      },

      closeProject: () => {
        const requestId = get().loadSession.requestId + 1;
        set({
          photos: [],
          activeId: null,
          params: {},
          history: {},
          lastEdit: null,
          projectPath: null,
          projectFaceRecords: {},
          projectSourceHashes: {},
          rawProjectPhotos: {},
          rawDoc: null,
          colorDirty: false,
          exportDirty: false,
          projectMeta: { projectUuid: "", revision: 0, createdAt: "", updatedAt: "" },
          unsaved: false,
          loadSnapshot: null,
          loadSession: { ...IDLE_LOAD_SESSION, requestId, phase: "closing" },
          renderedPreviews: {},
          faces: {},
          faceStatus: "idle",
          faceError: null,
          pendingFaceMatches: {},
          missingFaceRecords: {},
          beautyAnalysis: {},
          beautyStatus: "idle",
          beautyError: null,
          beautyProgress: null,
          slimReports: {},
          slimItems: defaultSixItems(),
          oneClick: defaultOneClick(),
          // 关项目后不能残留「看原图」锁定或别的项目的精修基线。
          originalPinned: false,
          holdOriginal: false,
          retouchBaseline: {},
          maskPreview: null,
          maskStatus: "idle",
          maskError: null,
          renderError: null,
        });
        set({ loadSession: { ...IDLE_LOAD_SESSION, requestId, phase: "idle" } });
      },


      updateParam: (key, value) => {
        apply((current) => ({ ...current, [key]: value }), PARAM_LABELS[key], key);
      },

      updateParams: (updater, label, coalesceKey) => apply(updater, label, coalesceKey),

      updateHsl: (channel, field, value) => {
        apply(
          (current) => ({
            ...current,
            hsl: {
              ...current.hsl,
              [channel]: { ...current.hsl[channel], [field]: clamp(value, -100, 100) },
            },
          }),
          "HSL",
          `hsl:${channel}:${field}`,
        );
      },

      setCurve: (channel, points) => {
        apply(
          (current) => ({ ...current, curves: { ...current.curves, [channel]: points } }),
          "曲线",
          `curve:${channel}`,
        );
      },

      resetCurve: (channel) => {
        apply(
          (current) => ({ ...current, curves: { ...current.curves, [channel]: [] } }),
          "重置曲线",
        );
      },

      setLut: (lut) => {
        apply((current) => ({ ...current, lut }), lut ? "应用 LUT" : "移除 LUT");
      },

      setExportSettings: (settings) => {
        set({ exportSettings: { ...settings }, exportDirty: true });
      },

      resetGroup: (groupId) => {
        const group = PARAM_GROUPS.find((item) => item.id === groupId);
        if (!group) return;
        const current = selectActiveParams(get());
        const next = cloneParams(current);
        for (const definition of group.params) {
          next[definition.key] = DEFAULT_PARAMS[definition.key];
        }
        commit(`重置${group.label}`, next);
      },

      resetAll: () => {
        commit("重置全部参数", DEFAULT_PARAMS);
      },

      copyParams: () => {
        const state = get();
        if (!state.activeId) return;
        set({ clipboard: cloneParams(selectActiveParams(state)) });
        get().notify("success", "已复制当前照片参数");
      },

      pasteParams: () => {
        const clipboard = get().clipboard;
        if (!clipboard) {
          get().notify("info", "剪贴板中没有可粘贴的参数");
          return;
        }
        apply(() => cloneParams(clipboard), "粘贴参数");
        get().notify("success", "已粘贴参数");
      },

      undo: () => {
        // 恢复期/加载失败时不允许改写参数（与 commit/apply 保持同一条规则）。
        if (!editable()) return;
        const state = get();
        const photoId = state.activeId;
        if (!photoId) return;
        const current = state.params[photoId] ?? DEFAULT_PARAMS;
        const step = undoHistory(state.history[photoId], current);
        if (!step) return;
        set({
          params: { ...state.params, [photoId]: step.state },
          history: { ...state.history, [photoId]: step.history },
          lastEdit: null,
          // 撤销回到无修改时，「看原图」必须自动退出：
          // 否则锁定标志残留，下一次修图会被旧状态影响（卡在原图）。
          originalPinned: isNeutral(step.state) ? false : state.originalPinned,
        });
      },

      redo: () => {
        if (!editable()) return;
        const state = get();
        const photoId = state.activeId;
        if (!photoId) return;
        const current = state.params[photoId] ?? DEFAULT_PARAMS;
        const step = redoHistory(state.history[photoId], current);
        if (!step) return;
        set({
          params: { ...state.params, [photoId]: step.state },
          history: { ...state.history, [photoId]: step.history },
          lastEdit: null,
          originalPinned: isNeutral(step.state) ? false : state.originalPinned,
        });
      },


      jumpHistory: (photoId, index) => {
        if (!editable()) return;
        const state = get();
        const current = state.params[photoId] ?? DEFAULT_PARAMS;
        const step = jumpToHistoryStep(state.history[photoId], current, index);
        if (!step) return;
        set({
          params: { ...state.params, [photoId]: step.state },
          history: { ...state.history, [photoId]: step.history },
          lastEdit: null,
          originalPinned: isNeutral(step.state) ? false : state.originalPinned,
        });
      },

      setCompareMode: (mode) => set({ compareMode: mode }),
      toggleCompare: () => set({ compareMode: nextCompareMode(get().compareMode) }),
      setCompareSplit: (value) => set({ compareSplit: clamp(value, 0.02, 0.98) }),
      setHoldOriginal: (value) => set({ holdOriginal: value }),

      toggleOriginalView: () => {
        const state = get();
        const photoId = state.activeId;
        if (!photoId) return;
        // 参数归零时切换没有意义：不静默翻转，交给 UI 的 disabled + 原因说明。
        if (isNeutral(state.params[photoId] ?? DEFAULT_PARAMS)) return;
        set({ originalPinned: !state.originalPinned });
      },
      setOriginalPinned: (value) => set({ originalPinned: value }),

      captureRetouchBaseline: (photoId, before) =>
        set((state) => ({
          retouchBaseline: { ...state.retouchBaseline, [photoId]: cloneParams(before) },
        })),

      clearRetouchBaseline: (photoId) =>
        set((state) => {
          const next = { ...state.retouchBaseline };
          delete next[photoId];
          return { retouchBaseline: next };
        }),

      revertToBeforeRetouch: () => {
        if (!editable()) return;
        const state = get();
        const photoId = state.activeId;
        if (!photoId) return;
        const baseline = state.retouchBaseline[photoId];
        if (!baseline) {
          get().notify("info", "没有可还原的修图结果");
          return;
        }
        const current = state.params[photoId] ?? DEFAULT_PARAMS;
        if (paramsEqual(current, baseline)) {
          // 已经在原图状态：再点一次就回到结果，避免按钮变成死按钮。
          get().toggleOriginalView();
          return;
        }
        set({
          params: { ...state.params, [photoId]: cloneParams(baseline) },
          history: {
            ...state.history,
            [photoId]: pushHistory(state.history[photoId], current, "还原到精修前", Date.now()),
          },
          lastEdit: null,
          originalPinned: false,
          // 还原后这份快照仍然有效：用户可以再点「看修图结果」/再精修。
          oneClick: { ...state.oneClick, applied: null },
        });
        get().notify("success", "已还原到精修前，⌘Z 可恢复修图结果");
      },

      setViewport: (size) => {
        const state = get();
        set({
          viewport: size,
          pan: clampPan(state.pan, activePhoto(), state.zoom, size),
        });
      },

      setFitZoom: (value) => {
        const safe = clamp(value, ZOOM_MIN, ZOOM_MAX);
        if (get().autoFit) {
          set({ fitZoom: safe, zoom: safe, pan: { x: 0, y: 0 } });
        } else {
          set({ fitZoom: safe });
        }
      },

      setZoom: (value, anchor) => {
        const state = get();
        const next = clamp(value, ZOOM_MIN, ZOOM_MAX);
        if (Math.abs(next - state.zoom) < 0.0001) return;
        let pan = state.pan;
        if (anchor) {
          const ratio = next / state.zoom;
          pan = {
            x: anchor.x - (anchor.x - pan.x) * ratio,
            y: anchor.y - (anchor.y - pan.y) * ratio,
          };
        }
        set({
          zoom: next,
          pan: clampPan(pan, activePhoto(), next, state.viewport),
          autoFit: false,
        });
      },

      zoomStep: (direction) => {
        const state = get();
        state.setZoom(state.zoom * (direction > 0 ? 1.3 : 1 / 1.3));
      },

      setPan: (pan) => {
        const state = get();
        set({ pan: clampPan(pan, activePhoto(), state.zoom, state.viewport) });
      },

      fitToWindow: () => set({ zoom: get().fitZoom, pan: { x: 0, y: 0 }, autoFit: true }),
      actualPixels: () => {
        set({ autoFit: false });
        get().setZoom(1);
      },

      markRendered: (photoId, url, key, elapsedMs, extra) =>
        set((state) => ({
          renderedPreviews: { ...state.renderedPreviews, [photoId]: { url, key, elapsedMs } },
          renderStatus: "ready",
          renderElapsedMs: elapsedMs,
          renderError: null,
          renderProgress: null,
          renderWarnings: extra?.warnings ?? [],
          reshapeReports: extra?.reshape ?? [],
          faceRetouchReports: extra?.faces ?? [],
          bodyReports: extra?.body ?? [],
          backgroundReport: extra?.background ?? null,
          maskReport: extra?.mask ?? null,
        })),

      setRenderStatus: (status) => set({ renderStatus: status }),
      setRenderError: (message) =>
        set({ renderStatus: "error", renderError: message, renderElapsedMs: null, renderProgress: null }),
      setRenderProgress: (progress) => set({ renderProgress: progress }),

      setFaces: (photoId, result) => {
        const state = get();
        // 项目恢复期禁止用检测结果重写参数；改用 setDetectedFaces。
        if (state.loadSession.phase !== "ready") return;
        const current = state.params[photoId] ?? DEFAULT_PARAMS;
        // 检测结果与参数按稳定 UUID 对齐；UUID 不可用时回退旧 faceId。
        const beauty = result.faces
          .map((face) => {
            const matched =
              current.faces.find((entry) => entry.faceUuid && entry.faceUuid === face.uuid) ??
              current.faces.find((entry) => entry.faceId === face.id) ??
              defaultFaceBeauty(face.id, face.uuid);
            return { ...matched, faceId: face.id, faceUuid: face.uuid || matched.faceUuid };
          })
          .sort((a, b) => a.faceId - b.faceId);
        const reshape = result.faces
          .map((face) => {
            const matched =
              current.reshape.find((entry) => entry.faceUuid && entry.faceUuid === face.uuid) ??
              current.reshape.find((entry) => entry.faceId === face.id) ??
              defaultFaceReshape(face.id, face.uuid);
            return { ...matched, faceId: face.id, faceUuid: face.uuid || matched.faceUuid };
          })
          .sort((a, b) => a.faceId - b.faceId);
        set({
          faces: { ...state.faces, [photoId]: result },
          params: { ...state.params, [photoId]: { ...current, faces: beauty, reshape } },
          faceStatus: "ready",
          faceError: null,
          faceProgress: null,
          activeFace: 0,
          showFaceOverlay: false,
          maskPreview: null,
          maskError: null,
          brushMode: "off",
        });
      },

      setDetectedFaces: (photoId, result, requestId) => {
        const state = get();
        if (requestId !== undefined && state.loadSession.requestId !== requestId) return;
        set({
          faces: { ...state.faces, [photoId]: result },
          faceStatus: "ready",
          faceError: null,
          faceProgress: null,
          activeFace: 0,
          showFaceOverlay: false,
          maskPreview: null,
          maskError: null,
          brushMode: "off",
        });
      },

      applyFaceRestore: (photoId, result, requestId) => {
        const state = get();
        if (requestId !== undefined && state.loadSession.requestId !== requestId) return;
        const previous = state.faces[photoId];
        if (!previous) return;
        // 唯一事实来源：加载快照。恢复期间参数只允许从快照合并，禁止默认值覆盖。
        const baseline = state.loadSnapshot?.[photoId] ?? state.params[photoId] ?? DEFAULT_PARAMS;
        const current = state.params[photoId] ?? DEFAULT_PARAMS;
        const restored = new Map(result.restored.map((entry) => [entry.faceUuid, entry]));
        const pending = new Map(result.pending.map((entry) => [entry.faceUuid, entry]));

        const mergeEntries = <T extends { faceId: number; faceUuid: string }>(
          base: T[],
          makeDefault: (id: number, uuid: string) => T,
        ): T[] => {
          const emitted = new Set<string>();
          const merged = result.faces.map((face) => {
            const entry = restored.get(face.uuid) ?? pending.get(face.uuid);
            const uuid = entry?.faceUuid ?? face.uuid;
            // finalFaceId 由后端在 apply_identities 之后回填，消除检测 ID 与持久 ID 的错位。
            const finalId = entry?.finalFaceId ?? entry?.faceId ?? face.id;
            const matched = entry
              ? base.find((item) => item.faceUuid && item.faceUuid === uuid) ??
                base.find((item) => item.faceId === entry.faceId)
              : base.find((item) => item.faceUuid && item.faceUuid === face.uuid);
            if (uuid) emitted.add(uuid);
            return { ...(matched ?? makeDefault(finalId, uuid)), faceId: finalId, faceUuid: uuid };
          });
          // 本次未检测到的人脸：保留原有参数，绝不因为结果里没有就丢弃。
          for (const item of base) {
            if (item.faceUuid && emitted.has(item.faceUuid)) continue;
            if (!item.faceUuid && merged.some((entry) => entry.faceId === item.faceId)) continue;
            merged.push(item);
          }
          return merged.sort((a, b) => a.faceId - b.faceId);
        };

        const beauty = mergeEntries(baseline.faces, defaultFaceBeauty);
        const reshape = mergeEntries(baseline.reshape, defaultFaceReshape);
        devLog("faces_restored", {
          requestId,
          restored: result.restored.length,
          pending: result.pending.length,
          missing: result.missing.length,
        });
        set({
          faces: {
            ...state.faces,
            [photoId]: { ...previous, faces: result.faces },
          },
          params: { ...state.params, [photoId]: { ...current, faces: beauty, reshape } },
          pendingFaceMatches: { ...state.pendingFaceMatches, [photoId]: result.pending },
          missingFaceRecords: { ...state.missingFaceRecords, [photoId]: result.missing },
          faceStatus: "ready",
          faceProgress: null,
          faceError: null,
          activeFace: 0,
        });
      },

      applyConfirmedFaces: (photoId, faces) => {
        const state = get();
        const result = state.faces[photoId];
        if (!result) return;
        const current = state.params[photoId] ?? DEFAULT_PARAMS;
        const byUuid = new Map(faces.map((face) => [face.uuid, face.id]));
        set({
          faces: { ...state.faces, [photoId]: { ...result, faces } },
          params: {
            ...state.params,
            [photoId]: {
              ...current,
              faces: current.faces.map((entry) => ({
                ...entry,
                faceId: byUuid.get(entry.faceUuid) ?? entry.faceId,
              })),
              reshape: current.reshape.map((entry) => ({
                ...entry,
                faceId: byUuid.get(entry.faceUuid) ?? entry.faceId,
              })),
            },
          },
          pendingFaceMatches: { ...state.pendingFaceMatches, [photoId]: [] },
        });
      },

      clearFaceAnalyses: (photoId) => {
        const state = get();
        const result = state.faces[photoId];
        if (!result) return;
        set({
          faces: {
            ...state.faces,
            [photoId]: {
              ...result,
              model: "未分析",
              faces: result.faces.map((face) => ({
                ...face,
                dense: null,
                level3: null,
              })),
            },
          },
        });
      },

      setWarpTool: (tool) =>
        set({
          warpTool: tool,
          brushMode: tool === "off" ? get().brushMode : "off",
          bodyTool: tool === "off" ? get().bodyTool : "off",
          subjectBrush: tool === "off" ? get().subjectBrush : "off",
        }),
      setWarpRadius: (radius) => set({ warpRadius: clamp(radius, 0.004, 0.25) }),
      setWarpStrength: (value) => set({ warpStrength: clamp(value, 0, 100) }),
      setWarpFeather: (value) => set({ warpFeather: clamp(value, 0, 100) }),
      setShowMesh: (value) => set({ showMesh: value }),

      updateFaceShape: (faceId, key, value) => {
        const state = get();
        const face = selectActiveFace(state);
        const uuid = face?.uuid ?? "";
        apply(
          (current) =>
            withFaceReshape(current, faceId, uuid, (entry) => ({
              ...entry,
              face: { ...entry.face, [key]: value },
            })),
          `面部塑形 · ${key}`,
          `reshape:${faceId}:${key}`,
        );
      },

      updateFaceFeature: (faceId, group, patch) => {
        const state = get();
        const face = selectActiveFace(state);
        const uuid = face?.uuid ?? "";
        apply(
          (current) =>
            withFaceReshape(current, faceId, uuid, (entry) => ({
              ...entry,
              [group]: { ...entry[group], ...patch },
            })),
          `五官轮廓精修 · ${group}`,
          `reshape:${faceId}:${group}`,
        );
      },

      appendWarpStroke: (faceId, stroke) => {
        const state = get();
        const face = selectActiveFace(state);
        const uuid = face?.uuid ?? "";
        apply(
          (current) =>
            withFaceReshape(current, faceId, uuid, (entry) => ({
              ...entry,
              manual: {
                enabled: true,
                strokes: [...entry.manual.strokes, stroke].slice(-400),
              },
            })),
          "手动塑形笔触",
        );
      },

      undoWarpStroke: (faceId) =>
        apply(
          (current) =>
            withFaceReshape(current, faceId, "", (entry) => ({
              ...entry,
              manual: { ...entry.manual, strokes: entry.manual.strokes.slice(0, -1) },
            })),
          "撤销塑形笔触",
        ),

      clearWarpStrokes: (faceId) =>
        apply(
          (current) =>
            withFaceReshape(current, faceId, "", (entry) => ({
              ...entry,
              manual: { ...entry.manual, strokes: [] },
            })),
          "清除塑形笔触",
        ),

      resetFaceReshape: (faceId) =>
        apply(
          (current) => ({
            ...current,
            reshape: current.reshape.filter((entry) => entry.faceId !== faceId),
          }),
          "重置该人脸塑形",
        ),

      resetAllReshape: () =>
        apply((current) => ({ ...current, reshape: [] }), "重置全部塑形"),

      copyFaceReshapeToOthers: (faceId) => {
        const state = get();
        const params = selectActiveParams(state);
        const source = findFaceReshape(params, faceId);
        if (!source) return;
        const result = selectActiveFaces(state);
        const targets = (result?.faces ?? []).filter((face) => face.id !== faceId);
        if (targets.length === 0) {
          get().notify("info", "当前照片没有其他可复制的人脸");
          return;
        }
        apply(
          (current) => ({
            ...current,
            reshape: current.reshape.map((entry) => {
              const target = targets.find((face) => face.id === entry.faceId);
              if (!target) return entry;
              return {
                ...entry,
                face: { ...source.face },
                manual: {
                  enabled: source.manual.enabled,
                  strokes: source.manual.strokes.map((stroke) => ({
                    ...stroke,
                    points: stroke.points.map((point) => ({ ...point })),
                  })),
                },
              };
            }),
          }),
          "复制人脸塑形",
        );
        get().notify("success", "已把当前人物塑形参数复制到其他人");
      },
      setFaceStatus: (status) => set({ faceStatus: status }),
      setFaceProgress: (progress) => set({ faceProgress: progress }),
      setFaceError: (message) =>
        set({ faceStatus: "error", faceError: message, faceProgress: null }),
      setActiveFace: (index) => set({ activeFace: Math.max(0, index) }),
      setShowFaceOverlay: (value) => set({ showFaceOverlay: value }),
      setModelStatus: (status) => set({ modelStatus: status }),

      setBeautyStatus: (status) => set({ beautyStatus: status }),
      setBeautyProgress: (progress) => set({ beautyProgress: progress }),
      setBeautyError: (message) =>
        set({ beautyStatus: "error", beautyError: message, beautyProgress: null }),
      setBeautyAnalysis: (photoId, analysis) =>
        set((state) => ({
          beautyAnalysis: { ...state.beautyAnalysis, [photoId]: analysis },
          beautyStatus: "ready",
          beautyError: null,
          beautyProgress: null,
        })),
      setSkinModel: (status) => set({ skinModel: status }),

      updateFaceBeauty: (faceId, key, value) => {
        const uuid = selectActiveFace(get())?.uuid ?? "";
        apply(
          (current) =>
            withFaceBeauty(
              current,
              faceId,
              (face) => ({
                ...face,
                beauty: { ...face.beauty, [key]: value },
              }),
              uuid,
            ),
          BEAUTY_LABELS[key],
          `beauty:${faceId}:${key}`,
        );
      },

      setFaceEnabled: (faceId, enabled) => {
        const uuid = selectActiveFace(get())?.uuid ?? "";
        apply(
          (current) =>
            withFaceBeauty(current, faceId, (face) => ({ ...face, enabled }), uuid),
          enabled ? "启用该人脸" : "停用该人脸",
        );
      },

      resetFaceBeauty: (faceId) => {
        const uuid = selectActiveFace(get())?.uuid ?? "";
        apply(
          (current) =>
            withFaceBeauty(
              current,
              faceId,
              (face) => ({
                ...face,
                beauty: defaultBeauty(),
              }),
              uuid,
            ),
          "重置该人脸",
        );
      },

      applyBeautySuggestion: (faceId, beauty, label) => {
        const uuid = selectActiveFace(get())?.uuid ?? "";
        apply(
          (current) =>
            withFaceBeauty(
              current,
              faceId,
              (face) => ({
                ...face,
                enabled: true,
                beauty: { ...beauty },
              }),
              uuid,
            ),
          label ?? "应用智能建议",
        );
      },

      copyFaceParamsToOthers: (faceId) => {
        const state = get();
        const params = selectActiveParams(state);
        const source = findFaceBeauty(params, faceId);
        if (!source) return;
        const result = selectActiveFaces(state);
        const targetIds = (result?.faces ?? []).map((face) => face.id);
        if (targetIds.length <= 1) {
          get().notify("info", "当前照片只有一张人脸");
          return;
        }
        apply(
          (current) => ({
            ...current,
            faces: current.faces.map((face) =>
              targetIds.includes(face.faceId)
                ? { ...face, beauty: { ...source.beauty } }
                : face,
            ),
          }),
          "复制人脸参数",
        );
        get().notify("success", "已把当前人脸参数复制到其他人物");
      },

      updateManualMask: (updater, label, coalesceKey) =>
        apply(
          (current) => ({ ...current, manualMask: updater(current.manualMask) }),
          label,
          coalesceKey,
        ),

      appendMaskStroke: (stroke) =>
        apply(
          (current) => ({
            ...current,
            manualMask: {
              ...current.manualMask,
              enabled: true,
              strokes: [...current.manualMask.strokes, stroke],
            },
          }),
          "手动蒙版笔触",
        ),

      undoMaskStroke: () =>
        apply(
          (current) => ({
            ...current,
            manualMask: {
              ...current.manualMask,
              strokes: current.manualMask.strokes.slice(0, -1),
            },
          }),
          "撤销笔触",
        ),

      clearMaskStrokes: () =>
        apply(
          (current) => ({
            ...current,
            manualMask: { ...current.manualMask, strokes: [] },
          }),
          "恢复自动蒙版",
        ),

      addRepairPoint: (x, y, radius) =>
        apply(
          (current) => ({
            ...current,
            repairPoints: [...current.repairPoints, { x, y, radius }].slice(-200),
          }),
          "添加修复点",
        ),

      undoRepairPoint: () =>
        apply(
          (current) => ({
            ...current,
            repairPoints: current.repairPoints.slice(0, -1),
          }),
          "撤销修复点",
        ),

      clearRepairPoints: () =>
        apply(
          (current) => ({ ...current, repairPoints: [] }),
          "清除修复点",
        ),

      setMaskVisible: (visible) => set({ maskVisible: visible }),
      setMaskPreview: (preview) =>
        set({ maskPreview: preview, maskStatus: preview ? "ready" : "idle" }),
      setMaskStatus: (status) => set({ maskStatus: status }),
      setMaskError: (message) => set({ maskStatus: "error", maskError: message }),
      setBrushMode: (mode) => set({ brushMode: mode }),
      setBrushRadius: (radius) => set({ brushRadius: clamp(radius, 0.004, 0.2) }),

      setSubjectBrush: (kind) =>
        set({
          subjectBrush: kind,
          warpTool: "off",
          bodyTool: "off",
          brushMode: "off",
        }),
      setSubjectBrushRadius: (radius) => set({ subjectBrushRadius: clamp(radius, 0.002, 0.5) }),
      setSubjectBrushHardness: (value) => set({ subjectBrushHardness: clamp(value, 0, 100) }),
      setSubjectBrushStrength: (value) => set({ subjectBrushStrength: clamp(value, 0, 100) }),
      setSubjectMaskView: (view) => set({ subjectMaskView: view }),
      setShowSubjectMask: (value) => set({ showSubjectMask: value }),
      setSubjectMaskTarget: (target) => set({ subjectMaskTarget: target }),
      updateSubjectMask: (updater, label, coalesceKey) =>
        apply(
          (current) => ({ ...current, subjectMask: updater(current.subjectMask) }),
          label,
          coalesceKey,
        ),
      appendSubjectMaskStroke: (stroke) => {
        const state = get();
        if (state.subjectMaskTarget === "subject") {
          apply(
            (current) =>
              withBodyAdjust(current, state.bodySubjectId, (entry) => ({
                ...entry,
                maskStrokes: [...entry.maskStrokes, stroke].slice(-400),
              })),
            "人物独立蒙版笔触",
          );
          return;
        }
        apply(
          (current) => ({
            ...current,
            subjectMask: {
              ...current.subjectMask,
              enabled: true,
              strokes: [...current.subjectMask.strokes, stroke].slice(-400),
            },
          }),
          "人物蒙版笔触",
        );
      },
      undoSubjectMaskStroke: () => {
        const state = get();
        if (state.subjectMaskTarget === "subject") {
          apply(
            (current) =>
              withBodyAdjust(current, state.bodySubjectId, (entry) => ({
                ...entry,
                maskStrokes: entry.maskStrokes.slice(0, -1),
              })),
            "撤销人物独立蒙版笔触",
          );
          return;
        }
        apply(
          (current) => ({
            ...current,
            subjectMask: { ...current.subjectMask, strokes: current.subjectMask.strokes.slice(0, -1) },
          }),
          "撤销人物蒙版笔触",
        );
      },
      clearSubjectMask: () =>
        apply(
          (current) => ({
            ...current,
            subjectMask: {
              ...current.subjectMask,
              enabled: false,
              strokes: [],
              invert: false,
            },
          }),
          "清除人物蒙版",
        ),
      setSubjectMaskEnabled: (enabled) =>
        apply(
          (current) => ({ ...current, subjectMask: { ...current.subjectMask, enabled } }),
          enabled ? "启用人物蒙版" : "停用人物蒙版",
        ),
      setSubjectMaskPreview: (preview) =>
        set({ subjectMaskPreview: preview, subjectMaskStatus: preview ? "ready" : "idle" }),
      setSubjectMaskStatus: (status) => set({ subjectMaskStatus: status }),
      setSubjectMaskError: (message) =>
        set({ subjectMaskStatus: "error", subjectMaskError: message }),
      setSegmentationCapability: (capability) =>
        set({ segmentationCapability: capability }),

      setBodyTool: (tool) =>
        set({
          bodyTool: tool,
          warpTool: "off",
          subjectBrush: "off",
          brushMode: "off",
        }),
      setBodyRadius: (radius) => set({ bodyRadius: clamp(radius, 0.004, 0.25) }),
      setBodyStrength: (value) => set({ bodyStrength: clamp(value, 0, 100) }),
      setBodyFeather: (value) => set({ bodyFeather: clamp(value, 0, 100) }),
      setBodyAnchorRadius: (radius) => set({ bodyAnchorRadius: clamp(radius, 0.02, 0.5) }),
      setBodySubjectId: (subjectId) =>
        set({ bodySubjectId: subjectId.trim() ? subjectId : "subject-1" }),
      setBodyCapability: (capability) => set({ bodyCapability: capability }),
      setShowBodyAnchors: (value) => set({ showBodyAnchors: value }),
      updateBodyShape: (key, value) => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({
              ...entry,
              shape: { ...entry.shape, [key]: value },
            })),
          `身材 · ${key}`,
          `body:${state.bodySubjectId}:${key}`,
        );
      },
      updateBody: (updater, label, coalesceKey) => {
        const state = get();
        apply(
          (current) => withBodyAdjust(current, state.bodySubjectId, updater),
          label,
          coalesceKey,
        );
      },
      addBodyAnchor: (anchor) => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({
              ...entry,
              anchors: [...entry.anchors, anchor].slice(-200),
            })),
          `添加锚点 · ${anchor.part}`,
        );
      },
      addBodyAnchorPresets: (presets) => {
        const state = get();
        if (presets.length === 0) return;
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => {
              const anchors = [...entry.anchors];
              for (const preset of presets) {
                if (anchors.some((anchor) => anchor.part === preset.part)) continue;
                anchors.push({
                  ...defaultBodyAnchor(preset.part),
                  x: clamp(preset.x, 0, 1),
                  y: clamp(preset.y, 0, 1),
                  radius: state.bodyAnchorRadius,
                });
              }
              return { ...entry, anchors: anchors.slice(-200) };
            }),
          "添加锚点建议",
        );
      },
      updateBodyAnchor: (index, patch) => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({
              ...entry,
              anchors: entry.anchors.map((anchor, i) =>
                i === index ? { ...anchor, ...patch } : anchor,
              ),
            })),
          "编辑锚点",
        );
      },
      removeBodyAnchor: (index) => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({
              ...entry,
              anchors: entry.anchors.filter((_, i) => i !== index),
            })),
          "删除锚点",
        );
      },
      lockBodyAnchor: (index, locked) => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({
              ...entry,
              anchors: entry.anchors.map((anchor, i) => (i === index ? { ...anchor, locked } : anchor)),
            })),
          locked ? "锁定锚点" : "解锁锚点",
        );
      },
      clearBodyAnchors: () => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({ ...entry, anchors: [] })),
          "清除锚点",
        );
      },
      appendBodyStroke: (stroke) => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({
              ...entry,
              strokes: [...entry.strokes, stroke].slice(-400),
            })),
          "身材推拉笔触",
        );
      },
      undoBodyStroke: () => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({
              ...entry,
              strokes: entry.strokes.slice(0, -1),
            })),
          "撤销身材笔触",
        );
      },
      clearBodyStrokes: () => {
        const state = get();
        apply(
          (current) =>
            withBodyAdjust(current, state.bodySubjectId, (entry) => ({ ...entry, strokes: [] })),
          "清除身材笔触",
        );
      },
      resetBodyAdjust: () => {
        const state = get();
        apply(
          (current) => ({
            ...current,
            body: current.body.filter((entry) => entry.subjectId !== state.bodySubjectId),
          }),
          "重置身材",
        );
      },
      resetBackground: () =>
        apply(
          (current) => ({ ...current, background: defaultBackground() }),
          "重置背景",
        ),
      setBackgroundImage: (info) =>
        apply(
          (current) => ({
            ...current,
            background: info
              ? {
                  ...current.background,
                  enabled: true,
                  mode: "image",
                  imagePath: info.path,
                }
              : { ...current.background, mode: current.background.imagePath ? "image" : "original" },
          }),
          info ? "选择背景图片" : "清除背景图片",
        ),
      updateBackground: (updater, label, coalesceKey) =>
        apply(
          (current) => ({ ...current, background: updater(current.background) }),
          label,
          coalesceKey,
        ),

      setImporting: (value) => set({ importing: value }),
      setExporting: (value) => set({ exporting: value }),
      setDragActive: (value) => set({ dragActive: value }),
      notify: (kind, text) => {
        noticeSeed += 1;
        set({ notice: { id: noticeSeed, kind, text } });
      },
      dismissNotice: (id) => {
        if (get().notice?.id === id) set({ notice: null });
      },
    };
  });
}

/** 批量偏好是机器级设置（见 `batchPrefs.ts`），启动时读取一次，修改时写回。 */
const initialBatchPrefs = loadBatchPrefs();

function persistBatchPrefs(state: EditorState): void {
  saveBatchPrefs({
    outputDir: state.batchOutputDir,
    naming: state.batchNaming,
    startIndex: state.batchStartIndex,
    conflict: state.batchConflict,
    settings: state.batchSettings,
  });
}

export const useEditorStore = createEditorStore();

export const selectActivePhoto = (state: EditorState): PhotoAsset | null =>
  state.photos.find((photo) => photo.id === state.activeId) ?? null;

export const selectActiveParams = (state: EditorState): EditParams =>
  (state.activeId ? state.params[state.activeId] : undefined) ?? DEFAULT_PARAMS;

export const selectCanUndo = (state: EditorState): boolean =>
  Boolean(state.activeId && (state.history[state.activeId]?.past.length ?? 0) > 0);

export const selectCanRedo = (state: EditorState): boolean =>
  Boolean(state.activeId && (state.history[state.activeId]?.future.length ?? 0) > 0);

export const selectActiveFaces = (state: EditorState) =>
  (state.activeId ? state.faces[state.activeId] : undefined) ?? null;

export const selectActiveFace = (state: EditorState) => {
  const result = selectActiveFaces(state);
  if (!result || result.faces.length === 0) return null;
  return result.faces[Math.min(state.activeFace, result.faces.length - 1)] ?? result.faces[0];
};

export const selectActiveBeautyAnalysis = (state: EditorState): BeautyAnalysis | null =>
  (state.activeId ? state.beautyAnalysis[state.activeId] : undefined) ?? null;

/** 当前照片的整图分析缓存（⑤⑥ 的方向与幅度）。 */
export const selectActiveSlimReport = (state: EditorState): SlimReport | null =>
  (state.activeId ? state.slimReports[state.activeId] : undefined) ?? null;

/** 当前选中人脸的参数条目；尚未同步时返回 null。 */
export const selectActiveFaceBeauty = (state: EditorState) => {
  const face = selectActiveFace(state);
  if (!face) return null;
  return findFaceBeauty(selectActiveParams(state), face.id) ?? null;
};

/** 当前编辑人物的身材参数条目；没有时返回 null。 */
export const selectActiveBodyAdjust = (state: EditorState) =>
  findBodyAdjust(selectActiveParams(state), state.bodySubjectId) ?? null;

/**
 * 效果图 URL。
 *
 * - 参数归零：直接用原图，省一次后端渲染；
 * - 放大到 100% 以上：即使参数归零，也要用预览器为高清请求回来的 3200px 结果，
 *   否则「实际像素」看到的仍是 1800px 的模糊预览（高清请求白跑）；
 * - 「查看原图」锁定或按住空格时返回 null：画布只显示底图，
 *   切换在任何缩放比例下都走同一条路径，不会出现「一半原图一半效果」。
 */
export function selectEffectUrl(state: EditorState): string | null {
  const photo = selectActivePhoto(state);
  if (!photo) return null;
  // 与按钮/空格共用的同一份判定：两条入口状态永远一致。
  if (state.originalPinned || state.holdOriginal) return null;
  const params = selectActiveParams(state);
  const detailed = state.zoom >= DETAIL_ZOOM_THRESHOLD;
  if (isNeutral(params)) {
    if (!detailed) return photo.previewUrl;
    return state.renderedPreviews[photo.id]?.url ?? photo.previewUrl;
  }
  return state.renderedPreviews[photo.id]?.url ?? photo.previewUrl;
}

/** 「查看原图」按钮是否可用（无照片/无修改时为 false，UI 用同一份判定）。 */
export function selectOriginalView(state: EditorState) {
  const photo = selectActivePhoto(state);
  return resolveOriginalView({
    hasPhoto: Boolean(photo),
    paramsNeutral: photo ? isNeutral(selectActiveParams(state)) : true,
    pinned: state.originalPinned,
    holdOriginal: state.holdOriginal,
    retouchApplied: Boolean(state.activeId && state.oneClick.applied?.photoId === state.activeId),
    hasBaseline: Boolean(state.activeId && state.retouchBaseline[state.activeId]),
  });
}
