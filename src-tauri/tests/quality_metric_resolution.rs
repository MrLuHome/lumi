//! 质量指标跨分辨率稳定性：`over_smooth_risk` / 纹理保留率在预览(1600)与
//! 大图(3200)上应给出可比结果。评估口径由 `quality::evaluate_canonical`
//! 归一到 1600px 基准（阈值即在该基准标定）。
use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceGeometry;
use lumi_retouch_lib::ai_engine::retouch::skin_engine::run_skin_retouch;
use lumi_retouch_lib::ai_engine::skin_segmentation::build_skin_mask;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::BeautyParams;
use lumi_retouch_lib::image_engine::params::ManualMask;

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn load_photo(name: &str) -> Option<Image16> {
    let path = workspace().join("test-assets/skin-v3/real").join(name);
    let decoded = lumi_retouch_lib::image_engine::decoder::decode(&path).ok()?;
    Some(decoded.image)
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn measure(photo: &Image16, max_edge: u32) -> Option<(f32, f32)> {
    let image = fit_within(photo, max_edge);
    let engine = FaceEngine::default();
    let detected = engine
        .detect(
            &yunet_path(),
            &image,
            image.width(),
            image.height(),
            &mut |_, _| {},
        )
        .ok()?;
    let faces: Vec<lumi_retouch_lib::ai_engine::face_frame::FaceFrame> = detected
        .faces
        .iter()
        .map(|face| {
            lumi_retouch_lib::ai_engine::face_frame::FaceFrame::from_detected(
                face,
                detected.image_width,
                detected.image_height,
            )
        })
        .collect();
    let face = faces.iter().find(|face| face.is_usable())?;
    let mask = build_skin_mask(&image, face, &ManualMask::default()).ok()?;
    if mask.alpha.iter().all(|alpha| *alpha <= 0.001) {
        return None;
    }
    let geometry = FaceGeometry::from_face(face, image.width(), image.height()).ok()?;
    let beauty = BeautyParams {
        skin_smooth: 70.0,
        texture: 55.0,
        detail: 28.0,
        ..Default::default()
    };
    let output = run_skin_retouch(
        &mut image.clone(),
        &mask,
        &geometry,
        &beauty,
        0.0,
        &CancelToken::default(),
    )
    .ok()?;
    Some((
        output.quality.over_smooth_risk,
        output.quality.skin.texture_keep_ratio,
    ))
}

fn compare(name: &str) {
    let Some(photo) = load_photo(name) else {
        eprintln!("跳过 {name}：素材不可用");
        return;
    };
    let Some((risk_small, keep_small)) = measure(&photo, 1600) else {
        eprintln!("跳过 {name}：1600 未检测到可用人脸/蒙版");
        return;
    };
    let Some((risk_large, keep_large)) = measure(&photo, 3200) else {
        eprintln!("跳过 {name}：3200 未检测到可用人脸/蒙版");
        return;
    };
    let risk_delta = (risk_small - risk_large).abs();
    let keep_delta = (keep_small - keep_large).abs();
    eprintln!(
        "{name}: 1600 risk={risk_small:.4} keep={keep_small:.4} | 3200 risk={risk_large:.4} keep={keep_large:.4} | Δrisk={risk_delta:.4} Δkeep={keep_delta:.4}"
    );
    // 归一化后口径一致：风险差应很小（放宽到 0.08 以吸收不同分辨率下的
    // 真实内容差异：3200 能看到的细节比 1600 多，磨皮效果本来就会略不同）。
    assert!(
        risk_delta < 0.08,
        "{name}: 风险值跨分辨率漂移过大 risk_delta={risk_delta}"
    );
    assert!(
        keep_delta < 0.06,
        "{name}: 纹理保留率跨分辨率漂移过大 keep_delta={keep_delta}"
    );
}

/// 慢速取证测试（debug 下约 4 分钟）。运行：
/// `cargo test --test quality_metric_resolution -- --ignored --nocapture`
#[test]
#[ignore = "慢速取证：真实照片 1600/3200 双分辨率渲染，约 4 分钟"]
fn quality_metric_is_stable_across_preview_and_export_resolutions() {
    compare("normal-frontal-01-rainer.jpg");
    compare("rough-texture-09-cheroot.jpg");
}
