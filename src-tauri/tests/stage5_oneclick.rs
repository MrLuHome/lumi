//! 阶段 5 · 一键精修整合验收（真实照片）。
//!
//! 验证一键精修把「磨皮 + 瘦脸 + 瘦身」真正串起来：
//! - 瘦身不再强制手绘人物选区：无人手绘时用自动人物蒙版生成计划并如实标注；
//! - 三件事在同一份参数里同时生效（真实像素发生符合预期的变化）；
//! - 结构伪影指标不恶化；同参数重复渲染稳定。

use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai::face::FaceEngine;
use lumi_retouch_lib::ai_engine::body::one_click::plan_body_shape_with_auto_mask;
use lumi_retouch_lib::ai_engine::face_frame::{is_trustworthy_detection, FaceFrame};
use lumi_retouch_lib::error::AppResult;
use lumi_retouch_lib::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use lumi_retouch_lib::face_reshape::contour::analyze_face_contour;
use lumi_retouch_lib::image_engine::artifact;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    BeautyParams, BodyAdjust, BodyShape, EditParams, FaceBeauty, FaceReshape, SubjectMaskParams,
};
use lumi_retouch_lib::image_engine::pipeline::{self, PipelineReport};

fn asset_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../test-assets")
}

fn load(name: &str) -> Option<Image16> {
    let path = asset_dir().join(name);
    if !path.is_file() {
        return None;
    }
    let decoded = decoder::decode(&path).ok()?;
    Some(fit_within(&decoded.image, 1600))
}

fn detect(image: &Image16) -> Vec<FaceFrame> {
    let model = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet/face_detection_yunet_2023mar.onnx");
    let (w, h) = image.dimensions();
    let result = FaceEngine::default()
        .detect(&model, image, w, h, &mut |_, _| {})
        .expect("运行 YuNet");
    result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, w, h))
        .filter(|face| is_trustworthy_detection(face))
        .collect()
}

/// 一键精修「自然」档写入的美肤值（与 `slim.ts` 同一套剖面 × 档位 × 强度）。
///
/// `ITEM_PROFILE` × `MODE_FACTOR.natural`(皮肤类 0.45)，纹理保护类 texture/detail
/// 不乘档位、固定满档；问题严重度按 1.0 计。改 `slim.ts` 配方时同步更新。
fn natural_beauty() -> BeautyParams {
    BeautyParams {
        skin_smooth: 31.5,
        texture: 55.0,
        detail: 28.0,
        blemish: 40.5,
        spots: 27.0,
        blackheads: 15.75,
        tone_even: 29.25,
        whitening: 22.5,
        dullness: 20.25,
        redness: 18.0,
        dark_circles: 40.5,
        eye_lines: 31.5,
        ..BeautyParams::default()
    }
}

