//! 阶段 0 技术基线（二）：分阶段贡献 + 瘦脸 / 瘦身实测。
//!
//! 回答任务书 §3.3：
//! - 美颜「效果不明显」到底是哪个子阶段没有产出（磨皮/祛痘/肤色/眼睛逐个拆开量）
//! - 瘦脸「不自然或无效果」：真实轮廓位移量与质量门降权
//! - 瘦身「扭曲背景」：背景区是否发生位移（无素材时如实记录不可测）
//!
//! 输出 `docs/assets/v2_audit/stage_baseline.json` 与对照 PNG。

use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};
use serde_json::json;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::skin_segmentation::{self, build_skin_mask};
use lumi_retouch_lib::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use lumi_retouch_lib::face_reshape::contour::analyze_face_contour;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    BeautyParams, EditParams, FaceBeauty, FaceReshape, ManualMask,
};
use lumi_retouch_lib::image_engine::pipeline;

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

fn samples() -> Vec<(&'static str, PathBuf)> {
    let root = repo_root().join("beauty-validation");
    vec![
        ("acne", root.join("01-acne/DSCF0030.JPG")),
        ("rough_tone", root.join("02-rough-tone/DSCF0053.JPG")),
        ("side_face", root.join("06-side-face/DSCF0052.JPG")),
    ]
}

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
        0.0
    } else {
        (sum / (count as f64 * 3.0)) as f32
    }
}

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
                lap += (4.0 * center - neigh) / 65535.0;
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

