//! 阶段 5：局部调色图层（画笔 / 线性 / 径向 / 主体 / 背景）集成测试。
//!
//! 验证：五类选区共用同一引擎、选区外像素逐字节不变、蒙版形状正确、
//! 主体/背景在缺少主体蒙版时如实跳过、报告字段可用于 UI 展示。

use image::{ImageBuffer, Rgba};
use lumi_retouch_lib::ai_engine::local_adjust::layers::{apply_layers, build_mask};
use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::image_engine::buffer::Image16;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalLinearMask, LocalMaskKind, LocalRadialMask, MaskPoint,
    MaskStroke, SubjectMaskParams,
};
use lumi_retouch_lib::image_engine::pipeline;

const W: u32 = 320;
const H: u32 = 240;

fn flat_image() -> Image16 {
    ImageBuffer::from_fn(W, H, |_, _| Rgba([30000u16, 32000u16, 34000u16, 65535u16]))
}

fn flare(adjustments: LocalAdjustments) -> LocalAdjustments {
    let _ = adjustments;
    LocalAdjustments {
        exposure: 60.0,
        ..Default::default()
    }
}

fn mean_luma(image: &Image16, x0: u32, y0: u32, x1: u32, y1: u32) -> f32 {
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for y in y0..y1.min(image.height()) {
        for x in x0..x1.min(image.width()) {
            let p = image.get_pixel(x, y);
            sum += (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64) / 65535.0;
            count += 1;
        }
    }
    (sum / count.max(1) as f64) as f32
}

fn linear_layer(id: u64, opacity: f32) -> LocalAdjustLayer {
    LocalAdjustLayer {
        id,
        kind: LocalMaskKind::Linear,
        opacity,
        feather_px: 6,
        linear: LocalLinearMask {
            x1: 0.1,
            y1: 0.5,
            x2: 0.9,
            y2: 0.5,
        },
        adjustments: flare(LocalAdjustments::default()),
        ..Default::default()
    }
}

#[test]
fn linear_gradient_adjusts_one_side_and_protects_the_other() {
    let original = flat_image();
    let mut image = original.clone();
    let layers = [linear_layer(1, 1.0)];
    let reports = apply_layers(
        &mut image,
        &layers,
        &SubjectMaskParams::default(),
        &CancelToken::default(),
    )
    .unwrap();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].applied_pixels > 0);
    assert!(reports[0].max_delta > 0.01);

    // 起始侧（x<15%）完全不变；结束侧（x>85%）明显变亮。
    for y in 0..H {
        for x in 0..(W / 7) {
            assert_eq!(image.get_pixel(x, y), original.get_pixel(x, y));
        }
    }
    let left = mean_luma(&image, 0, 0, W / 7, H);
    let right = mean_luma(&image, W * 6 / 7, 0, W, H);
    let right_before = mean_luma(&original, W * 6 / 7, 0, W, H);
    assert!(
        right > right_before + 0.02,
        "右侧应被提亮 right={right} before={right_before}"
    );
    let _ = left;
}

#[test]
fn radial_adjustment_only_affects_center() {
    let original = flat_image();
    let mut image = original.clone();
    let mut layer = linear_layer(2, 1.0);
    layer.kind = LocalMaskKind::Radial;
    layer.feather_px = 8;
    layer.radial = LocalRadialMask {
        cx: 0.5,
        cy: 0.5,
        rx: 0.2,
        ry: 0.2,
        rotation: 0.0,
    };
    let reports = apply_layers(
        &mut image,
        &[layer],
        &SubjectMaskParams::default(),
        &CancelToken::default(),
    )
    .unwrap();
    assert!(reports[0].applied_pixels > 0);

    for (x, y) in [(2u32, 2u32), (W - 3, 2), (2, H - 3), (W - 3, H - 3)] {
        assert_eq!(
            image.get_pixel(x, y),
            original.get_pixel(x, y),
            "角落不应被径向蒙版影响"
        );
    }
    let center = mean_luma(&image, W / 2 - 8, H / 2 - 8, W / 2 + 8, H / 2 + 8);
    let center_before = mean_luma(&original, W / 2 - 8, H / 2 - 8, W / 2 + 8, H / 2 + 8);
    assert!(center > center_before + 0.05);
}

#[test]
fn brush_layer_affects_painted_region_only() {
    let original = flat_image();
    let mut image = original.clone();
    let mut layer = linear_layer(3, 1.0);
    layer.kind = LocalMaskKind::Brush;
    layer.feather_px = 1;
    layer.strokes = vec![MaskStroke {
        erase: false,
        radius: 0.06,
        points: vec![MaskPoint { x: 0.2, y: 0.5 }, MaskPoint { x: 0.35, y: 0.5 }],
    }];
    let reports = apply_layers(
        &mut image,
        &[layer],
        &SubjectMaskParams::default(),
        &CancelToken::default(),
    )
    .unwrap();
    assert!(reports[0].applied_pixels > 100);

    let painted = mean_luma(
        &image,
        (W as f32 * 0.2) as u32,
        (H as f32 * 0.45) as u32,
        (W as f32 * 0.35) as u32,
        (H as f32 * 0.55) as u32,
    );
    let painted_before = mean_luma(
        &original,
        (W as f32 * 0.2) as u32,
        (H as f32 * 0.45) as u32,
        (W as f32 * 0.35) as u32,
        (H as f32 * 0.55) as u32,
    );
    assert!(painted > painted_before + 0.03);
    assert_eq!(
        image.get_pixel(W - 2, H - 2),
        original.get_pixel(W - 2, H - 2)
    );
}

