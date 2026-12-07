//! 局部调色「主体 / 背景」真实可用性验证：本地手动主体选区 → 主体/背景两类图层。
//!
//! 任务书 ⑨ 要求「画笔、线性、径向、主体、背景」。主体/背景依赖本地手动主体选区，
//! 本测试用与 UI 相同的数据结构（笔触 → SubjectMaskParams）验证：
//! 主体图层只改主体内像素、背景图层只改主体外像素（远离羽化边界的区域逐字节不变），
//! 没有主体选区时如实跳过并给出原因。

use image::{ImageBuffer, Rgba};
use lumi_retouch_lib::ai_engine::local_adjust::layers::apply_layers;
use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::ai_engine::segmentation;
use lumi_retouch_lib::image_engine::buffer::Image16;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{
    LocalAdjustLayer, LocalMaskKind, MaskPoint, SubjectMaskParams, SubjectMaskStroke,
    SubjectMaskStrokeKind,
};

const W: u32 = 320;
const H: u32 = 240;

// 笔触：x = 0.25（80px）、半径 0.12（约 38px）→ 主体约覆盖 x∈[42,118]，两侧都有干净区域。
fn subject_strokes() -> Vec<SubjectMaskStroke> {
    vec![SubjectMaskStroke {
        kind: SubjectMaskStrokeKind::Paint,
        radius: 0.12,
        hardness: 95.0,
        strength: 100.0,
        points: vec![
            MaskPoint { x: 0.25, y: 0.15 },
            MaskPoint { x: 0.25, y: 0.50 },
            MaskPoint { x: 0.25, y: 0.85 },
        ],
    }]
}

fn subject_mask(with_strokes: bool) -> SubjectMaskParams {
    SubjectMaskParams {
        enabled: with_strokes,
        feather: 0.0,
        strokes: if with_strokes {
            subject_strokes()
        } else {
            Vec::new()
        },
        ..Default::default()
    }
}

fn two_tone_image() -> Image16 {
    ImageBuffer::from_fn(W, H, |x, _| {
        if x < W / 2 {
            Rgba([24000u16, 26000u16, 28000u16, 65535u16])
        } else {
            Rgba([42000u16, 44000u16, 46000u16, 65535u16])
        }
    })
}

fn mean_luma(image: &Image16, x0: u32, y0: u32, x1: u32, y1: u32) -> f64 {
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for y in y0..y1.min(image.height()) {
        for x in x0..x1.min(image.width()) {
            let p = image.get_pixel(x, y);
            sum += (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64) / 65535.0;
            count += 1;
        }
    }
    sum / count.max(1) as f64
}

fn layer(kind: LocalMaskKind, exposure: f32) -> LocalAdjustLayer {
    LocalAdjustLayer {
        id: 1,
        kind,
        opacity: 1.0,
        feather_px: 0,
        adjustments: LocalAdjustments {
            exposure,
            ..Default::default()
        },
        ..Default::default()
    }
}

// 远离羽化边界的三块采样区：主体内部 / 左侧外部 / 右侧外部。
const INNER: (u32, u32, u32, u32) = (55, 20, 105, 220);
const OUTER_LEFT: (u32, u32, u32, u32) = (0, 0, 30, 240);
const OUTER_RIGHT: (u32, u32, u32, u32) = (190, 0, 320, 240);

#[test]
fn subject_mask_covers_expected_region() {
    let mask = segmentation::build_subject_mask(&two_tone_image(), &subject_mask(true));
    let mut inner = 0u32;
    let mut outer = 0u32;
    for y in 0..H {
        for x in 0..W {
            let a = mask.alpha[(y * W + x) as usize];
            if a > 0.9 {
                if x > 42 && x < 118 {
                    inner += 1;
                } else {
                    outer += 1;
                }
            }
        }
    }
    assert!(inner > 5000, "主体内部应有实心选区，实得 {inner}");
    assert!(outer < 2000, "主体选区不应大面积溢出，实得 {outer}");
}

