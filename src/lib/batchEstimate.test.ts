import { describe, expect, it } from "vitest";

import {
  batchEstimateLabel,
  estimateBatch,
  estimatePeakBytes,
  formatBytes,
  formatMegapixels,
} from "./batchEstimate";

const photo = (width: number, height: number, fileSize: number) => ({ width, height, fileSize });

describe("批量预检摘要", () => {
  it("空选择返回空摘要", () => {
    const estimate = estimateBatch([]);
    expect(estimate.count).toBe(0);
    expect(batchEstimateLabel(estimate)).toBe("");
  });

  it("汇总张数、源大小与总像素", () => {
    const estimate = estimateBatch([
      photo(6000, 4000, 8 * 1024 * 1024),
      photo(3000, 2000, 3 * 1024 * 1024),
      photo(1600, 1067, 1024 * 1024),
    ]);
    expect(estimate.count).toBe(3);
    expect(estimate.sourceBytes).toBe(12 * 1024 * 1024);
    expect(estimate.totalPixels).toBe(6000 * 4000 + 3000 * 2000 + 1600 * 1067);
    expect(estimate.largeCount).toBe(0);
    expect(formatBytes(estimate.sourceBytes)).toBe("12.0 MB");
    expect(batchEstimateLabel(estimate)).toContain("3 张");
    expect(batchEstimateLabel(estimate)).toContain("源 12.0 MB");
  });

  it("大图单独计数并给出内存提示（阈值与后端一致）", () => {
    const estimate = estimateBatch([photo(7300, 5480, 20 * 1024 * 1024)]);
    expect(estimate.largeCount).toBe(1);
    expect(estimatePeakBytes(7300, 5480)).toBeGreaterThan(2 * 1024 ** 3);
    const label = batchEstimateLabel(estimate);
    expect(label).toContain("1 张约 40.0MP+");
    expect(label).toContain("峰值内存");
  });

  it("24MP 不触发大图提示", () => {
    const estimate = estimateBatch([photo(6000, 4000, 10 * 1024 * 1024)]);
    expect(estimate.largeCount).toBe(0);
    expect(batchEstimateLabel(estimate)).not.toContain("峰值内存");
  });

  it("格式化函数处理边界值", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(999)).toBe("999 B");
    expect(formatBytes(2 * 1024 ** 2)).toBe("2.0 MB");
    expect(formatBytes(2 * 1024 ** 3)).toBe("2.0 GB");
    expect(formatMegapixels(0)).toBe("0MP");
    expect(formatMegapixels(12_000_000)).toBe("12.0MP");
    expect(estimatePeakBytes(Number.NaN, 10)).toBe(0);
  });
});
