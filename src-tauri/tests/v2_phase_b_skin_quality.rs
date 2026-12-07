//! 阶段 B · 皮肤质量回归测试（过度平滑 / 眼周 / 嘴部 / over_smooth_risk）。
//!
//! 只用 1600px 预览素材（`tests/fixtures/v2_preview/*.jpg`），不解码 40MP 原图。
//!
//! 运行：
//! ```text
//! cargo test --test v2_phase_b_skin_quality -- --nocapture --test-threads=1
//! ```
//!
//! 覆盖：
//! 1. `t1_texture_retention_in_target_band`：仅磨皮（72/55/28）皮肤区高频保留率
//!    从阶段 0 的 0.47–0.50 提升到 0.55–0.75；
//! 2. `t2_three_tiers_are_distinct`：自然/精修/高级三档纹理保留有区分度，自然档最高；
//! 3. `t3_eye_area_has_visible_effect`：眼周黑眼圈提亮 + 细纹平滑的局部量化效果，
//!    并检查无过曝；
//! 4. `t4_mouth_weight_excluded`：嘴/唇不再按皮肤处理（嘴角权重从 0.58–0.85 → <0.05），
//!    同时不误伤下巴/人中；
//! 5. `t5_over_smooth_risk_discriminates`：结构代理指标 | 好皮肤原图=低风险、
//!    合成过度磨皮=高风险、引擎磨皮强度单调上升。

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::lip_exclusion;
use lumi_retouch_lib::ai_engine::retouch::quality;
use lumi_retouch_lib::ai_engine::retouch::texture_protect;
use lumi_retouch_lib::ai_engine::retouch::{apply_face_retouch, FaceRetouchReport};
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

fn samples() -> Vec<(&'static str, PathBuf)> {
    let root = fixtures();
    vec![
        ("acne", root.join("01-acne_DSCF0030.jpg")),
        ("rough_tone", root.join("02-rough-tone_DSCF0053.jpg")),
        ("good_skin", root.join("03-good-skin_DSCF0055.jpg")),
        ("side_face", root.join("06-side-face_DSCF0052.jpg")),
    ]
}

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

fn luma(pixel: [u16; 4]) -> f32 {
    (0.299 * pixel[0] as f32 + 0.587 * pixel[1] as f32 + 0.114 * pixel[2] as f32) / 65535.0
}

fn rgb01(pixel: [u16; 4]) -> [f32; 3] {
    [
        pixel[0] as f32 / 65535.0,
        pixel[1] as f32 / 65535.0,
        pixel[2] as f32 / 65535.0,
    ]
}

