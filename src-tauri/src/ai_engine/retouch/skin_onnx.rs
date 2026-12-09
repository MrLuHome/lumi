//! 基于专用 AI 皮肤精修生成模型（`retouch_generator.onnx`）的智能磨皮/中性灰匀化引擎。
//!
//! 模型来源：`aoguai/skin-retouching-onnxruntime`（阿里 ModelScope `cv_unet_skin_retouching_torch`，Apache-2.0）。
//! 原理：模型输入 `[1, 3, 512, 512]` RGB `[-1, 1]`，输出 `[1, 3, 512, 512]` 的二次曲线修容图 `mg ∈ [0, 1]`：
//! `out = (1 - 2 * mg) * x^2 + 2 * mg * x`（`mg = 0.5` 为恒等映射）。
//! 天然消除斑驳阴影、法令纹与黑眼圈，同时 100% 保留原始毛孔肌理。
//! 若模型缺失则返回 `Ok(None)`，由调用方无缝回退到传统路径。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use ort::session::Session;
use ort::value::Tensor;

use crate::ai_engine::cache::BudgetCache;
use crate::ai_engine::execution::{AiExecutionReport, AiExecutionStatus};
use crate::ai_engine::inference::ort_backend::OrtBackend;
use crate::ai_engine::model_registry::{locate, manager};
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;

const GEN_SIDE: usize = 512;
const MODEL_ID: &str = "skin-retouch-generator";
const MODEL_VERSION: &str = "1.0.0";
const MODEL_SUBDIR: &str = "models/skin";
const GEN_FILE: &str = "retouch_generator.onnx";

type SessionInitResult = Result<Mutex<Session>, (AiExecutionStatus, String)>;
static GEN_SESSION: OnceLock<SessionInitResult> = OnceLock::new();
static MG_CACHE: OnceLock<Mutex<BudgetCache<u64, Arc<Vec<f32>>>>> = OnceLock::new();

fn mg_cache() -> &'static Mutex<BudgetCache<u64, Arc<Vec<f32>>>> {
    MG_CACHE.get_or_init(|| Mutex::new(BudgetCache::new(32 * 1024 * 1024)))
}

