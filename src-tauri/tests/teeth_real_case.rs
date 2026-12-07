//! 牙齿美白真实照片案例（单张定向，避免遍历大图）：
//! `test-assets/ai-suite/teeth_smile_01.jpg`（Wikimedia Commons，CC BY-SA 4.0，Knopik-som）。
//!
//! 验证真实照片上「检测→美白→唇/牙龈不变」；输出 2 联放大图供人工查看：
//! `docs/assets/ai_suite/stage3/teeth_real/teeth_smile_01_teeth.png`。

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::teeth::whiten_teeth;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn teeth_whitening_on_real_smile_photo() {
    let path = repo_root().join("test-assets/ai-suite/teeth_smile_01.jpg");
    if !path.exists() {
        println!("跳过：素材不存在（{}）", path.display());
        return;
    }
    let decoded = decoder::decode(&path).expect("decode");
    let image = fit_within(&decoded.image, 1600);
    let (w, h) = image.dimensions();
    let engine = FaceEngine::default();
    let detected = engine
        .detect(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("resources/models/yunet")
                .join(MODEL_FILE),
            &image,
            w,
            h,
            &mut |_, _| {},
        )
        .expect("detect");
    assert!(!detected.faces.is_empty(), "应至少检测到一张脸");
    let df = detected
        .faces
        .iter()
        .max_by(|a, b| a.width.total_cmp(&b.width))
        .unwrap();
    let face = FaceFrame::from_detected(df, w, h);
    let geometry = FaceGeometry::from_face(&face, w, h).expect("geometry");
    let mut copy = image.clone();
    let report = whiten_teeth(&mut copy, &geometry, 85.0, &CancelToken::default()).expect("whiten");
    println!(
        "image={}x{} face=({:.0},{:.0},{:.0},{:.0}) origin=({:.1},{:.1}) eye={:.1} mouth=({:.1},{:.1})-({:.1},{:.1}) local0={:?} local1={:?}",
        w, h, df.x, df.y, df.width, df.height, geometry.origin.0, geometry.origin.1, geometry.eye_distance,
        geometry.mouth[0].0, geometry.mouth[0].1, geometry.mouth[1].0, geometry.mouth[1].1,
        geometry.to_local(geometry.mouth[0].0, geometry.mouth[0].1),
        geometry.to_local(geometry.mouth[1].0, geometry.mouth[1].1),
    );
    println!(
        "face={:.0}x{:.0} eye={:.1} band_px={} main_area={} luma={:.3} sat={:.3} span={:.1} detected={} whitened={} conf={:.3} meanΔ={:.4} skipped={:?}",
        df.width,
        df.height,
        geometry.eye_distance,
        report.band_pixels,
        report.main_area,
        report.main_mean_luma,
        report.main_mean_saturation,
        report.main_span_px,
        report.detected,
        report.whitened_pixels,
        report.confidence,
        report.mean_delta,
        report.skipped_reason,
    );
    assert!(
        report.detected,
        "真实露牙照片应检测到牙齿: {:?}",
        report.skipped_reason
    );
    assert!(
        report.whitened_pixels > 60,
        "应处理足够像素: {}",
        report.whitened_pixels
    );
    assert!(report.main_mean_luma > 0.40);

    // 唇/脸颊区域应基本不变：取嘴角外侧 0.35 眼距处 12×12 平均亮度差。
    let (lx, ly) = geometry.from_local(-0.62, 1.55);
    let (rx, ry) = geometry.from_local(0.62, 1.55);
    let sample = |img: &Image16, cx: f32, cy: f32| -> f32 {
        let (mut sum, mut n) = (0f64, 0f64);
        for dy in -6i32..=6 {
            for dx in -6i32..=6 {
                let x = (cx.round() as i32 + dx).clamp(0, w as i32 - 1) as u32;
                let y = (cy.round() as i32 + dy).clamp(0, h as i32 - 1) as u32;
                let p = img.get_pixel(x, y).0;
                sum += (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64) / 65535.0;
                n += 1.0;
            }
        }
        (sum / n) as f32
    };
    let lip_delta = (sample(&image, lx, ly) - sample(&copy, lx, ly))
        .abs()
        .max((sample(&image, rx, ry) - sample(&copy, rx, ry)).abs());
    println!("嘴角外侧亮度差={lip_delta:.4}");
    assert!(lip_delta < 0.01, "嘴唇外侧不应被美白（Δ={lip_delta}）");

    // 输出 2 联放大图
    let out = repo_root().join("docs/assets/ai_suite/stage3/teeth_real");
    std::fs::create_dir_all(&out).unwrap();
    let cx = ((geometry.mouth[0].0 + geometry.mouth[1].0) * 0.5).round() as i32;
    let cy = ((geometry.mouth[0].1 + geometry.mouth[1].1) * 0.5).round() as i32;
    let half = (geometry.eye_distance * 1.1).round() as i32;
    let x0 = (cx - half).max(0) as u32;
    let y0 = (cy - half).max(0) as u32;
    let x1 = ((cx + half) as u32).min(w);
    let y1 = ((cy + half) as u32).min(h);
    let cw = x1 - x0;
    let ch = y1 - y0;
    let mut strip: Image16 =
        image::ImageBuffer::from_pixel(cw * 2, ch, image::Rgba([0u16, 0, 0, 65535]));
    for y in 0..ch {
        for x in 0..cw {
            strip.put_pixel(x, y, *image.get_pixel(x0 + x, y0 + y));
            strip.put_pixel(cw + x, y, *copy.get_pixel(x0 + x, y0 + y));
        }
    }
    let big = image::imageops::resize(
        &image::DynamicImage::ImageRgba16(strip).to_rgba8(),
        cw * 2 * 2,
        ch * 2,
        image::imageops::FilterType::Nearest,
    );
    big.save(out.join("teeth_smile_01_teeth.png")).unwrap();
    println!("输出：{}", out.join("teeth_smile_01_teeth.png").display());
}
