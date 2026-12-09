use std::fs;
use std::path::Path;
use std::time::Instant;

use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::face_reshape::apply_face_reshape;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::encoder;
use lumi_retouch_lib::image_engine::params::{FaceReshape, FaceShape};

#[test]
fn round3_real_portrait_face_reshape_acceptance() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().unwrap();
    let yunet = manifest.join("resources/models/yunet/face_detection_yunet_2023mar.onnx");
    assert!(yunet.is_file(), "缺少 YuNet 模型");

    let out_dir = root.join("test-results/round3/face");
    fs::create_dir_all(&out_dir).unwrap();

    let cases = [
        ("frontal", "test-assets/skin-v3/real/normal-frontal-01-rainer.jpg"),
        ("side_profile", "test-assets/skin-v3/real/acne-side-02-sedef94.jpg"),
        ("lowlight_profile", "test-assets/skin-v3/real/lowlight-profile-12-gnuckx.jpg"),
        ("glasses", "test-assets/skin-v3/real/glasses-frontal-11-bangladesh.jpg"),
        ("occlusion_hand", "test-assets/skin-v3/real/occlusion-hand-08-canadamike.jpg"),
    ];

    let engine = FaceEngine::default();
    let cancel = CancelToken::default();
    let mut summary_lines = Vec::new();

    for (label, rel) in cases {
        let photo_path = root.join(rel);
        assert!(photo_path.is_file(), "缺少真实测试图: {}", photo_path.display());
        let decoded = decoder::decode(&photo_path).unwrap();
        let orig = fit_within(&decoded.image, 1024);
        let (w, h) = orig.dimensions();
        let det = engine.detect(&yunet, &orig, w, h, &mut |_, _| {}).unwrap();
        assert!(!det.faces.is_empty(), "{} 未检测到人脸", rel);

        let frames: Vec<FaceFrame> = det
            .faces
            .iter()
            .map(|f| FaceFrame::from_detected(f, w, h))
            .collect();

        for (tier_name, slim_val) in [("light", 25.0), ("medium", 55.0), ("strong", 85.0)] {
            let mut img = orig.clone();
            let reshapes: Vec<FaceReshape> = frames
                .iter()
                .map(|f| FaceReshape {
                    face_id: f.id,
                    face_uuid: f.uuid.clone(),
                    enabled: true,
                    face: FaceShape {
                        slim: slim_val,
                        jaw: slim_val * 0.4,
                        ..FaceShape::default()
                    },
                    eyes: Default::default(),
                    nose: Default::default(),
                    mouth: Default::default(),
                    chin: Default::default(),
                    manual: Default::default(),
                })
                .collect();

            let started = Instant::now();
            let reports = apply_face_reshape(&mut img, &frames, &reshapes, &cancel).unwrap();
            let elapsed_ms = started.elapsed().as_millis();
            assert!(!reports.is_empty(), "{} 应生成塑形报告", label);
            for rep in &reports {
                assert_eq!(rep.flipped_triangles, 0, "{} ({}) 不应出现网格翻转", label, tier_name);
                assert!(rep.control_points > 0, "{} ({}) 应生成有效控制点", label, tier_name);
            }

            // Corner background pixel invariance check
            let c0 = orig.get_pixel(2, 2).0;
            let c1 = img.get_pixel(2, 2).0;
            assert_eq!(c0, c1, "{} ({}) 背景角像素应保持恒等", label, tier_name);

            if tier_name == "medium" {
                let ab_path = out_dir.join(format!("{}_medium.jpg", label));
                if let Ok(bytes) = encoder::jpeg_bytes(&img, 90) {
                    let _ = fs::write(&ab_path, bytes);
                }
            }

            let rep = &reports[0];
            summary_lines.push(format!(
                "{} [{}]: elapsed={}ms, applied_scale={:.3}, min_area={:.3}, max_area={:.3}, flips={}, max_disp_ratio={:.4}",
                label, tier_name, elapsed_ms, rep.applied_scale, rep.min_area_ratio, rep.max_area_ratio, rep.flipped_triangles, rep.max_displacement_ratio
            ));
        }
    }

    let log = summary_lines.join("\n");
    eprintln!("[FaceAcceptance]\n{}", log);
    fs::write(out_dir.join("face_acceptance_metrics.txt"), log).unwrap();
}
