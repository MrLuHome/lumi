//! Skin Engine V3 · 阶段 0 基线审计（只测量，不改算法）。
//!
//! 运行：
//! ```text
//! cargo test --test skin_v3_audit -- --nocapture --test-threads=1
//! ```
//!
//! 测量内容：
//! 1. `audit_strength_response`：磨皮强度扫描（20..100）在真实照片上的皮肤变化量、
//!    两尺度高频保留率、保护区泄漏，用于回答「自然档是否太弱 / 高级档是否只是更糊」；
//! 2. `audit_three_tiers`：按前端三档映射（自然 0.45 / 精修 0.70 / 高级 1.00）渲染，
//!    检查三档是否可区分、是否单调、是否出现塑料感指标；
//! 3. `audit_texture_detail_response`：texture/detail 两旋钮对纹理保留与平滑量的
//!    响应面，用于回答「texture 是否同时控制互相冲突的行为」；
//! 4. `audit_visual_crops`：输出 100% 局部（左右脸颊/额头/鼻翼/眼周/唇周）原图与
//!    三档处理图，供人工视觉检查（`docs/assets/skin_v3_audit/`）。
//!
//! 素材：`src-tauri/tests/fixtures/v2_preview/*.jpg`（1600px，已知缺陷：同一次
//! cosplay 拍摄、皮肤本身无瑕，因此本测试只用于算法机理审计，不作为视觉验收）。

use std::path::PathBuf;
use std::time::Instant;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::apply_face_retouch;
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, SkinMask};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, ManualMask, RepairPoint};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v2_preview")
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/assets/skin_v3_audit")
}

#[allow(dead_code)] // 保留：证据生成脚本仍会用到素材清单
fn samples() -> Vec<(&'static str, PathBuf)> {
    let root = fixtures();
    vec![
        ("acne", root.join("01-acne_DSCF0030.jpg")),
        ("rough", root.join("02-rough-tone_DSCF0053.jpg")),
        ("good", root.join("03-good-skin_DSCF0055.jpg")),
        ("side", root.join("06-side-face_DSCF0052.jpg")),
        ("light", root.join("05-lighting_DSCF0060.jpg")),
    ]
}

#[allow(dead_code)] // 保留：name 仅用于调试打印
struct Prepared {
    name: &'static str,
    image: Image16,
    geometry: FaceGeometry,
    mask: SkinMask,
}

fn prepare(name: &'static str, path: &std::path::Path) -> Prepared {
    let decoded = decoder::decode(path).expect("decode 预览素材");
    let image = fit_within(&decoded.image, 1600);
    let (w, h) = image.dimensions();
    let preview = fit_within(&image, 1800);
    let detected = FaceEngine::default()
        .detect(&yunet_path(), &preview, w, h, &mut |_, _| {})
        .expect("yunet detect")
        .faces
        .into_iter()
        .next()
        .expect("预览素材应至少检测到一张人脸");
    let face = FaceFrame::from_detected(&detected, w, h);
    let geometry = FaceGeometry::from_face(&face, w, h).expect("geometry");
    let mask = build_skin_mask(&image, &face, &ManualMask::default()).expect("skin mask");
    Prepared {
        name,
        image,
        geometry,
        mask,
    }
}

#[allow(dead_code)]
fn rgb01(pixel: [u16; 4]) -> [f32; 3] {
    [
        pixel[0] as f32 / 65535.0,
        pixel[1] as f32 / 65535.0,
        pixel[2] as f32 / 65535.0,
    ]
}

#[allow(dead_code)]
fn luma(pixel: [u16; 4]) -> f32 {
    let [r, g, b] = rgb01(pixel);
    0.299 * r + 0.587 * g + 0.114 * b
}

/// 9×9 均值平面（每像素三通道），供 scale-4 高频指标使用。
fn coarse_mean_planes(image: &Image16, radius: u32) -> (Vec<[f32; 3]>, u32, u32) {
    let (w, h) = image.dimensions();
    let n = (w * h) as usize;
    let mut horizontal = vec![[0f32; 3]; n];
    let r = radius as i32;
    let norm = (2 * r + 1) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 3];
            for k in -r..=r {
                let xx = (x as i32 + k).clamp(0, w as i32 - 1) as u32;
                let p = image.get_pixel(xx, y).0;
                for c in 0..3 {
                    acc[c] += p[c] as f32 / 65535.0;
                }
            }
            horizontal[(y * w + x) as usize] = [acc[0] / norm, acc[1] / norm, acc[2] / norm];
        }
    }
    let mut out = vec![[0f32; 3]; n];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 3];
            for k in -r..=r {
                let yy = (y as i32 + k).clamp(0, h as i32 - 1) as u32;
                let v = horizontal[(yy * w + x) as usize];
                for c in 0..3 {
                    acc[c] += v[c];
                }
            }
            out[(y * w + x) as usize] = [acc[0] / norm, acc[1] / norm, acc[2] / norm];
        }
    }
    (out, w, h)
}

