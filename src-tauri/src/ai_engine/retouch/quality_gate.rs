//! 阶段 3：过度平滑检测 + 局部纹理恢复（局部降级）。
//!
//! 任务书要求：质量检测必须可触发；发现过度平滑时必须**只降低问题区域的强度并
//! 重新融合**，而不是整张图一起变弱或只在测试里报个数。
//!
//! 本模块不按固定方块判断（方块会在边界留下硬接缝），而是构造一张**连续**的
//! 「纹理恢复图」：
//! 1. 分别计算处理前 / 处理后的局部高频能量 `e_before`、`e_after`
//!    （`|luma - 3×3 均值|` 再做 10×10 均值，尺度对应毛孔/细纹）；
//! 2. `ratio = e_after / e_before`；ratio 越低说明该处被抹得越狠；
//! 3. 只有「原本有纹理（`e_before > 0.010`）且皮肤占比高（alpha > 0.5）」的像素
//!    才允许恢复，避免把看起来光滑的高光/五官边缘当成问题区；
//! 4. 恢复量 `recovery = loss × 0.5`，调用方按
//!    `out = orig + (processed - orig) × (1 - recovery)` 把一半差分还原回原图
//!    （恢复图本身用 24×24 均值平滑，保证不会出现块状接缝）。
//!
//! 语义边界：这是「兜底降级」，只处理算法自身造成的非预期抹平；
//! 自适应衰减（`adaptive.rs`）负责「该磨的多磨、不该磨的少磨」，两者互补。

use crate::ai_engine::retouch::filter::box_mean;
use crate::error::AppResult;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::color::smoothstep;

/// 纹理恢复参数（可测试、可文档化）。
#[derive(Debug, Clone, Copy)]
pub struct RecoveryOptions {
    /// 局部能量窗口半径（像素）。
    pub energy_radius: u32,
    /// 高频提取半径（`|luma - box(luma, r)|`）。
    pub detail_radius: u32,
    /// 只处理原本有纹理的像素：`e_before` 低于该值不恢复。
    pub min_texture: f32,
    /// 只处理皮肤占比高的像素。
    pub min_skin: f32,
    /// 恢复图平滑半径（像素）：保证连续无接缝。
    pub smooth_radius: u32,
    /// 恢复量的上限比例（0..1）。0.5 = 最多还原一半差分。
    pub max_recovery: f32,
}

impl Default for RecoveryOptions {
    fn default() -> Self {
        Self {
            energy_radius: 10,
            detail_radius: 3,
            min_texture: 0.010,
            min_skin: 0.5,
            smooth_radius: 24,
            max_recovery: 0.5,
        }
    }
}

/// 局部纹理恢复的统计（进质量报告，便于验收）。
#[derive(Debug, Clone, Copy, Default)]
pub struct RecoveryStats {
    /// 被恢复的像素数（recovery > 0.01）。
    pub recovered_pixels: usize,
    /// 恢复量的平均、最大值。
    pub mean_recovery: f32,
    pub max_recovery: f32,
    /// 被恢复像素的平均高频损失比（1 - ratio；越大说明抹得越狠）。
    pub mean_loss_ratio: f32,
}

fn luma_plane(rgb: &[f32], n: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(0.299 * rgb[i * 3] + 0.587 * rgb[i * 3 + 1] + 0.114 * rgb[i * 3 + 2]);
    }
    out
}

/// 计算每像素纹理恢复图（0..max_recovery）。
pub fn build_texture_recovery(
    orig_rgb: &[f32],
    processed_rgb: &[f32],
    skin_w: &[f32],
    width: u32,
    height: u32,
    cancel: &CancelToken,
) -> AppResult<(Vec<f32>, RecoveryStats)> {
    let opts = RecoveryOptions::default();
    let n = (width * height) as usize;
    if orig_rgb.len() != n * 3 || processed_rgb.len() != n * 3 || skin_w.len() != n || n == 0 {
        return Err(crate::error::AppError::Unsupported(
            "纹理恢复输入尺寸不一致".into(),
        ));
    }
    cancel.check()?;
    let before = luma_plane(orig_rgb, n);
    let after = luma_plane(processed_rgb, n);

    // 高频能量（两尺度：3×3 细节 → 10×10 局部平均）
    let before_smooth = box_mean(&before, width, height, opts.detail_radius);
    let after_smooth = box_mean(&after, width, height, opts.detail_radius);
    let mut hp_before = vec![0f32; n];
    let mut hp_after = vec![0f32; n];
    for i in 0..n {
        hp_before[i] = (before[i] - before_smooth[i]).abs();
        hp_after[i] = (after[i] - after_smooth[i]).abs();
    }
    let e_before = box_mean(&hp_before, width, height, opts.energy_radius);
    let e_after = box_mean(&hp_after, width, height, opts.energy_radius);

    // 损失图：ratio 越低 → 抹得越狠
    let mut recovery = vec![0f32; n];
    let mut stats = RecoveryStats::default();
    let mut sum = 0.0f64;
    let mut sum_loss = 0.0f64;
    let mut count = 0usize;
    for i in 0..n {
        if i % (width.max(1) as usize) == 0 {
            cancel.check()?;
        }
        if skin_w[i] < opts.min_skin || e_before[i] < opts.min_texture {
            continue;
        }
        let ratio = e_after[i] / e_before[i].max(1e-5);
        // ratio ≥ 0.55 视为正常（磨皮本来就会降一部分纹理）；< 0.25 视为严重抹平。
        // 注意 smoothstep 的两个边界必须递增：用 1 - smoothstep(低, 高, ratio) 表示「越低越严重」。
        let loss = 1.0 - smoothstep(0.25, 0.55, ratio);
        if loss <= 0.01 {
            continue;
        }
        let r = loss * opts.max_recovery;
        recovery[i] = r;
        sum += r as f64;
        sum_loss += (1.0 - ratio) as f64;
        count += 1;
        stats.max_recovery = stats.max_recovery.max(r);
    }
    if count > 0 {
        stats.recovered_pixels = count;
        stats.mean_recovery = (sum / count as f64) as f32;
        stats.mean_loss_ratio = (sum_loss / count as f64) as f32;
    }
    // 先按「原本有纹理」做连续加权（避免恢复量扩散到干净皮肤），
    // 再平滑恢复图：保证连续、不产生方块接缝。
    for i in 0..n {
        recovery[i] *= smoothstep(opts.min_texture * 0.6, opts.min_texture * 1.4, e_before[i]);
    }
    let recovery = box_mean(&recovery, width, height, opts.smooth_radius);
    Ok((recovery, stats))
}

