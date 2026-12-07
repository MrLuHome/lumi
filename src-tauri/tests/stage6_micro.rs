//! 阶段 6：单功能微基准，定位真实瓶颈。

use std::path::Path;
use std::time::Instant;

use lumi_retouch_lib::ai::face::FaceDetectionResult;
use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::skin_engine;
use lumi_retouch_lib::ai_engine::skin_segmentation::build_skin_mask;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{EditParams, ManualMask};
use lumi_retouch_lib::image_engine::pipeline;

fn real_image() -> Option<image::ImageBuffer<image::Rgba<u16>, Vec<u16>>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("test-assets/skin-v3/real/normal-frontal-01-rainer.jpg");
    if !path.is_file() {
        return None;
    }
    let decoded = lumi_retouch_lib::image_engine::decoder::decode(&path).ok()?;
    Some(fit_within(&decoded.image, 1400))
}

#[test]
#[ignore]
fn micro_breakdown() {
    let Some(image) = real_image() else {
        eprintln!("跳过：缺少素材");
        return;
    };
    let model = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE);
    let started = Instant::now();
    let engine = FaceEngine::default();
    let result: FaceDetectionResult = engine
        .detect(
            &model,
            &image,
            image.width(),
            image.height(),
            &mut |_, _| {},
        )
        .expect("detect");
    println!(
        "detect: {}ms faces={}",
        started.elapsed().as_millis(),
        result.faces.len()
    );
    let faces: Vec<FaceFrame> = result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, result.image_width, result.image_height))
        .collect();
    let Some(face) = faces.first() else {
        eprintln!("无人脸，结束");
        return;
    };
    let started = Instant::now();
    let mask = build_skin_mask(&image, face, &ManualMask::default()).expect("mask");
    println!(
        "skin_mask: {}ms {}x{}",
        started.elapsed().as_millis(),
        mask.width,
        mask.height
    );
    let geometry = FaceGeometry::from_face(face, image.width(), image.height()).expect("geometry");
    let beauty = lumi_retouch_lib::image_engine::params::BeautyParams {
        skin_smooth: 40.0,
        ..Default::default()
    };
    let started = Instant::now();
    let out = skin_engine::run_skin_retouch(
        &mut image.clone(),
        &mask,
        &geometry,
        &beauty,
        0.0,
        &CancelToken::default(),
    )
    .expect("engine");
    let stage = &out.stage_ms;
    println!(
        "skin_engine: {}ms grid_ran={} fused={} | extract={} protect={} split={} grid={} adaptive={} recovery={} quality={} fuse={}",
        started.elapsed().as_millis(),
        out.grid_ran,
        out.fused_pixels,
        stage.extract,
        stage.texture_protect,
        stage.split,
        stage.grid,
        stage.adaptive,
        stage.recovery,
        stage.quality,
        stage.fuse
    );
    let started = Instant::now();
    let params = EditParams {
        skin_smooth: 40.0,
        ..Default::default()
    };
    let (_, _report) = pipeline::render_with_report(
        &image,
        &params,
        &faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("render");
    println!("pipeline_beauty_only: {}ms", started.elapsed().as_millis());
}
