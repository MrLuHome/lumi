import { describe, expect, it } from "vitest";
import {
  BATCH_PREFS_KEY,
  DEFAULT_BATCH_PREFS,
  loadBatchPrefs,
  normalizeBatchPrefs,
  saveBatchPrefs,
  type BatchPrefs,
} from "./batchPrefs";

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value);
    },
    removeItem: (key: string) => {
      data.delete(key);
    },
  };
}

describe("batchPrefs", () => {
  it("empty or broken cache falls back to defaults", () => {
    expect(loadBatchPrefs(memoryStorage())).toEqual(DEFAULT_BATCH_PREFS);
    expect(loadBatchPrefs(memoryStorage({ [BATCH_PREFS_KEY]: "{not json" }))).toEqual(
      DEFAULT_BATCH_PREFS,
    );
    expect(loadBatchPrefs(null)).toEqual(DEFAULT_BATCH_PREFS);
  });

  it("round-trips a valid preference object", () => {
    const storage = memoryStorage();
    const prefs: BatchPrefs = {
      outputDir: "/Users/lu/Exports",
      naming: "{name}-edit",
      startIndex: 12,
      conflict: "rename",
      settings: { format: "png", quality: 88 },
    };
    saveBatchPrefs(prefs, storage);
    expect(loadBatchPrefs(storage)).toEqual(prefs);
  });

  it("clamps and rejects illegal fields instead of trusting cache", () => {
    const normalized = normalizeBatchPrefs({
      outputDir: 42,
      naming: "",
      startIndex: -8,
      conflict: "delete-everything",
      settings: { format: "exe", quality: 400 },
    });
    expect(normalized.outputDir).toBe(DEFAULT_BATCH_PREFS.outputDir);
    expect(normalized.naming).toBe(DEFAULT_BATCH_PREFS.naming);
    expect(normalized.startIndex).toBe(1);
    expect(normalized.conflict).toBe("skip");
    expect(normalized.settings.format).toBe("jpeg");
    expect(normalized.settings.quality).toBe(100);
  });

  it("keeps webp/png/jpeg formats and bounded quality", () => {
    expect(normalizeBatchPrefs({ settings: { format: "webp" } }).settings.format).toBe("webp");
    expect(normalizeBatchPrefs({ settings: { quality: 0 } }).settings.quality).toBe(1);
    expect(normalizeBatchPrefs({ startIndex: 3.6 }).startIndex).toBe(4);
  });

  it("save is safe when storage throws", () => {
    const storage = {
      getItem: () => null,
      setItem: () => {
        throw new Error("quota");
      },
      removeItem: () => {},
    };
    expect(() => saveBatchPrefs(DEFAULT_BATCH_PREFS, storage)).not.toThrow();
  });
});
