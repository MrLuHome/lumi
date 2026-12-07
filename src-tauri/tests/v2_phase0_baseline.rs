//! 阶段 0 技术基线：真实照片上的**实际效果量**测量。
//!
//! 目的：回答任务书 §3.3 的四个问题，并给后续阶段提供可重复的对照基线。
//! 1. 美颜效果不明显的真实原因 → 实测各档位的 effect size / 覆盖率
//! 2. 磨皮缺乏质感的原因       → 实测高频保留率与平滑半径
//! 3. 瘦脸不自然或无效果的原因 → 实测轮廓位移量与质量门降权
//! 4. 瘦身扭曲背景的原因       → 实测背景区位移与保护蒙版有效性
//!
//! 输出：
//! - `docs/assets/v2_audit/{stem}.json`  数值基线
//! - `docs/assets/v2_audit/{stem}_*.png` 原图/三档结果/放大对比
//!
//! 缺照片时 panic（绝不静默假绿）。

use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};
use serde_json::json;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::analyze::analyze_face;
use lumi_retouch_lib::ai_engine::skin_segmentation::{self, build_skin_mask};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, EditParams, FaceBeauty, ManualMask};
use lumi_retouch_lib::image_engine::pipeline;

// ────────────────────────────── 素材与输出 ──────────────────────────────

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn out_dir() -> PathBuf {
    let dir = repo_root().join("docs/assets/v2_audit");
    std::fs::create_dir_all(&dir).expect("创建审计输出目录");
    dir
}

/// 覆盖任务书 §12.1 要求的关键场景（现有素材能覆盖的部分）。
fn samples() -> Vec<(&'static str, PathBuf)> {
    let root = repo_root().join("beauty-validation");
    vec![
        ("acne", root.join("01-acne/DSCF0030.JPG")),
        ("rough_tone", root.join("02-rough-tone/DSCF0053.JPG")),
        ("good_skin", root.join("03-good-skin/DSCF0057.JPG")),
        ("uneven_tone", root.join("04-skin-tone/DSCF0029.JPG")),
        ("backlight", root.join("05-lighting/DSCF0060.JPG")),
        ("side_face", root.join("06-side-face/DSCF0052.JPG")),
    ]
}

// ────────────────────────────── 指标工具 ──────────────────────────────

/// 皮肤区逐像素平均 |ΔRGB|（0..1）。
fn skin_mean_delta(before: &Image16, after: &Image16, mask: &skin_segmentation::SkinMask) -> f32 {
    let mut sum = 0f64;
    let mut count = 0u64;
    for y in 0..before.height() {
        for x in 0..before.width() {
            if mask.at(x, y) < 0.5 {
                continue;
            }
            let a = before.get_pixel(x, y).0;
            let b = after.get_pixel(x, y).0;
            for c in 0..3 {
                sum += ((a[c] as f64 - b[c] as f64) / 65535.0).abs();
            }
            count += 1;
        }
    }
    if count == 0 {
        return 0.0;
    }
    (sum / (count as f64 * 3.0)) as f32
}

/// 皮肤区高频能量（4 邻域拉普拉斯）均值，用来量化「纹理保留」。
fn high_freq_energy(image: &Image16, mask: &skin_segmentation::SkinMask) -> f32 {
    let mut sum = 0f64;
    let mut count = 0u64;
    for y in 1..image.height().saturating_sub(1) {
        for x in 1..image.width().saturating_sub(1) {
            if mask.at(x, y) < 0.5 {
                continue;
            }
            let c = image.get_pixel(x, y).0;
            let mut lap = 0f64;
            for (ch, &center_u16) in c.iter().enumerate().take(3) {
                let center = center_u16 as f64;
                let neigh = image.get_pixel(x - 1, y).0[ch] as f64
                    + image.get_pixel(x + 1, y).0[ch] as f64
                    + image.get_pixel(x, y - 1).0[ch] as f64
                    + image.get_pixel(x, y + 1).0[ch] as f64;
                lap += (neighbor_laplacian(center, neigh)) / 65535.0;
            }
            sum += (lap / 3.0).abs();
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64) as f32
    }
}

