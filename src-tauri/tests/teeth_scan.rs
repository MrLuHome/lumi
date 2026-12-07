//! 牙齿识别真实照片扫描：在 test-assets/skin-v3/real 16 张授权人像上，
//! 找出「真实露牙」的样本用于牙齿美白的真实照片前后对比。
//!
//! 输出：stdout 每张照片的检测结果；detected=true 的样本存 2 联放大图到
//! `docs/assets/ai_suite/stage3/teeth_real/`。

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

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

#[test]
fn scan_real_teeth() {
    let dir = std::env::var("TEETH_SCAN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo_root().join("test-assets/skin-v3/real"));
    if !dir.is_dir() {
        println!("skip: {} 不存在", dir.display());
        return;
    }
    let out = repo_root().join("docs/assets/ai_suite/stage3/teeth_real");
    std::fs::create_dir_all(&out).unwrap();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .map(|x| x == "jpg" || x == "JPG")
                .unwrap_or(false)
        })
        .collect();
    files.sort();
    let engine = FaceEngine::default();
    let mut hits = 0usize;
    let mut rows = Vec::new();
    for file in &files {
        let name = file.file_stem().unwrap().to_string_lossy().to_string();
        let Ok(decoded) = decoder::decode(file) else {
            continue;
        };
        let image = fit_within(&decoded.image, 1600);
        let (w, h) = image.dimensions();
        let Ok(detected) = engine.detect(&yunet_path(), &image, w, h, &mut |_, _| {}) else {
            continue;
        };
        let mut notes = Vec::new();
        for (i, df) in detected.faces.iter().enumerate() {
            let face = FaceFrame::from_detected(df, w, h);
            let Ok(geometry) = FaceGeometry::from_face(&face, w, h) else {
                continue;
            };
            let mut copy = image.clone();
            let Ok(report) = whiten_teeth(&mut copy, &geometry, 80.0, &CancelToken::default())
            else {
                continue;
            };
            notes.push(format!(
                "face{i}({:.0}x{:.0}) det={} px={} luma={:.3} sat={:.3} span={:.1} skipped={:?}",
                df.width,
                df.height,
                report.detected,
                report.whitened_pixels,
                report.main_mean_luma,
                report.main_mean_saturation,
                report.main_span_px,
                report.skipped_reason,
            ));
            if report.detected && df.width >= 120.0 {
                hits += 1;
                let cx = ((geometry.mouth[0].0 + geometry.mouth[1].0) * 0.5).round() as i32;
                let cy = ((geometry.mouth[0].1 + geometry.mouth[1].1) * 0.5).round() as i32;
                let half = ((geometry.eye_distance * 0.9).round() as i32).clamp(24, 200);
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
                big.save(out.join(format!("{name}_teeth.png"))).unwrap();
            }
        }
        rows.push(format!("{name:<40} {}", notes.join(" | ")));
    }
    println!("\n=== 真实人像牙齿识别扫描 ===");
    for r in &rows {
        println!("{r}");
    }
    println!(
        "\n检测到可信牙齿且脸宽≥120px 的样本：{hits}；输出目录：{}",
        out.display()
    );
}
