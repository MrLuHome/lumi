//! Phase A 基础修复验收测试（A1 Halo / A2 皮肤保护锐化 / A3 478 点五官保护 / A4 塑形后坐标一致性 + 真实照片对比）。

use std::path::Path;
use std::time::Instant;

use image::Rgba;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry, NormPoint};
use lumi_retouch_lib::ai_engine::skin_segmentation::{
    feature_protection_with_dense, has_dense_lip_protection,
};
use lumi_retouch_lib::face_intelligence::types::{
    BoundingBox, DenseFace, DenseRegion, Landmark, RegionKind,
};
use lumi_retouch_lib::face_reshape;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::operations::detail;
use lumi_retouch_lib::image_engine::params::{
    BeautyParams, EditParams, FaceBeauty, FaceReshape, FaceShape,
};
use lumi_retouch_lib::image_engine::pipeline;

fn make_dense_face(width: u32, height: u32, angle_rad: f32) -> (FaceFrame, DenseFace) {
    let cx = width as f32 * 0.5;
    let cy = height as f32 * 0.45;
    let d = width as f32 * 0.22;
    let rot = |dx: f32, dy: f32| -> (f32, f32) {
        let rx = dx * angle_rad.cos() - dy * angle_rad.sin();
        let ry = dx * angle_rad.sin() + dy * angle_rad.cos();
        ((cx + rx) / width as f32, (cy + ry) / height as f32)
    };
    let ring = |ox: f32, oy: f32, rx: f32, ry: f32, n: usize, prefix: &str| -> Vec<Landmark> {
        (0..n)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / n as f32;
                let (nx, ny) = rot(ox + rx * a.cos(), oy + ry * a.sin());
                Landmark::with_z(nx, ny, 0.0, 0.95, format!("{prefix}.{i}"))
            })
            .collect()
    };

    let regions = vec![
        DenseRegion {
            kind: RegionKind::RightEye,
            points: ring(-0.5 * d, 0.0, 0.14 * d, 0.07 * d, 12, "re"),
            closed: true,
        },
        DenseRegion {
            kind: RegionKind::LeftEye,
            points: ring(0.5 * d, 0.0, 0.14 * d, 0.07 * d, 12, "le"),
            closed: true,
        },
        DenseRegion {
            kind: RegionKind::RightEyebrow,
            points: ring(-0.5 * d, -0.22 * d, 0.22 * d, 0.05 * d, 8, "rb"),
            closed: true,
        },
        DenseRegion {
            kind: RegionKind::LeftEyebrow,
            points: ring(0.5 * d, -0.22 * d, 0.22 * d, 0.05 * d, 8, "lb"),
            closed: true,
        },
        DenseRegion {
            kind: RegionKind::OuterLips,
            points: ring(0.0, 0.85 * d, 0.34 * d, 0.12 * d, 16, "ol"),
            closed: true,
        },
        DenseRegion {
            kind: RegionKind::FaceContour,
            points: ring(0.0, 0.20 * d, 1.05 * d, 1.35 * d, 24, "fc"),
            closed: true,
        },
    ];
    let dense = DenseFace {
        provider_id: "mediapipe-face".into(),
        provider_version: "1.2.3".into(),
        topology_id: "mediapipe-478".into(),
        image_width: width,
        image_height: height,
        bounding_box: BoundingBox {
            x: 0.22,
            y: 0.15,
            width: 0.56,
            height: 0.68,
        },
        confidence: 0.96,
        regions,
        blendshapes: Vec::new(),
        transformation_matrix: None,
        valid: true,
    };
    let pt = |ox: f32, oy: f32| {
        let (x, y) = rot(ox, oy);
        NormPoint { x, y }
    };
    let frame = FaceFrame {
        id: 1,
        uuid: "phase-a-test".into(),
        score: 0.96,
        x: 0.22,
        y: 0.15,
        width: 0.56,
        height: 0.68,
        landmarks: vec![
            pt(-0.5 * d, 0.0),
            pt(0.5 * d, 0.0),
            pt(0.0, 0.45 * d),
            pt(-0.34 * d, 0.85 * d),
            pt(0.34 * d, 0.85 * d),
        ],
        dense: Some(dense.clone()),
        level3: None,
    };
    (frame, dense)
}