#[test]
fn subject_layer_only_changes_subject_pixels() {
    let mask_params = subject_mask(true);
    let mut image = two_tone_image();
    let before_inner = mean_luma(&image, INNER.0, INNER.1, INNER.2, INNER.3);
    let before_left = mean_luma(
        &image,
        OUTER_LEFT.0,
        OUTER_LEFT.1,
        OUTER_LEFT.2,
        OUTER_LEFT.3,
    );
    let before_right = mean_luma(
        &image,
        OUTER_RIGHT.0,
        OUTER_RIGHT.1,
        OUTER_RIGHT.2,
        OUTER_RIGHT.3,
    );

    let reports = apply_layers(
        &mut image,
        &[layer(LocalMaskKind::Subject, 50.0)],
        &mask_params,
        &CancelToken::default(),
    )
    .expect("主体图层应执行成功");
    assert!(reports[0].applied_pixels > 0, "主体图层应实际改像素");
    assert!(reports[0].skipped_reason.is_none());

    let after_inner = mean_luma(&image, INNER.0, INNER.1, INNER.2, INNER.3);
    let after_left = mean_luma(
        &image,
        OUTER_LEFT.0,
        OUTER_LEFT.1,
        OUTER_LEFT.2,
        OUTER_LEFT.3,
    );
    let after_right = mean_luma(
        &image,
        OUTER_RIGHT.0,
        OUTER_RIGHT.1,
        OUTER_RIGHT.2,
        OUTER_RIGHT.3,
    );
    assert!(
        (after_inner - before_inner).abs() > 0.02,
        "主体内部应被提亮：{before_inner:.4} → {after_inner:.4}"
    );
    assert!(
        (after_left - before_left).abs() < 1e-6,
        "主体外左侧必须逐字节不变"
    );
    assert!(
        (after_right - before_right).abs() < 1e-6,
        "主体外右侧必须逐字节不变"
    );
}

#[test]
fn background_layer_only_changes_outside_subject() {
    let mask_params = subject_mask(true);
    let mut image = two_tone_image();
    let before_inner = mean_luma(&image, INNER.0, INNER.1, INNER.2, INNER.3);
    let before_left = mean_luma(
        &image,
        OUTER_LEFT.0,
        OUTER_LEFT.1,
        OUTER_LEFT.2,
        OUTER_LEFT.3,
    );
    let before_right = mean_luma(
        &image,
        OUTER_RIGHT.0,
        OUTER_RIGHT.1,
        OUTER_RIGHT.2,
        OUTER_RIGHT.3,
    );

    let reports = apply_layers(
        &mut image,
        &[layer(LocalMaskKind::Background, -50.0)],
        &mask_params,
        &CancelToken::default(),
    )
    .expect("背景图层应执行成功");
    assert!(reports[0].applied_pixels > 0, "背景图层应实际改像素");
    assert!(reports[0].skipped_reason.is_none());

    let after_inner = mean_luma(&image, INNER.0, INNER.1, INNER.2, INNER.3);
    let after_left = mean_luma(
        &image,
        OUTER_LEFT.0,
        OUTER_LEFT.1,
        OUTER_LEFT.2,
        OUTER_LEFT.3,
    );
    let after_right = mean_luma(
        &image,
        OUTER_RIGHT.0,
        OUTER_RIGHT.1,
        OUTER_RIGHT.2,
        OUTER_RIGHT.3,
    );
    assert!(
        (after_left - before_left).abs() > 0.02,
        "背景左侧应被压暗：{before_left:.4} → {after_left:.4}"
    );
    assert!(
        (after_right - before_right).abs() > 0.02,
        "背景右侧应被压暗：{before_right:.4} → {after_right:.4}"
    );
    assert!(
        (after_inner - before_inner).abs() < 1e-6,
        "主体内部必须不受背景图层影响：{before_inner:.6} → {after_inner:.6}"
    );
}

#[test]
fn subject_layer_without_mask_reports_honest_reason() {
    let mut image = two_tone_image();
    let reports = apply_layers(
        &mut image,
        &[layer(LocalMaskKind::Subject, 50.0)],
        &subject_mask(false),
        &CancelToken::default(),
    )
    .expect("单图层失败不应中断整体流程");
    assert_eq!(reports[0].applied_pixels, 0);
    let reason = reports[0].skipped_reason.expect("必须给出跳过原因");
    assert!(reason.contains("主体选区不可用"), "实际原因：{reason}");
    assert_eq!(
        image.as_raw(),
        two_tone_image().as_raw(),
        "跳过时图像不能被改动"
    );
}

#[test]
fn background_layer_without_mask_reports_honest_reason() {
    let mut image = two_tone_image();
    let reports = apply_layers(
        &mut image,
        &[layer(LocalMaskKind::Background, -50.0)],
        &subject_mask(false),
        &CancelToken::default(),
    )
    .expect("单图层失败不应中断整体流程");
    assert_eq!(reports[0].applied_pixels, 0);
    let reason = reports[0].skipped_reason.expect("必须给出跳过原因");
    assert!(reason.contains("背景选区不可用"), "实际原因：{reason}");
    assert_eq!(
        image.as_raw(),
        two_tone_image().as_raw(),
        "跳过时图像不能被改动"
    );
}
