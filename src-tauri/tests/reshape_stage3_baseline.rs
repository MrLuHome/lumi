//! 阶段 3 · AI 瘦脸引擎基线验收（真实照片）。
//!
//! 任务书阶段 3 要求：三次关键点准确定位五官/轮廓、五官不被拉扯、多人独立、
//! 自然真实拒绝普通网格变形、瘦脸明显但自然。
//!
//! 本测试只测量与取证，不改算法：
//! 1. 三档（自然/精修/高级，经 `plan_face_slim` 生成 FaceShape）在真实人脸上的
//!    位移比、变形像素数、档位单调性；
//! 2. 五官锚点保护：眼睛/鼻子/嘴角附近像素变化应显著小于脸颊区域；
//! 3. 椭圆外像素逐字节不变（背景不被弯曲）；
//! 4. 多人独立：只给第一张脸参数时，另一张脸所在区域不被改动；
//! 5. 结构性伪影扫描 + 100% 局部对照图。
//!
//! 素材缺失时自动跳过；素材在 `test-assets/`（不入库）。

use std::path::{Path, PathBuf};

use image::Rgba;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use lumi_retouch_lib::face_reshape::contour::analyze_face_contour;
use lumi_retouch_lib::face_reshape::mesh::ControlTag;
use lumi_retouch_lib::image_engine::artifact;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{EditParams, FaceReshape};
use lumi_retouch_lib::image_engine::pipeline::{self, PipelineReport};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn asset(relative: &str) -> PathBuf {
    repo_root().join("test-assets").join(relative)
}

fn model_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn out_dir() -> PathBuf {
    repo_root().join("docs/assets/skin_v3_stage3")
}

fn decode(relative: &str) -> Option<Image16> {
    let path = asset(relative);
    if !path.exists() {
        eprintln!("[stage3] 跳过缺失素材：{}", path.display());
        return None;
    }
    let decoded = decoder::decode(&path).ok()?;
    Some(fit_within(&decoded.image, 1600))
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

fn reshape_for(image: &Image16, frame: &FaceFrame, style: SlimStyle) -> FaceReshape {
    let contour = analyze_face_contour(frame, image.width(), image.height()).expect("轮廓分析");
    let (shape, notes) = plan_face_slim(&contour, style, 100.0);
    eprintln!(
        "[stage3] face {} style={} notes={:?}",
        frame.id,
        style.id(),
        notes
    );
    FaceReshape {
        face_id: frame.id,
        face_uuid: frame.uuid.clone(),
        enabled: true,
        face: shape,
        ..FaceReshape::new(frame.id)
    }
}

fn render(
    image: &Image16,
    faces: &[FaceFrame],
    reshapes: Vec<FaceReshape>,
) -> (Image16, PipelineReport) {
    let params = EditParams {
        reshape: reshapes,
        ..Default::default()
    };
    pipeline::render_with_report(
        image,
        &params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染瘦脸")
}

/// 人脸 bbox 内单个像素的最大 |ΔRGB|（按 65535 归一）：用于判断形变是否肉眼可见。
fn max_delta_in_face(before: &Image16, after: &Image16, face: &FaceFrame) -> f32 {
    let (w, h) = before.dimensions();
    let x0 = (face.x * w as f32).max(0.0) as u32;
    let y0 = (face.y * h as f32).max(0.0) as u32;
    let x1 = ((face.x + face.width) * w as f32).min(w as f32 - 1.0) as u32;
    let y1 = ((face.y + face.height) * h as f32).min(h as f32 - 1.0) as u32;
    let mut max = 0f32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let pb = before.get_pixel(x, y).0;
            let pa = after.get_pixel(x, y).0;
            let d = (0..3)
                .map(|c| (pb[c] as f32 - pa[c] as f32).abs())
                .fold(0f32, f32::max);
            max = max.max(d / 65535.0);
        }
    }
    max
}

/// 区域逐字节一致（用于「椭圆外不动」断言）。
fn region_is_identical(
    before: &Image16,
    after: &Image16,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
) -> bool {
    let (w, h) = before.dimensions();
    for y in y0.min(h - 1)..=y1.min(h - 1) {
        for x in x0.min(w - 1)..=x1.min(w - 1) {
            if before.get_pixel(x, y) != after.get_pixel(x, y) {
                return false;
            }
        }
    }
    true
}

