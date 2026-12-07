//! 牙齿美白（阶段 3）：嘴角几何约束 + 颜色分类 + 连通域质量门 + 区域保护。
//!
//! # 为什么不能直接提亮嘴部
//!
//! 任务书明确禁止「直接对整张嘴或高亮区域美白」。YuNet 只有 5 点关键点，
//! 没有牙齿/牙龈/唇红缘语义，因此本模块用三层约束把美白限制在**可解释**的范围内：
//!
//! 1. 几何：只搜两个嘴角连线构成的旋转细带（半宽 0.09 眼距，小于唇带 0.16），
//!    嘴角张角异常（<0.25 或 >1.6 眼距）直接放弃——宁可不动，也不能动到脸颊；
//! 2. 颜色：牙齿是高亮度、低饱和、偏中性（YCbCr 中 Cb≈Cr≈0.5）的区域；
//!    牙龈（Cr 高）与唇（低亮度、高饱和）会被排除；
//! 3. 结构：候选必须形成足够大的连通域并沿嘴角方向横向延展，否则视为
//!    「闭口 / 侧脸 / 被遮挡 / 噪声」，返回 `detected=false` 与原因，不做美白。
//!
//! # 限制（如实说明）
//!
//! - 这是几何 + 颜色启发式检测，**不是**牙齿语义分割模型；歪嘴、大幅侧脸、
//!   张嘴露舌、假牙/金属牙、高色温柔光下可能漏检或误检，宁可漏检（detected=false）；
//! - 美白只降低黄色/红色偏色并轻微提亮，不改变牙齿形状与纹理；
//! - 高光（Y>0.96）像素不处理，避免过曝区域出现色块。

use std::collections::VecDeque;

use crate::ai_engine::face_frame::FaceGeometry;
use crate::error::AppResult;
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::color::smoothstep;

/// 嘴角张角（眼距单位）的可信下限。
pub const MOUTH_MIN_SPAN: f32 = 0.25;
/// 嘴角张角（眼距单位）的可信上限。
pub const MOUTH_MAX_SPAN: f32 = 1.6;
/// 牙齿搜索带半宽（眼距单位，明显小于唇带 0.16）。
pub const TEETH_HALF_WIDTH: f32 = 0.09;
/// 牙齿搜索带沿嘴角方向的端点外延（眼距单位）。
pub const TEETH_CORNER_MARGIN: f32 = 0.10;
/// 牙齿候选的最低亮度。
pub const TEETH_MIN_LUMA: f32 = 0.32;
/// 牙齿候选的最高饱和度。
pub const TEETH_MAX_SATURATION: f32 = 0.16;
/// 牙齿候选 Cr 上限（排除牙龈/嘴唇的红）。
pub const TEETH_MAX_CR: f32 = 0.56;
/// 牙齿候选 Cb 下限（排除过蓝的阴影）。
pub const TEETH_MIN_CB: f32 = 0.38;
/// 连通域面积下限（像素与带面积比例取大者）。
pub const TEETH_MIN_COMPONENT: usize = 12;
/// 连通域横向延展下限（相对嘴角长度）。
pub const TEETH_MIN_SPAN_RATIO: f32 = 0.32;
/// 高光保护阈值：Y 高于此值不处理。
pub const TEETH_HIGHLIGHT_LIMIT: f32 = 0.96;

/// 一次牙齿美白的真实执行结果。
#[derive(Debug, Clone, Default)]
pub struct TeethReport {
    /// 是否可靠识别到牙齿。
    pub detected: bool,
    /// 未识别/未执行的原因（detected=false 时给出）。
    pub skipped_reason: Option<String>,
    /// 搜索带内的候选像素数。
    pub candidate_pixels: usize,
    /// 实际被美白的像素数。
    pub whitened_pixels: usize,
    /// 候选面积 / 搜索带面积，用于判断检测是否可信。
    pub confidence: f32,
    /// 被处理像素的平均亮度变化（0..1）。
    pub mean_delta: f32,
    /// 附加说明（高光跳过数等）。
    pub notes: Vec<String>,
    /// 嘴部搜索带像素数（诊断）。
    pub band_pixels: usize,
    /// 主连通域面积（诊断）。
    pub main_area: usize,
    /// 主连通域平均亮度（诊断）。
    pub main_mean_luma: f32,
    /// 主连通域平均饱和度（诊断）。
    pub main_mean_saturation: f32,
    /// 主连通域沿嘴角方向的像素跨度（诊断）。
    pub main_span_px: f32,
}