/// sRGB → Lab L*（0..100），与 `retouch::lab::srgb_to_lab` 同公式。
fn lstar(pixel: [u16; 4]) -> f32 {
    let [r, g, b] = rgb01(pixel);
    let lin = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let y = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    if y > 0.008856 {
        116.0 * y.powf(1.0 / 3.0) - 16.0
    } else {
        903.3 * y
    }
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 与 `retouch::eyes::under_eye_weight` 一致（测试取区用）。
fn under_eye_weight(u: f32, v: f32, eye: (f32, f32)) -> f32 {
    let distance = (((u - eye.0) / 0.34).powi(2) + ((v - eye.1 - 0.30) / 0.20).powi(2)).sqrt();
    let ellipse = 1.0 - smoothstep(0.65, 1.0, distance);
    let eye_guard = smoothstep(
        0.85,
        1.05,
        (((u - eye.0) / 0.32).powi(2) + ((v - eye.1) / 0.22).powi(2)).sqrt(),
    );
    let brow_guard = smoothstep(-0.10, -0.02, v - eye.1);
    ellipse * eye_guard * brow_guard
}

/// 与 `retouch::eyes::eye_ring_weight` 一致。
fn eye_ring_weight(u: f32, v: f32, eye: (f32, f32)) -> f32 {
    let distance = (((u - eye.0) / 0.34).powi(2) + ((v - eye.1) / 0.24).powi(2)).sqrt();
    let band = smoothstep(1.02, 1.22, distance) * (1.0 - smoothstep(1.55, 2.05, distance));
    let below = smoothstep(-0.05, 0.05, v - eye.1);
    band * below
}

/// 与 `retouch::eyes::cheek_reference_lstar` 一致（排除眼下）。
fn cheek_reference_lstar(image: &Image16, mask: &SkinMask, geometry: &FaceGeometry) -> f32 {
    let eye_r = geometry.to_local(geometry.eyes[0].0, geometry.eyes[0].1);
    let eye_l = geometry.to_local(geometry.eyes[1].0, geometry.eyes[1].1);
    let (mut sum, mut count) = (0f32, 0f32);
    for y in (0..mask.height).step_by(3) {
        for x in (0..mask.width).step_by(3) {
            let index = (y * mask.width + x) as usize;
            if mask.alpha[index] <= 0.6 {
                continue;
            }
            let ix = mask.x0 as u32 + x;
            let iy = mask.y0 as u32 + y;
            if ix >= image.width() || iy >= image.height() {
                continue;
            }
            let (u, v) = geometry.to_local(ix as f32, iy as f32);
            if !(u.abs() > 0.30 && u.abs() < 0.75 && v > 0.20 && v < 0.75) {
                continue;
            }
            if under_eye_weight(u, v, eye_r).max(under_eye_weight(u, v, eye_l)) > 0.10 {
                continue;
            }
            sum += lstar(image.get_pixel(ix, iy).0);
            count += 1.0;
        }
    }
    if count > 0.0 {
        sum / count
    } else {
        65.0
    }
}

/// 阶段 0 口径的外部指标：mask.at>=0.5 的平均 |ΔRGB| 与 4 邻域拉普拉斯高频能量比。
fn skin_metrics(before: &Image16, after: &Image16, mask: &SkinMask) -> (f32, f32) {
    let (mut delta_sum, mut delta_n) = (0f64, 0f64);
    let (mut e_before, mut e_after) = (0f64, 0f64);
    let x_lo = mask.x0.max(1) as u32;
    let y_lo = mask.y0.max(1) as u32;
    let x_hi = (mask.x0 as u32 + mask.width).min(before.width() - 1);
    let y_hi = (mask.y0 as u32 + mask.height).min(before.height() - 1);
    for y in y_lo..y_hi {
        for x in x_lo..x_hi {
            if mask.at(x, y) < 0.5 {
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
            delta_n += 1.0;
            let lap = |img: &Image16| {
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
            e_before += lap(before);
            e_after += lap(after);
        }
    }
    let delta = if delta_n > 0.0 {
        (delta_sum / delta_n) as f32
    } else {
        0.0
    };
    let keep = if e_before > 1e-9 {
        (e_after / e_before) as f32
    } else {
        1.0
    };
    (delta, keep)
}

/// 复刻 slim.ts / v2_phase0_baseline.rs 的三档参数。
fn tier_beauty(mode: &str, suggested: &[f32; 12], blemish_density: f32) -> BeautyParams {
    let factor = match mode {
        "natural" => 0.45,
        "refined" => 0.70,
        _ => 1.0,
    };
    let peaks: [(&str, f32, f32); 12] = [
        ("skin_smooth", 70.0, 55.0),
        ("texture", 55.0, 70.0),
        ("detail", 28.0, 25.0),
        ("blemish", 90.0, 55.0),
        ("spots", 60.0, 35.0),
        ("blackheads", 35.0, 25.0),
        ("whitening", 50.0, 30.0),
        ("tone_even", 65.0, 45.0),
        ("dullness", 45.0, 40.0),
        ("redness", 40.0, 40.0),
        ("dark_circles", 90.0, 45.0),
        ("eye_lines", 70.0, 25.0),
    ];
    let severity = |s: f32, cap: f32| (0.85 + 0.3 * (s / cap)).clamp(0.85, 1.15);
    let mut p = BeautyParams::default();
    for (index, (name, peak, cap)) in peaks.iter().enumerate() {
        let value = suggested[index].max(0.0);
        let gain = if *name == "texture" || *name == "detail" {
            1.0
        } else {
            factor
        };
        let v = peak * gain * severity(value, *cap);
        match *name {
            "skin_smooth" => p.skin_smooth = v,
            "texture" => p.texture = v,
            "detail" => p.detail = v,
            "blemish" => p.blemish = if blemish_density >= 0.003 { v } else { 0.0 },
            "spots" => p.spots = if blemish_density >= 0.003 { v } else { 0.0 },
            "blackheads" => p.blackheads = if blemish_density >= 0.003 { v } else { 0.0 },
            "whitening" => p.whitening = v,
            "tone_even" => p.tone_even = v,
            "dullness" => p.dullness = v,
            "redness" => p.redness = v,
            "dark_circles" => p.dark_circles = v,
            "eye_lines" => p.eye_lines = v,
            _ => {}
        }
    }
    p
}

fn render(
    image: &Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    beauty: &BeautyParams,
) -> (Image16, FaceRetouchReport) {
    let mut copy = image.clone();
    let report = apply_face_retouch(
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
    (copy, report)
}

fn roi_planes(image: &Image16, mask: &SkinMask) -> Vec<f32> {
    lumi_retouch_lib::ai_engine::retouch::fusion::extract_roi(
        image,
        (mask.x0, mask.y0),
        mask.width,
        mask.height,
    )
}

fn box_blur_planes(src: &[f32], w: u32, h: u32, radius: u32) -> Vec<f32> {
    if radius == 0 {
        return src.to_vec();
    }
    let (w, h, r) = (w as usize, h as usize, radius as usize);
    let n = (2 * r + 1) as f32;
    let mut tmp = vec![0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 3];
            for k in 0..=2 * r {
                let xx = (x as isize + k as isize - r as isize).clamp(0, w as isize - 1) as usize;
                for c in 0..3 {
                    acc[c] += src[(y * w + xx) * 3 + c];
                }
            }
            for c in 0..3 {
                tmp[(y * w + x) * 3 + c] = acc[c] / n;
            }
        }
    }
    let mut out = vec![0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 3];
            for k in 0..=2 * r {
                let yy = (y as isize + k as isize - r as isize).clamp(0, h as isize - 1) as usize;
                for c in 0..3 {
                    acc[c] += tmp[(yy * w + x) * 3 + c];
                }
            }
            for c in 0..3 {
                out[(y * w + x) * 3 + c] = acc[c] / n;
            }
        }
    }
    out
}

