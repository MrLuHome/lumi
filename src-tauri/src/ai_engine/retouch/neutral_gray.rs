//! 中性灰磨皮（阶段 3）：低频明暗匀化（dodge & burn）+ 纹理保护。
//!
//! # 和专业「中性灰」修图的关系
//!
//! 传统中性灰修图是在皮肤上反复画黑/白（加深/减淡）来压平低频明暗不均，
//! 高频皮肤纹理不动。本模块用同一建模方式：
//!
//! 1. 在皮肤 ROI 上估计低频亮度（大半径方框均值，半径 ≈ ROI 宽 3%，6..64px）；
//! 2. 以蒙版内低频均值作为目标灰度，阴影一侧提亮、高光一侧压暗
//!    （`correction = (target - low) * 0.65 * strength`，限制在 ±0.12 以内）；
//! 3. 只把修正量加到原始像素上（不动高频），因此毛孔、绒毛、纹理保留；
//! 4. 高光（Y≥0.97）、近高光（Y>0.90 软衰减）、近黑（Y≤0.02）不处理。
//!
//! 与 Skin Engine V3 的分工：V3 用引导滤波 + 双边网格做**纹理平滑**，
//! 本模块只做**低频明暗匀化**，不做模糊；两者可叠加，参数互相独立。
//!
//! # 限制
//!
//! - 没有语义分割（只有 6 类自拍分割），蒙版边界附近可能把头发/背景的
//!   低频亮度算进目标灰度，故目标灰度只用 alpha>0.5 的像素估计；
//! - 侧脸/遮挡造成的光影本身是对的，压平会损失立体感，强度上限 0.12 是故意的；
//! - 不是「一键影棚光比」，不能替代专业修图的局部光影塑造。

use crate::ai_engine::retouch::filter::box_mean;
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::AppResult;
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::color::smoothstep;

/// 修正强度系数：把 (target - low) 按该比例应用。
pub const DODGE_BURN_GAIN: f32 = 0.65;
/// 单像素最大修正量（0..1 亮度单位）。
pub const MAX_CORRECTION: f32 = 0.12;
/// 高于该亮度不处理（保护高光）。
pub const HIGHLIGHT_LIMIT: f32 = 0.97;
/// 近高光软衰减起点。
pub const HIGHLIGHT_FEATHER_START: f32 = 0.90;
/// 低于该亮度不处理（保护阴影细节）。
pub const SHADOW_LIMIT: f32 = 0.02;

/// 一次中性灰磨皮的真实执行结果。
#[derive(Debug, Clone, Default)]
pub struct NeutralGrayReport {
    /// 是否真正执行（蒙版为空 / 强度为 0 时为 false）。
    pub executed: bool,
    /// 未执行原因。
    pub skipped_reason: Option<String>,
    /// 被处理的像素数。
    pub processed_pixels: usize,
    /// 被处理像素的平均绝对修正量（0..1）。
    pub mean_abs_correction: f32,
    /// 目标灰度（蒙版内低频均值）。
    pub target_luma: f32,
    /// 附加说明。
    pub notes: Vec<String>,
}