impl TeethReport {
    fn skipped(reason: impl Into<String>) -> Self {
        Self {
            detected: false,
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

/// RGB → YCbCr（BT.601 全范围，与 `skin_segmentation::onnx` 的色度公式一致）。
fn rgb_to_ycbcr(rgb: [f32; 3]) -> (f32, f32, f32) {
    let y = 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2];
    let cb = -0.168736 * rgb[0] - 0.331264 * rgb[1] + 0.5 * rgb[2] + 0.5;
    let cr = 0.5 * rgb[0] - 0.418688 * rgb[1] - 0.081312 * rgb[2] + 0.5;
    (y, cb, cr)
}

fn ycbcr_to_rgb(y: f32, cb: f32, cr: f32) -> [f32; 3] {
    let r = y + 1.402 * (cr - 0.5);
    let g = y - 0.344136 * (cb - 0.5) - 0.714136 * (cr - 0.5);
    let b = y + 1.772 * (cb - 0.5);
    [r, g, b]
}

/// 嘴部搜索带（局部坐标，单位=眼距）。
#[derive(Debug, Clone, Copy)]
struct TeethBand {
    center: (f32, f32),
    axis: (f32, f32),
    perp: (f32, f32),
    half_len: f32,
    half_width: f32,
}

impl TeethBand {
    fn from_geometry(geometry: &FaceGeometry) -> Option<Self> {
        let m0 = geometry.to_local(geometry.mouth[0].0, geometry.mouth[0].1);
        let m1 = geometry.to_local(geometry.mouth[1].0, geometry.mouth[1].1);
        if !m0.0.is_finite() || !m0.1.is_finite() || !m1.0.is_finite() || !m1.1.is_finite() {
            return None;
        }
        let dx = m1.0 - m0.0;
        let dy = m1.1 - m0.1;
        let len = (dx * dx + dy * dy).sqrt();
        if !len.is_finite() || !(MOUTH_MIN_SPAN..=MOUTH_MAX_SPAN).contains(&len) {
            return None;
        }
        let axis = (dx / len, dy / len);
        let perp = (-axis.1, axis.0);
        Some(Self {
            center: ((m0.0 + m1.0) * 0.5, (m0.1 + m1.1) * 0.5),
            axis,
            perp,
            half_len: len * 0.5 + TEETH_CORNER_MARGIN,
            half_width: TEETH_HALF_WIDTH,
        })
    }

    /// 归一化带内坐标 (along, across)：1 表示正好在边界上。
    fn band_coords(&self, geometry: &FaceGeometry, x: f32, y: f32) -> (f32, f32) {
        let (u, v) = geometry.to_local(x, y);
        let qx = u - self.center.0;
        let qy = v - self.center.1;
        let along = (qx * self.axis.0 + qy * self.axis.1).abs() / self.half_len;
        let across = (qx * self.perp.0 + qy * self.perp.1).abs() / self.half_width;
        (along, across)
    }

    /// 带内软权重（1=带中心，0=带外），用于羽化边界。
    fn soft_edge(&self, along: f32, across: f32) -> f32 {
        1.0 - smoothstep(0.82, 1.0, along.max(across))
    }
}

struct Component {
    pixels: Vec<usize>,
    area: usize,
    span: f32,
    mean_luma: f32,
    mean_saturation: f32,
}

/// 在候选网格上做 4 邻域 BFS，返回面积/横向延展/平均亮度达标的连通域。
fn collect_components(
    candidates: &[bool],
    components_luma: &[f32],
    components_saturation: &[f32],
    width: u32,
    height: u32,
    band: &TeethBand,
    geometry: &FaceGeometry,
    x0: i32,
    y0: i32,
) -> Vec<Component> {
    let mut visited = vec![false; candidates.len()];
    let mut components = Vec::new();
    let w = width as i32;
    let h = height as i32;
    for start in 0..candidates.len() {
        if candidates[start] || visited[start] {
            continue;
        }
        let mut queue = VecDeque::new();
        queue.push_back(start);
        visited[start] = true;
        let mut pixels = Vec::new();
        let mut min_along = f32::MAX;
        let mut max_along = f32::MIN;
        let mut luma_sum = 0.0f32;
        let mut saturation_sum = 0.0f32;
        while let Some(index) = queue.pop_front() {
            let local_x = (index % width as usize) as i32;
            let local_y = (index / width as usize) as i32;
            pixels.push(index);
            let pixel = components_luma.get(index).copied().unwrap_or(0.0);
            luma_sum += pixel;
            saturation_sum += components_saturation.get(index).copied().unwrap_or(0.0);
            let (along, _) =
                band.band_coords(geometry, (x0 + local_x) as f32, (y0 + local_y) as f32);
            min_along = min_along.min(along);
            max_along = max_along.max(along);
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let nx = local_x + dx;
                let ny = local_y + dy;
                if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    continue;
                }
                let neighbor = (ny as usize) * width as usize + nx as usize;
                if visited[neighbor] || !candidates[neighbor] {
                    continue;
                }
                visited[neighbor] = true;
                queue.push_back(neighbor);
            }
        }
        let span = (max_along - min_along) * band.half_len * 2.0;
        let area = pixels.len().max(1);
        components.push(Component {
            area: pixels.len(),
            pixels,
            span,
            mean_luma: luma_sum / area as f32,
            mean_saturation: saturation_sum / area as f32,
        });
    }
    components
}