fn quality_of(before: &Image16, after: &Image16, mask: &SkinMask) -> quality::QualityReport {
    let b = roi_planes(before, mask);
    let a = roi_planes(after, mask);
    let protect = vec![1f32; mask.alpha.len()];
    quality::evaluate(&b, &a, &mask.alpha, &protect, mask.width, mask.height)
}

// ---------------------------------------------------------------- t1

#[test]
fn t1_texture_retention_in_target_band() {
    println!("SKIN_QC|t1 仅磨皮 72/55/28：外部高频保留率目标区间 0.55–0.75（阶段 0 为 0.47–0.50）");
    let mut keeps = Vec::new();
    for (name, path) in samples() {
        let p = prepare(name, &path);
        let beauty = BeautyParams {
            skin_smooth: 72.0,
            texture: 55.0,
            detail: 28.0,
            ..Default::default()
        };
        let (after, report) = render(&p.image, &p.mask, &p.geometry, &beauty);
        let (delta, keep) = skin_metrics(&p.image, &after, &p.mask);
        println!(
            "SKIN_QC|t1 {:<11} keep={keep:.4} delta={delta:.5} 内部keep={:.4} 内部Δ={:.5} risk={:.3}",
            p.name, report.skin_keep_ratio, report.skin_mean_delta, report.over_smooth_risk
        );
        assert!(
            (0.55..=0.75).contains(&keep),
            "{} 纹理保留率 {keep:.4} 不在目标区间 0.55–0.75",
            p.name
        );
        assert!(
            delta > 0.010,
            "{} 磨皮皮肤区平均 |ΔRGB| 仅 {delta:.5}，说明没有真实处理",
            p.name
        );
        keeps.push(keep);
    }
    let mean = keeps.iter().sum::<f32>() / keeps.len() as f32;
    println!("SKIN_QC|t1 平均保留率={mean:.4}");
}

// ---------------------------------------------------------------- t2