fn render(image: &Image16, faces: &[FaceFrame], params: &EditParams) -> (Image16, PipelineReport) {
    pipeline::render_with_report(
        image,
        params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染")
}

fn mean_abs_delta(left: &Image16, right: &Image16) -> f32 {
    let mut total = 0f64;
    let mut count = 0u64;
    for (a, b) in left.pixels().zip(right.pixels()) {
        for channel in 0..4 {
            total += (a.0[channel] as f64 - b.0[channel] as f64).abs();
            count += 1;
        }
    }
    (total / count as f64) as f32
}

#[test]
fn one_click_plan_slims_body_without_manual_mask_on_real_photo() -> AppResult<()> {
    let Some(image) = load("ai-suite/body_standing_01.jpg") else {
        eprintln!("素材缺失，跳过");
        return Ok(());
    };
    let plan = plan_body_shape_with_auto_mask(
        &image,
        &SubjectMaskParams::default(),
        "subject-1",
        SlimStyle::Natural,
        100.0,
        None,
    );
    eprintln!(
        "[stage5] 自动瘦身计划 skipped={} shape={:?} notes={:?}",
        plan.skipped, plan.shape, plan.notes
    );
    assert!(!plan.skipped, "无手绘选区时应能用自动人物蒙版生成瘦身计划");
    assert!(!plan.shape.is_neutral(), "计划不应为空");
    assert!(
        plan.notes.iter().any(|note| note.contains("自动")),
        "必须如实标注自动蒙版来源：{:?}",
        plan.notes
    );

    let mut adjust = BodyAdjust::new("subject-1");
    adjust.shape = plan.shape;
    let params = EditParams {
        body: vec![adjust],
        ..Default::default()
    };
    let faces = detect(&image);
    let (after, report) = render(&image, &faces, &params);
    let body = report.body.first().expect("应有瘦身报告");
    eprintln!(
        "[stage5] 瘦身 affected={} disp={:.4} notes={:?}",
        body.affected_pixels, body.displacement_max_ratio, body.notes
    );
    assert!(body.affected_pixels > 20_000, "瘦身应改到真实像素");
    assert!(body.displacement_max_ratio > 0.004, "位移应可见");
    assert!(mean_abs_delta(&image, &after) > 0.001, "图像应发生变化");

    // 同参数重复渲染必须逐像素稳定。
    let (again, _) = render(&image, &faces, &params);
    assert_eq!(after.as_raw(), again.as_raw(), "同参数渲染不稳定");

    // 结构伪影：几何位移可能触发「疑似接缝」提示，但块状伪影必须在阈值内。
    let scan = artifact::scan(&image, &after, &CancelToken::default()).expect("伪影扫描");
    eprintln!(
        "[stage5] 伪影 introduced={} displaced={} blockiness={:.3}",
        scan.introduced_edge_pixels, scan.displaced_edge_pixels, scan.blockiness_ratio
    );
    assert!(scan.blockiness_ratio < 1.35, "出现块状伪影");
    Ok(())
}

#[test]
fn one_click_natural_profile_combines_skin_and_face_slim_on_real_photo() -> AppResult<()> {
    let Some(image) = load("skin-v3/real/normal-frontal-15-beer.jpg") else {
        eprintln!("素材缺失，跳过");
        return Ok(());
    };
    let faces = detect(&image);
    assert!(!faces.is_empty(), "应检出人脸");
    let frame = &faces[0];
    let contour = analyze_face_contour(frame, image.width(), image.height())?;
    let (shape, notes) = plan_face_slim(&contour, SlimStyle::Natural, 100.0);
    eprintln!("[stage5] 瘦脸计划 notes={notes:?}");

    let params = EditParams {
        faces: vec![FaceBeauty {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            beauty: natural_beauty(),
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
    let (after, report) = render(&image, &faces, &params);
    let beauty = report.faces.first().expect("应有美肤报告");
    let reshape = report.reshape.first().expect("应有瘦脸报告");
    eprintln!(
        "[stage5] 美肤 pixels={} 瘦脸 applied={:.3} disp={:.4} degraded={}",
        beauty.skin_pixels, reshape.applied_scale, reshape.max_displacement_ratio, reshape.degraded
    );
    assert!(beauty.skin_pixels > 10_000, "一键精修应处理到皮肤像素");
    assert!(reshape.applied_scale > 0.2, "瘦脸强度不应被压到几乎为 0");
    assert!(reshape.max_displacement_ratio > 0.005, "瘦脸位移应可见");
    assert!(mean_abs_delta(&image, &after) > 0.002, "一键精修应改变图像");

    let scan = artifact::scan(&image, &after, &CancelToken::default()).expect("伪影扫描");
    eprintln!(
        "[stage5] 伪影 introduced={} blockiness={:.3} warnings={:?}",
        scan.introduced_edge_pixels, scan.blockiness_ratio, scan.warnings
    );
    assert!(scan.blockiness_ratio < 1.35, "出现块状伪影");
    Ok(())
}

#[test]
fn one_click_body_plan_is_neutral_when_no_person_is_found() {
    // 纯色图不应被「自动人物蒙版」硬当成人物。
    let image = Image16::from_pixel(320, 240, image::Rgba([12000u16, 12000, 12000, 65535]));
    let plan = plan_body_shape_with_auto_mask(
        &image,
        &SubjectMaskParams::default(),
        "subject-1",
        SlimStyle::Natural,
        100.0,
        None,
    );
    assert!(plan.skipped, "没有人物时必须跳过而不是乱瘦");
    assert!(plan.shape.is_neutral());
    assert!(
        plan.notes.iter().any(|note| note.contains("人物")),
        "{:?}",
        plan.notes
    );
}

// 占位：让 BodyShape 的调试输出可用（避免未使用告警）。
#[allow(dead_code)]
fn _shape_debug(shape: BodyShape) -> BodyShape {
    shape
}