/// 搜索带半宽的尝试序列（眼距单位）：先窄带，失败后再逐步加宽。
///
/// 窄带（0.09）足够覆盖自然闭口/微笑；露牙较多的笑容里牙齿垂直范围
/// 会超出窄带，加宽到 0.12 / 0.15（仍小于唇带 0.16）后再用同一套
/// 颜色与结构门限判定，避免只靠几何放宽而放行脸颊高光。
pub const TEETH_HALF_WIDTH_ATTEMPTS: [f32; 3] = [TEETH_HALF_WIDTH, 0.12, 0.15];

/// 对一张脸做牙齿美白。`amount` 为 0..=100 的强度（0 直接跳过）。
///
/// 返回真实检测与美白统计；未检测到牙齿时 `detected=false` 并在
/// `skipped_reason` 中给出原因，调用方负责把原因展示给用户。
pub fn whiten_teeth(
    image: &mut Image16,
    geometry: &FaceGeometry,
    amount: f32,
    cancel: &CancelToken,
) -> AppResult<TeethReport> {
    let amount = amount.clamp(0.0, 100.0);
    if amount <= 0.0 {
        return Ok(TeethReport::skipped("牙齿美白强度为 0"));
    }
    let mut first_failure: Option<TeethReport> = None;
    for half_width in TEETH_HALF_WIDTH_ATTEMPTS {
        let Some(mut band) = TeethBand::from_geometry(geometry) else {
            return Ok(TeethReport::skipped(
                "嘴角关键点不可信（侧脸或遮挡），已跳过牙齿美白",
            ));
        };
        band.half_width = half_width;
        let report = whiten_teeth_with_band(image, geometry, amount, cancel, band)?;
        if report.detected {
            let mut report = report;
            if half_width > TEETH_HALF_WIDTH {
                report.notes.push(format!(
                    "嘴部搜索带已从 {TEETH_HALF_WIDTH:.2} 加宽到 {half_width:.2} 眼距以覆盖更大笑容"
                ));
            }
            return Ok(report);
        }
        // 未检测到时图像未被修改，继续尝试更宽的搜索带。
        if first_failure.is_none() {
            first_failure = Some(report);
        }
    }
    Ok(first_failure.unwrap_or_else(|| TeethReport::skipped("未在嘴部区域可靠识别到牙齿")))
}