#[test]
fn a2_skin_protected_sharpening_attenuates_skin_but_keeps_background_and_eyes_sharp() {
    let (w, h) = (128u32, 128u32);
    let mut img = Image16::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let ripple = if (x + y) % 2 == 0 { 36000u16 } else { 28000u16 };
            img.put_pixel(x, y, Rgba([ripple, ripple, ripple, 65535]));
        }
    }
    // 左半边为已磨皮皮肤 (protect = 1.0)，右半边为眼睛/背景 (protect = 0.0)。
    let mut protect = vec![0.0f32; (w * h) as usize];
    for y in 0..h {
        for x in 0..w / 2 {
            protect[(y * w + x) as usize] = 1.0;
        }
    }

    let unmasked = detail::unsharp_mask(&img, 1, 1.2);
    let masked = detail::unsharp_mask_with_skin_protect(&img, 1, 1.2, Some(&protect));

    let skin_delta_unmasked =
        (unmasked.get_pixel(32, 64).0[0] as i32 - img.get_pixel(32, 64).0[0] as i32).abs();
    let skin_delta_masked =
        (masked.get_pixel(32, 64).0[0] as i32 - img.get_pixel(32, 64).0[0] as i32).abs();
    let bg_delta_unmasked =
        (unmasked.get_pixel(96, 64).0[0] as i32 - img.get_pixel(96, 64).0[0] as i32).abs();
    let bg_delta_masked =
        (masked.get_pixel(96, 64).0[0] as i32 - img.get_pixel(96, 64).0[0] as i32).abs();

    assert!(
        skin_delta_masked * 3 < skin_delta_unmasked,
        "皮肤区域锐化应显著衰减：unmasked={skin_delta_unmasked} masked={skin_delta_masked}"
    );
    assert_eq!(
        bg_delta_masked, bg_delta_unmasked,
        "非皮肤/五官区域锐化不得退化"
    );
}

#[test]
fn a3_478_dense_feature_protection_handles_tilted_face_and_fallback() {
    let (w, h) = (400u32, 400u32);
    let (tilted, dense) = make_dense_face(w, h, 0.52); // ~30 度歪头/侧倾
    assert!(has_dense_lip_protection(&dense));
    let geometry = FaceGeometry::from_face(&tilted, w, h).unwrap();
    let (protect, used_dense) = feature_protection_with_dense(&geometry, Some(&dense), w, h, 0, 0);
    assert!(used_dense, "应启用 478 点稠密五官保护");

    // 旋转后嘴唇中心与右眼中心必须被保护 (protect ≈ 0.0)。
    let lip_pt = tilted.landmarks[3]; // 嘴角附近
    let lip_cx = ((tilted.landmarks[3].x + tilted.landmarks[4].x) * 0.5 * w as f32) as usize;
    let lip_cy = ((tilted.landmarks[3].y + tilted.landmarks[4].y) * 0.5 * h as f32) as usize;
    let lip_val = protect[lip_cy * w as usize + lip_cx];
    assert!(lip_val < 0.05, "倾斜人脸嘴唇中心必须被保护：{lip_val}");

    let eye_x = (tilted.landmarks[0].x * w as f32) as usize;
    let eye_y = (tilted.landmarks[0].y * h as f32) as usize;
    let eye_val = protect[eye_y * w as usize + eye_x];
    assert!(eye_val < 0.05, "倾斜人脸眼睛中心必须被保护：{eye_val}");

    // 脸颊区域应保持可磨皮 (protect > 0.8)。
    let cheek_x = ((lip_pt.x * w as f32 + geometry.origin.0) * 0.5) as usize;
    let cheek_y = ((lip_pt.y * h as f32 + geometry.origin.1) * 0.5) as usize;
    let cheek_val = protect[cheek_y * w as usize + cheek_x];
    assert!(cheek_val > 0.8, "脸颊皮肤应保持可磨皮：{cheek_val}");

    // 无 dense 时必须安全回退到 5 点保护。
    let (_fallback, used_fallback) = feature_protection_with_dense(&geometry, None, w, h, 0, 0);
    assert!(!used_fallback);
}

