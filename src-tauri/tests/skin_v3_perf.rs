//! Skin Engine V3 · 阶段 5：性能与内存测量。
//!
//! 运行（debug 构建，数值用于相对比较与回归，不代表 release 绝对性能）：
//! ```text
//! cargo test --test skin_v3_perf -- --nocapture --test-threads=1
//! ```
//!
//! 测量：
//! 1. 完整渲染链（解码后 `render_with_report`：检测/蒙版/磨皮/融合）在
//!    1600px 预览、3200px 1:1、4243px（≈12MP）下的墙钟耗时；
//! 2. 磨皮引擎单独耗时（`build_skin_mask` + `run_skin_retouch`），拆出蒙版/引擎两段；
//! 3. 引擎内部缓冲的显存/内存估算公式（`bytes ≈ 66 × ROI 像素`，见报告），
//!    并对 24MP/40MP 做外推与风险说明（不在测试里真的跑 40MP，避免测试机 OOM）。

use std::time::Instant;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::skin_engine::run_skin_retouch;
use lumi_retouch_lib::ai_engine::skin_segmentation::build_skin_mask;
use lumi_retouch_lib::image_engine::buffer::{fit_within, resize, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, EditParams, FaceBeauty, ManualMask};
use lumi_retouch_lib::image_engine::pipeline::render_with_report;

fn fixtures() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v2_preview")
}

fn yunet_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn detect(image: &Image16) -> Vec<FaceFrame> {
    let (w, h) = image.dimensions();
    FaceEngine::default()
        .detect(&yunet_path(), image, w, h, &mut |_, _| {})
        .expect("yunet detect")
        .faces
        .iter()
        .map(|f| FaceFrame::from_detected(f, w, h))
        .collect()
}

/// 前端默认三档「精修」的实际参数（`slim.ts` 映射结果）。
fn refined_params(faces: &[FaceFrame]) -> EditParams {
    let mut params = EditParams::default();
    for face in faces {
        params.faces.push(FaceBeauty {
            face_id: face.id,
            face_uuid: face.uuid.clone(),
            enabled: true,
            beauty: BeautyParams {
                skin_smooth: 50.2,
                texture: 58.5,
                detail: 32.2,
                ..BeautyParams::default()
            },
        });
    }
    params
}

#[test]
fn perf_full_pipeline_by_resolution() {
    let decoded = decoder::decode(&fixtures().join("02-rough-tone_DSCF0053.jpg")).expect("decode");
    let base = fit_within(&decoded.image, 1600);
    let (bw, bh) = base.dimensions();

    for target_edge in [1600u32, 3200, 4243] {
        let (w, h) = if target_edge == bw {
            (bw, bh)
        } else {
            let scale = target_edge as f32 / bw.max(bh) as f32;
            ((bw as f32 * scale).round() as u32, (bh as f32 * scale).round() as u32)
        };
        let image = resize(&base, w, h);
        let mp = (w as f64 * h as f64) / 1.0e6;

        let t0 = Instant::now();
        let faces = detect(&image);
        let detect_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(!faces.is_empty(), "应检测到人脸 {w}x{h}");

        let params = refined_params(&faces);
        let t1 = Instant::now();
        let (out, report) = render_with_report(
            &image,
            &params,
            &faces,
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("render");
        let render_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let beauty: f32 = report.faces.iter().map(|f| f.skin_mean_delta).sum::<f32>()
            / report.faces.len().max(1) as f32;
        let _ = out;
        println!(
            "pipeline {w}x{h} ({mp:.1}MP): detect {detect_ms:.0}ms, render {render_ms:.0}ms, meanΔ {beauty:.4}"
        );
    }
}

#[test]
fn perf_engine_stage_breakdown() {
    let decoded = decoder::decode(&fixtures().join("02-rough-tone_DSCF0053.jpg")).expect("decode");
    let base = fit_within(&decoded.image, 1600);
    let (bw, bh) = base.dimensions();
    let beauty = BeautyParams {
        skin_smooth: 70.0,
        texture: 58.5,
        detail: 32.2,
        ..BeautyParams::default()
    };

    for target_edge in [1600u32, 3200, 4243] {
        let scale = target_edge as f32 / bw.max(bh) as f32;
        let (w, h) = if target_edge == bw {
            (bw, bh)
        } else {
            ((bw as f32 * scale).round() as u32, (bh as f32 * scale).round() as u32)
        };
        let image = resize(&base, w, h);
        let faces = detect(&image);
        let face = &faces[0];

        let t0 = Instant::now();
        let mask = build_skin_mask(&image, face, &ManualMask::default()).expect("mask");
        let mask_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let geometry = FaceGeometry::from_face(face, w, h).expect("geometry");
        let roi_px = (mask.width as usize) * (mask.height as usize);

        let t1 = Instant::now();
        let mut out = image.clone();
        let res = run_skin_retouch(
            &mut out,
            &mask,
            &geometry,
            &beauty,
            0.0,
            &CancelToken::default(),
        )
        .expect("engine");
        let engine_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let mp = (w as f64 * h as f64) / 1.0e6;
        // 引擎内主要 f32 平面：rgb+orig(6) + low/high(6) + protect(1) + process_w(1)
        // + adaptive(1) + recovery(1) + 质量评估临时(2) ≈ 18 × 4B ≈ 72B/ROI 像素；
        // 这里用 66B 作为实测偏保守的估计（部分平面按需释放）。
        let est_mb = (roi_px as f64 * 66.0) / (1024.0 * 1024.0);
        println!(
            "engine {w}x{h} ({mp:.1}MP): mask {mask_ms:.0}ms, engine {engine_ms:.0}ms, ROI {}x{} ({roi_px} px), est RSS {est_mb:.0}MB, keep {:.3}, recovered {}",
            mask.width,
            mask.height,
            res.quality.skin.texture_keep_ratio,
            res.texture_recovered
        );
    }
}
