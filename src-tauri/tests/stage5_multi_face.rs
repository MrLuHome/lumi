//! 阶段 5 补充验收：一张照片里有多个明显人脸时，一键精修必须**逐脸**生效。
//!
//! 真实场景：合照/街景里有多张脸。前端 `OneClickPanel` 会为每张脸生成
//! `FaceBeauty`/`FaceReshape`，这里验证后端管线确实按参数逐脸执行：
//! - 每张脸的参数都出现在 `report.faces` / `report.reshape`；
//! - 至少一半的脸真的改变了像素（小脸/侧脸允许因蒙版为空如实跳过）；
//! - 关掉某张脸的开关时，只有那张脸不处理（真正的逐脸控制，不是一刀切）。

use std::path::Path;

use lumi_retouch_lib::ai::face::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use lumi_retouch_lib::face_reshape::contour::analyze_face_contour;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, EditParams, FaceBeauty, FaceReshape};
use lumi_retouch_lib::image_engine::pipeline;

fn load(relative: &str) -> Option<Image16> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../test-assets")
        .join(relative);
    if !path.is_file() {
        return None;
    }
    Some(fit_within(&decoder::decode(&path).ok()?.image, 1600))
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

fn base_params() -> EditParams {
    EditParams::default()
}

fn render(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
) -> (Image16, pipeline::PipelineReport) {
    pipeline::render_with_report(
        image,
        params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染")
}

#[test]
fn one_click_like_plan_applies_to_every_detected_face() {
    let Some(image) = load("ai-suite/passerby_street_01.jpg") else {
        eprintln!("素材缺失，跳过");
        return;
    };
    let faces = detect(&image);
    assert!(
        faces.len() >= 3,
        "街景照应检出多张脸（实际 {} 张），否则测试无意义",
        faces.len()
    );

    let mut params = base_params();
    for frame in &faces {
        params.faces.push(FaceBeauty {
            face_id: frame.id,
            face_uuid: frame.uuid.clone(),
            enabled: true,
            beauty: natural_beauty(),
        });
        if let Ok(contour) = analyze_face_contour(frame, image.width(), image.height()) {
            let (shape, _) = plan_face_slim(&contour, SlimStyle::Natural, 60.0);
            params.reshape.push(FaceReshape {
                face_id: frame.id,
                face_uuid: frame.uuid.clone(),
                enabled: true,
                face: shape,
                ..FaceReshape::new(frame.id)
            });
        }
    }
    let planned_faces = params.faces.len();
    let planned_reshape = params.reshape.len();

    let (after, report) = render(&image, &params, &faces);
    eprintln!(
        "[multi-face] 检出 {} 张脸，计划美肤 {} / 瘦脸 {}，报告美肤 {} / 瘦脸 {}",
        faces.len(),
        planned_faces,
        planned_reshape,
        report.faces.len(),
        report.reshape.len()
    );
    assert_eq!(
        report.faces.len(),
        planned_faces,
        "每张脸的参数都应出现在报告里"
    );
    assert_eq!(
        report.reshape.len(),
        planned_reshape,
        "瘦脸报告数量应与参数一致"
    );

    // 至少一半的脸真的处理了像素（远处小脸/侧脸允许如实跳过，不做「全脸必须全成功」的假断言）。
    let processed = report
        .faces
        .iter()
        .filter(|face| face.skin_pixels > 0 && face.skin_engine_ran)
        .count();
    assert!(
        processed * 2 >= planned_faces,
        "至少一半的脸应真实执行美肤，实际 {processed}/{planned_faces}"
    );

    // 逐脸关闭：只给第一张脸参数时，其余脸不应写进报告。
    let mut single = base_params();
    single.faces.push(params.faces[0].clone());
    let (_, single_report) = render(&image, &single, &faces);
    assert_eq!(
        single_report.faces.len(),
        1,
        "只有一张脸参数时不应处理其它脸"
    );

    assert!(!after.as_raw().is_empty());
}

#[test]
fn disabled_face_is_not_beautified_even_if_others_are() {
    let Some(image) = load("ai-suite/passerby_street_01.jpg") else {
        eprintln!("素材缺失，跳过");
        return;
    };
    let faces = detect(&image);
    if faces.len() < 2 {
        eprintln!("检出人脸不足 2 张，跳过");
        return;
    }

    // 第一张脸开启、第二张脸关闭：关闭的那张不得被处理。
    let mut params = base_params();
    params.faces.push(FaceBeauty {
        face_id: faces[0].id,
        face_uuid: faces[0].uuid.clone(),
        enabled: true,
        beauty: natural_beauty(),
    });
    params.faces.push(FaceBeauty {
        face_id: faces[1].id,
        face_uuid: faces[1].uuid.clone(),
        enabled: false,
        beauty: natural_beauty(),
    });
    let (_, report) = render(&image, &params, &faces);
    // 管线对关闭的人脸不会写报告（不处理也不假装处理），因此报告里只应出现开启的那张。
    assert_eq!(report.faces.len(), 1, "关闭的人脸不应出现在美肤报告里");
    assert_eq!(report.faces[0].face_id, faces[0].id);
    assert!(report.faces[0].skin_engine_ran, "开启的脸应执行美肤");
}
