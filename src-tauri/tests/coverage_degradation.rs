//! 覆盖率置信度降级：侧脸/遮挡（皮肤蒙版覆盖率低）时按比例降低处理量，并如实报告。
//!
//! 这是可解释的保守降级，不是「检测到侧脸就跳过」：覆盖率高时行为与之前完全一致
//! （scale=1.0），只有 ROI 内皮肤占比明显偏低时才降权。

use image::Rgba;
use lumi_retouch_lib::ai_engine::face_frame::FaceGeometry;
use lumi_retouch_lib::ai_engine::retouch::{
    apply_face_retouch, coverage_scale, degraded_beauty, FaceRetouchReport, SKIN_COVERAGE_HEALTHY,
    SKIN_COVERAGE_MIN_SCALE,
};
use lumi_retouch_lib::ai_engine::skin_segmentation::SkinMask;
use lumi_retouch_lib::image_engine::buffer::{Image16, CHANNEL_MAX};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::BeautyParams;

fn geometry(width: u32, height: u32) -> FaceGeometry {
    let eye_distance = width as f32 * 0.18;
    let origin = (width as f32 * 0.5, height as f32 * 0.42);
    FaceGeometry {
        id: 0,
        width,
        height,
        origin,
        axis_x: (1.0, 0.0),
        axis_y: (0.0, 1.0),
        eye_distance,
        eyes: [
            (origin.0 - eye_distance * 0.5, origin.1),
            (origin.0 + eye_distance * 0.5, origin.1),
        ],
        nose: (origin.0, origin.1 + eye_distance * 0.9),
        mouth: [
            (
                origin.0 - eye_distance * 0.4,
                origin.1 + eye_distance * 1.45,
            ),
            (
                origin.0 + eye_distance * 0.4,
                origin.1 + eye_distance * 1.45,
            ),
        ],
    }
}

/// 皮肤底色 + 一块 2×2 高频噪声，确保磨皮有可测量的变化。
fn scene() -> Image16 {
    let (w, h) = (320u32, 320u32);
    let mut image = Image16::from_pixel(w, h, Rgba([0, 0, 0, CHANNEL_MAX as u16]));
    for y in 0..h {
        for x in 0..w {
            let base = 0.62 + 0.10 * (x as f32 / w as f32) + 0.05 * (y as f32 / h as f32);
            let cell = ((x / 2) ^ (y / 2)) & 1;
            let jitter = if (120..160).contains(&x) && (120..160).contains(&y) {
                if cell == 0 {
                    0.030
                } else {
                    -0.030
                }
            } else {
                0.0
            };
            let value = (base + jitter).clamp(0.0, 1.0);
            let c = (value * CHANNEL_MAX).round() as u16;
            image.put_pixel(
                x,
                y,
                Rgba([
                    c,
                    (c as f32 * 0.96) as u16,
                    (c as f32 * 0.92) as u16,
                    CHANNEL_MAX as u16,
                ]),
            );
        }
    }
    image
}

fn mask_roi(block_only: bool) -> SkinMask {
    let (x0, y0, size) = (90i32, 90i32, 140u32);
    let mut alpha = vec![0.0f32; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let inside_block =
                (120..160).contains(&(x0 as u32 + x)) && (120..160).contains(&(y0 as u32 + y));
            let value = if block_only {
                if inside_block {
                    1.0
                } else {
                    0.0
                }
            } else {
                1.0
            };
            alpha[(y * size + x) as usize] = value;
        }
    }
    SkinMask {
        x0,
        y0,
        width: size,
        height: size,
        alpha,
    }
}

fn beauty() -> BeautyParams {
    BeautyParams {
        skin_smooth: 70.0,
        texture: 55.0,
        detail: 28.0,
        blemish: 40.0,
        spots: 20.0,
        ..Default::default()
    }
}

