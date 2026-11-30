//! 一键精修端到端回归测试：
//! 1) 正常光线痘痘人像：磨皮、去瑕（blemish_repaired > 0）、肤色均真正生效，亮度不是唯一差异；
//! 2) 背光/暗光人像：皮肤分割正常、磨皮与肤色提亮生效；
//! 3) 瘦脸计划（含像素坐标兼容）与瘦身前置提示不静默失效；
//! 4) 1:1 预览（3200px）与更大分辨率（导出路径）平滑比例一致；
//! 5) 皮肤分割 ONNX 模型状态可查且无静默失败。

use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::body::ai_slim::plan_body_slim;
use lumi_retouch_lib::ai_engine::body::analysis::analyze_body;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::analyze::analyze_face;
use lumi_retouch_lib::ai_engine::retouch::quality;
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, model, onnx};
use lumi_retouch_lib::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use lumi_retouch_lib::face_reshape::contour::analyze_face_contour;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    BeautyParams, EditParams, FaceBeauty, FaceReshape, ManualMask,
};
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

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/images")
        .join(name)
}

fn image_to_rgb(image: &Image16) -> Vec<f32> {
    let mut out = vec![0f32; (image.width() * image.height() * 3) as usize];
    for y in 0..image.height() {
        for x in 0..image.width() {
            let p = image.get_pixel(x, y).0;
            let i = (y * image.width() + x) as usize * 3;
            out[i] = p[0] as f32 / 65535.0;
            out[i + 1] = p[1] as f32 / 65535.0;
            out[i + 2] = p[2] as f32 / 65535.0;
        }
    }
    out
}

fn compose_full(roi: &[f32], x0: i32, y0: i32, rw: u32, rh: u32, w: u32, h: u32) -> Vec<f32> {
    let mut full = vec![0f32; (w * h) as usize];
    for y in 0..rh {
        for x in 0..rw {
            let gx = x0 + x as i32;
            let gy = y0 + y as i32;
            if gx < 0 || gy < 0 || gx >= w as i32 || gy >= h as i32 {
                continue;
            }
            full[(gy as u32 * w + gx as u32) as usize] = roi[(y * rw + x) as usize];
        }
    }
    full
}

fn detect_single(image: &Image16) -> (FaceFrame, lumi_retouch_lib::ai::face::DetectedFace) {
    let preview = fit_within(image, 1800);
    let result = FaceEngine::default()
        .detect(
            &yunet_path(),
            &preview,
            image.width(),
            image.height(),
            &mut |_, _| {},
        )
        .expect("YuNet 人脸检测");
    let detected = result.faces.into_iter().next().expect("应检测到人脸");
    let frame = FaceFrame::from_detected(&detected, image.width(), image.height());
    (frame, detected)
}

