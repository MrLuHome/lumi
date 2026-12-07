//! 牙齿检测诊断（临时/诊断用）：打印真实照片上每张脸的牙齿检测报告，
//! 并输出嘴部局部放大图（原图/美白后），用于判断误检来源。

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::teeth::whiten_teeth;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

#[test]
fn teeth_debug_passerby() {
    let path = repo_root().join("test-assets/ai-suite/passerby_street_01.jpg");
    if !path.exists() {
        println!("skip: no asset");
        return;
    }
    let decoded = decoder::decode(&path).unwrap();
    let image = fit_within(&decoded.image, 1600);
    let (w, h) = image.dimensions();
    let engine = FaceEngine::default();
    let detected = engine
        .detect(&yunet_path(), &image, w, h, &mut |_, _| {})
        .unwrap();
    println!("faces={} image={}x{}", detected.faces.len(), w, h);
    let out = repo_root().join("docs/assets/ai_suite/stage3/debug");
    std::fs::create_dir_all(&out).unwrap();
    for (i, df) in detected.faces.iter().enumerate() {
        let face = FaceFrame::from_detected(df, w, h);
        let Ok(geometry) = FaceGeometry::from_face(&face, w, h) else {
            continue;
        };
        let mut copy = image.clone();
        let report = whiten_teeth(&mut copy, &geometry, 80.0, &CancelToken::default()).unwrap();
        let eye = geometry.eye_distance;
        let face_w = df.width;
        println!(
            "face#{i} bbox=({:.0},{:.0},{:.0},{:.0}) eye={:.1} mouth=({:.0},{:.0})-({:.0},{:.0}) span={:.2} | detected={} skipped={:?} cand={} conf={:.3} whitened={} meanΔ={:.4} notes={:?}",
            df.x, df.y, df.width, df.height, eye,
            geometry.mouth[0].0, geometry.mouth[0].1, geometry.mouth[1].0, geometry.mouth[1].1,
            (geometry.mouth[1].0 - geometry.mouth[0].0).hypot(geometry.mouth[1].1 - geometry.mouth[0].1) / eye,
            report.detected, report.skipped_reason, report.candidate_pixels, report.confidence,
            report.whitened_pixels, report.mean_delta, report.notes,
        );
        if df.width < 80.0 {
            println!("  (face too small: {:.0}px, drop crop)", face_w);
            continue;
        }
        // 嘴部局部 4 倍放大：原图 | 美白后
        let cx = ((geometry.mouth[0].0 + geometry.mouth[1].0) * 0.5).round() as i32;
        let cy = ((geometry.mouth[0].1 + geometry.mouth[1].1) * 0.5).round() as i32;
        let half = ((eye * 1.2).round() as i32).clamp(20, 160);
        let (x0, y0) = ((cx - half).max(0), (cy - half).max(0));
        let (x1, y1) = ((cx + half).min(w as i32), (cy + half).min(h as i32));
        let cw = (x1 - x0) as u32;
        let ch = (y1 - y0) as u32;
        let mut strip: lumi_retouch_lib::image_engine::buffer::Image16 =
            image::ImageBuffer::from_pixel(cw * 2, ch, image::Rgba([0u16, 0, 0, 65535]));
        for y in 0..ch {
            for x in 0..cw {
                strip.put_pixel(x, y, *image.get_pixel(x0 as u32 + x, y0 as u32 + y));
                strip.put_pixel(cw + x, y, *copy.get_pixel(x0 as u32 + x, y0 as u32 + y));
            }
        }
        // 放大 3 倍
        let big = image::imageops::resize(
            &image::DynamicImage::ImageRgba16(strip).to_rgba8(),
            cw * 2 * 3,
            ch * 3,
            image::imageops::FilterType::Nearest,
        );
        big.save(out.join(format!("face{i}_mouth_x3.png"))).unwrap();
    }
}
