//! Local Adjustment Engine：局部调色的统一底层。
//!
//! 设计目标（阶段 1 基础设施）：
//! - 所有局部调色（画笔 / 线性渐变 / 径向 / 主体 / 背景）共用同一套「蒙版 + 参数」
//!   施加逻辑，不各自维护一套混合代码。
//! - 复用已验证的全局调色数学：在 ROI 上构建一份 `EditParams` 交给
//!   `GradePlan::apply`，再用蒙版 alpha 合成回原图 —— 保证「局部曝光」与
//!   「全局曝光」是同一个公式，不会出现两套调色。
//! - 选区外像素**逐字节不变**（只在 alpha > 0 的像素写回），并在报告里给出
//!   `applied_pixels`/`mean_abs_delta` 供 UI 显示真实执行状态。
//!
//! 不支持的能力（本地调整暂不含局部磨皮/局部放大器等）直接不在参数里出现，
//! 不做占位。

pub mod layers;

use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::ai_engine::mask::MaskBuffer;
use crate::error::AppResult;
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::color::luma;
use crate::image_engine::operations::grade::GradePlan;
use crate::image_engine::params::EditParams;

/// 局部调色参数（只包含真正实现并被渲染的字段）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalAdjustments {
    /// 曝光，-100..100。
    pub exposure: f32,
    /// 对比度，-100..100。
    pub contrast: f32,
    /// 高光，-100..100。
    pub highlights: f32,
    /// 阴影，-100..100。
    pub shadows: f32,
    /// 饱和度，-100..100。
    pub saturation: f32,
    /// 色温，-100..100（负冷正暖）。
    pub temperature: f32,
    /// 色调，-100..100（负绿正品红）。
    pub tint: f32,
}

impl LocalAdjustments {
    pub fn is_neutral(&self) -> bool {
        self.exposure == 0.0
            && self.contrast == 0.0
            && self.highlights == 0.0
            && self.shadows == 0.0
            && self.saturation == 0.0
            && self.temperature == 0.0
            && self.tint == 0.0
    }

    /// 生成全局调色参数（只填写局部调色支持的字段）。
    pub fn to_edit_params(&self) -> EditParams {
        EditParams {
            exposure: self.exposure,
            contrast: self.contrast,
            highlights: self.highlights,
            shadows: self.shadows,
            saturation: self.saturation,
            temperature: self.temperature,
            tint: self.tint,
            ..EditParams::default()
        }
    }
}

/// 一次局部调整请求。
#[derive(Debug, Clone)]
pub struct LocalAdjustRequest<'a> {
    pub mask: &'a MaskBuffer,
    pub adjustments: LocalAdjustments,
    /// 额外羽化半径（像素，0 = 用蒙版自身形状）。
    pub feather_px: u32,
    /// 反转蒙版（局部调色常用「背景压暗」）。
    pub invert: bool,
    /// 不透明度 0..1。
    pub opacity: f32,
}

impl<'a> LocalAdjustRequest<'a> {
    pub fn new(mask: &'a MaskBuffer, adjustments: LocalAdjustments) -> Self {
        Self {
            mask,
            adjustments,
            feather_px: 0,
            invert: false,
            opacity: 1.0,
        }
    }
}

/// 执行报告：UI 用它显示真实状态（不允许「点了没反应也不说话」）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAdjustReport {
    pub applied_pixels: u64,
    pub mean_abs_delta: f32,
    pub max_delta: f32,
    pub elapsed_ms: u64,
    /// 没有产生任何像素变化时给出人话原因，UI 直接展示。
    pub skipped_reason: Option<&'static str>,
}

