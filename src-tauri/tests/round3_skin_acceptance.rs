use std::fs;
use std::path::Path;
use std::time::Instant;

use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::execution::AiExecutionStatus;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::apply_face_retouch;
use lumi_retouch_lib::ai_engine::skin_segmentation::build_skin_mask;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::encoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, ManualMask};

#[test]
fn round3_real_portrait_skin_details_acceptance() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().unwrap();
    let yunet = manifest.join("resources/models/yunet/face_detection_yunet_2023mar.onnx");
    assert!(yunet.is_file(), "缺少 YuNet 模型");

    let skin_dir = root.join("test-results/round3/skin");
    let exec_dir = root.join("test-results/round3/model_execution");
    fs::create_dir_all(&skin_dir).unwrap();
    fs::create_dir_all(&exec_dir).unwrap();

    let cases = [
        ("normal_frontal", "test-assets/skin-v3/real/normal-frontal-01-rainer.jpg"),
        ("acne_side", "test-assets/skin-v3/real/acne-side-02-sedef94.jpg"),
        ("oily_sweat", "test-assets/skin-v3/real/oily-sweat-07-asc.jpg"),
        ("pores_closeup_oily", "test-assets/skin-v3/real/acne-oily-04-rosu.jpg"),
        ("normal_frontal_15", "test-assets/skin-v3/real/normal-frontal-15-beer.jpg"),
        ("rough_texture", "test-assets/skin-v3/real/rough-texture-09-cheroot.jpg"),
        ("hardlight", "test-assets/skin-v3/real/hardlight-06-rice.jpg"),
        ("skintone_african", "test-assets/skin-v3/real/skintone-african-13-williamstitt.jpg"),
        ("skintone_southasian", "test-assets/skin-v3/real/skintone-southasian-14-escriba.jpg"),
    ];

    let engine = FaceEngine::default();
    let cancel = CancelToken::default();
    let beauty = BeautyParams {
        skin_smooth: 65.0,
        texture: 60.0,
        detail: 45.0,
        blemish: 70.0,
        spots: 50.0,
        tone_even: 50.0,
        ..BeautyParams::default()
    };

    let mut summary_lines = Vec::new();
    let mut all_exec_reports = Vec::new();

    for (label, rel) in cases {
        let photo_path = root.join(rel);
        assert!(photo_path.is_file(), "缺少真实测试图: {}", photo_path.display());
        let decoded = decoder::decode(&photo_path).unwrap();
        let mut img = fit_within(&decoded.image, 1024);
        let (w, h) = img.dimensions();
        let det = engine.detect(&yunet, &img, w, h, &mut |_, _| {}).unwrap();
        assert!(!det.faces.is_empty(), "{} 未检测到人脸", rel);

        let frame = FaceFrame::from_detected(&det.faces[0], w, h);
        let mask = build_skin_mask(&img, &frame, &ManualMask::default()).unwrap();
        let geometry = FaceGeometry::from_face(&frame, w, h).unwrap();

        let started = Instant::now();
        let report = apply_face_retouch(
            &mut img,
            &mask,
            &geometry,
            &beauty,
            0.0,
            &[],
            0.0,
            0.0,
            &cancel,
        )
        .unwrap();
        let elapsed_ms = started.elapsed().as_millis();

        let skin_ai = report
            .ai_reports
            .iter()
            .find(|r| r.feature == "skinRetouch")
            .expect("必须产出 skinRetouch 执行报告");
        assert_eq!(
            skin_ai.status,
            AiExecutionStatus::Applied,
            "{} skinRetouch 必须真实执行 AI 模型，实际状态: {:?}",
            label,
            skin_ai.status
        );
        assert!(
            report.skin_keep_ratio >= 0.25,
            "{} 纹理保留率过低: {}",
            label,
            report.skin_keep_ratio
        );

        if label == "normal_frontal" || label == "acne_side" {
            if let Ok(bytes) = encoder::jpeg_bytes(&img, 90) {
                let _ = fs::write(skin_dir.join(format!("{}_retouched.jpg", label)), bytes);
            }
        }

        summary_lines.push(format!(
            "{}: elapsed={}ms, fused_px={}, blemish_detected={}, blemish_repaired={}, keep_ratio={:.3}, protected_leak={:.4}, skin_ai_ms={:?}",
            label,
            elapsed_ms,
            report.fused_pixels,
            report.blemish_detected,
            report.blemish_repaired,
            report.skin_keep_ratio,
            report.protected_leak,
            skin_ai.inference_ms
        ));
        all_exec_reports.extend(report.ai_reports);
    }

    let log = summary_lines.join("\n");
    eprintln!("[SkinAcceptance]\n{}", log);
    fs::write(skin_dir.join("skin_acceptance_metrics.txt"), log).unwrap();
    fs::write(
        exec_dir.join("model_execution_reports.json"),
        serde_json::to_string_pretty(&all_exec_reports).unwrap(),
    )
    .unwrap();
}
