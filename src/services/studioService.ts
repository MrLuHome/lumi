import {
  applyPresetToPhoto,
  autoWhiteBalance,
  batchCancelAll,
  batchPause,
  batchResume,
  batchRetryFailed,
  batchStart,
  batchStatus,
  colorStatus,
  gpuStatus,
  listPresets,
  modelLoad,
  modelRegistrySnapshot,
  modelUnload,
  pickBatchOutputDir,
  pickLut,
  rawCapabilities,
  rawDevelop,
  rawInfo,
  setComputeBackend,
  suggestColorAdjustments,
} from "../lib/backend";
import type {
  AppliedSuggestions,
  BatchExportRequest,
  BatchSnapshot,
  ColorStatus,
  ColorSuggestion,
  ComputeBackend,
  EditParams,
  GpuStatus,
  PresetList,
  RawCapabilities,
  RawDevelopParams,
  RawDevelopResult,
  RawInfo,
} from "../types";

export const StudioService = {
  // Presets & Color
  listPresets: (): Promise<PresetList> => listPresets(),
  applyPreset: (
    path: string,
    params: EditParams,
    presetId: string,
    strength: number,
  ): Promise<AppliedSuggestions> =>
    applyPresetToPhoto(path, params, presetId, strength),
  suggestColor: (path: string): Promise<ColorSuggestion> =>
    suggestColorAdjustments(path),
  autoWhiteBalance: (path: string): Promise<{ temperature: number; tint: number }> =>
    autoWhiteBalance(path),
  pickLut: (): Promise<{ path: string; name: string } | null> => pickLut(),
  colorStatus: (): Promise<ColorStatus> => colorStatus(),

  // GPU & Models
  gpuStatus: (): Promise<GpuStatus> => gpuStatus(),
  setComputeBackend: (backend: ComputeBackend) => setComputeBackend(backend),
  modelRegistrySnapshot: () => modelRegistrySnapshot(),
  modelLoad: (id: string) => modelLoad(id),
  modelUnload: (id: string) => modelUnload(id),

  // RAW
  rawCapabilities: (): Promise<RawCapabilities> => rawCapabilities(),
  rawInfo: (path: string): Promise<RawInfo> => rawInfo(path),
  rawDevelop: (path: string, params: RawDevelopParams): Promise<RawDevelopResult> =>
    rawDevelop(path, params),

  // Batch
  batchStart: (request: BatchExportRequest): Promise<BatchSnapshot> =>
    batchStart(request),
  batchStatus: (): Promise<BatchSnapshot> => batchStatus(),
  batchPause: (): Promise<BatchSnapshot> => batchPause(),
  batchResume: (): Promise<BatchSnapshot> => batchResume(),
  batchCancelAll: (): Promise<BatchSnapshot> => batchCancelAll(),
  batchRetryFailed: (): Promise<BatchSnapshot> => batchRetryFailed(),
  pickBatchOutputDir: (): Promise<string | null> => pickBatchOutputDir(),
};
