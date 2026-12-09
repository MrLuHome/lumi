import {
  cancelRender,
  exportImage,
  importPaths,
  pickImages,
  renderPreview,
  revealInFileManager,
  subscribeRenderProgress,
  subscribeToFileDrop,
  type DragDropHandlers,
} from "../lib/backend";
import type {
  EditParams,
  ExportResult,
  ExportSettings,
  PhotoAsset,
  RawDevelopParams,
  RenderProgress,
  RenderResult,
} from "../types";

export const ImageService = {
  pickImages: (): Promise<PhotoAsset[]> => pickImages(),
  importPaths: (paths: string[]): Promise<PhotoAsset[]> => importPaths(paths),
  renderPreview: (
    path: string,
    params: EditParams,
    requestId: number,
    maxEdge?: number,
    rawParams?: RawDevelopParams | null,
  ): Promise<RenderResult> => renderPreview(path, params, requestId, maxEdge, rawParams),
  cancelRender: (requestId: number): Promise<void> => cancelRender(requestId),
  exportImage: (
    path: string,
    params: EditParams,
    exportSettings: ExportSettings,
    targetPath?: string,
    rawParams?: RawDevelopParams | null,
  ): Promise<ExportResult> =>
    exportImage(path, params, exportSettings, targetPath, rawParams),
  revealInFinder: (path: string): Promise<void> => revealInFileManager(path),
  subscribeRenderProgress: (handler: (progress: RenderProgress) => void) =>
    subscribeRenderProgress(handler),
  subscribeFileDrop: (handlers: DragDropHandlers) => subscribeToFileDrop(handlers),
};
