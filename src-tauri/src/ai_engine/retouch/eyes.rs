//! 黑眼圈、眼下细纹、额头细纹、法令纹。
//!
//! 全部基于关键点局部蒙版：
//! - 黑眼圈只处理眼睛下方的椭圆，眼睛与眉毛权重为 0；
//! - 细纹只做小半径边缘保护平滑，并以蒙版权重限制强度；
//! - 默认参数为 0，用户开启后才生效。

use crate::ai_engine::face_frame::FaceGeometry;
use crate::ai_engine::retouch::filter::luma;
use crate::ai_engine::retouch::lab::{chroma, lab_to_srgb, srgb_to_lab};
use crate::ai_engine::retouch::smoothing::line_smoothing;
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::AppResult;
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::BeautyParams;

pub fn treat_eye_area(
    image: &mut Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    beauty: &BeautyParams,
    cancel: &CancelToken,
) -> AppResult<()> {
    if beauty.dark_circles == 0.0
        && beauty.eye_lines == 0.0
        && beauty.forehead_lines == 0.0
        && beauty.nasolabial == 0.0
    {
        return Ok(());
    }

    let width = mask.width;
    let height = mask.height;
    let count = (width * height) as usize;
    let eye_right = geometry.to_local(geometry.eyes[0].0, geometry.eyes[0].1);
    let eye_left = geometry.to_local(geometry.eyes[1].0, geometry.eyes[1].1);

    // 黑眼圈：先以脸颊 L* 为目标做提亮，再轻微降低冷色偏。
    // 阶段 B 修复：旧实现把 sRGB 亮度 cheek_luma(0..1)*100 当成 Lab L*(0..100) 用，
    // 中调皮肤 L*≈80 而 luma*100≈60，导致 lift 恒为 0（阶段 0 实测眼周 ΔRGB 仅
    // 0.001–0.002）。现在参考值与当前值都统一到 L* 空间；参考脸颊同时排除眼下暗区，
    // 避免“用被黑眼圈污染的脸颊当目标”。
    if beauty.dark_circles > 0.0 {
        let cheek_lstar = cheek_reference_lstar(image, mask, geometry, cancel)?;
        let amount = beauty.dark_circles / 100.0;
        for y in 0..height {
            if y % 64 == 0 {
                cancel.check()?;
            }
            for x in 0..width {
                let index = (y * width + x) as usize;
                if mask.alpha[index] <= 0.02 {
                    continue;
                }
                let (u, v) =
                    geometry.to_local((mask.x0 + x as i32) as f32, (mask.y0 + y as i32) as f32);
                let weight =
                    under_eye_weight(u, v, eye_right).max(under_eye_weight(u, v, eye_left)) * 0.85;
                if weight <= 0.02 {
                    continue;
                }
                let image_x = mask.x0 as u32 + x;
                let image_y = mask.y0 as u32 + y;
                if image_x >= image.width() || image_y >= image.height() {
                    continue;
                }
                let pixel = image.get_pixel(image_x, image_y).0;
                let r = pixel[0] as f32 / CHANNEL_MAX;
                let g = pixel[1] as f32 / CHANNEL_MAX;
                let b = pixel[2] as f32 / CHANNEL_MAX;
                let mut lab = srgb_to_lab(r, g, b);
                if lab[0] >= cheek_lstar {
                    continue;
                }
                // 单像素提亮上限 12 L*（黑眼圈通常 5–10 L*），避免局部过曝；
                // 系数 0.70 使满强度、权重 0.85 时仍留有余量，观感自然。
                let lift = (cheek_lstar - lab[0]).max(0.0).min(12.0) * 0.70 * amount * weight;
                lab[0] += lift;
                lab[0] = lab[0].min(96.0);
                // 降低偏紫/偏蓝的色度，避免眼下发青。
                let original = chroma(lab[1], lab[2]);
                if original > 0.5 {
                    let scale = (1.0 - 0.18 * amount * weight).max(0.6);
                    lab[1] *= scale;
                    lab[2] *= scale;
                }
                let rgb = lab_to_srgb(lab[0], lab[1], lab[2]);
                let pixel = image.get_pixel_mut(image_x, image_y);
                for channel in 0..3 {
                    pixel.0[channel] = (rgb[channel] * CHANNEL_MAX).round() as u16;
                }
            }
        }
    }

    // 细纹：一次小半径平滑，权重按三种细纹的最大值合成。
    if beauty.eye_lines > 0.0 || beauty.forehead_lines > 0.0 || beauty.nasolabial > 0.0 {
        // 先用 ROI 内真实亮度填满 plane（禁止 0 填充）：0 会被 guided/box 均值
        // 拉进邻域，产生横向条纹与异常比值。
        let mut plane = vec![0f32; count];
        let mut weights = vec![0f32; count];
        for y in 0..height {
            for x in 0..width {
                let index = (y * width + x) as usize;
                let image_x = mask.x0 as u32 + x;
                let image_y = mask.y0 as u32 + y;
                if image_x >= image.width() || image_y >= image.height() {
                    continue;
                }
                plane[index] = luma(image.get_pixel(image_x, image_y).0);
                if mask.alpha[index] <= 0.05 {
                    continue;
                }
                if plane[index] < 0.10 || plane[index] > 0.95 {
                    // 睫毛、高光不做平滑。
                    continue;
                }
                let (u, v) = geometry.to_local(image_x as f32, image_y as f32);
                let eye = eye_ring_weight(u, v, eye_right).max(eye_ring_weight(u, v, eye_left))
                    * (beauty.eye_lines / 100.0);
                let forehead = forehead_weight(u, v) * (beauty.forehead_lines / 100.0);
                let naso = nasolabial_weight(u, v) * (beauty.nasolabial / 100.0);
                weights[index] = eye.max(forehead).max(naso).clamp(0.0, 1.0);
            }
        }
        let smoothed = line_smoothing(&plane, width, height, &weights, 100.0, 2, cancel)?;
        for y in 0..height {
            for x in 0..width {
                let index = (y * width + x) as usize;
                if weights[index] <= 0.01 || plane[index] <= 0.001 {
                    continue;
                }
                let image_x = mask.x0 as u32 + x;
                let image_y = mask.y0 as u32 + y;
                let ratio = smoothed[index] / plane[index];
                let pixel = image.get_pixel_mut(image_x, image_y);
                for channel in 0..3 {
                    let value = pixel.0[channel] as f32 * ratio;
                    pixel.0[channel] = value.clamp(0.0, CHANNEL_MAX).round() as u16;
                }
            }
        }
    }

    Ok(())
}

