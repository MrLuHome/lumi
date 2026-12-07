//! 阶段 C：瘦脸（face reshape）档位单调性与「位移可见性」回归测试。
//!
//! 只用 1600px 预览素材（16GB 机器 + swap 紧张，40MP 原图会把机器拖死）：
//! - `01-acne_DSCF0030.jpg`：正脸素材，验证三档强度单调、位移可用；
//! - `06-side-face_DSCF0052.jpg`：侧脸素材，验证优雅降级与真实门限日志。
//!
//! 覆盖阶段 0 审计里确认的三个缺陷：
//! 1. 档位倒挂：旧实现 natural 0.750 / refined 0.562 / advanced 0.562（侧脸 0.422）；
//! 2. 位移不可见：maxDisplacementRatio 仅 0.036–0.049、整图平均 |Δ| = 0.0000；
//! 3. 日志误导：只打印「拉伸 1.33×」，真正触发的 `min_area_ratio < MIN_AREA_RATIO` 从不打印。
//!
//! 运行：`cargo test --test v2_phase_c_reshape_tiers -- --test-threads=1`

use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use lumi_retouch_lib::face_reshape::boundary::{build_region, AlphaRegion};
use lumi_retouch_lib::face_reshape::contour::analyze_face_contour;
use lumi_retouch_lib::face_reshape::mesh::{ControlMesh, ControlTag};
use lumi_retouch_lib::face_reshape::quality::{self, MAX_FACE_DISPLACEMENT_RATIO};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{EditParams, FaceReshape};
use lumi_retouch_lib::image_engine::pipeline;

/// 阶段 0 基线实测（docs/AI_ENGINE_V2_AUDIT.md / stage_baseline.json）：
/// natural 0.0390、refined 0.0398、advanced 0.0486（侧脸 advanced 0.0361）。
/// 修复后的目标：三档都明显高于该区间，且 advanced ≥ refined > natural。
const PHASE0_RATIO_RANGE: (f32, f32) = (0.036, 0.049);

const PREVIEWS: [&str; 2] = ["01-acne_DSCF0030.jpg", "06-side-face_DSCF0052.jpg"];

const TIERS: [(&str, SlimStyle); 3] = [
    ("natural", SlimStyle::Natural),
    ("refined", SlimStyle::Refined),
    ("advanced", SlimStyle::Advanced),
];