#[test]
fn subject_and_background_skip_honestly_without_subject_mask() {
    let original = flat_image();
    let mut image = original.clone();
    let mut subject = linear_layer(4, 1.0);
    subject.kind = LocalMaskKind::Subject;
    let mut background = linear_layer(5, 1.0);
    background.kind = LocalMaskKind::Background;
    let reports = apply_layers(
        &mut image,
        &[subject, background],
        &SubjectMaskParams::default(),
        &CancelToken::default(),
    )
    .unwrap();
    assert_eq!(reports.len(), 2);
    for report in &reports {
        assert!(report.skipped_reason.is_some(), "{:?}", report);
        assert!(report.skipped_reason.unwrap().contains("主体蒙版"));
        assert_eq!(report.applied_pixels, 0);
    }
    // 跳过时图像必须逐字节不变（不允许偷换成整图调色）。
    assert_eq!(image.as_raw(), original.as_raw());
}

#[test]
fn opacity_scales_the_effect() {
    let original = flat_image();
    let mut full = original.clone();
    let mut half = original.clone();
    let _ = apply_layers(
        &mut full,
        &[linear_layer(6, 1.0)],
        &SubjectMaskParams::default(),
        &CancelToken::default(),
    )
    .unwrap();
    let _ = apply_layers(
        &mut half,
        &[linear_layer(7, 0.5)],
        &SubjectMaskParams::default(),
        &CancelToken::default(),
    )
    .unwrap();
    let full_luma = mean_luma(&full, 0, 0, W, H);
    let half_luma = mean_luma(&half, 0, 0, W, H);
    let base_luma = mean_luma(&original, 0, 0, W, H);
    assert!(full_luma > half_luma);
    assert!(half_luma > base_luma);
    let full_gain = full_luma - base_luma;
    let half_gain = half_luma - base_luma;
    assert!(
        (half_gain / full_gain - 0.5).abs() < 0.12,
        "half/full ratio = {}",
        half_gain / full_gain
    );
}

#[test]
fn pipeline_reports_and_serializes_camel_case() {
    let image = flat_image();
    let params = EditParams {
        local_adjust_layers: vec![linear_layer(8, 1.0)],
        ..Default::default()
    };
    let (rendered, report) = pipeline::render_with_report(
        &image,
        &params,
        &[],
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(report.local_adjust.len(), 1);
    assert_eq!(report.local_adjust[0].kind, "linear");
    assert!(rendered.get_pixel(0, 0)[0] == image.get_pixel(0, 0)[0]);
    let json = serde_json::to_string(&report.local_adjust[0]).unwrap();
    assert!(json.contains("layerId"), "{json}");
    assert!(json.contains("appliedPixels"), "{json}");
}

#[test]
fn neutral_params_keep_pixels_identical() {
    let image = flat_image();
    let params = EditParams {
        local_adjust_layers: vec![LocalAdjustLayer {
            id: 9,
            ..Default::default()
        }],
        ..Default::default()
    };
    let (rendered, report) = pipeline::render_with_report(
        &image,
        &params,
        &[],
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();
    assert!(report.local_adjust.is_empty());
    assert_eq!(rendered.as_raw(), image.as_raw());
}

#[test]
fn brush_feather_scales_with_resolution() {
    // 同一套归一化笔触 + feather=6（1600px 口径）在两种分辨率下应得到
    // 「相对宽度相同」的软边，而不是 4 倍差距 —— 否则预览看着自然、导出变硬。
    let layer = LocalAdjustLayer {
        id: 1,
        kind: LocalMaskKind::Brush,
        enabled: true,
        feather_px: 6,
        strokes: vec![MaskStroke {
            erase: false,
            radius: 0.08,
            points: vec![MaskPoint { x: 0.5, y: 0.2 }, MaskPoint { x: 0.5, y: 0.8 }],
        }],
        ..Default::default()
    };
    let subject = SubjectMaskParams::default();

    let band = |width: u32, height: u32| -> f32 {
        let image: Image16 = ImageBuffer::from_fn(width, height, |_, _| {
            Rgba([30000u16, 32000u16, 34000u16, 65535u16])
        });
        let mask = build_mask(&image, &layer, &subject).expect("构建画笔蒙版失败");
        // 取穿过笔触中心的一行，统计过渡带像素数（0.05 < alpha < 0.95）。
        let y = height / 2;
        let mut count = 0u32;
        for x in 0..width {
            let alpha = mask.at(x as i32, y as i32);
            if alpha > 0.05 && alpha < 0.95 {
                count += 1;
            }
        }
        count as f32
    };

    let small = band(800, 600);
    let large = band(3200, 2400);
    assert!(small > 0.0, "小图过渡带不应为空：{small}");
    let ratio = large / small;
    assert!(
        (ratio - 4.0).abs() < 1.6,
        "羽化应随分辨率等比放大：800px 过渡带={small}px，3200px 过渡带={large}px，ratio={ratio}"
    );
}

#[test]
fn zero_feather_layer_is_hard_edged_but_still_applies() {
    let layer = LocalAdjustLayer {
        id: 2,
        kind: LocalMaskKind::Brush,
        enabled: true,
        feather_px: 0,
        strokes: vec![MaskStroke {
            erase: false,
            radius: 0.1,
            points: vec![MaskPoint { x: 0.5, y: 0.5 }],
        }],
        adjustments: LocalAdjustments {
            exposure: 30.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut image = flat_image();
    let before = image.clone();
    let outcome = apply_layers(
        &mut image,
        &[layer],
        &SubjectMaskParams::default(),
        &CancelToken::default(),
    )
    .expect("apply_layers");
    assert!(outcome.iter().any(|entry| entry.applied_pixels > 0));
    let changed = before
        .pixels()
        .zip(image.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert!(changed > 0, "feather=0 时图层仍应真实生效");
}