fn whiten_teeth_with_band(
    image: &mut Image16,
    geometry: &FaceGeometry,
    amount: f32,
    cancel: &CancelToken,
    band: TeethBand,
) -> AppResult<TeethReport> {
    let amount = amount.clamp(0.0, 100.0);
    if amount <= 0.0 {
        return Ok(TeethReport::skipped("牙齿美白强度为 0"));
    }

    // 搜索带在图像坐标下的包围盒。
    let corners = [
        geometry.from_local(
            band.center.0 - band.half_len,
            band.center.1 - band.half_width,
        ),
        geometry.from_local(
            band.center.0 + band.half_len,
            band.center.1 - band.half_width,
        ),
        geometry.from_local(
            band.center.0 - band.half_len,
            band.center.1 + band.half_width,
        ),
        geometry.from_local(
            band.center.0 + band.half_len,
            band.center.1 + band.half_width,
        ),
    ];
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for (x, y) in corners {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    let pad = 3.0;
    let x0 = ((min_x - pad).floor() as i32).max(0) as u32;
    let y0 = ((min_y - pad).floor() as i32).max(0) as u32;
    let x1 = ((max_x + pad).ceil() as i32)
        .min(image.width() as i32)
        .max(0) as u32;
    let y1 = ((max_y + pad).ceil() as i32)
        .min(image.height() as i32)
        .max(0) as u32;
    if x1 <= x0 || y1 <= y0 {
        return Ok(TeethReport::skipped("嘴部区域超出图像范围"));
    }
    let width = x1 - x0;
    let height = y1 - y0;
    let len = width as usize * height as usize;

    let mut candidates = vec![false; len];
    let mut band_pixels = 0usize;
    let mut candidate_pixels = 0usize;
    let mut luma_values = vec![0.0f32; len];
    let mut saturation_values = vec![0.0f32; len];

    for local_y in 0..height {
        let y = (y0 + local_y) as f32;
        for local_x in 0..width {
            let x = (x0 + local_x) as f32;
            let (along, across) = band.band_coords(geometry, x, y);
            if along > 1.0 || across > 1.0 {
                continue;
            }
            band_pixels += 1;
            let pixel = image.get_pixel(x0 + local_x, y0 + local_y).0;
            let rgb = rgb01(pixel);
            let (value, cb, cr) = rgb_to_ycbcr(rgb);
            let saturation = rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
            let index = local_y as usize * width as usize + local_x as usize;
            luma_values[index] = value;
            saturation_values[index] = saturation;
            let is_teeth = value >= TEETH_MIN_LUMA
                && saturation <= TEETH_MAX_SATURATION
                && cr <= TEETH_MAX_CR
                && cb >= TEETH_MIN_CB;
            if is_teeth {
                candidates[index] = true;
                candidate_pixels += 1;
            }
        }
    }

    if band_pixels == 0 {
        return Ok(TeethReport::skipped("嘴部搜索带为空"));
    }
    let confidence = candidate_pixels as f32 / band_pixels as f32;

    let components = collect_components(
        &candidates,
        &luma_values,
        &saturation_values,
        width,
        height,
        &band,
        geometry,
        x0 as i32,
        y0 as i32,
    );
    let mut kept: Vec<&Component> = Vec::new();
    let mut oversized = 0usize;
    for component in &components {
        if component.area < TEETH_MIN_COMPONENT {
            continue;
        }
        if component.area < (band_pixels as f32 * 0.02) as usize {
            continue;
        }
        // 牙齿在搜索带里不会占大半面积：白色口罩、遮挡物、大面积反光会超过该上限。
        if component.area as f32 > band_pixels as f32 * 0.80 {
            oversized += 1;
            continue;
        }
        if component.span < band.half_len * 2.0 * TEETH_MIN_SPAN_RATIO {
            continue;
        }
        // 牙齿是「高亮、近中性」的：闭口唇线高光/白色口罩会过不了亮度与饱和度门限。
        if component.mean_luma < 0.40 || component.mean_saturation > 0.16 {
            continue;
        }
        kept.push(component);
    }
    // 只保留最大的一个连通域（口腔内其它高光可能是反光/舌面）。
    kept.sort_by_key(|component| std::cmp::Reverse(component.area));
    let Some(main) = kept.first() else {
        let reason = if oversized > 0 {
            "嘴部候选区域过大（可能是白色口罩/遮挡物），已跳过牙齿美白"
        } else {
            "未在嘴部区域可靠识别到牙齿（可能闭口、侧脸或被遮挡）"
        };
        // 诊断：即便被拒，也把最大的候选连通域数据带出去，方便定位门限。
        let mut best: Option<&Component> = None;
        for component in &components {
            if best.map(|b| component.area > b.area).unwrap_or(true) {
                best = Some(component);
            }
        }
        let (main_area, main_mean_luma, main_mean_saturation, main_span_px) = best
            .map(|component| {
                (
                    component.area,
                    component.mean_luma,
                    component.mean_saturation,
                    component.span,
                )
            })
            .unwrap_or((0, 0.0, 0.0, 0.0));
        return Ok(TeethReport {
            detected: false,
            skipped_reason: Some(reason.into()),
            candidate_pixels,
            confidence,
            band_pixels,
            main_area,
            main_mean_luma,
            main_mean_saturation,
            main_span_px,
            ..Default::default()
        });
    };

    let main_luma_mean = {
        let sum: f32 = main.pixels.iter().map(|index| luma_values[*index]).sum();
        if main.pixels.is_empty() {
            0.0
        } else {
            sum / main.pixels.len() as f32
        }
    };
    if main_luma_mean < 0.40 {
        return Ok(TeethReport {
            detected: false,
            skipped_reason: Some("嘴部区域亮度不足，未识别到可信的牙齿区域".into()),
            candidate_pixels,
            confidence,
            band_pixels,
            main_area: main.area,
            main_mean_luma: main.mean_luma,
            main_mean_saturation: main.mean_saturation,
            main_span_px: main.span,
            ..Default::default()
        });
    }

    // 构建 1px 羽化的处理蒙版（只处理主连通域）。
    let mut alpha = vec![0.0f32; len];
    for index in &main.pixels {
        alpha[*index] = 1.0;
    }
    let mut blurred = vec![0.0f32; len];
    for local_y in 0..height as i32 {
        for local_x in 0..width as i32 {
            let mut sum = 0.0;
            let mut weight = 0.0;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let nx = local_x + dx;
                    let ny = local_y + dy;
                    if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                        continue;
                    }
                    sum += alpha[ny as usize * width as usize + nx as usize];
                    weight += 1.0;
                }
            }
            blurred[local_y as usize * width as usize + local_x as usize] = sum / weight;
        }
    }

    let strength = (amount / 100.0) * 0.80;
    let mut whitened_pixels = 0usize;
    let mut delta_sum = 0.0f32;
    let mut highlight_skipped = 0usize;

    for local_y in 0..height {
        cancel.check()?;
        let y = (y0 + local_y) as f32;
        for local_x in 0..width {
            let index = local_y as usize * width as usize + local_x as usize;
            let base_alpha = blurred[index];
            if base_alpha <= 0.001 {
                continue;
            }
            let x = (x0 + local_x) as f32;
            let (along, across) = band.band_coords(geometry, x, y);
            let band_weight = band.soft_edge(along, across);
            let alpha = (base_alpha * band_weight).clamp(0.0, 1.0);
            if alpha <= 0.001 {
                continue;
            }
            let pixel = image.get_pixel(x0 + local_x, y0 + local_y).0;
            let rgb = rgb01(pixel);
            let (value, cb, cr) = rgb_to_ycbcr(rgb);
            if value >= TEETH_HIGHLIGHT_LIMIT {
                highlight_skipped += 1;
                continue;
            }
            let new_value = (value + (1.0 - value) * 0.10 * strength).min(TEETH_HIGHLIGHT_LIMIT);
            let new_cb = 0.5 + (cb - 0.5) * (1.0 - 0.50 * strength);
            let new_cr = 0.5 + (cr - 0.5) * (1.0 - 0.35 * strength);
            let target = ycbcr_to_rgb(new_value, new_cb, new_cr);
            let blended = [
                rgb[0] + (target[0] - rgb[0]) * alpha,
                rgb[1] + (target[1] - rgb[1]) * alpha,
                rgb[2] + (target[2] - rgb[2]) * alpha,
            ];
            image.put_pixel(
                x0 + local_x,
                y0 + local_y,
                image::Rgba([
                    to_u16(blended[0]),
                    to_u16(blended[1]),
                    to_u16(blended[2]),
                    pixel[3],
                ]),
            );
            whitened_pixels += 1;
            delta_sum += (new_value - value).abs() * alpha;
        }
    }

    if whitened_pixels == 0 {
        return Ok(TeethReport {
            detected: false,
            skipped_reason: Some("牙齿区域全部为高光，已跳过以避免过曝伪影".into()),
            candidate_pixels,
            confidence,
            ..Default::default()
        });
    }

    let mut notes = Vec::new();
    if highlight_skipped > 0 {
        notes.push(format!("跳过 {highlight_skipped} 个高光像素"));
    }
    Ok(TeethReport {
        detected: true,
        skipped_reason: None,
        candidate_pixels,
        whitened_pixels,
        confidence,
        mean_delta: delta_sum / whitened_pixels as f32,
        notes,
        band_pixels,
        main_area: main.area,
        main_mean_luma: main.mean_luma,
        main_mean_saturation: main.mean_saturation,
        main_span_px: main.span,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_engine::cancel::CancelToken;
    use image::Rgba;

    fn geometry(width: u32, height: u32, mouth_span: f32) -> FaceGeometry {
        let eye_distance = width as f32 * 0.18;
        let origin = (width as f32 * 0.5, height as f32 * 0.42);
        FaceGeometry {
            id: 0,
            width,
            height,
            origin,
            axis_x: (1.0, 0.0),
            axis_y: (0.0, 1.0),
            eye_distance,
            eyes: [
                (origin.0 - eye_distance * 0.5, origin.1),
                (origin.0 + eye_distance * 0.5, origin.1),
            ],
            nose: (origin.0, origin.1 + eye_distance * 0.9),
            mouth: [
                (
                    origin.0 - mouth_span * 0.5 * eye_distance,
                    origin.1 + eye_distance * 1.45,
                ),
                (
                    origin.0 + mouth_span * 0.5 * eye_distance,
                    origin.1 + eye_distance * 1.45,
                ),
            ],
        }
    }

    fn canvas(width: u32, height: u32, skin: [u16; 4]) -> Image16 {
        Image16::from_pixel(width, height, Rgba(skin))
    }

    fn draw_ellipse_mouth(image: &mut Image16, geometry: &FaceGeometry, teeth: Option<[u16; 4]>) {
        let center = (
            (geometry.mouth[0].0 + geometry.mouth[1].0) * 0.5,
            (geometry.mouth[0].1 + geometry.mouth[1].1) * 0.5,
        );
        let rx = geometry.eye_distance * 0.55;
        let ry = geometry.eye_distance * 0.18;
        for y in 0..image.height() {
            for x in 0..image.width() {
                let dx = (x as f32 - center.0) / rx;
                let dy = (y as f32 - center.1) / ry;
                if dx * dx + dy * dy > 1.0 {
                    continue;
                }
                let color = if let Some(teeth_color) = teeth {
                    // 中间 60% 为牙齿，外侧为唇。
                    if dx.abs() < 0.62 && dy.abs() < 0.62 {
                        teeth_color
                    } else {
                        [42000, 12000, 14000, 65535]
                    }
                } else {
                    [42000, 12000, 14000, 65535]
                };
                image.put_pixel(x, y, Rgba(color));
            }
        }
    }

    #[test]
    fn whitens_visible_teeth_and_preserves_lips() {
        let mut image = canvas(320, 320, [52000, 40000, 36000, 65535]);
        let geometry = geometry(320, 320, 1.0);
        draw_ellipse_mouth(&mut image, &geometry, Some([50000, 48000, 41000, 65535]));
        let before = image.clone();
        let report = whiten_teeth(&mut image, &geometry, 80.0, &CancelToken::default())
            .expect("teeth whitening should run");
        assert!(
            report.detected,
            "visible teeth should be detected: {report:?}"
        );
        assert!(
            report.whitened_pixels > 40,
            "expected meaningful area, got {}",
            report.whitened_pixels
        );
        // 牙齿变白（黄色 b 分量被拉回中性，亮度略升）。
        let center = (
            (geometry.mouth[0].0 + geometry.mouth[1].0) as u32 / 2,
            (geometry.mouth[0].1 + geometry.mouth[1].1) as u32 / 2,
        );
        let after_pixel = image.get_pixel(center.0, center.1).0;
        let before_pixel = before.get_pixel(center.0, center.1).0;
        assert!(
            after_pixel[2] as f32 >= before_pixel[2] as f32,
            "teeth should not get more yellow"
        );
        // 唇部像素保持不变。
        let lip = (geometry.mouth[0].0 as u32, geometry.mouth[0].1 as u32);
        assert_eq!(
            image.get_pixel(lip.0, lip.1).0,
            before.get_pixel(lip.0, lip.1).0,
            "lips must stay untouched"
        );
        // 远离嘴部的皮肤像素保持不变。
        assert_eq!(image.get_pixel(5, 5).0, before.get_pixel(5, 5).0);
    }

    #[test]
    fn closed_mouth_is_skipped_with_reason() {
        let mut image = canvas(320, 320, [52000, 40000, 36000, 65535]);
        let geometry = geometry(320, 320, 1.0);
        draw_ellipse_mouth(&mut image, &geometry, None);
        let before = image.clone();
        let report = whiten_teeth(&mut image, &geometry, 80.0, &CancelToken::default())
            .expect("teeth whitening should not error");
        assert!(
            !report.detected,
            "closed mouth must not be treated as teeth"
        );
        assert!(report.skipped_reason.is_some());
        assert_eq!(
            image.as_raw(),
            before.as_raw(),
            "image must be unchanged when skipped"
        );
    }

    #[test]
    fn zero_amount_is_noop() {
        let mut image = canvas(320, 320, [52000, 40000, 36000, 65535]);
        let geometry = geometry(320, 320, 1.0);
        draw_ellipse_mouth(&mut image, &geometry, Some([52000, 50000, 43000, 65535]));
        let before = image.clone();
        let report = whiten_teeth(&mut image, &geometry, 0.0, &CancelToken::default())
            .expect("zero amount should succeed");
        assert!(!report.detected);
        assert_eq!(image.as_raw(), before.as_raw());
    }

    #[test]
    fn wide_smile_uses_widened_search_band() {
        let mut image = canvas(320, 320, [52000, 40000, 36000, 65535]);
        let geometry = geometry(320, 320, 1.0);
        let mouth_y = (geometry.mouth[0].1 + geometry.mouth[1].1) * 0.5;
        // 牙齿位于嘴角连线以上约 7px（1.22 倍窄带半宽，窄带覆盖不到）。
        // 这是「露牙较多的笑容」里牙齿垂直范围超出窄带的典型几何。
        let teeth_color = [50000u16, 48000, 41000, 65535];
        for y in (mouth_y as i32 - 8)..=(mouth_y as i32 - 6) {
            for x in 140..=180 {
                image.put_pixel(x as u32, y as u32, Rgba(teeth_color));
            }
        }
        let before = image.clone();
        let report = whiten_teeth(&mut image, &geometry, 80.0, &CancelToken::default())
            .expect("widened search should not error");
        assert!(
            report.detected,
            "wide smile should be detected via widening: {report:?}"
        );
        assert!(
            report.whitened_pixels > 30,
            "expected teeth pixels, got {}",
            report.whitened_pixels
        );
        assert!(
            report.notes.iter().any(|note| note.contains("加宽")),
            "report should explain the widened band: {:?}",
            report.notes
        );
        // 牙齿变白，嘴角附近皮肤不变。
        let center = image.get_pixel(160, mouth_y as u32 - 7).0;
        let before_center = before.get_pixel(160, mouth_y as u32 - 7).0;
        assert!(center[2] as f32 >= before_center[2] as f32);
        assert_eq!(image.get_pixel(5, 5).0, before.get_pixel(5, 5).0);
    }

    #[test]
    fn implausible_mouth_span_is_rejected() {
        let mut image = canvas(320, 320, [52000, 40000, 36000, 65535]);
        let mut geometry = geometry(320, 320, 1.0);
        geometry.mouth[1] = geometry.mouth[0]; // 张角为 0，关键点异常。
        let report = whiten_teeth(&mut image, &geometry, 50.0, &CancelToken::default())
            .expect("invalid geometry is reported, not panicked");
        assert!(!report.detected);
        assert!(report.skipped_reason.is_some());
    }
}