#[test]
fn t2_three_tiers_are_distinct() {
    println!("SKIN_QC|t2 三档（自然/精修/高级）纹理保留区分度：自然档必须保留最多纹理");
    let suggested = [
        80.0, 62.0, 30.0, 70.0, 40.0, 25.0, 55.0, 60.0, 45.0, 50.0, 60.0, 40.0,
    ];
    for (name, path) in samples() {
        let p = prepare(name, &path);
        let mut row = Vec::new();
        for mode in ["natural", "refined", "advanced"] {
            let beauty = tier_beauty(mode, &suggested, 0.0);
            let (after, report) = render(&p.image, &p.mask, &p.geometry, &beauty);
            let (delta, keep) = skin_metrics(&p.image, &after, &p.mask);
            println!(
                "SKIN_QC|t2 {:<11} {:<9} smooth={:>5.1} keep={keep:.4} delta={delta:.5} risk={:.3}",
                p.name, mode, beauty.skin_smooth, report.over_smooth_risk
            );
            row.push((mode, keep, report.over_smooth_risk));
        }
        let (natural, refined, advanced) = (row[0].1, row[1].1, row[2].1);
        assert!(
            natural > refined + 0.010,
            "{} 自然档 keep={natural:.4} 未明显高于精修档 {refined:.4}",
            p.name
        );
        assert!(
            refined > advanced + 0.005,
            "{} 精修档 keep={refined:.4} 未高于高级档 {advanced:.4}",
            p.name
        );
        assert!(
            natural - advanced >= 0.030,
            "{} 自然档与高级档纹理保留差仅 {:.4}，区分度不足",
            p.name,
            natural - advanced
        );
        assert!(
            (0.60..=0.75).contains(&natural),
            "{} 自然档 keep={natural:.4} 不在 0.60–0.75",
            p.name
        );
        assert!(
            (0.52..=0.68).contains(&advanced),
            "{} 高级档 keep={advanced:.4} 不在 0.52–0.68",
            p.name
        );
        // 风险随强度档上升，且自然档属于低风险。
        assert!(
            row[0].2 + 0.08 < row[2].2,
            "{} over_smooth_risk 未随档位上升：自然 {:.3} 高级 {:.3}",
            p.name,
            row[0].2,
            row[2].2
        );
    }
}

// ---------------------------------------------------------------- t3