/// 皮肤区指标：平均 |ΔRGB|、Laplacian(3×3) 高频保留率、粗尺度(半径4)高频保留率。
fn skin_metrics(before: &Image16, after: &Image16, mask: &SkinMask) -> (f32, f32, f32) {
    let x_lo = mask.x0.max(4) as u32;
    let y_lo = mask.y0.max(4) as u32;
    let x_hi = (mask.x0 as u32 + mask.width).min(before.width() - 4);
    let y_hi = (mask.y0 as u32 + mask.height).min(before.height() - 4);
    let (coarse_b, w, _) = coarse_mean_planes(before, 4);
    let (coarse_a, _, _) = coarse_mean_planes(after, 4);
    let (mut delta_sum, mut n) = (0f64, 0f64);
    let (mut e1b, mut e1a) = (0f64, 0f64);
    let (mut e4b, mut e4a) = (0f64, 0f64);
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
            n += 1.0;
            // scale-1 Laplacian
            let lap = |img: &Image16| -> f64 {
                let c = img.get_pixel(x, y).0;
                let up = img.get_pixel(x, y - 1).0;
                let down = img.get_pixel(x, y + 1).0;
                let left = img.get_pixel(x - 1, y).0;
                let right = img.get_pixel(x + 1, y).0;
                let mut s = 0f64;
                for ch in 0..3 {
                    s += (4.0 * c[ch] as f64
                        - up[ch] as f64
                        - down[ch] as f64
                        - left[ch] as f64
                        - right[ch] as f64)
                        .abs()
                        / 3.0;
                }
                s / 65535.0
            };
            e1b += lap(before);
            e1a += lap(after);
            // scale-4：像素与 9×9 均值的差
            let i = (y * w + x) as usize;
            let mut cb = 0f64;
            let mut ca = 0f64;
            for c in 0..3 {
                cb += (coarse_b[i][c] - pb[c] as f32 / 65535.0).abs() as f64;
                ca += (coarse_a[i][c] - pa[c] as f32 / 65535.0).abs() as f64;
            }
            e4b += cb / 3.0;
            e4a += ca / 3.0;
        }
    }
    let delta = if n > 0.0 { (delta_sum / n) as f32 } else { 0.0 };
    let keep1 = if e1b > 1e-9 { (e1a / e1b) as f32 } else { 1.0 };
    let keep4 = if e4b > 1e-9 { (e4a / e4b) as f32 } else { 1.0 };
    (delta, keep1, keep4)
}