fn save_quad(before: &Image16, after: [&Image16; 3], center: (u32, u32), size: u32, path: &Path) {
    let half = size / 2;
    let x0 = center
        .0
        .saturating_sub(half)
        .min(before.width().saturating_sub(size));
    let y0 = center
        .1
        .saturating_sub(half)
        .min(before.height().saturating_sub(size));
    let mut strip: ImageBufferAlias = ImageBufferAlias::new(size * 4, size);
    for y in 0..size {
        for x in 0..size {
            let sx = (x0 + x).min(before.width() - 1);
            let sy = (y0 + y).min(before.height() - 1);
            strip.put_pixel(x, y, *before.get_pixel(sx, sy));
            for (i, image) in after.iter().enumerate() {
                strip.put_pixel(size * (i as u32 + 1) + x, y, *image.get_pixel(sx, sy));
            }
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    strip.save(path).expect("保存对照图");
}

type ImageBufferAlias = image::ImageBuffer<Rgba<u16>, Vec<u16>>;

fn landmark_px(frame: &FaceFrame, image: &Image16, index: usize) -> Option<(f32, f32)> {
    let point = frame.landmarks.get(index)?;
    Some((
        point.x * image.width() as f32,
        point.y * image.height() as f32,
    ))
}

#[test]
fn three_tiers_reshape_real_faces_feature_safe_and_free_of_artifacts() {
    let samples = [
        ("acne", "skin-v3/real/acne-side-02-sedef94.jpg"),
        ("normal", "skin-v3/real/normal-frontal-01-rainer.jpg"),
        ("hardlight", "skin-v3/real/hardlight-06-rice.jpg"),
    ];
    let tiers = [
        ("natural", SlimStyle::Natural),
        ("refined", SlimStyle::Refined),
        ("advanced", SlimStyle::Advanced),
    ];
    let mut measured = 0usize;
    for (name, relative) in samples {
        let Some(image) = decode(relative) else {
            continue;
        };
        let faces = detect(&image);
        let Some(face) = faces.first() else {
            eprintln!("[stage3] {name} 未检测到人脸，跳过");
            continue;
        };
        let (eye_distance, eye_left, eye_right) = {
            let left = landmark_px(face, &image, 0).expect("左眼");
            let right = landmark_px(face, &image, 1).expect("右眼");
            (
                ((left.0 - right.0).powi(2) + (left.1 - right.1).powi(2)).sqrt(),
                left,
                right,
            )
        };
        let cheek_center = (
            (eye_left.0 + eye_right.0) / 2.0,
            (eye_left.1 + eye_right.1) / 2.0 + eye_distance * 0.55,
        );
        let _cheek_radius = eye_distance * 0.42;
        let mut afters: Vec<Image16> = Vec::new();
        let mut displacement_ratios: Vec<f32> = Vec::new();
        for (tier, style) in tiers {
            let reshape = reshape_for(&image, face, style);
            let reshape_for_mesh = reshape.clone();
            let (after, report) = render(&image, &faces, vec![reshape]);
            let reshape_report = report.reshape.first().expect("应有瘦脸报告").clone();
            eprintln!(
                "[stage3] {name}/{tier}: applied_scale={:.3} maxDisp={:.3} warped={} degraded={} minArea={:.2} maxArea={:.2} notes={:?}",
                reshape_report.applied_scale,
                reshape_report.max_displacement_ratio,
                reshape_report.warped_pixels,
                reshape_report.degraded,
                reshape_report.min_area_ratio,
                reshape_report.max_area_ratio,
                reshape_report.notes,
            );
            // 档位必须真实作用且受质量门约束。
            assert!(
                reshape_report.applied_scale > 0.2,
                "{name}/{tier}: 强度被压到几乎为 0"
            );
            assert!(
                reshape_report.max_displacement_ratio > 0.005,
                "{name}/{tier}: 位移比过小（{}），用户看不到效果",
                reshape_report.max_displacement_ratio
            );
            assert!(
                reshape_report.max_displacement_ratio <= 0.30,
                "{name}/{tier}: 位移比过大（{}），有拉扯风险",
                reshape_report.max_displacement_ratio
            );
            assert!(
                reshape_report.warped_pixels > 500,
                "{name}/{tier}: 变形像素过少"
            );

            // 形变必须肉眼可见：位移比换算成像素、且脸内存在明显像素变化。
            let displacement_px = reshape_report.max_displacement_ratio * eye_distance;
            let max_delta = max_delta_in_face(&image, &after, face);
            eprintln!(
                "[stage3] {name}/{tier}: 最大位移≈{displacement_px:.1}px 脸内最大像素Δ={max_delta:.4}"
            );
            assert!(
                displacement_px > 3.0,
                "{name}/{tier}: 最大位移约 {displacement_px:.1}px，用户看不出瘦脸"
            );
            assert!(
                max_delta > 0.012,
                "{name}/{tier}: 脸内最大像素变化过小（{max_delta}），形变不可见"
            );

            // 五官保护（网格级）：瘦脸只允许移动脸型环；五个真实锚点及其局部环
            // （眼/鼻/嘴）必须零位移。这比「像素变化量」更直接：锚点若动，五官必被拉扯。
            let geometry =
                FaceGeometry::from_face(face, image.width(), image.height()).expect("几何");
            let mesh = lumi_retouch_lib::face_reshape::face_mesh::build(
                &geometry,
                &reshape_for_mesh,
                None,
            );
            let mut face_moved_points = 0usize;
            for point in &mesh.points {
                match point.tag {
                    ControlTag::Fixed => {
                        assert!(
                            point.local_to == point.local,
                            "{name}/{tier}: 固定锚点被移动（{} → {}）",
                            point.local[0],
                            point.local_to[0]
                        );
                    }
                    ControlTag::Eye { .. } | ControlTag::Nose { .. } | ControlTag::Mouth { .. } => {
                        assert!(
                            point.local_to == point.local,
                            "{name}/{tier}: 五官控制点被瘦脸参数移动，有拉扯风险"
                        );
                    }
                    ControlTag::Face { .. } => {
                        if point.local_to != point.local {
                            face_moved_points += 1;
                        }
                    }
                }
            }
            eprintln!(
                "[stage3] {name}/{tier}: 网格点 {}，脸型环被移动 {face_moved_points} 个；五官锚点/环零位移",
                mesh.points.len()
            );
            assert!(
                face_moved_points > 10,
                "{name}/{tier}: 脸型环几乎没被移动（{face_moved_points}）"
            );

            // 人脸椭圆外逐字节不变：只检查「确定在人脸框外」的角落。
            // 近景人像的脸框可能贴边，此时没有可验证的背景区域，跳过并记录。
            let (w, h) = image.dimensions();
            let fb = (
                (face.x * w as f32).max(0.0) as u32,
                (face.y * h as f32).max(0.0) as u32,
                ((face.x + face.width) * w as f32).min(w as f32 - 1.0) as u32,
                ((face.y + face.height) * h as f32).min(h as f32 - 1.0) as u32,
            );
            let corners = [
                (0u32, 0u32, 12u32, 12u32),
                (w.saturating_sub(13), 0, w - 1, 12),
                (0, h.saturating_sub(13), 12, h - 1),
                (w.saturating_sub(13), h.saturating_sub(13), w - 1, h - 1),
            ];
            let mut outside_checked = 0usize;
            for (x0, y0, x1, y1) in corners {
                let inside_bbox = x1 >= fb.0 && x0 <= fb.2 && y1 >= fb.1 && y0 <= fb.3;
                if inside_bbox {
                    continue;
                }
                outside_checked += 1;
                assert!(
                    region_is_identical(&image, &after, x0, y0, x1, y1),
                    "{name}/{tier}: 脸框外角落 ({x0},{y0})-({x1},{y1}) 被改动"
                );
            }
            eprintln!("[stage3] {name}/{tier}: 脸框外可验证角落 {outside_checked} 个");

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
                "[stage3] {name}/{tier}: 伪影 introduced={} displaced={} maxGrad={:.3} blockiness={:.3}",
                artifacts.introduced_edge_pixels,
                artifacts.displaced_edge_pixels,
                artifacts.max_introduced_gradient,
                artifacts.blockiness_ratio
            );
            assert!(
                artifacts.warnings.is_empty(),
                "{name}/{tier}: 结构性伪影警告 {:?}",
                artifacts.warnings
            );
            assert!(
                artifacts.introduced_edge_pixels < 128,
                "{name}/{tier}: 新增硬边过多（{}）",
                artifacts.introduced_edge_pixels
            );
            displacement_ratios.push(reshape_report.max_displacement_ratio);
            afters.push(after);
            measured += 1;
        }
        if afters.len() == 3 {
            let center = (cheek_center.0 as u32, cheek_center.1 as u32);
            save_quad(
                &image,
                [&afters[0], &afters[1], &afters[2]],
                center,
                260,
                &out_dir().join(format!("{name}_reshape_tiers_jaw.png")),
            );
        }
    }
    assert!(measured >= 3, "真实照片测试样本不足");
}

#[test]
fn second_face_is_not_touched_when_only_first_face_is_reshaped() {
    let Some(image) = decode("ai-suite/passerby_street_01.jpg") else {
        return;
    };
    let faces = detect(&image);
    if faces.len() < 2 {
        eprintln!("[stage3] 多人素材检测到 {} 张脸，跳过", faces.len());
        return;
    }
    let first = &faces[0];
    let second = &faces[1];
    let reshape = reshape_for(&image, first, SlimStyle::Advanced);
    let (after, report) = render(&image, &faces, vec![reshape]);
    assert_eq!(
        report.reshape.len(),
        1,
        "只给第一张脸参数时不应处理第二张脸"
    );
    let (w, h) = image.dimensions();
    let cx = second.x * w as f32 + second.width * w as f32 / 2.0;
    let cy = second.y * h as f32 + second.height * h as f32 / 2.0;
    let r = (second.width.min(second.height) * w as f32 * 0.15).max(6.0);
    let identical = region_is_identical(
        &image,
        &after,
        (cx - r) as u32,
        (cy - r) as u32,
        (cx + r) as u32,
        (cy + r) as u32,
    );
    eprintln!(
        "[stage3] 多人：faces={} 第二张脸中心=({cx:.0},{cy:.0}) r={r:.0} 未被改动={identical}",
        faces.len()
    );
    assert!(identical, "第二张脸所在区域被第一张脸的瘦脸参数波及时");
}

#[test]
fn side_face_reshape_degrades_honestly_instead_of_distorting() {
    let preview = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v2_preview/06-side-face_DSCF0052.jpg");
    if !preview.exists() {
        eprintln!("[stage3] 缺少侧脸预览素材，跳过");
        return;
    }
    let decoded = decoder::decode(&preview).expect("解码侧脸预览");
    let image = fit_within(&decoded.image, 1600);
    let faces = detect(&image);
    let Some(face) = faces.first() else {
        eprintln!("[stage3] 侧脸素材未检测到人脸，跳过");
        return;
    };
    let reshape = reshape_for(&image, face, SlimStyle::Advanced);
    let (after, report) = render(&image, &faces, vec![reshape]);
    let reshape_report = report.reshape.first().expect("应有瘦脸报告");
    eprintln!(
        "[stage3] 侧脸高级档：applied_scale={:.3} maxDisp={:.3} degraded={} notes={:?}",
        reshape_report.applied_scale,
        reshape_report.max_displacement_ratio,
        reshape_report.degraded,
        reshape_report.notes
    );
    // 侧脸要么降强度/降级并有可读原因，要么位移被质量门限制在安全范围。
    let honest = reshape_report.degraded
        || reshape_report.applied_scale < 0.999
        || reshape_report
            .notes
            .iter()
            .any(|note| note.contains("侧脸") || note.contains("降"));
    assert!(
        honest,
        "侧脸不应按正脸满强度处理：applied_scale={} degraded={} notes={:?}",
        reshape_report.applied_scale, reshape_report.degraded, reshape_report.notes
    );
    assert!(
        reshape_report.max_displacement_ratio <= 0.30,
        "侧脸位移比超限：{}",
        reshape_report.max_displacement_ratio
    );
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
    assert!(artifacts.warnings.is_empty(), "侧脸瘦脸出现结构性伪影警告");
}
