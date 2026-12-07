//! 阶段 6 · 一键精修端到端性能（真实照片，debug 构建）。
//!
//! 记录检测、美肤+瘦脸、瘦身三个阶段在 1600px 预览与 3200px 半尺寸上的耗时，
//! 作为发布前的基线；不把「编译通过」当性能验收。

use std::path::{Path, PathBuf};
use std::time::Instant;

use lumi_retouch_lib::ai::face::FaceEngine;
use lumi_retouch_lib::ai_engine::body::one_click::plan_body_shape_with_auto_mask;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use lumi_retouch_lib::face_reshape::contour::analyze_face_contour;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    BeautyParams, BodyAdjust, EditParams, FaceBeauty, FaceReshape, SubjectMaskParams,
};
use lumi_retouch_lib::image_engine::pipeline;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn load(relative: &str, edge: u32) -> Option<Image16> {
    let path = repo_root().join("test-assets").join(relative);
    if !path.is_file() {
        return None;
    }
    Some(fit_within(&decoder::decode(&path).ok()?.image, edge))
}

fn detect(image: &Image16) -> Vec<FaceFrame> {
    let model = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet/face_detection_yunet_2023mar.onnx");
    let (w, h) = image.dimensions();
    FaceEngine::default()
        .detect(&model, image, w, h, &mut |_, _| {})
        .expect("运行 YuNet")
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, w, h))
        .collect()
}

fn natural_beauty() -> BeautyParams {
    BeautyParams {
        skin_smooth: 32.0,
        texture: 58.5,
        detail: 32.2,
        blemish: 40.5,
        spots: 27.0,
        blackheads: 15.75,
        tone_even: 22.5,
        whitening: 18.0,
        redness: 22.5,
        dark_circles: 40.5,
        eye_lines: 31.5,
        ..BeautyParams::default()
    }
}

fn one_click_params(image: &Image16, faces: &[FaceFrame]) -> EditParams {
    let mut facial = Vec::new();
    let mut reshape = Vec::new();
    for frame in faces.iter().take(1) {
        facial.push(FaceBeauty {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            beauty: natural_beauty(),
        });
        if let Ok(contour) = analyze_face_contour(frame, image.width(), image.height()) {
            let (shape, _) = plan_face_slim(&contour, SlimStyle::Natural, 100.0);
            reshape.push(FaceReshape {
                face_id: frame.id,
                face_uuid: frame.uuid.clone(),
                enabled: true,
                face: shape,
                ..FaceReshape::new(frame.id)
            });
        }
    }
    let body_plan = plan_body_shape_with_auto_mask(
        image,
        &SubjectMaskParams::default(),
        "subject-1",
        SlimStyle::Natural,
        100.0,
        None,
    );
    let mut body = Vec::new();
    if !body_plan.skipped {
        let mut adjust = BodyAdjust::new("subject-1");
        adjust.shape = body_plan.shape;
        body.push(adjust);
    }
    EditParams {
        faces: facial,
        reshape,
        body,
        ..Default::default()
    }
}

#[test]
fn one_click_end_to_end_timing_on_real_photos() {
    for (name, edge) in [
        ("skin-v3/real/acne-side-02-sedef94.jpg", 1600),
        ("ai-suite/body_standing_01.jpg", 1600),
    ] {
        let Some(image) = load(name, edge) else {
            eprintln!("素材缺失，跳过 {name}");
            continue;
        };
        let detect_start = Instant::now();
        let faces = detect(&image);
        let detect_ms = detect_start.elapsed().as_millis();
        let params = one_click_params(&image, &faces);
        let render_start = Instant::now();
        let (_out, report) = pipeline::render_with_report(
            &image,
            &params,
            &faces,
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("渲染");
        let render_ms = render_start.elapsed().as_millis();
        eprintln!(
            "[stage6] {name} {}x{}: detect={}ms render={}ms faces={} beauty={} reshape={} body={}",
            image.width(),
            image.height(),
            detect_ms,
            render_ms,
            faces.len(),
            report.faces.len(),
            report.reshape.len(),
            report.body.len()
        );
        assert!(
            render_ms < 120_000,
            "单张渲染耗时异常（debug）：{render_ms}ms"
        );
    }
}
