//! 阶段 4：AI 瘦身引擎的真实照片验收（探针 + 正式用例逐步补齐）。
//!
//! 素材：`test-assets/ai-suite/body_standing_01.jpg`（全身站姿，CC BY 4.0）、
//! `test-assets/ai-suite/body_rice_planting_01.jpg`（蹲姿，CC BY-SA 4.0）。
//! 目标：
//! 1. 评估「整图人像解析 → 人物蒙版」能否自动覆盖躯干/腿部（当前瘦身需要手绘蒙版）；
//! 2. 在真实照片上验证三档瘦身（自然/精修/高级）的位移、背景保护与伪影指标。

use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::image_engine::artifact;
use lumi_retouch_lib::image_engine::buffer::{self, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{
    BodyAdjust, EditParams, MaskPoint, SubjectMaskParams, SubjectMaskStroke, SubjectMaskStrokeKind,
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn decode(relative: &str) -> Option<Image16> {
    let path = repo_root().join(relative);
    if !path.exists() {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let image = image::load_from_memory(&bytes).ok()?.to_rgba16();
    Some(buffer::fit_within(&image, 1600))
}

fn model_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn detect(image: &Image16) -> Vec<FaceFrame> {
    let (w, h) = image.dimensions();
    let result = FaceEngine::default()
        .detect(&model_path(), image, w, h, &mut |_, _| {})
        .expect("运行 YuNet");
    result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, w, h))
        .collect()
}

fn out_dir() -> PathBuf {
    repo_root().join("docs/assets/ai_engine/stage4")
}

/// 用给定收腰/收胯强度渲染，返回输出与报告。
fn render_body(
    image: &Image16,
    faces: &[FaceFrame],
    waist: f32,
    hips: f32,
) -> (
    Image16,
    lumi_retouch_lib::image_engine::pipeline::PipelineReport,
) {
    let mut adjust = BodyAdjust::new("subject-1");
    adjust.shape.waist = waist;
    adjust.shape.hips = hips;
    let params = EditParams {
        body: vec![adjust],
        ..Default::default()
    };
    lumi_retouch_lib::image_engine::pipeline::render_with_report(
        image,
        &params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染瘦身")
}

fn corner_regions_identical(before: &Image16, after: &Image16, alpha: &[f32]) -> bool {
    let (w, h) = before.dimensions();
    let spots = [
        (0u32, 0u32),
        (w.saturating_sub(8), 0),
        (0, h.saturating_sub(8)),
        (w.saturating_sub(8), h.saturating_sub(8)),
    ];
    for (x0, y0) in spots {
        for y in y0..(y0 + 8).min(h) {
            for x in x0..(x0 + 8).min(w) {
                let index = (y as usize) * (w as usize) + x as usize;
                if alpha.get(index).copied().unwrap_or(0.0) > 0.01 {
                    continue;
                }
                if before.get_pixel(x, y) != after.get_pixel(x, y) {
                    return false;
                }
            }
        }
    }
    true
}

/// 把「原图 | 三档」拼成 4 联，聚焦躯干区域。
fn save_tier_strip(before: &Image16, after: [&Image16; 3], path: &Path) {
    let (w, h) = before.dimensions();
    let crop_w = (w as f32 * 0.65) as u32;
    let crop_h = (h as f32 * 0.65) as u32;
    let x0 = (w - crop_w) / 2;
    let y0 = (h as f32 * 0.35) as u32;
    let y0 = y0.min(h.saturating_sub(crop_h));
    let mut strip = image::RgbaImage::new(crop_w * 4, crop_h);
    for (panel, source) in std::iter::once(before).chain(after).enumerate() {
        for y in 0..crop_h {
            for x in 0..crop_w {
                let p = source.get_pixel((x0 + x).min(w - 1), (y0 + y).min(h - 1)).0;
                strip.put_pixel(
                    panel as u32 * crop_w + x,
                    y,
                    image::Rgba([(p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8, 255]),
                );
            }
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    strip.save(path).expect("保存三档对照");
}

fn save_diff(before: &Image16, after: &Image16, path: &Path) {
    let (w, h) = before.dimensions();
    let mut diff = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let a = before.get_pixel(x, y).0;
            let b = after.get_pixel(x, y).0;
            let d = (0..3)
                .map(|c| (a[c] as i32 - b[c] as i32).unsigned_abs() as u16)
                .max()
                .unwrap_or(0);
            let v = ((d as u32 * 8).min(65535) / 257) as u8;
            diff.put_pixel(x, y, image::Rgba([v, v, v, 255]));
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    diff.save(path).expect("保存差异图");
}

#[test]
fn auto_person_mask_lets_body_slim_work_without_manual_strokes() {
    let cases = [
        ("body_standing_01.jpg", -70.0f32, -40.0f32),
        ("body_rice_planting_01.jpg", -70.0, -40.0),
    ];
    let mut checked = 0usize;
    for (name, waist, hips) in cases {
        let Some(image) = decode(&format!("test-assets/ai-suite/{name}")) else {
            continue;
        };
        let faces = detect(&image);
        assert!(!faces.is_empty(), "{name}: 真实全身照应检出人脸");
        let (after, report) = render_body(&image, &faces, waist, hips);
        let mask = report.mask.as_ref().expect("应有蒙版报告");
        eprintln!(
            "[stage4] {name}: mask source={} coverage={:.3} body affected={} disp={:.3} degraded={} notes={:?}",
            mask.source,
            mask.coverage,
            report.body[0].affected_pixels,
            report.body[0].displacement_max_ratio,
            report.body[0].degraded,
            report.body[0].notes
        );
        // 自动蒙版必须如实标注来源，且真的覆盖了人物（不是整幅图）。
        assert_eq!(
            mask.source, "ai-person-approx",
            "{name}: 应使用自动人物蒙版"
        );
        assert!(
            mask.coverage > 0.02 && mask.coverage < 0.85,
            "{name}: 自动蒙版覆盖率不合理 {}",
            mask.coverage
        );
        // 自动生成的人物蒙版应让瘦身真正改像素。
        assert!(
            report.body[0].affected_pixels > 5_000,
            "{name}: 瘦身未改到像素 {}",
            report.body[0].affected_pixels
        );
        // 背景角落（蒙版 alpha≈0）必须逐字节不变。
        let auto = lumi_retouch_lib::ai_engine::segmentation::build_auto_subject_mask(&image);
        assert!(
            corner_regions_identical(&image, &after, &auto.alpha),
            "{name}: 蒙版外背景被改动"
        );
        // 伪影扫描：形变的已有边缘不应被算成接缝。
        let displacement_hint = lumi_retouch_lib::image_engine::pipeline::displacement_hint_px(
            &report,
            image.width(),
            image.height(),
        );
        let artifacts = artifact::scan_with_displacement(
            &image,
            &after,
            displacement_hint,
            &CancelToken::default(),
        )
        .expect("伪影扫描");
        eprintln!(
            "[stage4] {name}: 伪影 introduced={} displaced={} maxGrad={:.3} blockiness={:.3} warnings={:?}",
            artifacts.introduced_edge_pixels,
            artifacts.displaced_edge_pixels,
            artifacts.max_introduced_gradient,
            artifacts.blockiness_ratio,
            artifacts.warnings
        );
        // 管线把瘦身报告的最大位移比换成「位移提示」交给伪影扫描：
        // 被平移的已有边缘记为 displaced，不再计入 introduced，因此这里恢复严格断言。
        assert!(
            artifacts.introduced_edge_pixels < 64,
            "{name}: 新增硬边过多 {}（displaced {}）",
            artifacts.introduced_edge_pixels,
            artifacts.displaced_edge_pixels
        );
        assert!(
            artifacts.is_clean(),
            "{name}: 仍有结构警告 {:?}",
            artifacts.warnings
        );
        assert!(
            artifacts.blockiness_ratio < 1.35,
            "{name}: 块状伪影 {}",
            artifacts.blockiness_ratio
        );
        checked += 1;
    }
    assert!(
        checked >= 1,
        "缺少真实全身素材：test-assets/ai-suite/body_*.jpg"
    );
}

#[test]
fn body_slim_tiers_are_monotonic_and_keep_background_on_real_photo() {
    let Some(image) = decode("test-assets/ai-suite/body_standing_01.jpg") else {
        return;
    };
    let faces = detect(&image);
    assert!(!faces.is_empty());
    let tiers = [
        ("natural", -30.0f32, -18.0f32),
        ("refined", -60.0, -36.0),
        ("advanced", -90.0, -54.0),
    ];
    let mut last_disp = 0f32;
    let mut outputs = Vec::new();
    for (label, waist, hips) in tiers {
        let (after, report) = render_body(&image, &faces, waist, hips);
        let entry = &report.body[0];
        eprintln!(
            "[stage4] {label}: waist={waist} affected={} disp={:.4} folded={} degraded={} notes={:?}",
            entry.affected_pixels, entry.displacement_max_ratio, entry.folded_cells, entry.degraded, entry.notes
        );
        // 质量模块在折叠风险时会主动降强度（degraded=true），这是期望的保护行为：
        // 只在未降级时要求位移单调不减，降级时如实记录并允许回退。
        if !entry.degraded {
            assert!(
                entry.displacement_max_ratio >= last_disp - 1e-4,
                "{label}: 未降级时位移应单调不减（{} < {}）",
                entry.displacement_max_ratio,
                last_disp
            );
        }
        assert_eq!(entry.folded_cells, 0, "{label}: 不应出现折叠");
        assert!(entry.affected_pixels > 1_000, "{label}: 未改到像素");
        last_disp = entry.displacement_max_ratio;
        outputs.push(after);
    }
    assert!(outputs.len() == 3);
    assert!(last_disp > 0.005, "高级档位移过小：{last_disp}");
    let auto = lumi_retouch_lib::ai_engine::segmentation::build_auto_subject_mask(&image);
    assert!(
        corner_regions_identical(&image, &outputs[2], &auto.alpha),
        "高级档把蒙版外背景改了"
    );
    save_tier_strip(
        &image,
        [&outputs[0], &outputs[1], &outputs[2]],
        &out_dir().join("body_standing_tiers.png"),
    );
    save_diff(
        &image,
        &outputs[2],
        &out_dir().join("body_standing_advanced_diff_x8.png"),
    );
}

#[test]
fn manual_subject_mask_still_takes_priority_over_auto() {
    let Some(image) = decode("test-assets/ai-suite/body_standing_01.jpg") else {
        return;
    };
    let faces = detect(&image);
    assert!(!faces.is_empty());
    // 只画一小块手动蒙版：如果被自动蒙版覆盖，报告里的 source 会变成 ai-person-approx。
    let params = EditParams {
        subject_mask: SubjectMaskParams {
            enabled: true,
            feather: 6.0,
            strokes: vec![SubjectMaskStroke {
                kind: SubjectMaskStrokeKind::Paint,
                radius: 0.12,
                hardness: 60.0,
                strength: 100.0,
                points: vec![MaskPoint { x: 0.5, y: 0.5 }],
            }],
            ..Default::default()
        },
        body: vec![{
            let mut adjust = BodyAdjust::new("subject-1");
            adjust.shape.waist = -60.0;
            adjust
        }],
        ..Default::default()
    };
    let (_, report) = lumi_retouch_lib::image_engine::pipeline::render_with_report(
        &image,
        &params,
        &faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染瘦身");
    let mask = report.mask.as_ref().expect("蒙版报告");
    eprintln!(
        "[stage4] 手绘优先：source={} coverage={:.3} strokes={}",
        mask.source, mask.coverage, mask.strokes
    );
    assert_ne!(
        mask.source, "ai-person-approx",
        "有手绘蒙版时不应回退到自动蒙版"
    );
}