/// 保护区泄漏：五官几何区域内的平均 |ΔRGB|（眼/眉/唇/鼻翼椭圆内部）。
fn protect_leak(before: &Image16, after: &Image16, geometry: &FaceGeometry) -> (f32, f32) {
    let mut eye = (0f64, 0f64);
    let mut mouth = (0f64, 0f64);
    let (x0, y0) = (
        (geometry.origin.0 - geometry.eye_distance * 1.4).max(0.0) as u32,
        (geometry.origin.1 - geometry.eye_distance * 1.4).max(0.0) as u32,
    );
    let (x1, y1) = (
        (geometry.origin.0 + geometry.eye_distance * 1.4).min(before.width() as f32 - 1.0) as u32,
        (geometry.origin.1 + geometry.eye_distance * 2.6).min(before.height() as f32 - 1.0) as u32,
    );
    let eye_local = |index: usize| -> (f32, f32) {
        let p = geometry.eyes[index];
        geometry.to_local(p.0, p.1)
    };
    let (e0u, e0v) = eye_local(0);
    let (e1u, e1v) = eye_local(1);
    let mouth_local = (
        (geometry.mouth[0].0 + geometry.mouth[1].0) * 0.5,
        (geometry.mouth[0].1 + geometry.mouth[1].1) * 0.5,
    );
    let (mu, mv) = geometry.to_local(mouth_local.0, mouth_local.1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let (u, v) = geometry.to_local(x as f32, y as f32);
            let ellipse = |cu: f32, cv: f32, ru: f32, rv: f32| {
                (((u - cu) / ru).powi(2) + ((v - cv) / rv).powi(2)).sqrt()
            };
            let pb = before.get_pixel(x, y).0;
            let pa = after.get_pixel(x, y).0;
            let d: f32 = (0..3)
                .map(|c| (pb[c] as f32 - pa[c] as f32).abs())
                .sum::<f32>()
                / 3.0
                / 65535.0;
            let e = ellipse(e0u, e0v, 0.30, 0.20)
                .min(ellipse(e1u, e1v, 0.30, 0.20))
                .min(ellipse(e0u, e0v - 0.30, 0.36, 0.14))
                .min(ellipse(e1u, e1v - 0.30, 0.36, 0.14));
            if e < 0.85 {
                eye.0 += d as f64;
                eye.1 += 1.0;
            }
            if ellipse(mu, mv, 0.44, 0.24) < 0.85 {
                mouth.0 += d as f64;
                mouth.1 += 1.0;
            }
        }
    }
    let eye_avg = if eye.1 > 0.0 {
        (eye.0 / eye.1) as f32
    } else {
        0.0
    };
    let mouth_avg = if mouth.1 > 0.0 {
        (mouth.0 / mouth.1) as f32
    } else {
        0.0
    };
    (eye_avg, mouth_avg)
}