#[test]
fn a4_reshape_updates_face_frame_coordinates_for_downstream() {
    let (w, h) = (400u32, 400u32);
    let (face, _) = make_dense_face(w, h, 0.0);
    let orig_contour = face.dense.as_ref().unwrap().regions[5].points.clone();
    let mut img = Image16::from_pixel(w, h, Rgba([32000, 26000, 22000, 65535]));
    let mut active = vec![face];
    let reshape = vec![FaceReshape {
        face_uuid: "phase-a-test".into(),
        face: FaceShape {
            slim: 85.0,
            ..Default::default()
        },
        ..FaceReshape::new(1)
    }];
    let reports = face_reshape::apply_face_reshape_aligned(
        &mut img,
        &mut active,
        &reshape,
        &CancelToken::default(),
    )
    .unwrap();
    assert_eq!(reports.len(), 1);
    let updated_contour = &active[0].dense.as_ref().unwrap().regions[5].points;
    let max_shift_px = orig_contour
        .iter()
        .zip(updated_contour.iter())
        .map(|(a, b)| (((a.x - b.x) * w as f32).powi(2) + ((a.y - b.y) * h as f32).powi(2)).sqrt())
        .fold(0.0f32, f32::max);
    assert!(
        max_shift_px > 0.5,
        "瘦脸后 FaceContour 坐标应同步前向偏移，实测 max_shift_px={max_shift_px}"
    );
}

#[test]
fn real_photo_phase_a_acceptance_comparison() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap();
    let candidates = [
        root.join("test-assets/skin-v3/real/normal-frontal-01-rainer.jpg"),
        manifest_dir.join("tests/fixtures/v2_preview/03-good-skin_DSCF0055.jpg"),
        manifest_dir.join("tests/fixtures/v2_preview/06-side-face_DSCF0052.jpg"),
    ];
    let out_dir = root.join("test-artifacts/phase_a");
    let _ = std::fs::create_dir_all(&out_dir);

    let mut tested = 0usize;
    for path in candidates.iter().filter(|p| p.is_file()) {
        let decoded = decoder::decode(path).expect("解码真实测试图");
        let working = fit_within(&decoded.image, 1280);
        let (w, h) = working.dimensions();
        let faces = lumi_retouch_lib::ai::FaceEngine::default()
            .detect(
                &manifest_dir.join("resources/models/yunet/face_detection_yunet_2023mar.onnx"),
                &working,
                w,
                h,
                &mut |_, _| {},
            )
            .expect("检测人脸");
        if faces.faces.is_empty() {
            continue;
        }
        let frames: Vec<FaceFrame> = faces
            .faces
            .iter()
            .map(|f| FaceFrame::from_detected(f, w, h))
            .collect();
        let params = EditParams {
            skin_smooth: 55.0,
            clarity: 35.0,
            sharpness: 35.0,
            faces: vec![FaceBeauty {
                face_id: frames[0].id,
                face_uuid: frames[0].uuid.clone(),
                enabled: true,
                beauty: BeautyParams {
                    skin_smooth: 55.0,
                    texture: 55.0,
                    detail: 30.0,
                    ..Default::default()
                },
            }],
            reshape: vec![FaceReshape {
                face_uuid: frames[0].uuid.clone(),
                face: FaceShape {
                    slim: 40.0,
                    ..Default::default()
                },
                ..FaceReshape::new(frames[0].id)
            }],
            ..Default::default()
        };
        let t0 = Instant::now();
        let (rendered, report) = pipeline::render_with_report(
            &working,
            &params,
            &frames,
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("Phase A 管线渲染");
        let ms = t0.elapsed().as_millis();
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
        let artifacts = report.artifacts.as_ref().expect("伪影扫描报告");
        println!(
            "[PhaseA] {stem} ({w}x{h}) {ms}ms | blockiness={:.3} introduced_edge_pixels={} warnings={:?}",
            artifacts.blockiness_ratio, artifacts.introduced_edge_pixels, report.warnings
        );
        assert!(artifacts.blockiness_ratio < 1.35, "{stem} 出现块状伪影");

        // 保存前后对比 PNG 供人工复核。
        let to_rgba8 = |img: &Image16| -> image::RgbaImage {
            let mut out = image::RgbaImage::new(img.width(), img.height());
            for (x, y, p) in img.enumerate_pixels() {
                out.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        (p.0[0] >> 8) as u8,
                        (p.0[1] >> 8) as u8,
                        (p.0[2] >> 8) as u8,
                        255,
                    ]),
                );
            }
            out
        };
        to_rgba8(&working)
            .save(out_dir.join(format!("{stem}_before.png")))
            .ok();
        to_rgba8(&rendered)
            .save(out_dir.join(format!("{stem}_after.png")))
            .ok();
        tested += 1;
    }
    assert!(tested > 0, "至少应跑通 1 张真实人像照片");
}
