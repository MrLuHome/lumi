//! 基于专用 ONNX 模型（`local_detection.onnx` + `local_inpainting.onnx`）的 AI 祛痘祛斑管线。
//!
//! 模型来源：`aoguai/skin-retouching-onnxruntime`（衍生自阿里 ModelScope `cv_unet_skin_retouching_torch`，Apache-2.0）。
//! - `local_detection.onnx`：输入 `[1, 3, 768, 768]` RGB `[0, 1]`，输出 `[1, 1, 768, 768]` 瑕疵 logits；
//! - `local_inpainting.onnx`：输入 `image [1, 3, 576, 576]` + `mask [1, 1, 576, 576]`（`1=保留, 0=修复`），
//!   输出 `[1, 3, 576, 576]` 修复后图像。
//!
//! 缺失模型文件时返回 `Ok(None)`，由调用方自动回退到传统算法路径。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use ort::session::Session;
use ort::value::Tensor;

use crate::ai_engine::cache::BudgetCache;
use crate::ai_engine::execution::{AiExecutionReport, AiExecutionStatus};
use crate::ai_engine::inference::ort_backend::OrtBackend;
use crate::ai_engine::model_registry::{locate, manager};
use crate::ai_engine::retouch::blemish::BlemishReport;
use crate::ai_engine::retouch::heal;
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;

const DETECT_SIZE: usize = 768;
const INPAINT_SIZE: usize = 576;
const DETECT_MODEL_ID: &str = "blemish-local-detection";
const INPAINT_MODEL_ID: &str = "blemish-local-inpainting";
const MODEL_VERSION: &str = "1.0.0";
const MODEL_SUBDIR: &str = "models/blemish";

struct BlemishSessions {
    detect: Mutex<Session>,
    inpaint: Mutex<Session>,
}

type BlemishInitResult = Result<BlemishSessions, (AiExecutionStatus, String)>;
static SESSIONS: OnceLock<BlemishInitResult> = OnceLock::new();

struct HealCacheEntry {
    rgb: Vec<f32>,
    touched: Vec<bool>,
    components: usize,
    detected_pixels: usize,
    touched_px: usize,
}

static HEAL_CACHE: OnceLock<Mutex<BudgetCache<u64, Arc<HealCacheEntry>>>> = OnceLock::new();

fn heal_cache() -> &'static Mutex<BudgetCache<u64, Arc<HealCacheEntry>>> {
    HEAL_CACHE.get_or_init(|| Mutex::new(BudgetCache::new(64 * 1024 * 1024)))
}

fn blemish_roi_fingerprint(roi_hwc: &[f32], mw: usize, mh: usize) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |b: u8| {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for byte in (mw as u32).to_le_bytes() {
        mix(byte);
    }
    for byte in (mh as u32).to_le_bytes() {
        mix(byte);
    }
    let step = (roi_hwc.len() / 512).max(1);
    for &v in roi_hwc.iter().step_by(step) {
        mix((v.clamp(0.0, 1.0) * 255.0) as u8);
    }
    hash
}

fn candidate_dirs() -> Vec<PathBuf> {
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
    dirs
}

fn sessions() -> Result<&'static BlemishSessions, (AiExecutionStatus, String)> {
    let res = SESSIONS.get_or_init(|| {
        let dirs = candidate_dirs();
        let det_spec = manager::MANAGED_MODELS
            .iter()
            .find(|m| m.id == DETECT_MODEL_ID)
            .ok_or_else(|| {
                (
                    AiExecutionStatus::ModelLoadFailed,
                    format!("模型 {DETECT_MODEL_ID} 未在 ModelManager 中登记"),
                )
            })?;
        let inp_spec = manager::MANAGED_MODELS
            .iter()
            .find(|m| m.id == INPAINT_MODEL_ID)
            .ok_or_else(|| {
                (
                    AiExecutionStatus::ModelLoadFailed,
                    format!("模型 {INPAINT_MODEL_ID} 未在 ModelManager 中登记"),
                )
            })?;

        let det_rep = manager::verify_model(det_spec, &dirs);
        if !det_rep.found {
            return Err((
                AiExecutionStatus::ModelUnavailable,
                det_rep
                    .error
                    .unwrap_or_else(|| format!("缺失模型 {MODEL_SUBDIR}/{}", det_spec.file_name)),
            ));
        }
        if !det_rep.is_valid() {
            return Err((
                AiExecutionStatus::ModelLoadFailed,
                det_rep
                    .error
                    .unwrap_or_else(|| "祛痘检测模型 SHA256/体积校验失败".into()),
            ));
        }

        let inp_rep = manager::verify_model(inp_spec, &dirs);
        if !inp_rep.found {
            return Err((
                AiExecutionStatus::ModelUnavailable,
                inp_rep
                    .error
                    .unwrap_or_else(|| format!("缺失模型 {MODEL_SUBDIR}/{}", inp_spec.file_name)),
            ));
        }
        if !inp_rep.is_valid() {
            return Err((
                AiExecutionStatus::ModelLoadFailed,
                inp_rep
                    .error
                    .unwrap_or_else(|| "祛痘修复模型 SHA256/体积校验失败".into()),
            ));
        }

        let detect_path = PathBuf::from(det_rep.path.expect("validated report has path"));
        let inpaint_path = PathBuf::from(inp_rep.path.expect("validated report has path"));
        let backend = OrtBackend::from_env().map_err(|e| {
            (
                AiExecutionStatus::ModelLoadFailed,
                format!("ONNX Runtime 初始化失败：{e}"),
            )
        })?;
        let detect = backend
            .build_session(&detect_path, DETECT_MODEL_ID)
            .map_err(|e| {
                (
                    AiExecutionStatus::ModelLoadFailed,
                    format!("创建祛痘检测会话失败：{e}"),
                )
            })?;
        let inpaint = backend
            .build_session(&inpaint_path, INPAINT_MODEL_ID)
            .map_err(|e| {
                (
                    AiExecutionStatus::ModelLoadFailed,
                    format!("创建祛痘修复会话失败：{e}"),
                )
            })?;
        Ok(BlemishSessions {
            detect: Mutex::new(detect),
            inpaint: Mutex::new(inpaint),
        })
    });
    match res {
        Ok(s) => Ok(s),
        Err(e) => Err(e.clone()),
    }
}

