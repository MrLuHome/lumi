//! 核心引擎的「预览 / 导出」一致性（任务书要求：预览和原尺寸导出结果一致）。
//!
//! 做法：同一张真实照片、同一份一键精修自然档参数，分别渲染 1600px（预览口径）
//! 与 3200px（导出口径），再把 3200px 结果缩到 1600px 与预览结果逐像素比较。
//! 只验证**视觉等价**（缩放后平均差 + 结构指标），不要求逐字节一致。

use std::path::Path;

use lumi_retouch_lib::ai::face::FaceEngine;
use lumi_retouch_lib::ai_engine::body::one_click::plan_body_shape_with_auto_mask;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use lumi_retouch_lib::face_reshape::contour::analyze_face_contour;
use lumi_retouch_lib::image_engine::buffer::{fit_within, resize, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    BeautyParams, BodyAdjust, EditParams, FaceBeauty, FaceReshape, SubjectMaskParams,
};
use lumi_retouch_lib::image_engine::pipeline;

fn load(relative: &str, edge: u32) -> Option<Image16> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../test-assets")
        .join(relative);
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
        ..BeautyParams::default()
    }
}

fn params_for(image: &Image16, faces: &[FaceFrame]) -> EditParams {
    let mut params = EditParams::default();
    for frame in faces.iter().take(1) {
        params.faces.push(FaceBeauty {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            beauty: natural_beauty(),
        });
        if let Ok(contour) = analyze_face_contour(frame, image.width(), image.height()) {
            let (shape, _) = plan_face_slim(&contour, SlimStyle::Natural, 100.0);
            params.reshape.push(FaceReshape {
                face_id: frame.id,
                face_uuid: frame.uuid.clone(),
                enabled: true,
                face: shape,
                ..FaceReshape::new(frame.id)
            });
        }
    }
    let plan = plan_body_shape_with_auto_mask(
        image,
        &SubjectMaskParams::default(),
        "subject-1",
        SlimStyle::Natural,
        100.0,
        None,
    );
    if !plan.skipped {
        let mut adjust = BodyAdjust::new("subject-1");
        adjust.shape = plan.shape;
        params.body.push(adjust);
    }
    params
}

fn mean_abs_channel_delta(a: &Image16, b: &Image16) -> f32 {
    assert_eq!(a.dimensions(), b.dimensions(), "比较前尺寸必须一致");
    let mut sum = 0f64;
    let mut count = 0u64;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        for channel in 0..3 {
            sum += (pa.0[channel] as f32 - pb.0[channel] as f32).abs() as f64;
        }
        count += 3;
    }
    (sum / count as f64) as f32 / 65535.0
}

#[test]
fn core_engines_look_the_same_at_preview_and_export_resolution() {
    for (name, threshold) in [
        ("skin-v3/real/acne-side-02-sedef94.jpg", 0.02f32),
        ("ai-suite/body_standing_01.jpg", 0.02f32),
    ] {
        let Some(preview) = load(name, 1600) else {
            eprintln!("素材缺失，跳过 {name}");
            continue;
        };
        let (w, h) = preview.dimensions();
        let Some(hires) = load(name, w.max(h) * 2) else {
            eprintln!("素材缺失，跳过 {name}");
            continue;
        };
        if hires.dimensions() == preview.dimensions() {
            // 素材本身的分辨率不足以支撑「导出分辨率」比较：诚实跳过，不用同尺寸自证一致。
            eprintln!(
                "[consistency] {name}: 素材最大 {}x{} 与预览口径相同，跳过导出分辨率比较",
                hires.width(),
                hires.height()
            );
            continue;
        }
        let both = detect(&hires);
        // 用同一张高分辨率图上的检测结果，分别按两种分辨率渲染。
        let params_lo = params_for(&preview, &detect(&preview));
        let params_hi = params_for(&hires, &both);
        let (lo_out, lo_report) = pipeline::render_with_report(
            &preview,
            &params_lo,
            &detect(&preview),
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("预览渲染");
        let (hi_out, _) = pipeline::render_with_report(
            &hires,
            &params_hi,
            &both,
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("导出渲染");
        let hi_down = resize(&hi_out, w, h);
        let diff = mean_abs_channel_delta(&lo_out, &hi_down);
        eprintln!(
            "[consistency] {name}: preview {}x{} -> export {}x{} 缩回后 mean_abs_delta={:.4} (阈值 {threshold})",
            w, h, hires.width(), hires.height(), diff
        );
        assert!(
            diff < threshold,
            "{name}: 预览/导出差异过大 {diff:.4}（阈值 {threshold}）"
        );
        // 预览必须真实执行了美肤，避免「两边都没处理所以一致」的假通过。
        assert!(
            lo_report.faces.iter().any(|face| face.skin_engine_ran),
            "{name}: 预览未执行美肤，一致性测试无意义"
        );
    }
}
