/**
 * 批量处理开始前的预检摘要（只做提示，不影响导出）。
 *
 * 数据全部来自已导入照片的元数据（宽高/文件大小），不重新解码；
 * 大图阈值与 Rust 侧 `image_engine::memory` 一致（64B/像素、2GiB），
 * 这里只用来提前告诉用户「这一批里有多少张会很慢/吃内存」。
 */

export interface BatchEstimateInput {
  width: number;
  height: number;
  fileSize: number;
}

export interface BatchEstimate {
  /** 选中张数。 */
  count: number;
  /** 源文件总字节。 */
  sourceBytes: number;
  /** 总像素数。 */
  totalPixels: number;
  /** 预计单张峰值内存 ≥2GiB 的张数（约 33.5MP 起）。 */
  largeCount: number;
  /** 本批中最大的单张像素数。 */
  largestPixels: number;
}

/** 与 Rust `image_engine::memory::ESTIMATED_BYTES_PER_PIXEL` 保持一致。 */
export const BYTES_PER_PIXEL_ESTIMATE = 64;
/** 与 Rust `image_engine::memory::MEMORY_WARN_BYTES` 保持一致。 */
export const MEMORY_WARN_BYTES = 2 * 1024 ** 3;

export function estimatePeakBytes(width: number, height: number): number {
  if (!Number.isFinite(width) || !Number.isFinite(height)) return 0;
  return Math.max(0, Math.round(width * height)) * BYTES_PER_PIXEL_ESTIMATE;
}

export function estimateBatch(items: BatchEstimateInput[]): BatchEstimate {
  let sourceBytes = 0;
  let totalPixels = 0;
  let largeCount = 0;
  let largestPixels = 0;
  for (const item of items) {
    const pixels = Math.max(0, Math.round(item.width * item.height));
    sourceBytes += Math.max(0, Math.round(item.fileSize));
    totalPixels += pixels;
    largestPixels = Math.max(largestPixels, pixels);
    if (pixels * BYTES_PER_PIXEL_ESTIMATE >= MEMORY_WARN_BYTES) largeCount += 1;
  }
  return { count: items.length, sourceBytes, totalPixels, largeCount, largestPixels };
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${Math.round(bytes)} B`;
}

export function formatMegapixels(pixels: number): string {
  if (!Number.isFinite(pixels) || pixels <= 0) return "0MP";
  return `${(pixels / 1_000_000).toFixed(1)}MP`;
}

/** 批量开始按钮旁的一行摘要；空选择返回空串。 */
export function batchEstimateLabel(estimate: BatchEstimate): string {
  if (estimate.count === 0) return "";
  const parts = [
    `${estimate.count} 张`,
    `源 ${formatBytes(estimate.sourceBytes)}`,
    `合计 ${formatMegapixels(estimate.totalPixels)}`,
  ];
  if (estimate.largeCount > 0) {
    const perImageGb = (estimate.largestPixels * BYTES_PER_PIXEL_ESTIMATE) / 1024 ** 3;
    parts.push(
      `其中 ${estimate.largeCount} 张约 ${formatMegapixels(estimate.largestPixels)}+（单张导出预计峰值内存约 ${perImageGb.toFixed(1)}GB，会较慢）`,
    );
  }
  return parts.join(" · ");
}