fn luma(image: &Image16, x: u32, y: u32) -> f32 {
    let p = image.get_pixel(x, y).0;
    (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / CHANNEL_MAX
}

fn run(image: &mut Image16, mask: &SkinMask) -> FaceRetouchReport {
    apply_face_retouch(
        image,
        mask,
        &geometry(320, 320),
        &beauty(),
        0.0,
        &[],
        0.0,
        0.0,
        &CancelToken::default(),
    )
    .expect("apply_face_retouch")
}

#[test]
fn coverage_scale_maps_low_coverage_to_conservative_strength() {
    assert_eq!(coverage_scale(SKIN_COVERAGE_HEALTHY), 1.0);
    assert_eq!(coverage_scale(0.6), 1.0);
    let zero = coverage_scale(0.0);
    assert!(
        (zero - SKIN_COVERAGE_MIN_SCALE).abs() < 1e-6,
        "覆盖率为 0 时应取最低比例，实际 {zero}"
    );
    let mid = coverage_scale(SKIN_COVERAGE_HEALTHY * 0.5);
    assert!((mid - (SKIN_COVERAGE_MIN_SCALE + (1.0 - SKIN_COVERAGE_MIN_SCALE) * 0.5)).abs() < 1e-6);
    assert!(coverage_scale(f32::NAN) >= SKIN_COVERAGE_MIN_SCALE);
}

#[test]
fn degraded_beauty_scales_processing_but_keeps_protection() {
    let base = beauty();
    let scaled = degraded_beauty(&base, 0.6);
    assert!((scaled.skin_smooth - 42.0).abs() < 1e-4);
    assert!((scaled.blemish - 24.0).abs() < 1e-4);
    // 保护参数不降：texture/detail 越大越保守。
    assert_eq!(scaled.texture, base.texture);
    assert_eq!(scaled.detail, base.detail);
    // scale=1 时原样返回（高覆盖率行为不变）。
    assert_eq!(degraded_beauty(&base, 1.0), base);
}

#[test]
fn low_coverage_face_is_processed_less_and_reports_reason() {
    let original = scene();

    let mut full_image = original.clone();
    let full = run(&mut full_image, &mask_roi(false));
    let mut low_image = original.clone();
    let low = run(&mut low_image, &mask_roi(true));

    assert!((full.coverage_scale - 1.0).abs() < 1e-6, "全覆盖不应降级");
    assert!(low.coverage_scale < full.coverage_scale, "低覆盖必须降级");
    assert!(
        low.notes
            .iter()
            .any(|note| note.contains("皮肤区域占比较低")),
        "低覆盖必须在报告里如实说明，实际 notes={:?}",
        low.notes
    );
    assert!(!full
        .notes
        .iter()
        .any(|note| note.contains("皮肤区域占比较低")));

    // 在两者都覆盖的 40×40 噪声块上比较实际处理量：降级后变化必须更小。
    let (mut full_delta, mut low_delta) = (0.0f64, 0.0f64);
    for y in 120..160 {
        for x in 120..160 {
            full_delta += (luma(&full_image, x, y) - luma(&original, x, y)).abs() as f64;
            low_delta += (luma(&low_image, x, y) - luma(&original, x, y)).abs() as f64;
        }
    }
    assert!(full_delta > 0.0, "完整覆盖率下应处理噪声区");
    assert!(
        low_delta < full_delta * 0.9,
        "低覆盖降级后处理量应明显更小：full={full_delta} low={low_delta}"
    );

    // 蒙版外像素必须逐像素不变（降级不能变成「大面积处理」）。
    for y in 0..320u32 {
        for x in 0..320u32 {
            let covered = (90..230).contains(&x) && (90..230).contains(&y);
            if covered {
                continue;
            }
            let f = full_image.get_pixel(x, y).0;
            let l = low_image.get_pixel(x, y).0;
            let o = original.get_pixel(x, y).0;
            assert_eq!(f, o, "full 修改了 ROI 外像素 ({x},{y})");
            assert_eq!(l, o, "low 修改了 ROI 外像素 ({x},{y})");
        }
    }
}