#[test]
fn t3_eye_area_has_visible_effect() {
    println!("SKIN_QC|t3 眼周（黑眼圈 90 + 细纹 70）：眼下局部 |ΔRGB|、亮度、黑眼圈间隙、细纹平滑");
    let mut sample_names = Vec::new();
    for (name, path) in samples() {
        let p = prepare(name, &path);
        let eye_r = p
            .geometry
            .to_local(p.geometry.eyes[0].0, p.geometry.eyes[0].1);
        let eye_l = p
            .geometry
            .to_local(p.geometry.eyes[1].0, p.geometry.eyes[1].1);
        let cheek = cheek_reference_lstar(&p.image, &p.mask, &p.geometry);

        let beauty = BeautyParams {
            dark_circles: 90.0,
            eye_lines: 70.0,
            ..Default::default()
        };
        let (after, _report) = render(&p.image, &p.mask, &p.geometry, &beauty);
        // 阶段 0 口径的全皮肤平均 |ΔRGB|（会被大量未处理的皮肤稀释，仅作对照）。
        let (skin_delta_external, _) = skin_metrics(&p.image, &after, &p.mask);
        let (mut n, mut delta_sum) = (0f64, 0f64);
        let (mut luma_b, mut luma_a) = (0f64, 0f64);
        let (mut gap_b, mut gap_a) = (0f64, 0f64);
        let mut peak_after = 0f32;
        for y in 1..p.image.height() - 1 {
            for x in 1..p.image.width() - 1 {
                let (u, v) = p.geometry.to_local(x as f32, y as f32);
                let weight = under_eye_weight(u, v, eye_r).max(under_eye_weight(u, v, eye_l));
                if weight <= 0.15 {
                    continue;
                }
                let pb = p.image.get_pixel(x, y).0;
                let pa = after.get_pixel(x, y).0;
                delta_sum += (0..3)
                    .map(|c| (pb[c] as f32 - pa[c] as f32).abs())
                    .sum::<f32>() as f64
                    / 3.0
                    / 65535.0;
                luma_b += luma(pb) as f64;
                luma_a += luma(pa) as f64;
                gap_b += (cheek - lstar(pb)).max(0.0) as f64;
                gap_a += (cheek - lstar(pa)).max(0.0) as f64;
                peak_after = peak_after.max(luma(pa));
                n += 1.0;
            }
        }
        assert!(n > 100.0, "{} 眼下有效像素太少({n})，无法评估", p.name);
        let mean_delta = (delta_sum / n) as f32;
        let luma_gain = ((luma_a - luma_b) / n) as f32;
        let gap_reduction = ((gap_b - gap_a) / n) as f32;
        println!(
            "SKIN_QC|t3 {:<11} 眼下px={n:.0} ΔRGB={mean_delta:.4} luma_gain={luma_gain:+.4} 黑眼圈间隙-{gap_reduction:.2}L* peak_luma={peak_after:.3} 全皮肤Δ={skin_delta_external:.5}",
            p.name
        );
        assert!(
            mean_delta >= 0.025,
            "{} 眼下平均 |ΔRGB| 仅 {mean_delta:.4}，眼周仍近乎无效",
            p.name
        );
        assert!(
            luma_gain >= 0.020,
            "{} 眼下亮度提升仅 {luma_gain:+.4}",
            p.name
        );
        assert!(
            gap_reduction >= 1.5,
            "{} 黑眼圈与脸颊的 L* 间隙只缩小 {gap_reduction:.2}",
            p.name
        );
        assert!(
            peak_after <= 0.99,
            "{} 眼下出现过曝 peak_luma={peak_after:.3}",
            p.name
        );

        // 细纹：单独开启 eye_lines 时眼环区域高频应被平滑。
        let lines_only = BeautyParams {
            eye_lines: 70.0,
            ..Default::default()
        };
        let (after_lines, _) = render(&p.image, &p.mask, &p.geometry, &lines_only);
        let (mut lap_b, mut lap_a) = (0f64, 0f64);
        for y in 1..p.image.height() - 1 {
            for x in 1..p.image.width() - 1 {
                let (u, v) = p.geometry.to_local(x as f32, y as f32);
                if eye_ring_weight(u, v, eye_r).max(eye_ring_weight(u, v, eye_l)) <= 0.15 {
                    continue;
                }
                let lap = |img: &Image16| {
                    let c = img.get_pixel(x, y).0;
                    let up = img.get_pixel(x, y - 1).0;
                    let down = img.get_pixel(x, y + 1).0;
                    let left = img.get_pixel(x - 1, y).0;
                    let right = img.get_pixel(x + 1, y).0;
                    (0..3)
                        .map(|ch| {
                            (4.0 * c[ch] as f64
                                - up[ch] as f64
                                - down[ch] as f64
                                - left[ch] as f64
                                - right[ch] as f64)
                                .abs()
                                / 3.0
                        })
                        .sum::<f64>()
                        / 65535.0
                };
                lap_b += lap(&p.image);
                lap_a += lap(&after_lines);
            }
        }
        let lines_keep = if lap_b > 1e-9 { lap_a / lap_b } else { 1.0 };

        // 局部对比度：眼下区域 3×3 亮度标准差的均值（提亮后应下降、但不得被压成塑料）。
        let local_contrast = |img: &Image16| -> f64 {
            let mut sum = 0f64;
            let mut cnt = 0f64;
            for y in 1..img.height() - 1 {
                for x in 1..img.width() - 1 {
                    let (u, v) = p.geometry.to_local(x as f32, y as f32);
                    if under_eye_weight(u, v, eye_r).max(under_eye_weight(u, v, eye_l)) <= 0.15 {
                        continue;
                    }
                    let mut mean = 0f64;
                    let mut vals = [0f64; 9];
                    let mut k = 0;
                    for dy in 0..3i32 {
                        for dx in 0..3i32 {
                            let px = img
                                .get_pixel((x as i32 + dx - 1) as u32, (y as i32 + dy - 1) as u32)
                                .0;
                            let l = luma(px) as f64;
                            mean += l;
                            vals[k] = l;
                            k += 1;
                        }
                    }
                    mean /= 9.0;
                    let var = vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / 9.0;
                    sum += var.sqrt();
                    cnt += 1.0;
                }
            }
            if cnt > 0.0 {
                sum / cnt
            } else {
                0.0
            }
        };
        let contrast_before = local_contrast(&p.image);
        let contrast_after = local_contrast(&after);
        let contrast_ratio = if contrast_before > 1e-9 {
            contrast_after / contrast_before
        } else {
            1.0
        };
        println!(
            "SKIN_QC|t3 {:<11} 眼环细纹平滑 keep={lines_keep:.4} 眼下局部对比度 3×3std {contrast_before:.5}→{contrast_after:.5} ratio={contrast_ratio:.4}",
            p.name
        );
        assert!(
            contrast_ratio <= 1.01,
            "{} 眼下局部对比度未下降（{contrast_ratio:.4}），提亮未作用于黑眼圈结构",
            p.name
        );
        assert!(
            lines_keep < 0.995,
            "{} 眼环细纹几乎没有被平滑 keep={lines_keep:.4}",
            p.name
        );
        sample_names.push(p.name);
    }
    println!("SKIN_QC|t3 样本={:?}", sample_names);
}