/// 施加一次局部调色。
pub fn apply(
    image: &mut Image16,
    request: &LocalAdjustRequest,
    cancel: &CancelToken,
) -> AppResult<LocalAdjustReport> {
    let start = Instant::now();
    if request.adjustments.is_neutral() {
        return Ok(report(start, 0, 0.0, 0.0, Some("参数为中性，无需处理")));
    }
    let opacity = request.opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return Ok(report(start, 0, 0.0, 0.0, Some("不透明度为 0")));
    }

    // 蒙版预处理：反转 → 羽化。
    let mut mask = request.mask.clone();
    if request.invert {
        mask = mask.invert();
    }
    if request.feather_px > 0 {
        mask = mask.feather(request.feather_px);
    }
    let bounds = mask.bounds(0.003);
    let Some((x0, y0, x1, y1)) = bounds else {
        return Ok(report(start, 0, 0.0, 0.0, Some("蒙版为空")));
    };
    let (image_width, image_height) = image.dimensions();
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    let x1 = x1.min(image_width as i32);
    let y1 = y1.min(image_height as i32);
    if x1 <= x0 || y1 <= y0 {
        return Ok(report(start, 0, 0.0, 0.0, Some("蒙版不覆盖任何图像像素")));
    }

    // 只对 ROI 跑一次全局调色，成本与选区面积成正比。
    let roi_width = (x1 - x0) as u32;
    let roi_height = (y1 - y0) as u32;
    let mut roi = image::imageops::crop_imm(image, x0 as u32, y0 as u32, roi_width, roi_height)
        .to_image();
    let graded = GradePlan::build(&request.adjustments.to_edit_params())?;
    graded.apply(&mut roi, cancel)?;

    let mut applied_pixels: u64 = 0;
    let mut sum_delta: f64 = 0.0;
    let mut max_delta: f32 = 0.0;
    for local_y in 0..roi_height {
        for local_x in 0..roi_width {
            let alpha = mask.at(x0 + local_x as i32, y0 + local_y as i32);
            if alpha <= 0.0 {
                continue;
            }
            let alpha = (alpha * opacity).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let before = image.get_pixel(x0 as u32 + local_x, y0 as u32 + local_y).0;
            let after = roi.get_pixel(local_x, local_y).0;
            let mut blended = [0u16; 3];
            for channel in 0..3 {
                let a = before[channel] as f32;
                let b = after[channel] as f32;
                blended[channel] = (a + (b - a) * alpha).round().clamp(0.0, CHANNEL_MAX) as u16;
            }
            let delta = (luma(
                (blended[0] as f32 - before[0] as f32) / CHANNEL_MAX,
                (blended[1] as f32 - before[1] as f32) / CHANNEL_MAX,
                (blended[2] as f32 - before[2] as f32) / CHANNEL_MAX,
            ))
            .abs();
            applied_pixels += 1;
            sum_delta += delta as f64;
            max_delta = max_delta.max(delta);
            image.put_pixel(
                x0 as u32 + local_x,
                y0 as u32 + local_y,
                image::Rgba([blended[0], blended[1], blended[2], before[3]]),
            );
        }
    }

    if applied_pixels == 0 {
        return Ok(report(start, 0, 0.0, 0.0, Some("蒙版内没有可处理像素")));
    }
    Ok(report(
        start,
        applied_pixels,
        (sum_delta / applied_pixels as f64) as f32,
        max_delta,
        None,
    ))
}

fn report(
    start: Instant,
    applied_pixels: u64,
    mean_abs_delta: f32,
    max_delta: f32,
    skipped_reason: Option<&'static str>,
) -> LocalAdjustReport {
    LocalAdjustReport {
        applied_pixels,
        mean_abs_delta,
        max_delta,
        elapsed_ms: start.elapsed().as_millis() as u64,
        skipped_reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_adjustments_are_detected() {
        assert!(LocalAdjustments::default().is_neutral());
        assert!(!LocalAdjustments {
            exposure: 5.0,
            ..LocalAdjustments::default()
        }
        .is_neutral());
    }

    #[test]
    fn request_maps_only_supported_fields() {
        let params = LocalAdjustments {
            exposure: 12.0,
            contrast: -8.0,
            highlights: 5.0,
            shadows: -4.0,
            saturation: 3.0,
            temperature: 6.0,
            tint: -2.0,
        }
        .to_edit_params();
        assert_eq!(params.exposure, 12.0);
        assert_eq!(params.tint, -2.0);
        // 局部调色不支持的字段必须保持中性，不能偷偷全局生效。
        assert_eq!(params.whites, 0.0);
        assert_eq!(params.clarity, 0.0);
        assert_eq!(params.curves, Default::default());
        assert!(params.lut.is_none());
    }
}
