//! 阶段 6：管线各功能耗时拆解（debug 构建，用于定位瓶颈；报告引用相对值）。

use std::path::{Path, PathBuf};
use std::time::Instant;

use lumi_retouch_lib::ai::face::FaceDetectionResult;
use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::color_match::ColorMatchParams;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalLinearMask, LocalMaskKind, RelightModeKind, SkyParams,
    SkyPresetKind,
};
use lumi_retouch_lib::image_engine::pipeline;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn source() -> Option<image::ImageBuffer<image::Rgba<u16>, Vec<u16>>> {
    let path = repo_root().join("test-assets/skin-v3/real/normal-frontal-01-rainer.jpg");
    if !path.is_file() {
        return None;
    }
    let decoded = lumi_retouch_lib::image_engine::decoder::decode(&path).ok()?;
    Some(fit_within(&decoded.image, 1800))
}

fn faces(image: &image::ImageBuffer<image::Rgba<u16>, Vec<u16>>) -> Vec<FaceFrame> {
    let model = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE);
    let engine = FaceEngine::default();
    let result: FaceDetectionResult = engine
        .detect(&model, image, image.width(), image.height(), &mut |_, _| {})
        .expect("detect");
    result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, result.image_width, result.image_height))
        .collect()
}

fn run(
    name: &str,
    image: &image::ImageBuffer<image::Rgba<u16>, Vec<u16>>,
    faces: &[FaceFrame],
    params: EditParams,
) {
    let started = Instant::now();
    let (_, report) = pipeline::render_with_report(
        image,
        &params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("render");
    println!(
        "{name}: {}ms  faces={} sky={} colorMatch={} local={}",
        started.elapsed().as_millis(),
        report.faces.len(),
        report.sky.is_some(),
        report.color_match.is_some(),
        report.local_adjust.len()
    );
}

#[test]
#[ignore]
fn breakdown_by_feature() {
    let Some(image) = source() else {
        eprintln!("跳过：缺少真实照片素材");
        return;
    };
    let faces = faces(&image);
    let reference = repo_root().join("test-assets/ai-suite/teeth_smile_01.jpg");
    let reference_path = if reference.is_file() {
        Some(reference.to_string_lossy().into_owned())
    } else {
        None
    };

    let beauty = EditParams {
        skin_smooth: 40.0,
        ..Default::default()
    };
    let stage3 = EditParams {
        skin_smooth: 40.0,
        neutral_gray: 40.0,
        teeth_whiten: 40.0,
        relight_mode: RelightModeKind::Natural,
        relight_amount: 30.0,
        ..Default::default()
    };
    let stage4 = EditParams {
        sky: SkyParams {
            enabled: true,
            preset: SkyPresetKind::Sunset,
            ..Default::default()
        },
        ..stage3.clone()
    };
    let stage5a = EditParams {
        color_match: ColorMatchParams {
            enabled: reference_path.is_some(),
            reference_path: reference_path.clone(),
            strength: 40.0,
            light_transfer: 40.0,
            ..Default::default()
        },
        ..stage4.clone()
    };
    let stage5b = EditParams {
        local_adjust_layers: vec![LocalAdjustLayer {
            id: 1,
            kind: LocalMaskKind::Linear,
            opacity: 0.6,
            feather_px: 8,
            linear: LocalLinearMask {
                x1: 0.0,
                y1: 0.6,
                x2: 1.0,
                y2: 0.2,
            },
            adjustments: LocalAdjustments {
                exposure: 12.0,
                ..Default::default()
            },
            ..Default::default()
        }],
        ..stage5a.clone()
    };

    run(
        "default(no features)",
        &image,
        &faces,
        EditParams::default(),
    );
    run("beauty", &image, &faces, beauty);
    run("+stage3(neutral/teeth/relight)", &image, &faces, stage3);
    run("+sky", &image, &faces, stage4);
    run("+colorMatch", &image, &faces, stage5a);
    run("+localAdjust", &image, &faces, stage5b);
}
