//! 阶段 0 性能基线：量化「一次渲染」里各段耗时，确认是否存在重复推理。

use std::path::PathBuf;
use std::time::Instant;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::skin_segmentation::{self, build_skin_mask};
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, EditParams, FaceBeauty, ManualMask};
use lumi_retouch_lib::image_engine::pipeline;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

#[test]
fn phase0_pipeline_timing() {
    let path = repo_root().join("beauty-validation/01-acne/DSCF0030.JPG");
    assert!(path.is_file(), "缺少素材：{}", path.display());

    let t0 = Instant::now();
    let decoded = decoder::decode(&path).expect("解码");
    let decode_ms = t0.elapsed().as_millis();

    let working = fit_within(&decoded.image, 1600);

    let t1 = Instant::now();
    let preview = fit_within(&working, 1800);
    let result = FaceEngine::default()
        .detect(
            &yunet_path(),
            &preview,
            working.width(),
            working.height(),
            &mut |_, _| {},
        )
        .expect("检测");
    let detect_ms = t1.elapsed().as_millis();
    let frame = FaceFrame::from_detected(&result.faces[0], working.width(), working.height());
    let geometry =
        FaceGeometry::from_face(&frame, working.width(), working.height()).expect("geometry");

    // 冷启动第一次推理（含 plan 编译）
    let t2 = Instant::now();
    let _ = build_skin_mask(&working, &frame, &ManualMask::default()).expect("蒙版");
    let mask_cold_ms = t2.elapsed().as_millis();

    // 热态推理（plan 已缓存）
    let t3 = Instant::now();
    let mask = build_skin_mask(&working, &frame, &ManualMask::default()).expect("蒙版");
    let mask_warm_ms = t3.elapsed().as_millis();

    let beauty = BeautyParams {
        skin_smooth: 72.0,
        texture: 55.0,
        detail: 28.0,
        ..BeautyParams::default()
    };
    let params = EditParams {
        faces: vec![FaceBeauty {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            beauty,
        }],
        ..Default::default()
    };

    let t4 = Instant::now();
    let _ = pipeline::render_with_report(
        &working,
        &params,
        std::slice::from_ref(&frame),
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染");
    let render_ms = t4.elapsed().as_millis();

    let _ = geometry;
    let _ = skin_segmentation::model::status(None);

    println!("\n=== 阶段 0 性能基线（1600px 预览，单脸，40MP 原图）===");
    println!("  解码 40MP JPEG        : {decode_ms:>7} ms");
    println!("  YuNet 人脸检测        : {detect_ms:>7} ms");
    println!("  皮肤 ONNX 推理(冷)    : {mask_cold_ms:>7} ms");
    println!("  皮肤 ONNX 推理(热)    : {mask_warm_ms:>7} ms   ← 每次渲染都会重跑");
    println!("  整条 render_with_report: {render_ms:>7} ms  (含一次热态分割)");
    println!(
        "  仅磨皮算子            ≈ {render_ms:>7} - {mask_warm_ms:>7} = {} ms",
        render_ms.saturating_sub(mask_warm_ms)
    );
    println!(
        "  蒙版覆盖率            : {:.1}%",
        mask_coverage(&mask) * 100.0
    );

    assert!(render_ms > 0);
}

fn mask_coverage(mask: &skin_segmentation::SkinMask) -> f32 {
    let total = (mask.width * mask.height).max(1) as f32;
    let hit = mask.alpha.iter().filter(|v| **v > 0.5).count() as f32;
    hit / total
}