// ---------------------------------------------------------------- t4

#[test]
fn t4_mouth_weight_excluded() {
    println!("SKIN_QC|t4 嘴部误纳入修复：嘴角 mask/process 权重应 <0.05，下巴/人中不受影响");
    for (name, path) in samples() {
        let p = prepare(name, &path);
        let m0 = p.geometry.mouth[0];
        let m1 = p.geometry.mouth[1];
        let corners = [
            (m0.0.round() as u32, m0.1.round() as u32),
            (m1.0.round() as u32, m1.1.round() as u32),
        ];
        let before_mask =
            (p.mask.at(corners[0].0, corners[0].1) + p.mask.at(corners[1].0, corners[1].1)) / 2.0;
        let protect = texture_protect::build_texture_protection(
            &p.image,
            &p.mask,
            &p.geometry,
            &CancelToken::default(),
        )
        .expect("protect");
        let process_at = |mask: &SkinMask, x: u32, y: u32| -> f32 {
            let lx = x as i32 - mask.x0;
            let ly = y as i32 - mask.y0;
            if lx < 0 || ly < 0 || lx >= mask.width as i32 || ly >= mask.height as i32 {
                return 0.0;
            }
            let idx = (ly as usize) * (mask.width as usize) + lx as usize;
            let alpha = mask.alpha[idx];
            let pr = protect.get(idx).copied().unwrap_or(0.0);
            alpha * pr
        };
        let before_process = (process_at(&p.mask, corners[0].0, corners[0].1)
            + process_at(&p.mask, corners[1].0, corners[1].1))
            / 2.0;

        let filtered = lip_exclusion::exclude_lips_from_mask(&p.mask, &p.geometry)
            .expect("正脸/侧脸嘴角关键点应可构造唇带");
        let after_mask = (filtered.at(corners[0].0, corners[0].1)
            + filtered.at(corners[1].0, corners[1].1))
            / 2.0;
        let after_process = (process_at(&filtered, corners[0].0, corners[0].1)
            + process_at(&filtered, corners[1].0, corners[1].1))
            / 2.0;

        // 下巴/人中：不应被唇带误伤（保留原权重的 80% 以上）。
        let vm = (p.geometry.to_local(m0.0, m0.1).1 + p.geometry.to_local(m1.0, m1.1).1) / 2.0;
        let keep_ratio_at = |u: f32, v: f32| -> f32 {
            let (x, y) = p.geometry.from_local(u, v);
            let (ix, iy) = (
                (x.round() as i32).clamp(0, p.image.width() as i32 - 1) as u32,
                (y.round() as i32).clamp(0, p.image.height() as i32 - 1) as u32,
            );
            let raw = p.mask.at(ix, iy);
            if raw <= 1e-4 {
                return 1.0;
            }
            filtered.at(ix, iy) / raw
        };
        let chin_keep = keep_ratio_at(0.0, vm + 0.38);
        let philtrum_keep = keep_ratio_at(0.0, vm - 0.22);

        println!(
            "SKIN_QC|t4 {:<11} 嘴角 mask {before_mask:.3}->{after_mask:.3} process {before_process:.3}->{after_process:.3} 下巴保留={chin_keep:.3} 人中保留={philtrum_keep:.3}",
            p.name
        );
        // 阶段 0 的缺陷证据：修复前嘴角确实被当皮肤处理。
        assert!(
            before_mask >= 0.50 && before_process >= 0.40,
            "{} 修复前嘴角权重异常（mask={before_mask:.3} process={before_process:.3}），无复现阶段 0 缺陷",
            p.name
        );
        assert!(
            after_mask < 0.05,
            "{} 修复后嘴角 mask 仍为 {after_mask:.3}",
            p.name
        );
        assert!(
            after_process < 0.05,
            "{} 修复后嘴角 process 仍为 {after_process:.3}",
            p.name
        );
        assert!(
            chin_keep > 0.80,
            "{} 唇带误伤下巴，保留下巴权重 {chin_keep:.3}",
            p.name
        );
        assert!(
            philtrum_keep > 0.80,
            "{} 唇带误伤人中，保留人中权重 {philtrum_keep:.3}",
            p.name
        );
    }
}

// ---------------------------------------------------------------- t5