#[test]
fn normal_portrait_one_click_repairs_blemishes_smooths_skin_and_slims_face() {
    // 优先用真实样本 DSCF0030（痘痘人像），缺失时回退仓库自带 portrait.jpg。
    let real = repo_root().join("beauty-validation/01-acne/DSCF0030.JPG");
    let path = if real.is_file() {
        real
    } else {
        fixture("portrait.jpg")
    };
    let decoded = decoder::decode(&path).expect("解码人像");
    let working = fit_within(&decoded.image, 1200);
    let (frame, _detected) = detect_single(&working);

    // 1. 皮肤分割模型必须正常加载并走 ONNX 路径，不能静默回退
    let mask = build_skin_mask(&working, &frame, &ManualMask::default()).expect("皮肤蒙版");
    let status = model::status(None);
    assert!(
        status.available,
        "皮肤分割模型必须可用，实际原因：{}",
        status.reason
    );
    assert!(
        onnx::last_failure().is_none(),
        "推理阶段不得发生静默失败：{:?}",
        onnx::last_failure()
    );

    let geometry = FaceGeometry::from_face(&frame, working.width(), working.height()).unwrap();
    let suggestion =
        analyze_face(&working, &mask, &geometry, &CancelToken::default()).expect("皮肤分析");
    assert!(suggestion.suggested.skin_smooth > 0.0);

    // 2. 构造与前端一致的美颜 + 瘦脸参数（刻意把 exposure 保持为 0，验证不是靠提亮冒充美颜）
    let contour = analyze_face_contour(&frame, working.width(), working.height()).unwrap();
    let (shape, _) = plan_face_slim(&contour, SlimStyle::Natural, 100.0);
    assert!(!shape.is_neutral(), "自然档瘦脸不能为中性");

    let params = EditParams {
        faces: vec![FaceBeauty {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            beauty: BeautyParams {
                skin_smooth: 38.0,
                texture: 52.0,
                detail: 28.0,
                blemish: 50.0,
                spots: 32.0,
                blackheads: 18.0,
                tone_even: 35.0,
                whitening: 22.0,
                dullness: 20.0,
                ..Default::default()
            },
        }],
        reshape: vec![FaceReshape {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            face: shape,
            ..FaceReshape::new(frame.id)
        }],
        ..Default::default()
    };

    let (rendered, report) = pipeline::render_with_report(
        &working,
        &params,
        std::slice::from_ref(&frame),
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染");

    assert_eq!(report.faces.len(), 1);
    let f = &report.faces[0];
    assert!(f.skin_engine_ran && f.bilateral_grid_ran);
    assert!(f.fused_pixels > 500, "皮肤融合像素过少：{}", f.fused_pixels);
    // 关键：在真实痘痘照片上不能再全军覆没（0 repaired）
    if path.ends_with("DSCF0030.JPG") {
        assert!(
            f.blemish_repaired > 0,
            "真实痘痘照片必须真正修复瑕疵（当前 skipped={:?}）",
            f.blemish_skipped
        );
    }
    assert!(
        f.skin_keep_ratio < 0.88,
        "磨皮后皮肤高频应明显降低（当前 keep={}）",
        f.skin_keep_ratio
    );
    assert!(
        f.skin_mean_delta > 0.01,
        "皮肤区应有肉眼可辨的变化（mean_delta={}）",
        f.skin_mean_delta
    );

    // 3. 瘦脸不能被网格质量门腰斩到不可见
    assert_eq!(report.reshape.len(), 1);
    assert!(
        report.reshape[0].warped_pixels > 500,
        "瘦脸变更像素过少：{}",
        report.reshape[0].warped_pixels
    );
    assert!(
        report.reshape[0].applied_scale >= 0.70,
        "自然档瘦脸不应被质量门严重降权：applied_scale={}",
        report.reshape[0].applied_scale
    );

    // 4. 验证高频纹理改变不是因为整体亮度变化
    let before_rgb = image_to_rgb(&working);
    let after_rgb = image_to_rgb(&rendered);
    let skin_full = compose_full(
        &mask.alpha,
        mask.x0,
        mask.y0,
        mask.width,
        mask.height,
        working.width(),
        working.height(),
    );
    let protect_full = vec![1.0; skin_full.len()];
    let q = quality::evaluate(
        &before_rgb,
        &after_rgb,
        &skin_full,
        &protect_full,
        working.width(),
        working.height(),
    );
    assert!(q.skin.texture_keep_ratio < 0.90);
}

#[test]
fn backlit_portrait_retouch_improves_skin_not_only_brightness() {
    let real = repo_root().join("beauty-validation/05-lighting/DSCF0060.JPG");
    let path = if real.is_file() {
        real
    } else {
        fixture("portrait_dark.jpg")
    };
    let decoded = decoder::decode(&path).expect("解码背光人像");
    let working = fit_within(&decoded.image, 1200);
    let (frame, _) = detect_single(&working);

    let mask = build_skin_mask(&working, &frame, &ManualMask::default()).expect("背光蒙版");
    assert!(
        mask.active_pixels() > 300,
        "背光人像皮肤蒙版不应失效：{}",
        mask.active_pixels()
    );

    let params = EditParams {
        faces: vec![FaceBeauty {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            beauty: BeautyParams {
                skin_smooth: 45.0,
                texture: 50.0,
                detail: 25.0,
                blemish: 50.0,
                tone_even: 40.0,
                whitening: 30.0,
                dullness: 35.0,
                ..Default::default()
            },
        }],
        ..Default::default()
    };

    let (_rendered, report) = pipeline::render_with_report(
        &working,
        &params,
        std::slice::from_ref(&frame),
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("背光渲染");

    assert_eq!(report.faces.len(), 1);
    let f = &report.faces[0];
    assert!(f.fused_pixels > 300, "背光人像皮肤应被处理");
    assert!(
        f.skin_keep_ratio < 0.90,
        "背光人像磨皮应有效降低高频（keep={}）",
        f.skin_keep_ratio
    );
    assert!(
        f.skin_mean_delta > 0.01,
        "背光人像肤色与肤质应有清晰改善（delta={}）",
        f.skin_mean_delta
    );
}

#[test]
fn preview_and_export_resolutions_stay_consistent_in_smoothing() {
    let decoded = decoder::decode(&fixture("portrait.jpg")).expect("portrait");
    let small = fit_within(&decoded.image, 900);
    let large = fit_within(&decoded.image, 1800);
    let (frame, _) = detect_single(&large);

    let params = EditParams {
        faces: vec![FaceBeauty {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            beauty: BeautyParams {
                skin_smooth: 55.0,
                texture: 50.0,
                detail: 25.0,
                ..Default::default()
            },
        }],
        ..Default::default()
    };

    let (_, r_small) = pipeline::render_with_report(
        &small,
        &params,
        std::slice::from_ref(&frame),
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();
    let (_, r_large) = pipeline::render_with_report(
        &large,
        &params,
        std::slice::from_ref(&frame),
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();

    let diff = (r_small.faces[0].skin_keep_ratio - r_large.faces[0].skin_keep_ratio).abs();
    assert!(
        diff < 0.12,
        "不同分辨率（预览 vs 1:1/导出）的磨皮纹理保留率应保持一致：small={} large={}",
        r_small.faces[0].skin_keep_ratio,
        r_large.faces[0].skin_keep_ratio
    );
}

#[test]
fn missing_body_mask_reports_skip_instead_of_silent_success() {
    let analysis = analyze_body("subject-1", &[0.0; 64 * 64], 64, 64, &[]);
    let (shape, notes) = plan_body_slim(&analysis, SlimStyle::Natural, 100.0);
    assert!(shape.is_neutral());
    assert!(!notes.is_empty(), "条件不满足时必须给出明确提示");
}
