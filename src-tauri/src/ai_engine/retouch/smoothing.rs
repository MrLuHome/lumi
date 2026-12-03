//! 局部线状细纹平滑（眼下细纹/额头细纹/法令纹）。
//!
//! 历史背景：本文件曾包含 `smooth_skin`（早期引导滤波全身磨皮，S1 阶段即被
//! `skin_engine` 取代）与 `mean_skin_luma`/`texture_energy` 两个无调用方的
//! 分析函数。按《旧技术淘汰要求》已删除死代码，仅保留仍被 `eyes.rs` 使用的
//! 边缘保持亮度平滑；正式磨皮内核由 S3 的 Bilateral Skin Smoothing 接管，
//! 届时本文件将一并删除。

use crate::ai_engine::retouch::filter::guided_filter;
use crate::error::AppResult;
use crate::image_engine::cancel::CancelToken;

/// 小半径局部平滑，用于眼下细纹、额头细纹、法令纹。只平滑亮度，保留色度。
pub fn line_smoothing(
    plane: &[f32],
    width: u32,
    height: u32,
    weights: &[f32],
    amount: f32,
    radius: u32,
    cancel: &CancelToken,
) -> AppResult<Vec<f32>> {
    if amount <= 0.0001 {
        return Ok(plane.to_vec());
    }
    let smoothed = guided_filter(plane, width, height, radius.max(1), 0.0012);
    let mut output = plane.to_vec();
    for y in 0..height {
        if y % 64 == 0 {
            cancel.check()?;
        }
        for x in 0..width {
            let index = (y * width + x) as usize;
            let weight = weights[index];
            if weight <= 0.01 {
                continue;
            }
            let base = smoothed[index];
            let detail = plane[index] - base;
            // 保留约一半高频，避免把皮肤纹理磨成塑料。
            let target = base + detail * 0.5;
            let mix = (amount / 100.0) * 0.55 * weight;
            output[index] = plane[index] + (target - plane[index]) * mix;
        }
    }
    Ok(output)
}