fn save_png(image: &Image16, path: &Path) {
    let mut buf = RgbaImage::new(image.width(), image.height());
    for (x, y, px) in buf.enumerate_pixels_mut() {
        let p = image.get_pixel(x, y).0;
        *px = Rgba([(p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8, 255]);
    }
    buf.save(path).expect("写 PNG");
}

/// 整图平均绝对位移（0..1）：把 before/after 逐像素 RGB 差异归一化。
fn full_mean_delta(before: &Image16, after: &Image16) -> f32 {
    let mut sum = 0f64;
    let mut count = 0u64;
    for y in 0..before.height() {
        for x in 0..before.width() {
            let a = before.get_pixel(x, y).0;
            let b = after.get_pixel(x, y).0;
            for c in 0..3 {
                sum += ((a[c] as f64 - b[c] as f64) / 65535.0).abs();
            }
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum / (count as f64 * 3.0)) as f32
    }
}

fn round4(v: f32) -> f64 {
    (v as f64 * 10000.0).round() / 10000.0
}
fn round2(v: f32) -> f64 {
    (v as f64 * 100.0).round() / 100.0
}

fn stages() -> Vec<(&'static str, BeautyParams)> {
    vec![
        (
            "skin_only",
            BeautyParams {
                skin_smooth: 72.0,
                texture: 55.0,
                detail: 28.0,
                ..BeautyParams::default()
            },
        ),
        (
            "blemish_only",
            BeautyParams {
                blemish: 90.0,
                spots: 60.0,
                blackheads: 35.0,
                ..BeautyParams::default()
            },
        ),
        (
            "tone_only",
            BeautyParams {
                whitening: 50.0,
                tone_even: 65.0,
                dullness: 45.0,
                redness: 40.0,
                ..BeautyParams::default()
            },
        ),
        (
            "eyes_only",
            BeautyParams {
                dark_circles: 90.0,
                eye_lines: 70.0,
                ..BeautyParams::default()
            },
        ),
        (
            "all_advanced",
            BeautyParams {
                skin_smooth: 72.0,
                texture: 55.0,
                detail: 28.0,
                blemish: 90.0,
                spots: 60.0,
                blackheads: 35.0,
                whitening: 50.0,
                tone_even: 65.0,
                dullness: 45.0,
                redness: 40.0,
                dark_circles: 90.0,
                eye_lines: 70.0,
                ..BeautyParams::default()
            },
        ),
    ]
}

#[test]
fn phase0_stage_and_reshape_baseline() {
    let cancel = CancelToken::default();
    let dir = out_dir();
    let mut rows = Vec::new();

    for (name, path) in samples() {
        assert!(path.is_file(), "缺少审计素材：{}", path.display());
        let decoded = decoder::decode(&path).expect("解码");
        let working = fit_within(&decoded.image, 1600);
        let Some(frame) = detect_first(&working) else {
            eprintln!("{name}: 未检测到人脸，跳过");
            continue;
        };
        let geometry = FaceGeometry::from_face(&frame, working.width(), working.height())
            .expect("FaceGeometry");
        let mask = build_skin_mask(&working, &frame, &ManualMask::default()).expect("皮肤蒙版");
        let base_hf = high_freq_energy(&working, &mask);

        // ── 分阶段贡献 ──
        let mut stage_rows = Vec::new();
        for (stage, beauty) in stages() {
            let params = EditParams {
                faces: vec![FaceBeauty {
                    face_id: frame.id,
                    face_uuid: frame.uuid.clone(),
                    enabled: true,
                    beauty,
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
            let hf = high_freq_energy(&rendered, &mask);
            let face = report.faces.first();
            save_png(&rendered, &dir.join(format!("{name}_stage_{stage}.png")));
            stage_rows.push(json!({
                "stage": stage,
                "skinMeanAbsDelta": round4(skin_mean_delta(&working, &rendered, &mask)),
                "highFreqKeep": round4(if base_hf > 0.0 { hf / base_hf } else { 1.0 }),
                "fusedPixels": face.map(|f| f.fused_pixels).unwrap_or(0),
                "blemishRepaired": face.map(|f| f.blemish_repaired).unwrap_or(0),
                "blemishSkipped": face.and_then(|f| f.blemish_skipped.clone()),
            }));
        }

        // ── 瘦脸：三档计划的真实位移与质量门 ──
        let contour =
            analyze_face_contour(&frame, working.width(), working.height()).expect("轮廓");
        let mut reshape_rows = Vec::new();
        for (style_name, style) in [
            ("natural", SlimStyle::Natural),
            ("refined", SlimStyle::Refined),
            ("advanced", SlimStyle::Advanced),
        ] {
            let (shape, _plan) = plan_face_slim(&contour, style, 100.0);
            if shape.is_neutral() {
                reshape_rows.push(json!({"style": style_name, "planned": false}));
                continue;
            }
            let params = EditParams {
                reshape: vec![FaceReshape {
                    face_id: frame.id,
                    face_uuid: frame.uuid.clone(),
                    enabled: true,
                    face: shape,
                    ..FaceReshape::new(frame.id)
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
            .expect("渲染 reshape");
            save_png(
                &rendered,
                &dir.join(format!("{name}_slim_{style_name}.png")),
            );
            let r = report.reshape.first();
            reshape_rows.push(json!({
                "style": style_name,
                "planned": true,
                "controlPoints": r.map(|x| x.control_points).unwrap_or(0),
                "triangles": r.map(|x| x.triangles).unwrap_or(0),
                "flippedTriangles": r.map(|x| x.flipped_triangles).unwrap_or(0),
                "maxDisplacementRatio": r.map(|x| round4(x.max_displacement_ratio)).unwrap_or(0.0),
                "appliedScale": r.map(|x| round4(x.applied_scale)).unwrap_or(0.0),
                "degraded": r.map(|x| x.degraded).unwrap_or(false),
                "denseLandmarks": r.map(|x| x.dense_landmarks).unwrap_or(false),
                "source": r.map(|x| x.source.clone()).unwrap_or_default(),
                "warpedPixels": r.map(|x| x.warped_pixels).unwrap_or(0),
                "wholeImageMeanDelta": round4(full_mean_delta(&working, &rendered)),
                "notes": r.map(|x| x.notes.clone()).unwrap_or_default(),
            }));
        }

        rows.push(json!({
            "sample": name,
            "width": working.width(),
            "height": working.height(),
            "faceWidthPx": round2(geometry.width as f32),
            "eyeDistancePx": round2(geometry.eye_distance),
            "stages": stage_rows,
            "reshape": reshape_rows,
        }));
    }

    let report = json!({
        "note": "分阶段与瘦脸实测；数值来自真实渲染，缺素材会 panic。",
        "samples": rows,
    });
    std::fs::write(
        dir.join("stage_baseline.json"),
        serde_json::to_string_pretty(&report).unwrap(),
    )
    .expect("写 JSON");

    assert!(!rows.is_empty(), "没有任何样本跑通");
}