#[test]
fn t5_over_smooth_risk_discriminates() {
    println!("SKIN_QC|t5 over_smooth_risk（结构代理指标，非视觉质量）：好皮肤低风险 / 合成过度磨皮高风险 / 随强度单调");
    let root = fixtures();
    for (name, file) in [
        ("acne", "01-acne_DSCF0030.jpg"),
        ("good_skin", "03-good-skin_DSCF0055.jpg"),
    ] {
        let p = prepare(name, &root.join(file));

        // 好皮肤原图（未处理）→ 结构上纹理完整，风险应为 0。
        let q = quality_of(&p.image, &p.image, &p.mask);
        println!(
            "SKIN_QC|t5 {:<9} 原图(未处理) keep1={:.4} keep2={:.4} risk={:.3}",
            p.name, q.skin.texture_keep_ratio, q.skin.texture_keep_ratio2, q.over_smooth_risk
        );
        assert!(
            q.over_smooth_risk < 0.05,
            "{} 原图不应有过度磨皮风险，实测 {:.3}",
            p.name,
            q.over_smooth_risk
        );

        // 引擎磨皮强度扫描：risk 必须单调不降，且最高强度显著高于最低强度。
        let mut risks = Vec::new();
        for smooth in [20.0f32, 40.0, 60.0, 72.0, 90.0, 100.0] {
            let beauty = BeautyParams {
                skin_smooth: smooth,
                texture: 55.0,
                detail: 28.0,
                ..Default::default()
            };
            let (after, report) = render(&p.image, &p.mask, &p.geometry, &beauty);
            let (delta, keep) = skin_metrics(&p.image, &after, &p.mask);
            println!(
                "SKIN_QC|t5 {:<9} smooth={smooth:>5.1} risk={:.3} 外部keep={keep:.4} Δ={delta:.5} 内部keep={:.4}",
                p.name, report.over_smooth_risk, report.skin_keep_ratio
            );
            risks.push((smooth, report.over_smooth_risk));
        }
        for pair in risks.windows(2) {
            assert!(
                pair[1].1 >= pair[0].1 - 1e-6,
                "{} risk 未随磨皮强度单调：smooth={} {:.3} → smooth={} {:.3}",
                p.name,
                pair[0].0,
                pair[0].1,
                pair[1].0,
                pair[1].1
            );
        }
        let (smin, rmin) = risks.first().copied().unwrap();
        let (smax, rmax) = risks.last().copied().unwrap();
        assert!(
            rmax - rmin >= 0.20,
            "{} over_smooth_risk 区分度不足：smooth={smin} {rmin:.3} → smooth={smax} {rmax:.3}",
            p.name
        );

        // 合成过度磨皮（8px 盒式模糊，纹理被结构性抹平）→ 高风险。
        let before = roi_planes(&p.image, &p.mask);
        let blurred = box_blur_planes(&before, p.mask.width, p.mask.height, 8);
        let protect = vec![1f32; p.mask.alpha.len()];
        let q_blur = quality::evaluate(
            &before,
            &blurred,
            &p.mask.alpha,
            &protect,
            p.mask.width,
            p.mask.height,
        );
        println!(
            "SKIN_QC|t5 {:<9} 合成过度磨皮(8px) keep1={:.4} keep2={:.4} blended≈{:.4} risk={:.3} notes={:?}",
            p.name,
            q_blur.skin.texture_keep_ratio,
            q_blur.skin.texture_keep_ratio2,
            0.75 * q_blur.skin.texture_keep_ratio + 0.25 * q_blur.skin.texture_keep_ratio2,
            q_blur.over_smooth_risk,
            q_blur.notes
        );
        assert!(
            q_blur.over_smooth_risk >= 0.85,
            "{} 合成过度磨皮应判定高风险，实测 {:.3}",
            p.name,
            q_blur.over_smooth_risk
        );
        // 合成磨皮风险应高于引擎在 UI 最大强度下的风险（引擎仍保留保护，风险中等）。
        assert!(
            q_blur.over_smooth_risk > rmax,
            "{} 合成过度磨皮 risk {:.3} 未高于引擎 max risk {:.3}",
            p.name,
            q_blur.over_smooth_risk,
            rmax
        );
        // 结果必须带「结构代理」note，不得冒充视觉质量结论。
        assert!(
            q_blur.notes.iter().any(|n| n.contains("结构代理")),
            "{} 风险 note 未声明结构代理：{:?}",
            p.name,
            q_blur.notes
        );
    }
}

// ---------------------------------------------------------------- t6

