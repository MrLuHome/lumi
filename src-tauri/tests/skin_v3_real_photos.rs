//! Skin Engine V3 · 阶段 4：真实照片测试集（16 张 Wikimedia Commons 授权素材）。
//!
//! 运行：
//! ```text
//! cargo test --test skin_v3_real_photos -- --nocapture --test-threads=1
//! ```
//!
//! 素材：`test-assets/skin-v3/real/`（来源与许可见 `docs/SKIN_ENGINE_V3_IMAGE_SOURCES.md`；
//! 该目录被 `.gitignore` 排除，不存在时本测试自动跳过，不失败）。
//!
//! 本测试做两件事：
//! 1. 对每张真实照片跑「原图 / 自然 / 精修 / 高级」，输出 100% 局部对比条到
//!    `docs/assets/skin_v3_real/`（供真人视觉验收）；
//! 2. 打印每张图的蒙版皮肤占比、ΔRGB、高频保留与三档单调性，作为**结构代理**数据。
//!
//! 注意：这只是结构代理 + 素材准备，**不是人工视觉验收**。

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::apply_face_retouch;
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, SkinMask};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, ManualMask, RepairPoint};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn real_dir() -> PathBuf {
    repo_root().join("test-assets/skin-v3/real")
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/assets/skin_v3_real")
}

fn luma(pixel: [u16; 4]) -> f32 {
    0.299 * pixel[0] as f32 / 65535.0
        + 0.587 * pixel[1] as f32 / 65535.0
        + 0.114 * pixel[2] as f32 / 65535.0
}

fn luma_plane(image: &Image16) -> (Vec<f32>, u32, u32) {
    let (w, h) = image.dimensions();
    let mut plane = vec![0f32; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            plane[(y * w + x) as usize] = luma(image.get_pixel(x, y).0);
        }
    }
    (plane, w, h)
}

fn box_mean(plane: &[f32], width: u32, height: u32, radius: u32) -> Vec<f32> {
    let r = radius as i32;
    let norm = (2 * r + 1) as f32;
    let mut out = vec![0f32; plane.len()];
    for y in 0..height {
        for x in 0..width {
            let mut acc = 0f32;
            for k in -r..=r {
                let xx = (x as i32 + k).clamp(0, width as i32 - 1) as u32;
                acc += plane[(y * width + xx) as usize];
            }
            out[(y * width + x) as usize] = acc / norm;
        }
    }
    // 垂直方向再平均一遍
    let mut out2 = vec![0f32; plane.len()];
    for y in 0..height {
        for x in 0..width {
            let mut acc = 0f32;
            for k in -r..=r {
                let yy = (y as i32 + k).clamp(0, height as i32 - 1) as u32;
                acc += out[(yy * width + x) as usize];
            }
            out2[(y * width + x) as usize] = acc / norm;
        }
    }
    out2
}

/// 蒙版内平均 |ΔRGB| 与 3×3 尺度高频保留比。
fn skin_metrics(before: &Image16, after: &Image16, mask: &SkinMask) -> (f32, f32, f32) {
    let x_lo = mask.x0.max(4) as u32;
    let y_lo = mask.y0.max(4) as u32;
    let x_hi = (mask.x0 as u32 + mask.width).min(before.width() - 4);
    let y_hi = (mask.y0 as u32 + mask.height).min(before.height() - 4);
    let (plane_b, w, _) = luma_plane(before);
    let (plane_a, _, _) = luma_plane(after);
    let smooth_b = box_mean(&plane_b, w, before.height(), 1);
    let smooth_a = box_mean(&plane_a, w, after.height(), 1);
    let (mut delta_sum, mut n) = (0f64, 0f64);
    let (mut e_b, mut e_a) = (0f64, 0f64);
    for y in y_lo..y_hi {
        for x in x_lo..x_hi {
            if mask.at(x, y) < 0.6 {
                continue;
            }
            let pb = before.get_pixel(x, y).0;
            let pa = after.get_pixel(x, y).0;
            let d: f32 = (0..3)
                .map(|c| (pb[c] as f32 - pa[c] as f32).abs())
                .sum::<f32>()
                / 3.0
                / 65535.0;
            delta_sum += d as f64;
            let idx = (y * w + x) as usize;
            e_b += (plane_b[idx] - smooth_b[idx]).abs() as f64;
            e_a += (plane_a[idx] - smooth_a[idx]).abs() as f64;
            n += 1.0;
        }
    }
    if n == 0.0 {
        return (0.0, 1.0, 0.0);
    }
    let keep = if e_b > 1e-9 { (e_a / e_b) as f32 } else { 1.0 };
    (
        (delta_sum / n) as f32,
        keep,
        (n / (mask.width * mask.height) as f64) as f32,
    )
}

fn tier_skin(factor: f32) -> BeautyParams {
    BeautyParams {
        skin_smooth: 70.0 * factor,
        texture: 55.0,
        detail: 28.0,
        ..Default::default()
    }
}

fn render(
    image: &Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    beauty: &BeautyParams,
) -> Image16 {
    let mut copy = image.clone();
    apply_face_retouch(
        &mut copy,
        mask,
        geometry,
        beauty,
        0.0,
        &[] as &[RepairPoint],
        0.0,
        0.0,
        &CancelToken::default(),
    )
    .expect("apply_face_retouch");
    copy
}

