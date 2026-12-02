//! 阶段 5：局部调色图层（画笔 / 线性渐变 / 径向 / 主体 / 背景）。
//!
//! 五种选区共用同一套「蒙版构建 + LocalAdjustEngine 施加」逻辑：
//! - 蒙版坐标：全部在图幅坐标系里构建，最后交给 `LocalAdjustRequest`；
//! - 选区外像素逐字节不变（由 `local_adjust::apply` 保证）；
//! - 主体/背景选区来自 `SubjectMaskParams`（本地手动主体蒙版，不是 AI 分割），
//!   没有可用主体蒙版时**跳过并给出人话原因**，绝不偷换成整图。
//!
//! 说明：线性/径向蒙版的羽化在构建阶段直接写进 alpha，`feather_px` 不再二次膨胀。

use serde::Serialize;

use crate::ai_engine::local_adjust::{apply, LocalAdjustRequest};
use crate::ai_engine::mask::MaskBuffer;
use crate::ai_engine::segmentation;
use crate::error::AppResult;
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::{LocalAdjustLayer, LocalMaskKind, MaskStroke, SubjectMaskParams};

/// 单个图层的执行报告（UI 用来显示真实状态与跳过原因）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAdjustLayerReport {
    pub layer_id: u64,
    pub kind: &'static str,
    pub applied_pixels: u64,
    pub mean_abs_delta: f32,
    pub max_delta: f32,
    pub elapsed_ms: u64,
    pub skipped_reason: Option<&'static str>,
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 图层羽化跟随分辨率缩放：参数按 1600px 预览口径保存，导出更大图时同比例放大。
/// 与修复图层、天空边缘使用同一口径，避免「预览软、导出硬」。
fn scaled_feather(feather_px: u32, width: u32) -> u32 {
    if feather_px == 0 {
        return 0;
    }
    let scale = (width as f32 / 1600.0).clamp(0.5, 6.0);
    ((feather_px as f32) * scale).round().max(1.0) as u32
}

fn brush_mask(width: u32, height: u32, strokes: &[MaskStroke], feather_px: u32) -> Result<MaskBuffer, &'static str> {
    if strokes.iter().all(|stroke| stroke.points.is_empty()) {
        return Err("画笔选区为空：请先在图像上涂抹");
    }
    let mut mask = MaskBuffer::new(0, 0, width, height);
    let w = width.max(1) as f32;
    for stroke in strokes {
        if stroke.points.is_empty() {
            continue;
        }
        let radius = (stroke.radius * w).max(0.6);
        if stroke.erase {
            let mut cut = MaskBuffer::new(0, 0, width, height);
            paint_polyline(&mut cut, stroke, radius, width, height);
            mask = mask.subtract(&cut);
        } else {
            paint_polyline(&mut mask, stroke, radius, width, height);
        }
    }
    let active = mask.active_pixels(0.02);
    if active == 0 {
        return Err("画笔选区为空：笔触全被橡皮擦除");
    }
    if feather_px > 0 {
        mask = mask.feather(feather_px);
    }
    Ok(mask)
}

fn paint_polyline(
    mask: &mut MaskBuffer,
    stroke: &MaskStroke,
    radius: f32,
    width: u32,
    height: u32,
) {
    let to_px = |x: f32, y: f32| (x * width as f32, y * height as f32);
    if stroke.points.len() == 1 {
        let (x, y) = to_px(stroke.points[0].x, stroke.points[0].y);
        mask.paint_circle(x.round() as i32, y.round() as i32, radius, 0.75, 1.0);
        return;
    }
    for pair in stroke.points.windows(2) {
        let (x0, y0) = to_px(pair[0].x, pair[0].y);
        let (x1, y1) = to_px(pair[1].x, pair[1].y);
        mask.paint_stroke((x0, y0), (x1, y1), radius, 0.75, 1.0);
    }
}

fn linear_mask(width: u32, height: u32, layer: &LocalAdjustLayer) -> Result<MaskBuffer, &'static str> {
    let lin = layer.linear;
    let x1 = lin.x1 * width as f32;
    let y1 = lin.y1 * height as f32;
    let x2 = lin.x2 * width as f32;
    let y2 = lin.y2 * height as f32;
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len2 = dx * dx + dy * dy;
    if len2 < 4.0 {
        return Err("线性渐变长度的起止点过近，请拉开两端");
    }
    let len = len2.sqrt();
    let soft = (layer.feather_px as f32 / len).clamp(0.0, 0.9);
    let lo = 0.5 - soft * 0.5;
    let hi = 0.5 + soft * 0.5;
    let mut mask = MaskBuffer::new(0, 0, width, height);
    for y in 0..height {
        for x in 0..width {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let t = ((px - x1) * dx + (py - y1) * dy) / len2;
            let t = t.clamp(0.0, 1.0);
            let alpha = if soft > 0.0 {
                smoothstep(lo, hi, t)
            } else {
                smoothstep(0.0, 1.0, t)
            };
            if alpha > 0.001 {
                let _ = mask.set_local(x, y, alpha);
            }
        }
    }
    Ok(mask)
}