pub fn model_available() -> bool {
    sessions().is_ok()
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

/// 执行 ONNX 深度学习祛痘祛斑管线，返回 `(Option<BlemishReport>, AiExecutionReport)`。
pub fn execute_blemishes_onnx(
    image: &mut Image16,
    mask: &SkinMask,
    amount: f32,
    cancel: &CancelToken,
) -> AppResult<(Option<BlemishReport>, AiExecutionReport)> {
    let sess = match sessions() {
        Ok(s) => s,
        Err((status, msg)) => {
            let rep = match status {
                AiExecutionStatus::ModelUnavailable => AiExecutionReport::unavailable(
                    "blemishRepair",
                    DETECT_MODEL_ID,
                    msg,
                    mask.width,
                    mask.height,
                ),
                _ => AiExecutionReport::load_failed(
                    "blemishRepair",
                    DETECT_MODEL_ID,
                    msg,
                    mask.width,
                    mask.height,
                ),
            };
            return Ok((None, rep));
        }
    };
    let mw = mask.width as usize;
    let mh = mask.height as usize;
    if mw < 16 || mh < 16 || amount <= 0.0 {
        return Ok((
            Some(BlemishReport::default()),
            AiExecutionReport::skipped(
                "blemishRepair",
                Some(DETECT_MODEL_ID),
                "强度为 0 或皮肤区域过小",
                mask.width,
                mask.height,
            ),
        ));
    }
    let started = Instant::now();
    cancel.check()?;

    // 1) 提取 ROI RGB 到 HWC [0, 1]（供 Heal v4）与 CHW [-1, 1]（供检测模型）
    let plane = mw * mh;
    let mut roi_hwc = vec![0.0f32; 3 * plane];
    let mut roi_chw_norm = vec![0.0f32; 3 * plane];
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
            roi_hwc[idx * 3] = r;
            roi_hwc[idx * 3 + 1] = g;
            roi_hwc[idx * 3 + 2] = b;
            roi_chw_norm[idx] = r * 2.0 - 1.0;
            roi_chw_norm[plane + idx] = g * 2.0 - 1.0;
            roi_chw_norm[2 * plane + idx] = b * 2.0 - 1.0;
        }
    }

    let strength = (amount / 100.0).clamp(0.0, 1.0);
    let cache_key = blemish_roi_fingerprint(&roi_hwc, mw, mh);
    let cached_entry: Arc<HealCacheEntry> =
        if let Some(hit) = heal_cache().lock().ok().and_then(|mut c| c.get(&cache_key).cloned()) {
            hit
        } else {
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

            let prob_roi = resize_chw_bilinear(&prob_768, DETECT_SIZE, DETECT_SIZE, 1, mw, mh);
            let mut blemish_alpha = vec![0.0f32; plane];
            let mut detected_pixels = 0usize;
            for i in 0..plane {
                if mask.alpha[i] <= 0.25 {
                    continue;
                }
                let p = prob_roi[i];
                let soft = if p < 0.25 {
                    0.0
                } else if p >= 0.40 {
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

            let entry = if detected_pixels < 4 {
                HealCacheEntry {
                    rgb: Vec::new(),
                    touched: Vec::new(),
                    components: 0,
                    detected_pixels: 0,
                    touched_px: 0,
                }
            } else {
                // 3) Heal v4：满强度 1.0 计算并缓存，后续滑块调整只做线性混合
                let p576 = INPAINT_SIZE * INPAINT_SIZE;
                let mut inpaint_fn = |crop_hwc: &[f32], keep: &[f32]| -> AppResult<Vec<f32>> {
                    let mut masked_img_576 = vec![0.0f32; 3 * p576];
                    for i in 0..p576 {
                        let k = keep[i];
                        masked_img_576[i] = (crop_hwc[i * 3] * 2.0 - 1.0) * k;
                        masked_img_576[p576 + i] = (crop_hwc[i * 3 + 1] * 2.0 - 1.0) * k;
                        masked_img_576[2 * p576 + i] = (crop_hwc[i * 3 + 2] * 2.0 - 1.0) * k;
                    }
                    let img_tensor =
                        Tensor::from_array(([1usize, 3, INPAINT_SIZE, INPAINT_SIZE], masked_img_576))
                            .map_err(|e| AppError::Task(format!("构建祛痘修复图像张量失败：{e}")))?;
                    let mask_tensor =
                        Tensor::from_array(([1usize, 1, INPAINT_SIZE, INPAINT_SIZE], keep.to_vec()))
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

                    let mut out_hwc = vec![0.0f32; 3 * p576];
                    for i in 0..p576 {
                        out_hwc[i * 3] = ((inpainted_576[i] + 1.0) * 0.5).clamp(0.0, 1.0);
                        out_hwc[i * 3 + 1] = ((inpainted_576[p576 + i] + 1.0) * 0.5).clamp(0.0, 1.0);
                        out_hwc[i * 3 + 2] = ((inpainted_576[2 * p576 + i] + 1.0) * 0.5).clamp(0.0, 1.0);
                    }
                    Ok(out_hwc)
                };

                let heal_out = heal::heal_roi(
                    &roi_hwc,
                    mw,
                    mh,
                    &mask.alpha,
                    &blemish_alpha,
                    1.0,
                    &mut inpaint_fn,
                    cancel,
                )?;
                HealCacheEntry {
                    rgb: heal_out.rgb,
                    touched: heal_out.touched,
                    components: heal_out.stats.components,
                    detected_pixels,
                    touched_px: heal_out.stats.touched_px,
                }
            };
            let arc = Arc::new(entry);
            let bytes = arc.rgb.len() * std::mem::size_of::<f32>() + arc.touched.len();
            if let Ok(mut c) = heal_cache().lock() {
                c.insert(cache_key, Arc::clone(&arc), bytes);
            }
            arc
        };

    if cached_entry.detected_pixels < 4 || cached_entry.touched.is_empty() {
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let exec = AiExecutionReport::applied(
            "blemishRepair",
            DETECT_MODEL_ID,
            MODEL_VERSION,
            elapsed_ms,
            mask.width,
            mask.height,
            0,
        );
        return Ok((
            Some(BlemishReport {
                detected: 0,
                repaired: 0,
                skipped_reason: None,
                ai_report: Some(exec.clone()),
            }),
            exec,
        ));
    }

    // 4) 按当前强度线性混合缓存的满强度修复结果，未触及像素逐位保留原值
    for y in 0..mh {
        let gy = mask.y0 + y as i32;
        for x in 0..mw {
            let idx = y * mw + x;
            if !cached_entry.touched[idx] {
                continue;
            }
            let gx = mask.x0 + x as i32;
            if gx < 0 || gy < 0 || gx as u32 >= image.width() || gy as u32 >= image.height() {
                continue;
            }
            let px = image.get_pixel_mut(gx as u32, gy as u32);
            for c in 0..3 {
                let orig = roi_hwc[idx * 3 + c];
                let healed = cached_entry.rgb[idx * 3 + c];
                let blended = (orig * (1.0 - strength) + healed * strength).clamp(0.0, 1.0);
                px.0[c] = (blended * CHANNEL_MAX).round() as u16;
            }
        }
    }

    let repaired = if cached_entry.touched_px == 0 {
        0
    } else {
        (cached_entry.touched_px / 16).max(1)
    };
    let detected = cached_entry
        .components
        .max((cached_entry.detected_pixels / 16).max(1));
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let exec = AiExecutionReport::applied(
        "blemishRepair",
        INPAINT_MODEL_ID,
        MODEL_VERSION,
        elapsed_ms,
        mask.width,
        mask.height,
        cached_entry.touched_px as u64,
    );
    Ok((
        Some(BlemishReport {
            detected,
            repaired,
            skipped_reason: None,
            ai_report: Some(exec.clone()),
        }),
        exec,
    ))
}

/// 兼容旧签名：仅返回 `Option<BlemishReport>`。
pub fn try_repair_blemishes_onnx(
    image: &mut Image16,
    mask: &SkinMask,
    amount: f32,
    cancel: &CancelToken,
) -> AppResult<Option<BlemishReport>> {
    let (rep, exec) = execute_blemishes_onnx(image, mask, amount, cancel)?;
    if matches!(
        exec.status,
        AiExecutionStatus::ModelUnavailable | AiExecutionStatus::ModelLoadFailed
    ) {
        return Ok(None);
    }
    Ok(rep)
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
        assert!(photo.is_file(), "缺少真实测试照片: {}", photo.display());
        assert!(yunet.is_file(), "缺少 YuNet 模型: {}", yunet.display());
        assert!(model_available(), "local_detection/local_inpainting 模型不可用，禁止静默跳过");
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