#[test]
fn real_photo_set_three_tiers() {
    let dir = real_dir();
    if !dir.is_dir() {
        println!("跳过：真实照片素材目录不存在（{}）", dir.display());
        return;
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .map(|x| x == "jpg" || x == "JPG")
                .unwrap_or(false)
        })
        .collect();
    files.sort();
    assert!(
        files.len() >= 12,
        "真实照片素材应 ≥12 张（实际 {}），请检查 test-assets/skin-v3/real/",
        files.len()
    );

    let assets = out_dir();
    std::fs::create_dir_all(&assets).expect("create assets dir");
    const CROP: i32 = 200;

    let engine = FaceEngine::default();
    let mut processed = 0usize;
    let mut skipped = Vec::new();
    let mut monotone = 0usize;
    let mut natural_visible = 0usize;
    let mut rows: Vec<String> = Vec::new();

    for file in &files {
        let name = file
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let decoded = match decoder::decode(file) {
            Ok(d) => d,
            Err(err) => {
                skipped.push(format!("{name}: decode 失败 {err}"));
                continue;
            }
        };
        let image = fit_within(&decoded.image, 1600);
        drop(decoded);
        let (w, h) = image.dimensions();
        let preview = fit_within(&image, 1800);
        let detected = match engine.detect(&yunet_path(), &preview, w, h, &mut |_, _| {}) {
            Ok(r) => r,
            Err(err) => {
                skipped.push(format!("{name}: detect 失败 {err}"));
                continue;
            }
        };
        let Some(detected_face) = detected.faces.into_iter().next() else {
            skipped.push(format!("{name}: 未检测到人脸"));
            continue;
        };
        let face = FaceFrame::from_detected(&detected_face, w, h);
        let geometry = match FaceGeometry::from_face(&face, w, h) {
            Ok(g) => g,
            Err(_) => {
                skipped.push(format!("{name}: 几何不可用（5 点退化）"));
                continue;
            }
        };
        let mask = match build_skin_mask(&image, &face, &ManualMask::default()) {
            Ok(m) => m,
            Err(err) => {
                skipped.push(format!("{name}: 蒙版失败 {err}"));
                continue;
            }
        };

        let mut renders: Vec<(&str, Image16, f32, f32)> = Vec::new();
        renders.push(("orig", image.clone(), 0.0, 1.0));
        let mut keeps = Vec::new();
        for (mode, factor) in [("natural", 0.45f32), ("refined", 0.70), ("advanced", 1.0)] {
            let beauty = tier_skin(factor);
            let out = render(&image, &mask, &geometry, &beauty);
            let (delta, keep, _coverage) = skin_metrics(&image, &out, &mask);
            keeps.push(keep);
            renders.push((mode, out, delta, keep));
        }
        if keeps[0] > keeps[1] && keeps[1] > keeps[2] {
            monotone += 1;
        }
        let nat_delta = renders[1].2;
        if nat_delta > 0.004 {
            natural_visible += 1;
        }
        rows.push(format!(
            "{:<34} Δnat={:.4} keep={:.3}/{:.3}/{:.3} mask={}x{}",
            name, nat_delta, keeps[0], keeps[1], keeps[2], mask.width, mask.height
        ));

        // 输出 100% 局部对比条：以左颊为中心
        let (cx, cy) = geometry.from_local(-0.62, 0.34);
        let (cx, cy) = (cx.round() as i32, cy.round() as i32);
        let x0 = (cx - CROP / 2).clamp(0, image.width() as i32 - CROP);
        let y0 = (cy - CROP / 2).clamp(0, image.height() as i32 - CROP);
        if x0 >= 0 && y0 >= 0 {
            let strip_w = (CROP * renders.len() as i32) as u32;
            let mut strip: Image16 = image::ImageBuffer::from_pixel(
                strip_w,
                CROP as u32,
                image::Rgba([0u16, 0, 0, 65535]),
            );
            for (index, (_, img, _, _)) in renders.iter().enumerate() {
                for y in 0..CROP as u32 {
                    for x in 0..CROP as u32 {
                        let p = img.get_pixel(x0 as u32 + x, y0 as u32 + y);
                        strip.put_pixel(index as u32 * CROP as u32 + x, y, *p);
                    }
                }
            }
            let path = assets.join(format!("{name}_cheek_orig_nat_ref_adv.png"));
            image::DynamicImage::ImageRgba16(strip)
                .save(&path)
                .expect("save crop");
        }
        processed += 1;
    }

    println!(
        "\n=== 真实照片测试集（{} 张，处理 {} 张） ===",
        files.len(),
        processed
    );
    for row in &rows {
        println!("{row}");
    }
    for skip in &skipped {
        println!("skip: {skip}");
    }
    println!(
        "\n三档 keep 单调：{}/{}；自然档 Δ>0.004：{}/{}；对比条目录：{}",
        monotone,
        processed,
        natural_visible,
        processed,
        assets.display()
    );

    assert!(
        processed >= 8,
        "至少应处理 8 张真实照片（实际 {processed}）"
    );
    assert!(
        monotone * 10 >= processed * 7,
        "三档高频保留应至少 70% 的图片单调（{monotone}/{processed}）"
    );
    assert!(
        natural_visible * 10 >= processed * 5,
        "自然档应至少在 50% 的图片上产生可测变化（{natural_visible}/{processed}）"
    );
}