/// 前端三档的磨皮参数（只开磨皮，其它美肤项置 0）。
fn tier_skin(mode: &str) -> BeautyParams {
    let factor = match mode {
        "natural" => 0.45,
        "refined" => 0.70,
        _ => 1.0,
    };
    let mut p = BeautyParams {
        skin_smooth: 70.0 * factor,
        texture: 55.0,
        detail: 28.0,
        ..Default::default()
    };
    p.whitening = 0.0;
    p.tone_even = 0.0;
    p.dullness = 0.0;
    p.redness = 0.0;
    p.dark_circles = 0.0;
    p.eye_lines = 0.0;
    p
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
fn audit_strength_response() {
    println!("\n=== 强度扫描（texture=55 detail=28）===");
    println!(
        "{:<6} {:>6} {:>8} {:>9} {:>9} {:>9} {:>9} {:>8}",
        "样本", "强度", "ΔRGB", "keep1", "keep4", "眼区Δ", "嘴区Δ", "ms"
    );
    for name in ["acne", "rough", "good", "side", "light"] {
        let path = fixtures().join(match name {
            "acne" => "01-acne_DSCF0030.jpg",
            "rough" => "02-rough-tone_DSCF0053.jpg",
            "good" => "03-good-skin_DSCF0055.jpg",
            "side" => "06-side-face_DSCF0052.jpg",
            _ => "05-lighting_DSCF0060.jpg",
        });
        let p = prepare(name, &path);
        for strength in [0.0, 20.0, 35.0, 50.0, 65.0, 80.0, 100.0] {
            let mut beauty = tier_skin("advanced");
            beauty.skin_smooth = strength;
            let start = Instant::now();
            let out = render(&p.image, &p.mask, &p.geometry, &beauty);
            let ms = start.elapsed().as_millis();
            let (delta, keep1, keep4) = skin_metrics(&p.image, &out, &p.mask);
            let (eye, mouth) = protect_leak(&p.image, &out, &p.geometry);
            println!(
                "{:<6} {:>6.0} {:>8.4} {:>9.3} {:>9.3} {:>9.4} {:>9.4} {:>8}",
                name, strength, delta, keep1, keep4, eye, mouth, ms
            );
        }
    }
}

#[test]
fn audit_three_tiers() {
    println!("\n=== 三档（只开磨皮：自然 31.5 / 精修 49 / 高级 70）===");
    println!(
        "{:<6} {:<9} {:>8} {:>9} {:>9} {:>9} {:>9}",
        "样本", "档位", "ΔRGB", "keep1", "keep4", "眼区Δ", "嘴区Δ"
    );
    for name in ["acne", "rough", "good", "side", "light"] {
        let path = fixtures().join(match name {
            "acne" => "01-acne_DSCF0030.jpg",
            "rough" => "02-rough-tone_DSCF0053.jpg",
            "good" => "03-good-skin_DSCF0055.jpg",
            "side" => "06-side-face_DSCF0052.jpg",
            _ => "05-lighting_DSCF0060.jpg",
        });
        let p = prepare(name, &path);
        for mode in ["natural", "refined", "advanced"] {
            let beauty = tier_skin(mode);
            let out = render(&p.image, &p.mask, &p.geometry, &beauty);
            let (delta, keep1, keep4) = skin_metrics(&p.image, &out, &p.mask);
            let (eye, mouth) = protect_leak(&p.image, &out, &p.geometry);
            println!(
                "{:<6} {:<9} {:>8.4} {:>9.3} {:>9.3} {:>9.4} {:>9.4}",
                name, mode, delta, keep1, keep4, eye, mouth
            );
        }
    }
}

#[test]
fn audit_texture_detail_response() {
    println!("\n=== texture/detail 响应面（skin_smooth=70, acne 样本）===");
    println!(
        "{:>9} {:>9} {:>8} {:>9} {:>9}",
        "texture", "detail", "ΔRGB", "keep1", "keep4"
    );
    let p = prepare("acne", &fixtures().join("01-acne_DSCF0030.jpg"));
    for texture in [0.0, 30.0, 55.0, 80.0, 100.0] {
        for detail in [0.0, 28.0, 60.0, 100.0] {
            let mut beauty = tier_skin("advanced");
            beauty.skin_smooth = 70.0;
            beauty.texture = texture;
            beauty.detail = detail;
            let out = render(&p.image, &p.mask, &p.geometry, &beauty);
            let (delta, keep1, keep4) = skin_metrics(&p.image, &out, &p.mask);
            println!(
                "{:>9.0} {:>9.0} {:>8.4} {:>9.3} {:>9.3}",
                texture, detail, delta, keep1, keep4
            );
        }
    }
}

/// 100% 局部裁剪：左右脸颊/额头/鼻翼/眼周/唇周。
#[test]
fn audit_visual_crops() {
    let dir = out_dir();
    std::fs::create_dir_all(&dir).expect("create assets dir");
    const CROP: i32 = 200;
    let regions: [(&str, f32, f32); 6] = [
        ("cheek_l", -0.62, 0.34),
        ("cheek_r", 0.62, 0.34),
        ("forehead", 0.0, -0.52),
        ("nose", 0.0, 0.10),
        ("eye", -0.48, -0.06),
        ("mouth", 0.0, 1.02),
    ];
    for (name, file) in [
        ("acne", "01-acne_DSCF0030.jpg"),
        ("rough", "02-rough-tone_DSCF0053.jpg"),
        ("good", "03-good-skin_DSCF0055.jpg"),
    ] {
        let p = prepare(name, &fixtures().join(file));
        let mut renders: Vec<(&str, Image16)> = vec![("orig", p.image.clone())];
        for mode in ["natural", "refined", "advanced"] {
            let beauty = tier_skin(mode);
            renders.push((mode, render(&p.image, &p.mask, &p.geometry, &beauty)));
        }
        for (region, u, v) in regions {
            let (cx, cy) = p.geometry.from_local(u, v);
            let (cx, cy) = (cx.round() as i32, cy.round() as i32);
            let x0 = (cx - CROP / 2).clamp(0, p.image.width() as i32 - CROP);
            let y0 = (cy - CROP / 2).clamp(0, p.image.height() as i32 - CROP);
            if x0 < 0 || y0 < 0 {
                continue;
            }
            // 四个渲染横向拼接成一张对比条：orig | natural | refined | advanced
            let w = (CROP * renders.len() as i32) as u32;
            let mut strip: Image16 =
                image::ImageBuffer::from_pixel(w, CROP as u32, image::Rgba([0u16, 0, 0, 65535]));
            for (index, (_, img)) in renders.iter().enumerate() {
                for y in 0..CROP as u32 {
                    for x in 0..CROP as u32 {
                        let p = img.get_pixel(x0 as u32 + x, y0 as u32 + y);
                        strip.put_pixel(index as u32 * CROP as u32 + x, y, *p);
                    }
                }
            }
            let path = dir.join(format!("{name}_{region}_orig_nat_ref_adv.png"));
            image::DynamicImage::ImageRgba16(strip)
                .save(&path)
                .expect("save crop");
            println!("crop: {}", path.display());
        }
    }
}
