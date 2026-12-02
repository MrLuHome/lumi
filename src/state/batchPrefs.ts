import type { ConflictPolicy } from "../types";
import { DEFAULT_EXPORT, type ExportSettings } from "./params";

/**
 * 批量处理偏好（输出目录、命名、起始序号、冲突策略、导出设置）。
 *
 * 这些设置与「当前项目」无关，属于机器级偏好，因此单独持久化到
 * `localStorage`（键 `lumi.batchPrefs.v1`），不写进项目文件、不进撤销栈。
 * 读取时逐字段校验：损坏/旧版本数据回退默认值，绝不因缓存坏数据而阻塞批量流程。
 */
export interface BatchPrefs {
  outputDir: string;
  naming: string;
  startIndex: number;
  conflict: ConflictPolicy;
  settings: ExportSettings;
}

export const BATCH_PREFS_KEY = "lumi.batchPrefs.v1";

export const DEFAULT_BATCH_PREFS: BatchPrefs = {
  outputDir: "",
  naming: "{name}-lumi",
  startIndex: 1,
  conflict: "skip",
  settings: { ...DEFAULT_EXPORT },
};

type StorageLike = {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
};

function defaultStorage(): StorageLike | null {
  try {
    const candidate = (globalThis as { localStorage?: StorageLike }).localStorage;
    return candidate ?? null;
  } catch {
    // 隐私模式等场景访问 localStorage 可能抛异常：批量偏好退化为内存默认值。
    return null;
  }
}

const CONFLICT_POLICIES: ConflictPolicy[] = ["skip", "rename", "overwrite"];
const EXPORT_FORMATS = ["jpeg", "png", "webp"] as const;

function toNumber(value: unknown, fallback: number, min: number, max: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, value));
}

function toStringOr(value: unknown, fallback: string): string {
  return typeof value === "string" ? value : fallback;
}

/** 把任意（可能损坏的）JSON 值归一成合法偏好；不做任何「保留未知字段」的宽容处理。 */
export function normalizeBatchPrefs(raw: unknown): BatchPrefs {
  const record = (raw !== null && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const rawSettings = (record.settings !== null && typeof record.settings === "object"
    ? record.settings
    : {}) as Record<string, unknown>;
  const format = EXPORT_FORMATS.includes(rawSettings.format as (typeof EXPORT_FORMATS)[number])
    ? (rawSettings.format as (typeof EXPORT_FORMATS)[number])
    : DEFAULT_EXPORT.format;
  return {
    outputDir: toStringOr(record.outputDir, DEFAULT_BATCH_PREFS.outputDir),
    naming: toStringOr(record.naming, DEFAULT_BATCH_PREFS.naming) || DEFAULT_BATCH_PREFS.naming,
    startIndex: Math.round(toNumber(record.startIndex, DEFAULT_BATCH_PREFS.startIndex, 1, 99999)),
    conflict: CONFLICT_POLICIES.includes(record.conflict as ConflictPolicy)
      ? (record.conflict as ConflictPolicy)
      : DEFAULT_BATCH_PREFS.conflict,
    settings: {
      format,
      quality: Math.round(toNumber(rawSettings.quality, DEFAULT_EXPORT.quality, 1, 100)),
    },
  };
}

export function loadBatchPrefs(store: StorageLike | null = defaultStorage()): BatchPrefs {
  if (!store) return { ...DEFAULT_BATCH_PREFS, settings: { ...DEFAULT_EXPORT } };
  try {
    const text = store.getItem(BATCH_PREFS_KEY);
    if (!text) return { ...DEFAULT_BATCH_PREFS, settings: { ...DEFAULT_EXPORT } };
    return normalizeBatchPrefs(JSON.parse(text));
  } catch {
    return { ...DEFAULT_BATCH_PREFS, settings: { ...DEFAULT_EXPORT } };
  }
}

/** 保存偏好；失败（配额/隐私模式）静默忽略，批量功能本身不依赖持久化。 */
export function saveBatchPrefs(prefs: BatchPrefs, store: StorageLike | null = defaultStorage()): void {
  if (!store) return;
  try {
    store.setItem(BATCH_PREFS_KEY, JSON.stringify(normalizeBatchPrefs(prefs)));
  } catch {
    /* 忽略持久化失败 */
  }
}
