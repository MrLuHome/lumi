//! 基于专用 ONNX 模型（`local_detection.onnx` + `local_inpainting.onnx`）的 AI 祛痘祛斑管线。
//!
//! 模型来源：`aoguai/skin-retouching-onnxruntime`（衍生自阿里 ModelScope `cv_unet_skin_retouching_torch`，Apache-2.0）。
//! - `local_detection.onnx`：输入 `[1, 3, 768, 768]` RGB `[0, 1]`，输出 `[1, 1, 768, 768]` 瑕疵 logits；
//! - `local_inpainting.onnx`：输入 `image [1, 3, 576, 576]` + `mask [1, 1, 576, 576]`（`1=保留, 0=修复`），
//!   输出 `[1, 3, 576, 576]` 修复后图像。
//!
//! 缺失模型文件时返回 `Ok(None)`，由调用方自动回退到传统算法路径。

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;

use crate::ai_engine::inference::ort_backend::OrtBackend;
use crate::ai_engine::model_registry::locate;
use crate::ai_engine::retouch::blemish::BlemishReport;
use crate::ai_engine::retouch::filter::box_mean;
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;

const DETECT_SIZE: usize = 768;
const INPAINT_SIZE: usize = 576;
const MODEL_SUBDIR: &str = "models/blemish";
const DETECT_FILE: &str = "local_detection.onnx";
const INPAINT_FILE: &str = "local_inpainting.onnx";

struct BlemishSessions {
    detect: Mutex<Session>,
    inpaint: Mutex<Session>,
}

static SESSIONS: OnceLock<Option<BlemishSessions>> = OnceLock::new();

fn find_model_pair() -> Option<(PathBuf, PathBuf)> {
    let mut dirs = locate::dev_base_dirs();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.to_path_buf());
            dirs.push(parent.join("resources"));
            if let Some(res) = parent.parent().map(|p| p.join("Resources")) {
                dirs.push(res.clone());
                dirs.push(res.join("resources"));
            }
        }
    }
    for dir in dirs {
        let d = dir.join(MODEL_SUBDIR).join(DETECT_FILE);
        let i = dir.join(MODEL_SUBDIR).join(INPAINT_FILE);
        if d.is_file() && i.is_file() {
            return Some((d, i));
        }
    }
    None
}

fn sessions() -> Option<&'static BlemishSessions> {
    SESSIONS
        .get_or_init(|| {
            let (detect_path, inpaint_path) = find_model_pair()?;
            let backend = OrtBackend::from_env().ok()?;
            let detect = backend
                .build_session(&detect_path, "blemish-local-detection")
                .ok()?;
            let inpaint = backend
                .build_session(&inpaint_path, "blemish-local-inpainting")
                .ok()?;
            Some(BlemishSessions {
                detect: Mutex::new(detect),
                inpaint: Mutex::new(inpaint),
            })
        })
        .as_ref()
}

pub fn model_available() -> bool {
    sessions().is_some()
}