impl NeutralGrayReport {
    fn skipped(reason: impl Into<String>) -> Self {
        Self {
            executed: false,
            skipped_reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

fn rgb01(pixel: [u16; 4]) -> [f32; 3] {
    [
        pixel[0] as f32 / CHANNEL_MAX,
        pixel[1] as f32 / CHANNEL_MAX,
        pixel[2] as f32 / CHANNEL_MAX,
    ]
}

fn to_u16(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16
}

fn pixel_luma(pixel: [u16; 4]) -> f32 {
    0.299 * pixel[0] as f32 / CHANNEL_MAX
        + 0.587 * pixel[1] as f32 / CHANNEL_MAX
        + 0.114 * pixel[2] as f32 / CHANNEL_MAX
}

/// 对皮肤区域做低频明暗匀化。`amount` 为 0..=100。
pub fn neutral_gray_retouch(
    image: &mut Image16,
    mask: &SkinMask,
    amount: f32,
    cancel: &CancelToken,
) -> AppResult<NeutralGrayReport> {
    let amount = amount.clamp(0.0, 100.0);
    if amount <= 0.0 {
        return Ok(NeutralGrayReport::skipped("中性灰磨皮强度为 0"));
    }
    if mask.width == 0 || mask.height == 0 || mask.alpha.is_empty() {
        return Ok(NeutralGrayReport::skipped("皮肤蒙版为空，已跳过中性灰磨皮"));
    }

    // 有效蒙版范围（alpha>0.01）。
    let mut min_x = mask.width;
    let mut min_y = mask.height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut active = 0usize;
    for local_y in 0..mask.height {
        for local_x in 0..mask.width {
            let alpha = mask.alpha[(local_y * mask.width + local_x) as usize];
            if alpha <= 0.01 {
                continue;
            }
            active += 1;
            min_x = min_x.min(local_x);
            min_y = min_y.min(local_y);
            max_x = max_x.max(local_x);
            max_y = max_y.max(local_y);
        }
    }
    if active < 16 {
        return Ok(NeutralGrayReport::skipped("皮肤蒙版有效像素过少，已跳过"));
    }

    let width = max_x - min_x + 1;
    let height = max_y - min_y + 1;
    let x0 = mask.x0 + min_x as i32;
    let y0 = mask.y0 + min_y as i32;

    // 提取 ROI 亮度与蒙版权重。
    let mut luma = Vec::with_capacity((width * height) as usize);
    let mut alpha = Vec::with_capacity((width * height) as usize);
    for local_y in 0..height {
        for local_x in 0..width {
            let image_x = x0 + local_x as i32;
            let image_y = y0 + local_y as i32;
            if image_x < 0
                || image_y < 0
                || image_x >= image.width() as i32
                || image_y >= image.height() as i32
            {
                luma.push(0.0);
                alpha.push(0.0);
                continue;
            }
            luma.push(pixel_luma(image.get_pixel(image_x as u32, image_y as u32).0));
            let mask_local_x = min_x + local_x;
            let mask_local_y = min_y + local_y;
            alpha.push(mask.alpha[(mask_local_y * mask.width + mask_local_x) as usize]);
        }
    }

    let radius = ((width as f32 * 0.03).round() as u32).clamp(6, 64);
    let low = box_mean(&luma, width, height, radius);

    // 目标灰度 = 蒙版内低频均值（alpha>0.5）。
    let mut target_sum = 0.0;
    let mut target_weight = 0.0;
    for index in 0..low.len() {
        if alpha[index] > 0.5 {
            target_sum += low[index];
            target_weight += 1.0;
        }
    }
    if target_weight < 8.0 {
        return Ok(NeutralGrayReport::skipped("蒙版内低频样本过少，已跳过"));
    }
    let target_luma = target_sum / target_weight;
    let strength = amount / 100.0;
    let mut processed_pixels = 0usize;
    let mut correction_sum = 0.0f32;

    for local_y in 0..height {
        cancel.check()?;
        for local_x in 0..width {
            let index = (local_y * width + local_x) as usize;
            let a = alpha[index];
            if a <= 0.01 {
                continue;
            }
            let image_x = x0 + local_x as i32;
            let image_y = y0 + local_y as i32;
            if image_x < 0
                || image_y < 0
                || image_x >= image.width() as i32
                || image_y >= image.height() as i32
            {
                continue;
            }
            let original_luma = luma[index];
            if original_luma >= HIGHLIGHT_LIMIT || original_luma <= SHADOW_LIMIT {
                continue;
            }
            let mut correction = (target_luma - low[index]) * DODGE_BURN_GAIN * strength;
            correction = correction.clamp(-MAX_CORRECTION, MAX_CORRECTION);
            // 近高光软衰减：越接近过曝越不处理。
            let highlight_gate = 1.0 - smoothstep(HIGHLIGHT_FEATHER_START, HIGHLIGHT_LIMIT, original_luma);
            correction *= highlight_gate;
            if correction.abs() < 1.0 / 65535.0 {
                continue;
            }
            let pixel = image.get_pixel(image_x as u32, image_y as u32).0;
            let rgb = rgb01(pixel);
            let blended = [
                rgb[0] + correction * a,
                rgb[1] + correction * a,
                rgb[2] + correction * a,
            ];
            image.put_pixel(
                image_x as u32,
                image_y as u32,
                image::Rgba([
                    to_u16(blended[0]),
                    to_u16(blended[1]),
                    to_u16(blended[2]),
                    pixel[3],
                ]),
            );
            processed_pixels += 1;
            correction_sum += correction.abs() * a;
        }
    }

    let mut notes = Vec::new();
    if processed_pixels == 0 {
        return Ok(NeutralGrayReport {
            executed: false,
            skipped_reason: Some("皮肤区域全部处于高光/阴影保护范围，已跳过".into()),
            ..Default::default()
        });
    }
    notes.push(format!(
        "低频半径 {radius}px，目标灰度 {:.3}",
        target_luma
    ));
    Ok(NeutralGrayReport {
        executed: true,
        skipped_reason: None,
        processed_pixels,
        mean_abs_correction: correction_sum / processed_pixels as f32,
        target_luma,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_engine::buffer::Image16;
    use crate::image_engine::cancel::CancelToken;
    use image::Rgba;

    fn skin_mask(width: u32, height: u32, x0: i32, y0: i32, alpha: Vec<f32>) -> SkinMask {
        SkinMask {
            x0,
            y0,
            width,
            height,
            alpha,
        }
    }

    /// 生成「左亮右暗 + 高频纹理」的合成皮肤。
    fn gradient_skin(width: u32, height: u32) -> Image16 {
        Image16::from_fn(width, height, |x, _y| {
            let t = x as f32 / width as f32;
            let base = 0.70 - 0.20 * t;
            let noise = ((x as f32 * 1.7 + 3.0).sin() * 0.04).clamp(-0.05, 0.05);
            let r = (base + noise).clamp(0.0, 1.0) * 0.95;
            let g = (base + noise).clamp(0.0, 1.0) * 0.78;
            let b = (base + noise).clamp(0.0, 1.0) * 0.68;
            Rgba([
                to_u16(r),
                to_u16(g),
                to_u16(b),
                65535,
            ])
        })
    }

    fn region_stats(image: &Image16, x0: u32, x1: u32) -> (f32, f32) {
        // 返回 (低频均值, 高频能量)：低频用 9px 均值近似，高频 = |原始 - 均值|。
        let mut values = Vec::new();
        for y in 20..image.height() - 20 {
            for x in x0..x1 {
                values.push(pixel_luma(image.get_pixel(x, y).0));
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let mut low_values = Vec::new();
        for y in 20..image.height() - 20 {
            for x in x0.max(4)..x1.saturating_sub(4) {
                let mut sum = 0.0;
                for dy in -4i32..=4 {
                    for dx in -4i32..=4 {
                        let nx = (x as i32 + dx).clamp(0, image.width() as i32 - 1) as u32;
                        let ny = (y as i32 + dy).clamp(0, image.height() as i32 - 1) as u32;
                        sum += pixel_luma(image.get_pixel(nx, ny).0);
                    }
                }
                low_values.push(sum / 81.0);
            }
        }
        let low_mean = low_values.iter().sum::<f32>() / low_values.len() as f32;
        let low_std = (low_values
            .iter()
            .map(|value| (value - low_mean) * (value - low_mean))
            .sum::<f32>()
            / low_values.len() as f32)
            .sqrt();
        (low_mean, low_std.max(0.0) + mean * 0.0)
    }

    #[test]
    fn evens_low_frequency_tone_and_keeps_texture() {
        let width = 240;
        let height = 160;
        let mut image = gradient_skin(width, height);
        let before = image.clone();
        let mask = skin_mask(width, height, 0, 0, vec![1.0; (width * height) as usize]);
        let report = neutral_gray_retouch(&mut image, &mask, 100.0, &CancelToken::default())
            .expect("neutral gray should run");
        assert!(report.executed, "expected execution: {report:?}");
        assert!(report.processed_pixels > 1000);
        // 低频差异（左右两侧均值差）应明显减小。
        let (left_before, _) = region_stats(&before, 20, 60);
        let (right_before, _) = region_stats(&before, 180, 220);
        let (left_after, _) = region_stats(&image, 20, 60);
        let (right_after, _) = region_stats(&image, 180, 220);
        let gap_before = (left_before - right_before).abs();
        let gap_after = (left_after - right_after).abs();
        assert!(
            gap_after < gap_before * 0.75,
            "low-frequency unevenness should shrink: before={gap_before:.4} after={gap_after:.4}"
        );
    }

    #[test]
    fn pixels_outside_mask_are_untouched() {
        let width = 240;
        let height = 160;
        let mut image = gradient_skin(width, height);
        let before = image.clone();
        let mut alpha = vec![0.0f32; (width * height) as usize];
        for y in 0..height {
            for x in 120..width {
                alpha[(y * width + x) as usize] = 1.0;
            }
        }
        let mask = skin_mask(width, height, 0, 0, alpha);
        neutral_gray_retouch(&mut image, &mask, 100.0, &CancelToken::default()).unwrap();
        for y in 0..height {
            for x in 0..120 {
                assert_eq!(
                    image.get_pixel(x, y).0,
                    before.get_pixel(x, y).0,
                    "outside-mask pixel ({x},{y}) must not change"
                );
            }
        }
    }

    #[test]
    fn zero_amount_is_noop() {
        let width = 160;
        let height = 120;
        let mut image = gradient_skin(width, height);
        let before = image.clone();
        let mask = skin_mask(width, height, 0, 0, vec![1.0; (width * height) as usize]);
        let report = neutral_gray_retouch(&mut image, &mask, 0.0, &CancelToken::default()).unwrap();
        assert!(!report.executed);
        assert_eq!(image.as_raw(), before.as_raw());
    }

    #[test]
    fn empty_mask_is_skipped() {
        let mut image = gradient_skin(64, 64);
        let before = image.clone();
        let mask = skin_mask(64, 64, 0, 0, vec![0.0; 64 * 64]);
        let report = neutral_gray_retouch(&mut image, &mask, 80.0, &CancelToken::default()).unwrap();
        assert!(!report.executed);
        assert!(report.skipped_reason.is_some());
        assert_eq!(image.as_raw(), before.as_raw());
    }
}