pub(crate) fn under_eye_weight(u: f32, v: f32, eye: (f32, f32)) -> f32 {
    let distance = (((u - eye.0) / 0.34).powi(2) + ((v - eye.1 - 0.30) / 0.20).powi(2)).sqrt();
    let ellipse = 1.0 - smoothstep(0.65, 1.0, distance);
    // 避开眼球与眉毛。
    let eye_guard = smoothstep(
        0.85,
        1.05,
        (((u - eye.0) / 0.32).powi(2) + ((v - eye.1) / 0.22).powi(2)).sqrt(),
    );
    let brow_guard = smoothstep(-0.10, -0.02, v - eye.1);
    ellipse * eye_guard * brow_guard
}

fn eye_ring_weight(u: f32, v: f32, eye: (f32, f32)) -> f32 {
    let distance = (((u - eye.0) / 0.34).powi(2) + ((v - eye.1) / 0.24).powi(2)).sqrt();
    let band = smoothstep(1.02, 1.22, distance) * (1.0 - smoothstep(1.55, 2.05, distance));
    let below = smoothstep(-0.05, 0.05, v - eye.1);
    band * below
}

pub(crate) fn forehead_weight(u: f32, v: f32) -> f32 {
    let vertical = smoothstep(-1.15, -1.00, v) * (1.0 - smoothstep(-0.45, -0.30, v));
    let horizontal = 1.0 - smoothstep(0.42, 0.62, u.abs());
    vertical * horizontal
}

pub(crate) fn nasolabial_weight(u: f32, v: f32) -> f32 {
    let right = ((u - 0.52) / 0.18).powi(2) + ((v - 0.82) / 0.42).powi(2);
    let left = ((u + 0.52) / 0.18).powi(2) + ((v - 0.82) / 0.42).powi(2);
    let distance = right.min(left).sqrt();
    (1.0 - smoothstep(0.55, 1.0, distance)) * 0.8
}

/// 脸颊参考亮度（Lab L*，0..100）。
///
/// 旧实现返回 sRGB 亮度 0..1（并在调用处误乘 100 当 L* 用），且采样区
/// v∈(0.20,0.75) 与眼下椭圆 (v≈0.30) 重叠，参考值被黑眼圈自身拉低。
/// 现在：统一返回 L*，并排除 `under_eye_weight > 0.10` 的眼下像素。
fn cheek_reference_lstar(
    image: &Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    cancel: &CancelToken,
) -> AppResult<f32> {
    let eye_right = geometry.to_local(geometry.eyes[0].0, geometry.eyes[0].1);
    let eye_left = geometry.to_local(geometry.eyes[1].0, geometry.eyes[1].1);
    let mut sum = 0f32;
    let mut count = 0f32;
    let step = 3u32;
    for y in (0..mask.height).step_by(step as usize) {
        if y % 96 == 0 {
            cancel.check()?;
        }
        for x in (0..mask.width).step_by(step as usize) {
            let index = (y * mask.width + x) as usize;
            if mask.alpha[index] <= 0.6 {
                continue;
            }
            let image_x = mask.x0 as u32 + x;
            let image_y = mask.y0 as u32 + y;
            if image_x >= image.width() || image_y >= image.height() {
                continue;
            }
            let (u, v) = geometry.to_local(image_x as f32, image_y as f32);
            // 采样区域保持与旧实现一致（脸颊/颧部），但避开眼下暗区。
            if !(u.abs() > 0.30 && u.abs() < 0.75 && v > 0.20 && v < 0.75) {
                continue;
            }
            let under = under_eye_weight(u, v, eye_right).max(under_eye_weight(u, v, eye_left));
            if under > 0.10 {
                continue;
            }
            let l = luma(image.get_pixel(image_x, image_y).0);
            sum += srgb_to_lab(l, l, l)[0];
            count += 1.0;
        }
    }
    Ok(if count > 0.0 {
        sum / count
    } else {
        // 回退：拿不到干净脸颊时按中性中间调处理，宁可少提亮也不要过曝。
        65.0
    })
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