/// 双线性缩放到目标尺寸（CHW 平面布局，RGB 0..1）。
fn resize_chw_bilinear(src: &[f32], sw: usize, sh: usize, channels: usize, dw: usize, dh: usize) -> Vec<f32> {
    let mut dst = vec![0.0f32; channels * dw * dh];
    let sx_scale = sw as f32 / dw.max(1) as f32;
    let sy_scale = sh as f32 / dh.max(1) as f32;
    for c in 0..channels {
        let s_off = c * sw * sh;
        let d_off = c * dw * dh;
        for y in 0..dh {
            let fy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, (sh - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let wy = fy - y0 as f32;
            for x in 0..dw {
                let fx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, (sw - 1) as f32);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let wx = fx - x0 as f32;

                let v00 = src[s_off + y0 * sw + x0];
                let v10 = src[s_off + y0 * sw + x1];
                let v01 = src[s_off + y1 * sw + x0];
                let v11 = src[s_off + y1 * sw + x1];
                let top = v00 * (1.0 - wx) + v10 * wx;
                let bot = v01 * (1.0 - wx) + v11 * wx;
                dst[d_off + y * dw + x] = top * (1.0 - wy) + bot * wy;
            }
        }
    }
    dst
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// 尝试用 ONNX 深度学习模型执行祛痘祛斑；模型不可用时返回 `Ok(None)`。
pub fn try_repair_blemishes_onnx(
    image: &mut Image16,
    mask: &SkinMask,
    amount: f32,
    cancel: &CancelToken,
) -> AppResult<Option<BlemishReport>> {
    let Some(sess) = sessions() else {
        return Ok(None);
    };
    let mw = mask.width as usize;
    let mh = mask.height as usize;
    if mw < 16 || mh < 16 || amount <= 0.0 {
        return Ok(Some(BlemishReport::default()));
    }
    cancel.check()?;

    // 1) 提取 ROI RGB 到 CHW [0, 1] 与模型所需的 [-1, 1]
    let mut roi_chw = vec![0.0f32; 3 * mw * mh];
    let mut roi_chw_norm = vec![0.0f32; 3 * mw * mh];
    let plane = mw * mh;
    for y in 0..mh {
        let gy = mask.y0 + y as i32;
        for x in 0..mw {
            let gx = mask.x0 + x as i32;
            if gx < 0 || gy < 0 || gx as u32 >= image.width() || gy as u32 >= image.height() {
                continue;
            }
            let p = image.get_pixel(gx as u32, gy as u32).0;
            let idx = y * mw + x;
            let r = p[0] as f32 / CHANNEL_MAX;
            let g = p[1] as f32 / CHANNEL_MAX;
            let b = p[2] as f32 / CHANNEL_MAX;
            roi_chw[idx] = r;
            roi_chw[plane + idx] = g;
            roi_chw[2 * plane + idx] = b;
            roi_chw_norm[idx] = r * 2.0 - 1.0;
            roi_chw_norm[plane + idx] = g * 2.0 - 1.0;
            roi_chw_norm[2 * plane + idx] = b * 2.0 - 1.0;
        }
    }

    // 2) 运行 local_detection.onnx (1x3x768x768 [-1,1] -> 1x1x768x768 logits)
    let det_input = resize_chw_bilinear(&roi_chw_norm, mw, mh, 3, DETECT_SIZE, DETECT_SIZE);
    let det_tensor = Tensor::from_array(([1usize, 3, DETECT_SIZE, DETECT_SIZE], det_input))
        .map_err(|e| AppError::Task(format!("构建祛痘检测张量失败：{e}")))?;

    let logits_768: Vec<f32> = {
        let mut guard = sess
            .detect
            .lock()
            .map_err(|_| AppError::Task("祛痘检测会话锁中毒".into()))?;
        let outputs = guard
            .run(ort::inputs![det_tensor])
            .map_err(|e| AppError::Task(format!("祛痘检测模型推理失败：{e}")))?;
        let (_shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| AppError::Task(format!("读取祛痘检测输出失败：{e}")))?;
        data.to_vec()
    };
    cancel.check()?;

    let mut prob_768 = vec![0.0f32; DETECT_SIZE * DETECT_SIZE];
    for (dst, &logit) in prob_768.iter_mut().zip(logits_768.iter()) {
        *dst = sigmoid(logit);
    }

    // 映射回 ROI 尺寸并叠加皮肤蒙版保护（眼/眉/唇/发丝绝不进入修复）
    let prob_roi = resize_chw_bilinear(&prob_768, DETECT_SIZE, DETECT_SIZE, 1, mw, mh);
    let mut blemish_alpha = vec![0.0f32; plane];
    let mut detected_pixels = 0usize;
    for i in 0..plane {
        if mask.alpha[i] <= 0.35 {
            continue;
        }
        let p = prob_roi[i];
        let soft = if p < 0.35 {
            0.0
        } else if p >= 0.50 {
            1.0
        } else {
            p
        };
        let w = soft * mask.alpha[i];
        if w > 0.05 {
            blemish_alpha[i] = w;
            detected_pixels += 1;
        }
    }

    if detected_pixels < 4 {
        return Ok(Some(BlemishReport {
            detected: 0,
            repaired: 0,
            skipped_reason: None,
        }));
    }

    // 3) 构造 local_inpainting.onnx 输入（1=保留, 0=修复）
    let strength = (amount / 100.0).clamp(0.0, 1.0);
    let mut keep_mask_roi = vec![1.0f32; plane];
    for i in 0..plane {
        keep_mask_roi[i] = (1.0 - blemish_alpha[i]).clamp(0.0, 1.0);
    }

    let inp_img_576 = resize_chw_bilinear(&roi_chw_norm, mw, mh, 3, INPAINT_SIZE, INPAINT_SIZE);
    let inp_mask_576 = resize_chw_bilinear(&keep_mask_roi, mw, mh, 1, INPAINT_SIZE, INPAINT_SIZE);
    let mut masked_img_576 = vec![0.0f32; 3 * INPAINT_SIZE * INPAINT_SIZE];
    let p576 = INPAINT_SIZE * INPAINT_SIZE;
    for c in 0..3 {
        for i in 0..p576 {
            masked_img_576[c * p576 + i] = inp_img_576[c * p576 + i] * inp_mask_576[i];
        }
    }

    let img_tensor = Tensor::from_array(([1usize, 3, INPAINT_SIZE, INPAINT_SIZE], masked_img_576))
        .map_err(|e| AppError::Task(format!("构建祛痘修复图像张量失败：{e}")))?;
    let mask_tensor = Tensor::from_array(([1usize, 1, INPAINT_SIZE, INPAINT_SIZE], inp_mask_576))
        .map_err(|e| AppError::Task(format!("构建祛痘修复蒙版张量失败：{e}")))?;

    let inpainted_576: Vec<f32> = {
        let mut guard = sess
            .inpaint
            .lock()
            .map_err(|_| AppError::Task("祛痘修复会话锁中毒".into()))?;
        let outputs = guard
            .run(ort::inputs![
                "image" => img_tensor,
                "mask" => mask_tensor,
            ])
            .map_err(|e| AppError::Task(format!("祛痘修复模型推理失败：{e}")))?;
        let (_shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| AppError::Task(format!("读取祛痘修复输出失败：{e}")))?;
        data.to_vec()
    };
    cancel.check()?;

    let mut inpainted_roi = resize_chw_bilinear(&inpainted_576, INPAINT_SIZE, INPAINT_SIZE, 3, mw, mh);
    for v in &mut inpainted_roi {
        *v = ((*v + 1.0) * 0.5).clamp(0.0, 1.0);
    }

    // 4) 保留原图 4px 高频微纹理（毛孔细节），避免局部重绘丢失皮肤质感
    let lr = box_mean(&roi_chw[0..plane], mask.width, mask.height, 4);
    let lg = box_mean(&roi_chw[plane..2 * plane], mask.width, mask.height, 4);
    let lb = box_mean(&roi_chw[2 * plane..3 * plane], mask.width, mask.height, 4);

    let mut repaired_px = 0usize;
    for y in 0..mh {
        let gy = mask.y0 + y as i32;
        for x in 0..mw {
            let idx = y * mw + x;
            let w_b = blemish_alpha[idx] * strength;
            if w_b <= 0.01 {
                continue;
            }
            let gx = mask.x0 + x as i32;
            if gx < 0 || gy < 0 || gx as u32 >= image.width() || gy as u32 >= image.height() {
                continue;
            }
            let hf_r = roi_chw[idx] - lr[idx];
            let hf_g = roi_chw[plane + idx] - lg[idx];
            let hf_b = roi_chw[2 * plane + idx] - lb[idx];

            let pred_r = (inpainted_roi[idx] + hf_r * 0.35).clamp(0.0, 1.0);
            let pred_g = (inpainted_roi[plane + idx] + hf_g * 0.35).clamp(0.0, 1.0);
            let pred_b = (inpainted_roi[2 * plane + idx] + hf_b * 0.35).clamp(0.0, 1.0);

            let out_r = roi_chw[idx] * (1.0 - w_b) + pred_r * w_b;
            let out_g = roi_chw[plane + idx] * (1.0 - w_b) + pred_g * w_b;
            let out_b = roi_chw[2 * plane + idx] * (1.0 - w_b) + pred_b * w_b;

            let px = image.get_pixel_mut(gx as u32, gy as u32);
            px.0[0] = (out_r * CHANNEL_MAX).round() as u16;
            px.0[1] = (out_g * CHANNEL_MAX).round() as u16;
            px.0[2] = (out_b * CHANNEL_MAX).round() as u16;
            repaired_px += 1;
        }
    }

    Ok(Some(BlemishReport {
        detected: (detected_pixels / 16).max(1),
        repaired: (repaired_px / 16).max(1),
        skipped_reason: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::FaceEngine;
    use crate::ai_engine::face_frame::FaceFrame;
    use crate::ai_engine::skin_segmentation::build_skin_mask;
    use crate::image_engine::buffer::fit_within;
    use crate::image_engine::decoder;
    use crate::image_engine::params::ManualMask;

    #[test]
    fn onnx_blemish_repairs_real_acne_portrait() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest_dir.parent().unwrap();
        let photo = root.join("test-assets/skin-v3/real/acne-side-02-sedef94.jpg");
        let yunet = manifest_dir.join("resources/models/yunet/face_detection_yunet_2023mar.onnx");
        if !photo.is_file() || !yunet.is_file() || !model_available() {
            return;
        }
        let decoded = decoder::decode(&photo).unwrap();
        let mut preview = fit_within(&decoded.image, 1280);
        let (pw, ph) = preview.dimensions();
        let detected = FaceEngine::default()
            .detect(&yunet, &preview, pw, ph, &mut |_, _| {})
            .unwrap();
        let frames: Vec<FaceFrame> = detected
            .faces
            .iter()
            .map(|f| FaceFrame::from_detected(f, pw, ph))
            .collect();
        let Some(face) = frames.iter().find(|f| f.is_usable()) else {
            return;
        };
        let mask = build_skin_mask(&preview, face, &ManualMask::default()).unwrap();
        let before = preview.clone();
        let t0 = std::time::Instant::now();
        let report = try_repair_blemishes_onnx(&mut preview, &mask, 90.0, &CancelToken::default())
            .unwrap()
            .expect("ONNX 祛痘模型应可用");
        let elapsed_ms = t0.elapsed().as_millis();

        let changed_px = before
            .pixels()
            .zip(preview.pixels())
            .filter(|(a, b)| a.0 != b.0)
            .count();
        eprintln!(
            "[ONNX Blemish] detected={}, repaired={}, changed_px={}, elapsed={}ms",
            report.detected, report.repaired, changed_px, elapsed_ms
        );
        assert!(report.detected > 0, "ONNX 模型应检测到真实痘印");
        assert!(changed_px > 50, "ONNX 模型应实际修复痘印像素");
    }
}