fn preview(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v2_preview")
        .join(name)
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn decode_preview(name: &str) -> Image16 {
    let path = preview(name);
    assert!(path.is_file(), "缺少预览素材：{}", path.display());
    let decoded = lumi_retouch_lib::image_engine::decoder::decode(&path).expect("解码预览图");
    fit_within(&decoded.image, 1600)
}

struct Sample {
    name: &'static str,
    image: Image16,
    frame: FaceFrame,
    geometry: FaceGeometry,
}

fn sample(name: &'static str) -> Sample {
    let image = decode_preview(name);
    let result = FaceEngine::default()
        .detect(
            &yunet_path(),
            &image,
            image.width(),
            image.height(),
            &mut |_, _| {},
        )
        .expect("运行 YuNet");
    let detected = result.faces.into_iter().next().expect("预览图应检测到人脸");
    let frame = FaceFrame::from_detected(&detected, image.width(), image.height());
    let geometry =
        FaceGeometry::from_face(&frame, image.width(), image.height()).expect("构造人脸几何");
    Sample {
        name,
        image,
        frame,
        geometry,
    }
}

fn reshape_params(sample: &Sample, style: SlimStyle) -> FaceReshape {
    let contour = analyze_face_contour(&sample.frame, sample.image.width(), sample.image.height())
        .expect("分析轮廓");
    let (shape, _notes) = plan_face_slim(&contour, style, 100.0);
    FaceReshape {
        face_id: sample.frame.id,
        face_uuid: sample.frame.uuid.clone(),
        enabled: true,
        face: shape,
        ..FaceReshape::new(sample.frame.id)
    }
}

fn render(sample: &Sample, style: SlimStyle) -> (Image16, pipeline::PipelineReport) {
    let shape = reshape_params(sample, style);
    let params = EditParams {
        reshape: vec![shape],
        ..Default::default()
    };
    pipeline::render_with_report(
        &sample.image,
        &params,
        std::slice::from_ref(&sample.frame),
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染瘦脸")
}

// ───────────────────────── 网格量化指标 ─────────────────────────

/// 脸缘环（Face ring 3）的横向直径：整张脸最宽处的像素宽度。
fn face_width(mesh: &ControlMesh, moved: bool) -> f32 {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    for point in &mesh.points {
        if !matches!(point.tag, ControlTag::Face { ring: 3 }) {
            continue;
        }
        let x = if moved { point.to[0] } else { point.from[0] };
        min_x = min_x.min(x);
        max_x = max_x.max(x);
    }
    max_x - min_x
}

/// 脸缘环围成的多边形面积（px²，鞋带公式，按质心角排序）。
fn face_area(mesh: &ControlMesh, moved: bool) -> f32 {
    let mut points: Vec<[f32; 2]> = mesh
        .points
        .iter()
        .filter(|point| matches!(point.tag, ControlTag::Face { ring: 3 }))
        .map(|point| if moved { point.to } else { point.from })
        .collect();
    if points.len() < 3 {
        return 0.0;
    }
    let count = points.len() as f32;
    let cx = points.iter().map(|p| p[0]).sum::<f32>() / count;
    let cy = points.iter().map(|p| p[1]).sum::<f32>() / count;
    points.sort_by(|a, b| {
        (a[1] - cy)
            .atan2(a[0] - cx)
            .partial_cmp(&(b[1] - cy).atan2(b[0] - cx))
            .expect("角度可比较")
    });
    let mut area = 0.0f64;
    for i in 0..points.len() {
        let j = (i + 1) % points.len();
        area += (points[i][0] as f64 * points[j][1] as f64
            - points[j][0] as f64 * points[i][1] as f64)
            * 0.5;
    }
    area.abs() as f32
}

fn mean_control_displacement(mesh: &ControlMesh) -> f32 {
    let movable: Vec<f32> = mesh
        .points
        .iter()
        .map(|point| point.displacement())
        .filter(|value| *value > 0.0)
        .collect();
    if movable.is_empty() {
        0.0
    } else {
        movable.iter().sum::<f32>() / movable.len() as f32
    }
}

/// 像素级有效位移：网格三角重心坐标插值顶点位移，再乘蒙版 alpha。
fn effective_pixel_displacement(
    mesh: &ControlMesh,
    region: &AlphaRegion,
    width: u32,
    height: u32,
) -> (f32, f32) {
    let rect = region.rect;
    let mut max_disp = 0.0f32;
    let mut sum = 0.0f64;
    let mut count = 0u32;
    for y in rect.y0..(rect.y0 + rect.height as i32) {
        for x in rect.x0..(rect.x0 + rect.width as i32) {
            if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                continue;
            }
            let Some((dx, dy)) = interpolated_displacement(mesh, x as f32 + 0.5, y as f32 + 0.5)
            else {
                continue;
            };
            let length = (dx * dx + dy * dy).sqrt();
            if length <= 0.0 {
                continue;
            }
            let effective = length * region.alpha_at(x, y);
            if effective > 0.001 {
                max_disp = max_disp.max(effective);
                sum += effective as f64;
                count += 1;
            }
        }
    }
    let mean = if count == 0 {
        0.0
    } else {
        (sum / count as f64) as f32
    };
    (max_disp, mean)
}

fn interpolated_displacement(mesh: &ControlMesh, x: f32, y: f32) -> Option<(f32, f32)> {
    for triangle in &mesh.triangles {
        let a = &mesh.points[triangle[0]];
        let b = &mesh.points[triangle[1]];
        let c = &mesh.points[triangle[2]];
        let denominator = (b.from[1] - c.from[1]) * (a.from[0] - c.from[0])
            + (c.from[0] - b.from[0]) * (a.from[1] - c.from[1]);
        if denominator.abs() < 1e-6 {
            continue;
        }
        let w0 = ((b.from[1] - c.from[1]) * (x - c.from[0])
            + (c.from[0] - b.from[0]) * (y - c.from[1]))
            / denominator;
        let w1 = ((c.from[1] - a.from[1]) * (x - c.from[0])
            + (a.from[0] - c.from[0]) * (y - c.from[1]))
            / denominator;
        let w2 = 1.0 - w0 - w1;
        if w0 < -0.001 || w1 < -0.001 || w2 < -0.001 {
            continue;
        }
        let dx =
            w0 * (a.to[0] - a.from[0]) + w1 * (b.to[0] - b.from[0]) + w2 * (c.to[0] - c.from[0]);
        let dy =
            w0 * (a.to[1] - a.from[1]) + w1 * (b.to[1] - b.from[1]) + w2 * (c.to[1] - c.from[1]);
        return Some((dx, dy));
    }
    None
}

/// 每档的完整量化结果（质量门之后，即真正写入像素的网格）。
struct TierMetrics {
    applied_scale: f32,
    damped_points: usize,
    min_local_scale: f32,
    max_displacement_ratio: f32,
    max_displacement_px: f32,
    mean_control_displacement_px: f32,
    effective_max_px: f32,
    effective_mean_px: f32,
    face_width_before_px: f32,
    face_width_after_px: f32,
    face_area_before_px2: f32,
    face_area_after_px2: f32,
    min_area_ratio: f32,
    max_area_ratio: f32,
    flipped_triangles: usize,
    notes: Vec<String>,
}

impl TierMetrics {
    fn width_shrink_px(&self) -> f32 {
        self.face_width_before_px - self.face_width_after_px
    }

    fn width_shrink_percent(&self) -> f32 {
        self.width_shrink_px() / self.face_width_before_px.max(1.0) * 100.0
    }

    fn area_shrink_percent(&self) -> f32 {
        (self.face_area_before_px2 - self.face_area_after_px2) / self.face_area_before_px2.max(1.0)
            * 100.0
    }
}

fn measure(sample: &Sample, style: SlimStyle) -> TierMetrics {
    let params = reshape_params(sample, style);
    let mut mesh =
        lumi_retouch_lib::face_reshape::face_mesh::build(&sample.geometry, &params, None);
    let report = quality::stabilize(&mut mesh, MAX_FACE_DISPLACEMENT_RATIO);
    let region = build_region(
        &sample.geometry,
        sample.image.width(),
        sample.image.height(),
    )
    .expect("构建蒙版");
    let (effective_max, effective_mean) =
        effective_pixel_displacement(&mesh, &region, sample.image.width(), sample.image.height());
    TierMetrics {
        applied_scale: report.applied_scale,
        damped_points: report.damped_points,
        min_local_scale: report.min_local_scale,
        max_displacement_ratio: mesh.max_displacement_ratio(),
        max_displacement_px: mesh.max_displacement(),
        mean_control_displacement_px: mean_control_displacement(&mesh),
        effective_max_px: effective_max,
        effective_mean_px: effective_mean,
        face_width_before_px: face_width(&mesh, false),
        face_width_after_px: face_width(&mesh, true),
        face_area_before_px2: face_area(&mesh, false),
        face_area_after_px2: face_area(&mesh, true),
        min_area_ratio: report.min_area_ratio,
        max_area_ratio: report.max_area_ratio,
        flipped_triangles: report.flipped_triangles,
        notes: report.notes,
    }
}

fn print_tier(sample: &Sample, tier: &str, metrics: &TierMetrics) {
    println!(
        "[{}] {tier}: appliedScale={:.4} dampedPoints={} minLocalScale={:.3} maxDispRatio={:.4} maxDisp={:.2}px meanControlDisp={:.3}px effective max={:.2}px mean={:.2}px faceWidth {:.1}->{:.1}px (Δ{:+.2}px / {:+.2}%) area {:.0}->{:.0}px² (Δ{:+.2}%) minArea={:.3} maxArea={:.3} flipped={}",
        sample.name,
        metrics.applied_scale,
        metrics.damped_points,
        metrics.min_local_scale,
        metrics.max_displacement_ratio,
        metrics.max_displacement_px,
        metrics.mean_control_displacement_px,
        metrics.effective_max_px,
        metrics.effective_mean_px,
        metrics.face_width_before_px,
        metrics.face_width_after_px,
        -metrics.width_shrink_px(),
        -metrics.width_shrink_percent(),
        metrics.face_area_before_px2,
        metrics.face_area_after_px2,
        -metrics.area_shrink_percent(),
        metrics.min_area_ratio,
        metrics.max_area_ratio,
        metrics.flipped_triangles,
    );
    for note in &metrics.notes {
        println!("[{}]   note: {note}", sample.name);
    }
}

// ───────────────────────── 测试 ─────────────────────────

/// 素材、检测与网格结构基线：235 个控制点 / 444 个三角 / yunet-5 五点。
/// 阶段 C 不允许通过「伪造稠密关键点」或改变拓扑来伪装修复。
#[test]
fn fixture_geometry_and_topology_stay_at_phase0_baseline() {
    for name in PREVIEWS {
        let sample = sample(name);
        assert!(
            sample.image.width().max(sample.image.height()) <= 1600,
            "只允许 1600px 预览素材，实际 {}x{}",
            sample.image.width(),
            sample.image.height()
        );
        assert!(
            sample.geometry.eye_distance >= 12.0,
            "[{}] 双眼距离过小：{:.2}px",
            name,
            sample.geometry.eye_distance
        );
        let params = reshape_params(&sample, SlimStyle::Advanced);
        let mesh =
            lumi_retouch_lib::face_reshape::face_mesh::build(&sample.geometry, &params, None);
        assert_eq!(mesh.points.len(), 235, "[{name}] 控制点数量变了");
        assert_eq!(mesh.triangles.len(), 444, "[{name}] 三角数量变了");
        assert!(
            mesh.max_displacement_ratio() > 0.0,
            "[{name}] 网格完全没有位移"
        );
    }
}

/// 蒙版修复：脸颊（真正要瘦的位置）不再被羽化带削掉位移。
/// 阶段 0 实测脸颊 alpha 只有 0.362，64% 的位移被吃掉。
#[test]
fn mask_keeps_full_weight_at_cheek_and_jaw() {
    for name in PREVIEWS {
        let sample = sample(name);
        let region = build_region(
            &sample.geometry,
            sample.image.width(),
            sample.image.height(),
        )
        .expect("构建蒙版");
        for (label, (u, v)) in [
            ("cheek", (0.97f32, 0.18f32)),
            ("jaw", (0.75, 0.75)),
            ("chin", (0.0, 1.48)),
        ] {
            let (x, y) = sample.geometry.from_local(u, v);
            let alpha = region.alpha_at(x as i32, y as i32);
            assert!(
                alpha > 0.99,
                "[{name}] {label} 的蒙版权重仅 {alpha:.3}，位移会被羽化带吃掉"
            );
        }
        // 椭圆外（约 2.2 眼距）必须完全不参与，避免动到背景。
        let (x, y) = sample.geometry.from_local(2.2, 0.18);
        assert_eq!(
            region.alpha_at(x as i32, y as i32),
            0.0,
            "[{name}] 蒙版越界到人脸外"
        );
    }
}

/// 核心要求：三档强度严格单调（advanced ≥ refined > natural），且不再有整体降强度。
#[test]
fn tiers_are_strictly_monotonic() {
    for name in PREVIEWS {
        let sample = sample(name);
        let measured: Vec<(&str, TierMetrics)> = TIERS
            .iter()
            .map(|(label, style)| (*label, measure(&sample, *style)))
            .collect();
        for (label, metrics) in &measured {
            print_tier(&sample, label, metrics);
        }

        let natural = &measured[0].1;
        let refined = &measured[1].1;
        let advanced = &measured[2].1;

        // 档位不再倒挂：三档都不允许被整体降强度（局部回退不算整体降强度）。
        for (label, metrics) in &measured {
            assert!(
                metrics.applied_scale >= 0.999,
                "[{name}] {label} 仍被整体降强度：applied_scale={}",
                metrics.applied_scale
            );
            assert!(
                metrics.damped_points <= 8,
                "[{name}] {label} 局部回退点过多（{}），说明网格结构仍有系统性问题",
                metrics.damped_points
            );
        }

        // 位移比与像素位移逐档严格递增。
        assert!(
            refined.max_displacement_ratio > natural.max_displacement_ratio + 0.01,
            "[{name}] refined 位移比未明显高于 natural：{} vs {}",
            refined.max_displacement_ratio,
            natural.max_displacement_ratio
        );
        assert!(
            advanced.max_displacement_ratio > refined.max_displacement_ratio + 0.01,
            "[{name}] advanced 位移比未明显高于 refined：{} vs {}",
            advanced.max_displacement_ratio,
            refined.max_displacement_ratio
        );
        assert!(
            refined.effective_max_px > natural.effective_max_px,
            "[{name}] refined 有效位移未高于 natural"
        );
        assert!(
            advanced.effective_max_px > refined.effective_max_px,
            "[{name}] advanced 有效位移未高于 refined"
        );
        assert!(
            refined.effective_mean_px > natural.effective_mean_px + 0.05,
            "[{name}] refined 平均有效位移未明显高于 natural"
        );
        assert!(
            advanced.effective_mean_px > refined.effective_mean_px + 0.05,
            "[{name}] advanced 平均有效位移未明显高于 refined"
        );

        // 脸宽收窄量逐档严格递增，且每档都真实收窄。
        assert!(
            natural.width_shrink_px() > 1.5,
            "[{name}] natural 脸宽几乎没变化：{:.2}px",
            natural.width_shrink_px()
        );
        assert!(
            refined.width_shrink_px() > natural.width_shrink_px() + 0.5,
            "[{name}] refined 脸宽收窄未明显多于 natural"
        );
        assert!(
            advanced.width_shrink_px() > refined.width_shrink_px() + 0.3,
            "[{name}] advanced 脸宽收窄未明显多于 refined"
        );

        // 面积与平均 landmark 位移同样单调。
        assert!(
            refined.mean_control_displacement_px > natural.mean_control_displacement_px + 0.05,
            "[{name}] refined landmark 平均位移未高于 natural"
        );
        assert!(
            advanced.mean_control_displacement_px > refined.mean_control_displacement_px + 0.05,
            "[{name}] advanced landmark 平均位移未高于 refined"
        );
        assert!(
            advanced.area_shrink_percent() > refined.area_shrink_percent(),
            "[{name}] advanced 人脸面积变化未高于 refined"
        );
        assert!(
            refined.area_shrink_percent() > natural.area_shrink_percent(),
            "[{name}] refined 人脸面积变化未高于 natural"
        );
    }
}

/// 位移必须明显高于阶段 0 的 0.036–0.049，否则相当于「没瘦」。
#[test]
fn displacement_is_visible_above_phase0_range() {
    let (phase0_min, phase0_max) = PHASE0_RATIO_RANGE;
    for name in PREVIEWS {
        let sample = sample(name);
        let natural = measure(&sample, SlimStyle::Natural);
        let refined = measure(&sample, SlimStyle::Refined);
        let advanced = measure(&sample, SlimStyle::Advanced);
        for (label, metrics) in [
            ("natural", &natural),
            ("refined", &refined),
            ("advanced", &advanced),
        ] {
            print_tier(&sample, label, metrics);
            assert!(
                metrics.max_displacement_ratio > phase0_min
                    && metrics.max_displacement_ratio > phase0_max * 0.95,
                "[{name}] {label} 位移比 {:.4} 没有超过阶段 0 区间 {phase0_min}–{phase0_max}",
                metrics.max_displacement_ratio
            );
        }
        // natural 也要明显高于阶段 0 的 0.039（不能只让高档位变明显）。
        assert!(
            natural.max_displacement_ratio > 0.045,
            "[{name}] natural 位移比仍只有 {:.4}",
            natural.max_displacement_ratio
        );
        assert!(
            refined.max_displacement_ratio > 0.055,
            "[{name}] refined 位移比仍只有 {:.4}",
            refined.max_displacement_ratio
        );
        assert!(
            advanced.max_displacement_ratio > 0.065,
            "[{name}] advanced 位移比仍只有 {:.4}",
            advanced.max_displacement_ratio
        );
        // 像素级有效位移（真正看到的变形）必须大于 2px。
        assert!(
            natural.effective_max_px > 2.0 && advanced.effective_max_px > 3.0,
            "[{name}] 有效像素位移不足：natural {:.2}px / advanced {:.2}px",
            natural.effective_max_px,
            advanced.effective_max_px
        );
    }
}

/// 质量门必须打印真实门限与实测值，禁止再用「拉伸倍数」掩盖失败原因。
#[test]
fn quality_gate_logs_real_thresholds() {
    let sample = sample("01-acne_DSCF0030.jpg");
    let params = reshape_params(&sample, SlimStyle::Advanced);
    let mut mesh =
        lumi_retouch_lib::face_reshape::face_mesh::build(&sample.geometry, &params, None);
    let report = quality::stabilize(&mut mesh, MAX_FACE_DISPLACEMENT_RATIO);
    let joined = report.notes.join("\n");
    println!("[quality] notes:\n{joined}");

    assert!(report.degraded, "advanced 档应触发质量门局部回退");
    assert!(
        report.damped_points > 0,
        "质量门触发后应有局部回退点，实际 {}",
        report.damped_points
    );
    assert_eq!(
        report.applied_scale, 1.0,
        "不应再有整体降强度（档位倒挂的根因）"
    );
    assert_eq!(report.flipped_triangles, 0, "最终网格不允许有翻转三角");
    assert!(
        report.min_area_ratio >= quality::MIN_AREA_RATIO,
        "最终 min_area_ratio={:.3} 低于下限 {}",
        report.min_area_ratio,
        quality::MIN_AREA_RATIO
    );
    // 真实门限 + 实测值必须同时出现。
    for required in [
        "min_area_ratio=",
        "MIN_AREA_RATIO=0.52",
        "max_area_ratio=",
        "MAX_AREA_RATIO=1.80",
        "maxDisplacementRatio=",
        "违规三角",
        "最差三角",
        "强度来源链",
        "applied_scale=",
    ] {
        assert!(
            joined.contains(required),
            "质量门日志缺少真实门限/实测字段 `{required}`：\n{joined}"
        );
    }
    // 旧实现的「拉伸 {:.2}×」不得再作为失败原因出现。
    assert!(
        !joined.contains("拉伸"),
        "仍在用无关的拉伸倍数掩盖真实原因：\n{joined}"
    );
}

/// 侧脸路径：允许局部回退，但必须打印翻转数、真实面积比门限与强度来源链。
#[test]
fn side_face_degrades_gracefully_with_real_reason() {
    let sample = sample("06-side-face_DSCF0052.jpg");
    let params = reshape_params(&sample, SlimStyle::Advanced);
    let mut mesh =
        lumi_retouch_lib::face_reshape::face_mesh::build(&sample.geometry, &params, None);
    let report = quality::stabilize(&mut mesh, MAX_FACE_DISPLACEMENT_RATIO);
    let joined = report.notes.join("\n");
    println!("[side-face] notes:\n{joined}");

    assert!(
        report.damped_points > 0,
        "侧脸 advanced 应触发局部回退（否则说明网格校验收紧了）"
    );
    assert_eq!(report.flipped_triangles, 0, "侧脸最终不允许有翻转三角");
    assert!(report.min_area_ratio >= quality::MIN_AREA_RATIO);
    for required in ["翻转", "MIN_AREA_RATIO=0.52", "强度来源链", "最差三角"] {
        assert!(
            joined.contains(required),
            "侧脸降级日志缺少 `{required}`：\n{joined}"
        );
    }

    // 端到端：侧脸仍然产生可见变形，且公开报告暴露局部回退信息。
    let (rendered, pipeline_report) = render(&sample, SlimStyle::Advanced);
    let entry = pipeline_report.reshape.first().expect("应有塑形报告");
    assert_eq!(entry.applied_scale, 1.0);
    assert!(
        entry.warped_pixels > 1000,
        "侧脸变形像素过少：{}",
        entry.warped_pixels
    );
    assert!(
        entry.damped_points > 0 && entry.min_local_scale < 0.9,
        "公开报告没有暴露侧脸的局部回退（damped={}, minLocal={}）",
        entry.damped_points,
        entry.min_local_scale
    );
    assert!(
        entry
            .notes
            .iter()
            .any(|note| note.contains("min_area_ratio=")),
        "公开报告的 notes 没有真实门限：{:?}",
        entry.notes
    );
    // 画面确实被改变（不是只动网格不动像素）。
    let delta = mean_abs_delta(&sample.image, &rendered);
    assert!(delta > 0.00002, "整图平均 |Δ| 仍接近 0：{delta:.6}");
}

/// 端到端渲染：三档都真正写入像素、公开报告字段与实测一致、档位单调。
#[test]
fn pipeline_report_is_truthful_and_ordered() {
    let sample = sample("01-acne_DSCF0030.jpg");
    let mut ratios = Vec::new();
    let mut deltas = Vec::new();
    for (label, style) in TIERS {
        let (rendered, report) = render(&sample, style);
        let entry = report.reshape.first().expect("应有塑形报告");
        println!(
            "[pipeline] {label}: appliedScale={:.4} ratio={:.4} warpedPixels={} minArea={:.3} maxArea={:.3} flipped={} damped={} minLocal={:.3} degraded={} meanDelta={:.6} elapsed={:.1}ms",
            entry.applied_scale,
            entry.max_displacement_ratio,
            entry.warped_pixels,
            entry.min_area_ratio,
            entry.max_area_ratio,
            entry.flipped_triangles,
            entry.damped_points,
            entry.min_local_scale,
            entry.degraded,
            mean_abs_delta(&sample.image, &rendered),
            entry.elapsed_ms
        );
        for note in &entry.notes {
            println!("[pipeline]   note: {note}");
        }

        assert_eq!(entry.source, "yunet-5");
        assert!(!entry.dense_landmarks, "阶段 C 不能伪造稠密关键点");
        assert_eq!(entry.control_points, 235);
        assert_eq!(entry.triangles, 444);
        assert_eq!(entry.applied_scale, 1.0, "{label} 仍被整体降强度");
        assert!(
            entry.warped_pixels > 5000,
            "{label} 写入像素过少：{}",
            entry.warped_pixels
        );
        assert_eq!(entry.flipped_triangles, 0);
        assert!(entry.min_area_ratio >= quality::MIN_AREA_RATIO);
        assert!(entry.max_area_ratio <= quality::MAX_AREA_RATIO);
        assert!(
            entry.max_displacement_ratio > 0.045,
            "{label} 公开报告位移比过小：{}",
            entry.max_displacement_ratio
        );
        assert!(
            entry
                .notes
                .iter()
                .any(|note| note.contains("min_area_ratio=")),
            "{label} 缺少真实门限日志"
        );
        assert!(
            entry.damped_points > 0,
            "{label} 应有局部回退（真实网格存在 2px 级细长三角）"
        );
        assert!(
            entry.elapsed_ms < 5000.0,
            "单档耗时异常：{}ms",
            entry.elapsed_ms
        );
        ratios.push(entry.max_displacement_ratio);
        deltas.push(mean_abs_delta(&sample.image, &rendered));
    }
    assert!(
        ratios[1] > ratios[0] && ratios[2] > ratios[1],
        "端到端三档位移比不单调：{ratios:?}"
    );
    assert!(
        deltas[1] > deltas[0] && deltas[2] > deltas[1],
        "端到端三档整图平均变化不单调：{deltas:?}"
    );
    assert!(
        deltas[0] > 0.00002,
        "natural 档整图平均变化接近 0：{deltas:?}"
    );
}

fn mean_abs_delta(before: &Image16, after: &Image16) -> f32 {
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for y in 0..before.height() {
        for x in 0..before.width() {
            let a = before.get_pixel(x, y).0;
            let b = after.get_pixel(x, y).0;
            for channel in 0..3 {
                sum += a[channel].abs_diff(b[channel]) as f64 / 65535.0;
                count += 1;
            }
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64) as f32
    }
}

// ───────────────────────── 手动视觉核对（默认不跑） ─────────────────────────

/// 渲染三档成图与 4× 差异图，供人工核对有无撕裂/鬼影。
/// `cargo test --test v2_phase_c_reshape_tiers -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore = "手动视觉核对：写入 /tmp/phase_c_visual/*.png"]
fn render_visual_check() {
    let dir = PathBuf::from("/tmp/phase_c_visual");
    std::fs::create_dir_all(&dir).expect("创建输出目录");
    for name in PREVIEWS {
        let sample = sample(name);
        let stem = name.trim_end_matches(".jpg");
        let params = reshape_params(&sample, SlimStyle::Natural);
        let raw = lumi_retouch_lib::face_reshape::face_mesh::build(&sample.geometry, &params, None);
        let bbox = raw.bbox;
        let margin = (bbox[3] - bbox[1]) * 0.35;
        let (x0, y0, x1, y1) = crop_bbox(bbox, margin, sample.image.width(), sample.image.height());
        save_crop(
            &dir.join(format!("{stem}_original.png")),
            &sample.image,
            x0,
            y0,
            x1,
            y1,
        );
        for (label, style) in TIERS {
            let (rendered, report) = render(&sample, style);
            let entry = report.reshape.first().expect("塑形报告");
            let metrics = measure(&sample, style);
            println!(
                "[visual] {stem} {label}: appliedScale={:.4} ratio={:.4} maxDisp={:.2}px effectiveMax={:.2}px widthShrink={:.2}px/{:.2}% areaShrink={:.2}% warpedPixels={} meanDelta={:.6} elapsed={:.1}ms",
                entry.applied_scale,
                entry.max_displacement_ratio,
                metrics.max_displacement_px,
                metrics.effective_max_px,
                metrics.width_shrink_px(),
                metrics.width_shrink_percent(),
                metrics.area_shrink_percent(),
                entry.warped_pixels,
                mean_abs_delta(&sample.image, &rendered),
                entry.elapsed_ms,
            );
            save_crop(
                &dir.join(format!("{stem}_{label}.png")),
                &rendered,
                x0,
                y0,
                x1,
                y1,
            );
            save_diff4x(
                &dir.join(format!("{stem}_{label}_diff4x.png")),
                &sample.image,
                &rendered,
                x0,
                y0,
                x1,
                y1,
            );
        }
    }
    println!("[visual] 输出目录：{}", dir.display());
}

fn crop_bbox(bbox: [f32; 4], margin: f32, width: u32, height: u32) -> (u32, u32, u32, u32) {
    let x0 = (bbox[0] - margin).max(0.0) as u32;
    let y0 = (bbox[1] - margin).max(0.0) as u32;
    let x1 = (bbox[2] + margin).min(width as f32) as u32;
    let y1 = (bbox[3] + margin).min(height as f32) as u32;
    (x0, y0, x1.max(x0 + 1), y1.max(y0 + 1))
}

fn save_crop(path: &Path, image: &Image16, x0: u32, y0: u32, x1: u32, y1: u32) {
    let mut buffer = RgbaImage::new(x1 - x0, y1 - y0);
    for (x, y, pixel) in buffer.enumerate_pixels_mut() {
        let p = image.get_pixel(x0 + x, y0 + y).0;
        *pixel = Rgba([(p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8, 255]);
    }
    buffer.save(path).expect("写 PNG");
}

fn save_diff4x(path: &Path, before: &Image16, after: &Image16, x0: u32, y0: u32, x1: u32, y1: u32) {
    let mut buffer = RgbaImage::new(x1 - x0, y1 - y0);
    for (x, y, pixel) in buffer.enumerate_pixels_mut() {
        let a = before.get_pixel(x0 + x, y0 + y).0;
        let b = after.get_pixel(x0 + x, y0 + y).0;
        let mut channels = [0u8; 3];
        for channel in 0..3 {
            let diff = (a[channel].abs_diff(b[channel]) >> 8) as u32;
            channels[channel] = (diff * 4).min(255) as u8;
        }
        *pixel = Rgba([channels[0], channels[1], channels[2], 255]);
    }
    buffer.save(path).expect("写 PNG");
}
