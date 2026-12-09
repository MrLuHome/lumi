import {
  analyzeBeauty,
  analyzeRetouch,
  applyRetouchSuggestions,
  bodyAnchorPresets,
  bodyCapability,
  detectFaces,
  faceModelStatus,
  planBodyShape,
  planFaceShape,
  previewSkinMask,
  previewSubjectMask,
  reshapeCapability,
  restoreFaces,
  skinModelStatus,
  subscribeBeautyProgress,
  subscribeFaceProgress,
} from "../lib/backend";
import type {
  AnalysisResponse,
  AppliedSuggestions,
  BeautyAnalysis,
  BeautyProgress,
  BodyAnchorPreset,
  BodyCapability,
  BodyShapePlan,
  DetectedFace,
  EditParams,
  FaceDetectionResult,
  FaceModelStatus,
  FaceProgress,
  FaceRestoreResult,
  FaceShapePlan,
  MaskPreview,
  ProjectFaceRecord,
  ReshapeCapability,
  RetouchMode,
  RetouchSuggestion,
  SkinModelStatus,
  SubjectMaskParams,
  SubjectMaskPreview,
} from "../types";

export type ShapePlanStyle = "natural" | "refined" | "advanced";

export const AIService = {
  faceModelStatus: (): Promise<FaceModelStatus> => faceModelStatus(),
  skinModelStatus: (): Promise<SkinModelStatus> => skinModelStatus(),
  reshapeCapability: (): Promise<ReshapeCapability> => reshapeCapability(),
  bodyCapability: (): Promise<BodyCapability> => bodyCapability(),

  detectFaces: (path: string): Promise<FaceDetectionResult> => detectFaces(path),
  restoreFaces: (
    path: string,
    records: ProjectFaceRecord[],
  ): Promise<FaceRestoreResult> => restoreFaces(path, records),
  analyzeBeauty: (path: string): Promise<BeautyAnalysis> => analyzeBeauty(path),
  analyzeRetouch: (
    path: string,
    params: EditParams,
    mode: RetouchMode,
  ): Promise<AnalysisResponse> => analyzeRetouch(path, params, mode),
  applyRetouchSuggestions: (
    path: string,
    params: EditParams,
    suggestions: RetouchSuggestion[],
  ): Promise<AppliedSuggestions> =>
    applyRetouchSuggestions(path, params, suggestions),

  planFaceShape: (
    face: DetectedFace,
    imageWidth: number,
    imageHeight: number,
    style: ShapePlanStyle,
    strength: number,
  ): Promise<FaceShapePlan> =>
    planFaceShape(face, imageWidth, imageHeight, style, strength),
  planBodyShape: (
    path: string,
    mask: SubjectMaskParams,
    subjectId: string,
    style: ShapePlanStyle,
    strength: number,
    composition?: { faceCount: number; maxFaceHeightRatio: number },
  ): Promise<BodyShapePlan> =>
    planBodyShape(path, mask, subjectId, style, strength, composition),
  bodyAnchorPresets: (
    path: string,
    subjectMask: SubjectMaskParams,
  ): Promise<BodyAnchorPreset[]> => bodyAnchorPresets(path, subjectMask),

  previewSkinMask: (path: string, params: EditParams): Promise<MaskPreview> =>
    previewSkinMask(path, params),
  previewSubjectMask: (
    path: string,
    subjectMask: SubjectMaskParams,
  ): Promise<SubjectMaskPreview> => previewSubjectMask(path, subjectMask),

  subscribeFaceProgress: (handler: (progress: FaceProgress) => void) =>
    subscribeFaceProgress(handler),
  subscribeBeautyProgress: (handler: (progress: BeautyProgress) => void) =>
    subscribeBeautyProgress(handler),
};