fn roi_fingerprint(roi_01: &[f32], mw: usize, mh: usize) -> u64 {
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
    let step = (roi_01.len() / 512).max(1);
    for &v in roi_01.iter().step_by(step) {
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

fn session() -> Result<&'static Mutex<Session>, (AiExecutionStatus, String)> {
    let res = GEN_SESSION.get_or_init(|| {
        let dirs = candidate_dirs();
        let Some(spec) = manager::MANAGED_MODELS.iter().find(|m| m.id == MODEL_ID) else {
            return Err((
                AiExecutionStatus::ModelLoadFailed,
                format!("模型 {MODEL_ID} 未在 ModelManager 中登记"),
            ));
        };
        let report = manager::verify_model(spec, &dirs);
        if !report.found {
            return Err((
                AiExecutionStatus::ModelUnavailable,
                report
                    .error
                    .unwrap_or_else(|| format!("缺失模型 {MODEL_SUBDIR}/{GEN_FILE}")),
            ));
        }
        if !report.is_valid() {
            return Err((
                AiExecutionStatus::ModelLoadFailed,
                report
                    .error
                    .unwrap_or_else(|| "模型 SHA256/体积校验失败".to_string()),
            ));
        }
        let path = PathBuf::from(report.path.expect("validated report has path"));
        let backend = OrtBackend::from_env().map_err(|e| {
            (
                AiExecutionStatus::ModelLoadFailed,
                format!("ONNX Runtime 初始化失败：{e}"),
            )
        })?;
        let sess = backend
            .build_session(&path, MODEL_ID)
            .map_err(|e| {
                (
                    AiExecutionStatus::ModelLoadFailed,
                    format!("创建模型会话失败：{e}"),
                )
            })?;
        Ok(Mutex::new(sess))
    });
    match res {
        Ok(s) => Ok(s),
        Err(e) => Err(e.clone()),
    }
}

pub fn model_available() -> bool {
    session().is_ok()
}

fn resize_chw_bilinear(
    src: &[f32],
    sw: usize,
    sh: usize,
    channels: usize,
    dw: usize,
    dh: usize,
) -> Vec<f32> {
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

/// 运行 AI 皮肤精修生成模型，返回 `(Option<受影响像素数>, AiExecutionReport)`。
pub fn execute_ai_skin_retouch(
    image: &mut Image16,
    mask: &SkinMask,
    strength_pct: f32,
    cancel: &CancelToken,
) -> AppResult<(Option<u64>, AiExecutionReport)> {
    let sess = match session() {
        Ok(s) => s,
        Err((status, msg)) => {
            let rep = match status {
                AiExecutionStatus::ModelUnavailable => {
                    AiExecutionReport::unavailable("skinRetouch", MODEL_ID, msg, mask.width, mask.height)
                }
                _ => AiExecutionReport::load_failed("skinRetouch", MODEL_ID, msg, mask.width, mask.height),
            };
            return Ok((None, rep));
        }
    };
    let degree = (strength_pct / 100.0).clamp(0.0, 1.0);
    if degree <= 0.001 || mask.width < 16 || mask.height < 16 {
        return Ok((
            Some(0),
            AiExecutionReport::skipped(
                "skinRetouch",
                Some(MODEL_ID),
                "强度为 0 或皮肤区域过小",
                mask.width,
                mask.height,
            ),
        ));
    }
    let started = Instant::now();
    cancel.check()?;

    let mw = mask.width as usize;
    let mh = mask.height as usize;
    let plane = mw * mh;
    let mut roi_01 = vec![0.0f32; 3 * plane];
    let mut roi_norm = vec![0.0f32; 3 * plane];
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
            roi_01[idx] = r;
            roi_01[plane + idx] = g;
            roi_01[2 * plane + idx] = b;
            roi_norm[idx] = r * 2.0 - 1.0;
            roi_norm[plane + idx] = g * 2.0 - 1.0;
            roi_norm[2 * plane + idx] = b * 2.0 - 1.0;
        }
    }

    let cache_key = roi_fingerprint(&roi_01, mw, mh);
    let mg_512: Arc<Vec<f32>> = if let Some(hit) = mg_cache().lock().ok().and_then(|mut c| c.get(&cache_key).cloned()) {
        hit
    } else {
        let gen_input = resize_chw_bilinear(&roi_norm, mw, mh, 3, GEN_SIDE, GEN_SIDE);
        let tensor = Tensor::from_array(([1usize, 3, GEN_SIDE, GEN_SIDE], gen_input))
            .map_err(|e| AppError::Task(format!("构建 AI 磨皮张量失败：{e}")))?;

        let vec_out: Vec<f32> = {
            let mut guard = sess
                .lock()
                .map_err(|_| AppError::Task("AI 磨皮会话锁中毒".into()))?;
            let outputs = guard
                .run(ort::inputs![tensor])
                .map_err(|e| AppError::Task(format!("AI 磨皮推理失败：{e}")))?;
            let (_shape, data) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| AppError::Task(format!("读取 AI 磨皮输出失败：{e}")))?;
            data.to_vec()
        };
        let arc = Arc::new(vec_out);
        let bytes = arc.len() * std::mem::size_of::<f32>();
        if let Ok(mut c) = mg_cache().lock() {
            c.insert(cache_key, Arc::clone(&arc), bytes);
        }
        arc
    };
    cancel.check()?;

    let mg_roi = resize_chw_bilinear(&mg_512, GEN_SIDE, GEN_SIDE, 3, mw, mh);
    let mut fused = 0u64;
    for y in 0..mh {
        let gy = mask.y0 + y as i32;
        for x in 0..mw {
            let idx = y * mw + x;
            let alpha = mask.alpha[idx];
            if alpha <= 0.01 {
                continue;
            }
            let gx = mask.x0 + x as i32;
            if gx < 0 || gy < 0 || gx as u32 >= image.width() || gy as u32 >= image.height() {
                continue;
            }
            let px = image.get_pixel_mut(gx as u32, gy as u32);
            for c in 0..3 {
                let x_val = roi_01[c * plane + idx];
                let mg = ((mg_roi[c * plane + idx] - 0.5) * degree + 0.5).clamp(0.0, 1.0);
                let pred = ((1.0 - 2.0 * mg) * x_val * x_val + 2.0 * mg * x_val).clamp(0.0, 1.0);
                let out = (x_val * (1.0 - alpha) + pred * alpha).clamp(0.0, 1.0);
                px.0[c] = (out * CHANNEL_MAX).round() as u16;
            }
            fused += 1;
        }
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    Ok((
        Some(fused),
        AiExecutionReport::applied(
            "skinRetouch",
            MODEL_ID,
            MODEL_VERSION,
            elapsed_ms,
            mask.width,
            mask.height,
            fused,
        ),
    ))
}

/// 兼容旧签名：仅返回受影响像素数（成功时 `Some(fused)`）。
pub fn try_apply_ai_skin_retouch(
    image: &mut Image16,
    mask: &SkinMask,
    strength_pct: f32,
    cancel: &CancelToken,
) -> AppResult<Option<u64>> {
    let (fused, report) = execute_ai_skin_retouch(image, mask, strength_pct, cancel)?;
    if matches!(
        report.status,
        AiExecutionStatus::ModelUnavailable | AiExecutionStatus::ModelLoadFailed
    ) {
        return Ok(None);
    }
    Ok(fused)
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
    fn onnx_skin_generator_runs_on_real_portrait() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest_dir.parent().unwrap();
        let photo = root.join("test-assets/skin-v3/real/normal-frontal-01-rainer.jpg");
        let yunet = manifest_dir.join("resources/models/yunet/face_detection_yunet_2023mar.onnx");
        assert!(photo.is_file(), "缺少真实测试照片: {}", photo.display());
        assert!(yunet.is_file(), "缺少 YuNet 模型: {}", yunet.display());
        assert!(model_available(), "retouch_generator.onnx 模型不可用，禁止静默跳过");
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
        let t0 = std::time::Instant::now();
        let fused = try_apply_ai_skin_retouch(&mut preview, &mask, 65.0, &CancelToken::default())
            .unwrap()
            .expect("retouch_generator.onnx 应可用");
        let elapsed_ms = t0.elapsed().as_millis();
        eprintln!("[ONNX SkinGenerator] fused_px={fused}, elapsed={elapsed_ms}ms");
        assert!(fused > 1000, "AI 磨皮生成模型应处理皮肤像素");
    }
}
