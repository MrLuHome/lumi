//! 阶段 6：工作流性能测量（真实照片，预览/导出同一管线）。
//!
//! 只做测量与断言，不改变任何算法；报告里引用这些数字。

use std::path::{Path, PathBuf};
use std::time::Instant;

use lumi_retouch_lib::ai::face::FaceDetectionResult;
use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalLinearMask, LocalMaskKind, RelightModeKind, SkyParams,
    SkyPresetKind,
};
use lumi_retouch_lib::image_engine::pipeline;
use lumi_retouch_lib::image_engine::render_target::{render_for_target, RenderTarget};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn model_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

type LoadedSource = (
    image::ImageBuffer<image::Rgba<u16>, Vec<u16>>,
    Vec<FaceFrame>,
);

fn load_source() -> Option<LoadedSource> {
    let path = repo_root().join("test-assets/skin-v3/real/normal-frontal-01-rainer.jpg");
    let path = if path.is_file() {
        path
    } else {
        let fallback = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/v2_preview/03-good-skin_DSCF0055.jpg");
        if !fallback.is_file() {
            return None;
        }
        fallback
    };
    let decoded = lumi_retouch_lib::image_engine::decoder::decode(&path).ok()?;
    let engine = FaceEngine::default();
    let result: FaceDetectionResult = engine
        .detect(
            &model_path(),
            &decoded.image,
            decoded.image.width(),
            decoded.image.height(),
            &mut |_, _| {},
        )
        .ok()?;
    let faces: Vec<FaceFrame> = result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, result.image_width, result.image_height))
        .collect();
    Some((decoded.image, faces))
}

fn full_params() -> EditParams {
    let reference = repo_root().join("test-assets/ai-suite/teeth_smile_01.jpg");
    let reference_path = if reference.is_file() {
        Some(reference.to_string_lossy().into_owned())
    } else {
        None
    };
    EditParams {
        skin_smooth: 40.0,
        neutral_gray: 40.0,
        teeth_whiten: 40.0,
        relight_mode: RelightModeKind::Natural,
        relight_amount: 30.0,
        sky: SkyParams {
            enabled: true,
            preset: SkyPresetKind::Sunset,
            ..Default::default()
        },
        color_match: lumi_retouch_lib::ai_engine::color_match::ColorMatchParams {
            enabled: reference_path.is_some(),
            reference_path,
            strength: 40.0,
            light_transfer: 40.0,
            ..Default::default()
        },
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
        ..Default::default()
    }
}

#[test]
#[ignore = "重型性能测量：cargo test --release --test stage6_perf -- --ignored --nocapture"]
fn preview_and_export_full_feature_timing() {
    let Some((image, faces)) = load_source() else {
        eprintln!("跳过：缺少真实照片素材");
        return;
    };
    let params = full_params();
    let base = fit_within(&image, 1800);
    let export = fit_within(&image, 3200);

    let started = Instant::now();
    let preview = render_for_target(
        &base,
        &params,
        &faces,
        RenderTarget::Preview {
            max_edge: 1800,
            interactive: true,
        },
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("preview render");
    let preview_ms = started.elapsed().as_millis();

    let started = Instant::now();
    let exported = render_for_target(
        &export,
        &params,
        &faces,
        RenderTarget::Export,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("export render");
    let export_ms = started.elapsed().as_millis();

    println!(
        "preview {}x{} {}ms | export {}x{} {}ms | sky={:?} repair={} local={} colorMatch={}",
        preview.image.width(),
        preview.image.height(),
        preview_ms,
        exported.image.width(),
        exported.image.height(),
        export_ms,
        exported
            .report
            .sky
            .as_ref()
            .map(|report| (report.applied, report.mode)),
        exported.report.repair.len(),
        exported.report.local_adjust.len(),
        exported.report.color_match.is_some(),
    );
    assert!(preview_ms < 120_000, "preview too slow: {preview_ms}ms");
    assert!(export_ms < 300_000, "export too slow: {export_ms}ms");
    assert!(exported.report.sky.is_some());
    assert_eq!(exported.report.local_adjust.len(), 1);
}

#[test]
#[ignore]
fn pipeline_stage_profile_on_preview() {
    let Some((image, faces)) = load_source() else {
        eprintln!("跳过：缺少真实照片素材");
        return;
    };
    let base = fit_within(&image, 1400);
    let params = full_params();
    let started = Instant::now();
    let (_, report) = pipeline::render_with_report(
        &base,
        &params,
        &faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("render");
    println!(
        "stage profile: total {}ms | repair {} layers | beauty faces {} | sky {} | colorMatch {:?} | local {}",
        started.elapsed().as_millis(),
        report.repair.len(),
        report.faces.len(),
        report.sky.as_ref().map(|report| report.applied).unwrap_or(false),
        report.color_match.as_ref().map(|report| report.applied_pixels),
        report.local_adjust.len(),
    );
}

#[test]
#[ignore = "重型性能测量：release 预热后交互渲染耗时"]
fn warm_interactive_render_uses_caches() {
    let Some((image, faces)) = load_source() else {
        eprintln!("跳过：缺少素材");
        return;
    };
    let image = fit_within(&image, 1800);
    let mut params = full_params();
    for index in 0..4 {
        let started = Instant::now();
        let _ = render_for_target(
            &image,
            &params,
            &faces,
            RenderTarget::Preview {
                max_edge: 1800,
                interactive: true,
            },
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("warm render");
        println!("warm render #{index}: {}ms", started.elapsed().as_millis());
        // 模拟拖动滑杆：只改参数，不换图不换脸。
        params.skin_smooth = 38.0 + index as f32 * 2.0;
    }
}