/// 把恢复图施加到处理后 RGB（原地）：
/// `out = orig + (processed - orig) × (1 - recovery)`。
pub fn apply_texture_recovery(orig_rgb: &[f32], processed_rgb: &mut [f32], recovery: &[f32]) {
    for i in 0..recovery.len() {
        let r = recovery[i].clamp(0.0, 1.0);
        if r <= 0.001 {
            continue;
        }
        let keep = 1.0 - r;
        for c in 0..3 {
            let idx = i * 3 + c;
            processed_rgb[idx] =
                (orig_rgb[idx] + (processed_rgb[idx] - orig_rgb[idx]) * keep).clamp(0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luma_to_rgb(l: &[f32]) -> Vec<f32> {
        l.iter().flat_map(|v| [*v, *v, *v]).collect()
    }

    /// 右半被抹平、原本有纹理 → 该处恢复量明显高；左半干净 → 不恢复。
    #[test]
    fn recovers_flattened_texture_only() {
        let (w, h) = (120u32, 120u32);
        let n = (w * h) as usize;
        let mut orig = vec![0.5f32; n];
        let mut flat = vec![0.5f32; n];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if x >= w / 2 {
                    // 原始有 2px 周期纹理；处理后完全抹平
                    let checker = ((x / 2 + y / 2) % 2) as f32;
                    orig[i] = 0.5 + (checker - 0.5) * 0.09;
                    flat[i] = 0.5;
                }
            }
        }
        let skin = vec![1f32; n];
        let (recovery, stats) = build_texture_recovery(
            &luma_to_rgb(&orig),
            &luma_to_rgb(&flat),
            &skin,
            w,
            h,
            &CancelToken::default(),
        )
        .unwrap();
        let right: f32 = (0..n)
            .filter(|i| (*i as u32 % w) >= w / 2)
            .map(|i| recovery[i])
            .sum::<f32>()
            / (n / 2) as f32;
        let left_clean: f32 = (0..n)
            .filter(|i| ((*i as u32) % w) < w / 4)
            .map(|i| recovery[i])
            .sum::<f32>()
            / (n / 4) as f32;
        assert!(right > 0.15, "被抹平的纹理区应恢复 right={right}");
        assert!(left_clean < 0.02, "干净区不应恢复 left_clean={left_clean}");
        assert!(stats.recovered_pixels > 0 && stats.mean_loss_ratio > 0.5);
    }

    /// 正常磨皮（纹理只掉 30%）不应触发恢复。
    #[test]
    fn normal_smoothing_does_not_trigger() {
        let (w, h) = (80u32, 80u32);
        let n = (w * h) as usize;
        let mut orig = vec![0.5f32; n];
        let mut after = vec![0.5f32; n];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let checker = ((x / 2 + y / 2) % 2) as f32;
                orig[i] = 0.5 + (checker - 0.5) * 0.09;
                after[i] = 0.5 + (checker - 0.5) * 0.09 * 0.70; // 保留 70%
            }
        }
        let skin = vec![1f32; n];
        let (recovery, stats) = build_texture_recovery(
            &luma_to_rgb(&orig),
            &luma_to_rgb(&after),
            &skin,
            w,
            h,
            &CancelToken::default(),
        )
        .unwrap();
        let max = recovery.iter().cloned().fold(0f32, f32::max);
        assert!(max < 0.05, "正常磨皮不应触发恢复 max={max}");
        assert_eq!(stats.recovered_pixels, 0);
    }

    /// 恢复图必须连续（不能出现块状接缝）。
    #[test]
    fn recovery_map_is_continuous() {
        let (w, h) = (100u32, 100u32);
        let n = (w * h) as usize;
        let mut orig = vec![0.5f32; n];
        let mut flat = vec![0.5f32; n];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if (40..60).contains(&x) {
                    let checker = ((x / 2 + y / 2) % 2) as f32;
                    orig[i] = 0.5 + (checker - 0.5) * 0.09;
                    flat[i] = 0.5;
                } else {
                    orig[i] = 0.5;
                }
            }
        }
        let skin = vec![1f32; n];
        let (recovery, _) = build_texture_recovery(
            &luma_to_rgb(&orig),
            &luma_to_rgb(&flat),
            &skin,
            w,
            h,
            &CancelToken::default(),
        )
        .unwrap();
        let mut max_step = 0f32;
        for y in 0..h {
            for x in 1..w {
                let i = (y * w + x) as usize;
                max_step = max_step.max((recovery[i] - recovery[i - 1]).abs());
            }
        }
        assert!(max_step < 0.08, "恢复图不应有硬接缝 max_step={max_step}");
    }
}