/// 复刻 `tests/v2_phase0_baseline.rs::tier_beauty`（用真实 AI skin_smooth 建议值近似
/// 所有字段的问题严重度），用于与阶段 0 `docs/assets/v2_audit/beauty_baseline.json`
/// 做同输入、同素材的改前/改后对照。
fn tier_beauty_phase0(
    mode: &str,
    skin_smooth_suggested: f32,
    blemish_density: f32,
) -> BeautyParams {
    let factor = match mode {
        "natural" => 0.45,
        "refined" => 0.70,
        _ => 1.0,
    };
    let severity = |suggested: f32, cap: f32| -> f32 {
        (0.85 + 0.3 * (suggested / cap).clamp(0.0, 1.0)).clamp(0.85, 1.15)
    };
    let peaks: [(&str, f32, f32); 12] = [
        ("skin_smooth", 70.0, 55.0),
        ("texture", 55.0, 70.0),
        ("detail", 28.0, 25.0),
        ("blemish", 90.0, 55.0),
        ("spots", 60.0, 35.0),
        ("blackheads", 35.0, 25.0),
        ("whitening", 50.0, 30.0),
        ("tone_even", 65.0, 45.0),
        ("dullness", 45.0, 40.0),
        ("redness", 40.0, 40.0),
        ("dark_circles", 90.0, 45.0),
        ("eye_lines", 70.0, 25.0),
    ];
    let mut p = BeautyParams::default();
    let has_blemish = blemish_density >= 0.003;
    for (key, peak, cap) in peaks {
        if (key.starts_with("blemish") || key == "spots" || key == "blackheads") && !has_blemish {
            continue;
        }
        let sev = severity(skin_smooth_suggested, cap);
        let gain = if key == "texture" || key == "detail" {
            1.0
        } else {
            factor
        };
        let value = peak * gain * sev;
        match key {
            "skin_smooth" => p.skin_smooth = value,
            "texture" => p.texture = value,
            "detail" => p.detail = value,
            "blemish" => p.blemish = value,
            "spots" => p.spots = value.min(p.blemish),
            "blackheads" => p.blackheads = value.min(p.spots),
            "whitening" => p.whitening = value,
            "tone_even" => p.tone_even = value,
            "dullness" => p.dullness = value,
            "redness" => p.redness = value,
            "dark_circles" => p.dark_circles = value,
            "eye_lines" => p.eye_lines = value,
            _ => {}
        }
    }
    p
}

/// 与阶段 0 基线 JSON 完全同输入的三档对照（改前数值见
/// `docs/assets/v2_audit/beauty_baseline.json`）。
#[test]
fn t6_phase0_baseline_inputs_comparison() {
    println!(
        "SKIN_QC|t6 与阶段 0 同输入三档对照（阶段 0 见 docs/assets/v2_audit/beauty_baseline.json）"
    );
    println!("SKIN_QC|t6 阶段 0 基线: acne nat/ref/adv keep=0.4744/0.4391/0.4145；rough 0.4743/0.4467/0.4323；good 0.4949/0.4639/0.4412；side 0.4828/0.4550/0.4392");
    // (name, file, AI 建议 skin_smooth, blemishDensity) —— 取自 beauty_baseline.json。
    let recorded = [
        ("acne", "01-acne_DSCF0030.jpg", 30.37f32, 0.0388f32),
        ("rough_tone", "02-rough-tone_DSCF0053.jpg", 37.62, 0.0529),
        ("good_skin", "03-good-skin_DSCF0055.jpg", 34.16, 0.0554),
        ("side_face", "06-side-face_DSCF0052.jpg", 38.36, 0.0641),
    ];
    let root = fixtures();
    for (name, file, suggested_smooth, density) in recorded {
        let p = prepare(name, &root.join(file));
        for mode in ["natural", "refined", "advanced"] {
            let beauty = tier_beauty_phase0(mode, suggested_smooth, density);
            let (after, report) = render(&p.image, &p.mask, &p.geometry, &beauty);
            let (delta, keep) = skin_metrics(&p.image, &after, &p.mask);
            println!(
                "SKIN_QC|t6 {:<11} {:<9} smooth={:>5.2} keep={keep:.4} delta={delta:.5} 内部keep={:.4} risk={:.3}",
                p.name, mode, beauty.skin_smooth, report.skin_keep_ratio, report.over_smooth_risk
            );
            assert!(
                (0.55..=0.75).contains(&keep),
                "{} {} keep={keep:.4} 不在 0.55–0.75",
                p.name,
                mode
            );
        }
    }
}