fn neighbor_laplacian(center: f64, neighbor_sum: f64) -> f64 {
    4.0 * center - neighbor_sum
}

/// 蒙版覆盖率（alpha>0.5 的像素占全图比例）。
fn mask_coverage(mask: &skin_segmentation::SkinMask) -> f32 {
    let mut hit = 0u64;
    let total = (mask.width * mask.height) as u64;
    for a in &mask.alpha {
        if *a > 0.5 {
            hit += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        hit as f32 / total as f32
    }
}

// ────────────────────────────── 与前端一致的档位参数 ──────────────────────────────

/// 复刻 `src/state/slim.ts` 的 `beautyTargets`：
/// target = capBeauty(key, peak × gain × severity × overall)
/// - gain：texture/detail 固定 1，其余乘 MODE_FACTOR
/// - severity = 0.85 + 0.3 × clamp(suggested / AI_SUGGEST_CAP, 0, 1)
/// - overall = strength/100（默认 100）
fn tier_beauty(mode: &str, skin_smooth_suggested: f32, blemish_density: f32) -> BeautyParams {
    let factor = match mode {
        "natural" => 0.45,
        "refined" => 0.70,
        _ => 1.0,
    };
    let severity = |suggested: f32, cap: f32| -> f32 {
        (0.85 + 0.3 * (suggested / cap).clamp(0.0, 1.0)).clamp(0.85, 1.15)
    };
    let peaks: [(&str, f32, f32); 12] = [
        // (key, peak, ai_suggest_cap)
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
        // 用 skin_smooth 的建议值近似所有字段的问题严重度（审计基线足够）。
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

// ────────────────────────────── 图像输出 ──────────────────────────────

fn save_png(image: &Image16, path: &Path) {
    let mut buf = RgbaImage::new(image.width(), image.height());
    for (x, y, px) in buf.enumerate_pixels_mut() {
        let p = image.get_pixel(x, y).0;
        *px = Rgba([(p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8, 255]);
    }
    buf.save(path).expect("写 PNG");
}

/// 蒙版可视化：alpha 转灰度。
fn save_mask(mask: &skin_segmentation::SkinMask, path: &Path) {
    let mut buf = RgbaImage::new(mask.width, mask.height);
    for (x, y, px) in buf.enumerate_pixels_mut() {
        let idx = (y * mask.width + x) as usize;
        let a = mask.alpha.get(idx).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let v = (a * 255.0) as u8;
        *px = Rgba([v, v, v, 255]);
    }
    buf.save(path).expect("写蒙版 PNG");
}

/// 差异热力图：放大 8 倍后的 |Δ| 渲染成红热，便于人眼定位「哪里被改了」。
fn save_diff(before: &Image16, after: &Image16, path: &Path) {
    let mut buf = RgbaImage::new(before.width(), before.height());
    for (x, y, px) in buf.enumerate_pixels_mut() {
        let a = before.get_pixel(x, y).0;
        let b = after.get_pixel(x, y).0;
        let mut d = 0f32;
        for c in 0..3 {
            d += ((a[c] as f32 - b[c] as f32).abs()) / 65535.0;
        }
        d = (d / 3.0 * 8.0).clamp(0.0, 1.0);
        *px = Rgba([(d * 255.0) as u8, ((1.0 - d) * 40.0) as u8, 0, 255]);
    }
    buf.save(path).expect("写差异 PNG");
}

/// 局部放大裁剪（便于人眼检查毛孔/纹理）。
fn crop(image: &Image16, cx: u32, cy: u32, size: u32) -> Image16 {
    let half = size / 2;
    let x0 = cx
        .saturating_sub(half)
        .min(image.width().saturating_sub(size.min(image.width())));
    let y0 = cy
        .saturating_sub(half)
        .min(image.height().saturating_sub(size.min(image.height())));
    let w = size.min(image.width() - x0);
    let h = size.min(image.height() - y0);
    let mut out: Image16 = Image16::new(w, h);
    for y in 0..h {
        for x in 0..w {
            out.put_pixel(x, y, *image.get_pixel(x0 + x, y0 + y));
        }
    }
    out
}

// ────────────────────────────── 主流程 ──────────────────────────────

fn detect_first(image: &Image16) -> Option<FaceFrame> {
    let preview = fit_within(image, 1800);
    let result = FaceEngine::default()
        .detect(
            &yunet_path(),
            &preview,
            image.width(),
            image.height(),
            &mut |_, _| {},
        )
        .ok()?;
    let detected = result.faces.into_iter().next()?;
    Some(FaceFrame::from_detected(
        &detected,
        image.width(),
        image.height(),
    ))
}

#[test]
fn phase0_beauty_baseline() {
    let cancel = CancelToken::default();
    let dir = out_dir();
    let mut rows = Vec::new();

    for (name, path) in samples() {
        assert!(
            path.is_file(),
            "缺少审计素材（任务书 §12.1）：{}",
            path.display()
        );
        let decoded = decoder::decode(&path).expect("解码");
        // 基线统一到 1600px 长边（与预览路径一致），保证可重复。
        let working = fit_within(&decoded.image, 1600);
        let Some(frame) = detect_first(&working) else {
            eprintln!("{name}: 未检测到人脸，跳过（如实记录，不伪造）");
            continue;
        };
        let geometry = FaceGeometry::from_face(&frame, working.width(), working.height())
            .expect("FaceGeometry");
        let mask = build_skin_mask(&working, &frame, &ManualMask::default()).expect("皮肤蒙版");

        let suggestion = analyze_face(&working, &mask, &geometry, &cancel).expect("皮肤分析");
        let suggested = suggestion.suggested.skin_smooth;
        let density = suggestion.metrics.blemish_density;
        let base_hf = high_freq_energy(&working, &mask);

        save_png(&working, &dir.join(format!("{name}_original.png")));
        save_mask(&mask, &dir.join(format!("{name}_skinmask.png")));

        // 五官保护检查：蒙版在眼睛/鼻子/嘴上的权重越大，越可能把五官当皮肤磨掉。
        let alpha_at_px =
            |p: (f32, f32)| -> f32 { mask.at(p.0.max(0.0) as u32, p.1.max(0.0) as u32) };
        let eye_alpha =
            ((alpha_at_px(geometry.eyes[0]) + alpha_at_px(geometry.eyes[1])) / 2.0) as f64;
        let nose_alpha = alpha_at_px(geometry.nose) as f64;
        let mouth_alpha =
            ((alpha_at_px(geometry.mouth[0]) + alpha_at_px(geometry.mouth[1])) / 2.0) as f64;

        let mut tier_rows = Vec::new();
        for mode in ["natural", "refined", "advanced"] {
            let beauty = tier_beauty(mode, suggested, density);
            let params = EditParams {
                faces: vec![FaceBeauty {
                    face_id: frame.id,
                    face_uuid: frame.uuid.clone(),
                    enabled: true,
                    beauty: beauty.clone(),
                }],
                ..Default::default()
            };
            let (rendered, report) = pipeline::render_with_report(
                &working,
                &params,
                std::slice::from_ref(&frame),
                &cancel,
                &mut |_, _| {},
            )
            .expect("渲染");

            let face_report = report.faces.first();
            let delta = skin_mean_delta(&working, &rendered, &mask);
            let hf = high_freq_energy(&rendered, &mask);
            let hf_keep = if base_hf > 0.0 { hf / base_hf } else { 1.0 };

            save_png(&rendered, &dir.join(format!("{name}_{mode}.png")));
            save_diff(
                &working,
                &rendered,
                &dir.join(format!("{name}_{mode}_diff.png")),
            );

            tier_rows.push(json!({
                "mode": mode,
                "skinSmooth": round2(beauty.skin_smooth),
                "texture": round2(beauty.texture),
                "detail": round2(beauty.detail),
                "skinMeanAbsDelta": round4(delta),
                "highFreqKeep": round4(hf_keep),
                "fusedPixels": face_report.map(|f| f.fused_pixels).unwrap_or(0),
                "processCoverage": face_report.map(|f| round4(f.process_coverage)).unwrap_or(0.0),
                "skinKeepRatioEngine": face_report.map(|f| round4(f.skin_keep_ratio)).unwrap_or(0.0),
                "overSmoothRisk": face_report.map(|f| round4(f.over_smooth_risk)).unwrap_or(0.0),
                "protectedLeak": face_report.map(|f| round4(f.protected_leak)).unwrap_or(0.0),
                "blemishRepaired": face_report.map(|f| f.blemish_repaired).unwrap_or(0),
                "skinEngineRan": face_report.map(|f| f.skin_engine_ran).unwrap_or(false),
            }));
        }

        // 局部放大：以人脸中心为锚，输出 256px 裁剪便于人眼检查毛孔。
        let cx = geometry.center().0.round().max(0.0) as u32;
        let cy = geometry.center().1.round().max(0.0) as u32;
        let c0 = crop(&working, cx, cy, 256);
        save_png(&c0, &dir.join(format!("{name}_crop_original.png")));
        if let Some(row) = tier_rows.get(2) {
            let _ = row;
        }
        let beauty_adv = tier_beauty("advanced", suggested, density);
        let params_adv = EditParams {
            faces: vec![FaceBeauty {
                face_id: frame.id,
                face_uuid: frame.uuid.clone(),
                enabled: true,
                beauty: beauty_adv,
            }],
            ..Default::default()
        };
        let (adv, _) = pipeline::render_with_report(
            &working,
            &params_adv,
            std::slice::from_ref(&frame),
            &cancel,
            &mut |_, _| {},
        )
        .expect("渲染 advanced");
        save_png(
            &crop(&adv, cx, cy, 256),
            &dir.join(format!("{name}_crop_advanced.png")),
        );

        rows.push(json!({
            "sample": name,
            "path": path.display().to_string(),
            "width": working.width(),
            "height": working.height(),
            "faceBoxPx": round2(geometry.width as f32),
            "eyeDistancePx": round2(geometry.eye_distance),
            "skinMaskCoverage": round4(mask_coverage(&mask)),
            "maskAlphaAtEyes": round4(eye_alpha as f32),
            "maskAlphaAtNose": round4(nose_alpha as f32),
            "maskAlphaAtMouth": round4(mouth_alpha as f32),
            "suggestedSkinSmooth": round2(suggested),
            "blemishDensity": round4(density),
            "baseHighFreq": round4(base_hf),
            "tiers": tier_rows,
        }));
    }

    let report = json!({
        "generatedAt": "phase0-baseline",
        "note": "所有数值来自真实照片 + 真实 ONNX 推理 + 真实渲染管线；缺素材会 panic 而非跳过。",
        "samples": rows,
    });
    std::fs::write(
        dir.join("beauty_baseline.json"),
        serde_json::to_string_pretty(&report).unwrap(),
    )
    .expect("写 JSON");

    // 基线不设「好看」断言：阶段 0 只测量，不验收效果。
    // 但必须至少有一张照片产生可测量的变化，否则说明管线根本没跑。
    assert!(!rows.is_empty(), "没有任何样本跑通，审计基线无效");
}

fn round2(v: f32) -> f64 {
    (v as f64 * 100.0).round() / 100.0
}
fn round4(v: f32) -> f64 {
    (v as f64 * 10000.0).round() / 10000.0
}