fn radial_mask(width: u32, height: u32, layer: &LocalAdjustLayer) -> Result<MaskBuffer, &'static str> {
    let rad = layer.radial;
    let cx = rad.cx * width as f32;
    let cy = rad.cy * height as f32;
    let rx = (rad.rx * width as f32).max(2.0);
    let ry = (rad.ry * height as f32).max(2.0);
    let cos = rad.rotation.cos();
    let sin = rad.rotation.sin();
    let max_r = rx.max(ry);
    let soft = (layer.feather_px as f32 / max_r).clamp(0.0, 0.95);
    let hi = 1.0;
    let lo = (1.0 - soft).max(0.02);
    let mut mask = MaskBuffer::new(0, 0, width, height);
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let rdx = dx * cos + dy * sin;
            let rdy = -dx * sin + dy * cos;
            let dist = ((rdx / rx) * (rdx / rx) + (rdy / ry) * (rdy / ry)).sqrt();
            let alpha = if soft > 0.0 {
                1.0 - smoothstep(lo, hi, dist)
            } else if dist <= 1.0 {
                1.0
            } else {
                0.0
            };
            if alpha > 0.001 {
                let _ = mask.set_local(x, y, alpha);
            }
        }
    }
    Ok(mask)
}

fn subject_coverage(mask: &crate::ai_engine::segmentation::SubjectMask) -> f32 {
    if mask.alpha.is_empty() {
        return 0.0;
    }
    let active = mask.alpha.iter().filter(|alpha| **alpha > 0.5).count();
    active as f32 / mask.alpha.len() as f32
}

/// 构建图层对应的选区蒙版；返回 Err 表示该图层应当被跳过（原因直接给 UI）。
pub fn build_mask(
    image: &Image16,
    layer: &LocalAdjustLayer,
    subject: &SubjectMaskParams,
) -> Result<MaskBuffer, &'static str> {
    let (width, height) = image.dimensions();
    let feather_px = scaled_feather(layer.feather_px, width);
    let mut mask = match layer.kind {
        LocalMaskKind::Brush => brush_mask(width, height, &layer.strokes, feather_px)?,
        LocalMaskKind::Linear => linear_mask(width, height, layer)?,
        LocalMaskKind::Radial => radial_mask(width, height, layer)?,
        LocalMaskKind::Subject => {
            let subject_mask = segmentation::build_subject_mask(image, subject);
            if subject_mask.alpha.is_empty() || subject_coverage(&subject_mask) < 0.02 {
                return Err("主体选区不可用：没有可用的主体蒙版（请在「人物蒙版」里涂抹主体，当前为本地手动蒙版，不是 AI 分割）");
            }
            let mut buffer = MaskBuffer::from(&subject_mask);
            if feather_px > 0 {
                buffer = buffer.feather(feather_px);
            }
            buffer
        }
        LocalMaskKind::Background => {
            let subject_mask = segmentation::build_subject_mask(image, subject);
            if subject_mask.alpha.is_empty() || subject_coverage(&subject_mask) < 0.02 {
                return Err("背景选区不可用：需要先有主体蒙版才能反选背景（当前为本地手动蒙版，不是 AI 分割）");
            }
            // 背景 = 全画布反选：MaskBuffer::from 会把蒙版裁到主体 bbox，
            // 直接对裁剪后的 ROI 取反只会在 bbox 内反选（背景变成「主体框内非主体」）。
            let mut buffer = MaskBuffer::from_alpha(
                0,
                0,
                width,
                height,
                subject_mask.alpha.clone(),
            )
            .invert();
            if feather_px > 0 {
                buffer = buffer.feather(feather_px);
            }
            buffer
        }
    };
    if layer.invert {
        mask = mask.invert();
    }
    if mask.active_pixels(0.01) == 0 {
        return Err("选区为空：请检查蒙版参数");
    }
    Ok(mask)
}

/// 逐个执行启用中的局部调色图层；单个图层失败不中断其它图层。
pub fn apply_layers(
    image: &mut Image16,
    layers: &[LocalAdjustLayer],
    subject: &SubjectMaskParams,
    cancel: &CancelToken,
) -> AppResult<Vec<LocalAdjustLayerReport>> {
    let mut reports = Vec::with_capacity(layers.len());
    for layer in layers {
        if !layer.enabled || layer.is_empty() {
            continue;
        }
        let mut report = LocalAdjustLayerReport {
            layer_id: layer.id,
            kind: layer.kind.id(),
            applied_pixels: 0,
            mean_abs_delta: 0.0,
            max_delta: 0.0,
            elapsed_ms: 0,
            skipped_reason: None,
        };
        match build_mask(image, layer, subject) {
            Err(reason) => {
                report.skipped_reason = Some(reason);
                reports.push(report);
            }
            Ok(mask) => {
                let request = LocalAdjustRequest {
                    mask: &mask,
                    adjustments: layer.adjustments,
                    feather_px: 0,
                    invert: false,
                    opacity: layer.opacity,
                };
                let result = apply(image, &request, cancel)?;
                report.applied_pixels = result.applied_pixels;
                report.mean_abs_delta = result.mean_abs_delta;
                report.max_delta = result.max_delta;
                report.elapsed_ms = result.elapsed_ms;
                report.skipped_reason = result.skipped_reason;
                reports.push(report);
            }
        }
    }
    Ok(reports)
}
