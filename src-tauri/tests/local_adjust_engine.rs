//! Local Adjustment Engine 集成测试（阶段 1 基础设施）。
//!
//! 验收点：局部参数只影响蒙版内像素、选区外逐像素不变、反转/羽化/不透明度
//! 行为正确、报告反映真实执行量。

use lumi_retouch_lib::ai_engine::local_adjust::{apply, LocalAdjustRequest, LocalAdjustments};
use lumi_retouch_lib::ai_engine::mask::MaskBuffer;
use lumi_retouch_lib::image_engine::buffer::{Image16, CHANNEL_MAX};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::color::luma;

fn mid_gray(width: u32, height: u32) -> Image16 {
    let mut image = Image16::new(width, height);
    let value = (CHANNEL_MAX * 0.45) as u16;
    for pixel in image.pixels_mut() {
        *pixel = image::Rgba([value, value, value, u16::MAX]);
    }
    image
}

/// 左半边蒙版的彩色图（左：暖色，右：冷色），用于检查区域隔离。
fn split_color_image(width: u32, height: u32) -> Image16 {
    let mut image = Image16::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let warm = x < width / 2;
            let pixel = if warm {
                image::Rgba([56000u16, 30000u16, 26000u16, u16::MAX])
            } else {
                image::Rgba([26000u16, 30000u16, 56000u16, u16::MAX])
            };
            image.put_pixel(x, y, pixel);
        }
    }
    image
}

fn left_half_mask(width: u32, height: u32) -> MaskBuffer {
    let mut mask = MaskBuffer::new(0, 0, width, height);
    for y in 0..height {
        for x in 0..(width / 2) {
            mask.set_local(x, y, 1.0);
        }
    }
    mask
}

fn rect_mask(width: u32, height: u32, x0: u32, y0: u32, rect_w: u32, rect_h: u32) -> MaskBuffer {
    let mut mask = MaskBuffer::new(0, 0, width, height);
    for y in y0..(y0 + rect_h).min(height) {
        for x in x0..(x0 + rect_w).min(width) {
            mask.set_local(x, y, 1.0);
        }
    }
    mask
}

fn pixel_luma(image: &Image16, x: u32, y: u32) -> f32 {
    let p = image.get_pixel(x, y).0;
    luma(
        p[0] as f32 / CHANNEL_MAX,
        p[1] as f32 / CHANNEL_MAX,
        p[2] as f32 / CHANNEL_MAX,
    )
}

#[test]
fn exposure_changes_only_inside_mask() {
    let width = 120;
    let height = 80;
    let original = mid_gray(width, height);
    let mut image = original.clone();
    let mask = rect_mask(width, height, 20, 10, 40, 30);
    let request = LocalAdjustRequest::new(
        &mask,
        LocalAdjustments {
            exposure: 40.0,
            ..LocalAdjustments::default()
        },
    );
    let report = apply(&mut image, &request, &CancelToken::default()).unwrap();
    assert!(report.applied_pixels > 0);
    assert!(report.mean_abs_delta > 0.01, "局部曝光应产生可见变化");
    assert!(report.skipped_reason.is_none());

    // 蒙版内变亮。
    let inside = pixel_luma(&image, 40, 25);
    let inside_before = pixel_luma(&original, 40, 25);
    assert!(inside > inside_before + 0.02, "蒙版内应被提亮");

    // 蒙版外逐像素完全不变。
    for y in 0..height {
        for x in 0..width {
            if (20..60).contains(&x) && (10..40).contains(&y) {
                continue;
            }
            assert_eq!(
                image.get_pixel(x, y).0[..3],
                original.get_pixel(x, y).0[..3],
                "选区外像素 (x={x}, y={y}) 被修改"
            );
        }
    }
}

#[test]
fn saturation_and_temperature_are_local() {
    let width = 100;
    let height = 60;
    let original = split_color_image(width, height);
    let mut image = original.clone();
    let mask = left_half_mask(width, height);
    let request = LocalAdjustRequest::new(
        &mask,
        LocalAdjustments {
            saturation: -80.0,
            ..LocalAdjustments::default()
        },
    );
    apply(&mut image, &request, &CancelToken::default()).unwrap();

    // 左侧（暖色）去饱和后，红蓝差缩小。
    let before = original.get_pixel(10, 30).0;
    let after = image.get_pixel(10, 30).0;
    let before_gap = (before[0] as i32 - before[2] as i32).abs();
    let after_gap = (after[0] as i32 - after[2] as i32).abs();
    assert!(after_gap < before_gap, "左侧应被去饱和");

    // 右侧不受影响。
    assert_eq!(
        image.get_pixel(90, 30).0[..3],
        original.get_pixel(90, 30).0[..3]
    );
}

#[test]
fn inverted_mask_affects_outside_only() {
    let width = 100;
    let height = 60;
    let original = mid_gray(width, height);
    let mut image = original.clone();
    let mask = rect_mask(width, height, 10, 10, 30, 30);
    let mut request = LocalAdjustRequest::new(
        &mask,
        LocalAdjustments {
            exposure: -50.0,
            ..LocalAdjustments::default()
        },
    );
    request.invert = true;
    let report = apply(&mut image, &request, &CancelToken::default()).unwrap();
    assert!(report.applied_pixels > 0);
    // 反转后：矩形内不变，外部压暗。
    assert_eq!(
        image.get_pixel(20, 20).0[..3],
        original.get_pixel(20, 20).0[..3]
    );
    assert!(pixel_luma(&image, 90, 50) < pixel_luma(&original, 90, 50) - 0.01);
}

#[test]
fn opacity_scales_effect() {
    let width = 80;
    let height = 60;
    let mask = rect_mask(width, height, 0, 0, width, height);
    let adjustments = LocalAdjustments {
        exposure: 40.0,
        ..LocalAdjustments::default()
    };

    let full = {
        let mut image = mid_gray(width, height);
        let request = LocalAdjustRequest::new(&mask, adjustments);
        apply(&mut image, &request, &CancelToken::default()).unwrap();
        pixel_luma(&image, 40, 30)
    };
    let half = {
        let mut image = mid_gray(width, height);
        let mut request = LocalAdjustRequest::new(&mask, adjustments);
        request.opacity = 0.5;
        apply(&mut image, &request, &CancelToken::default()).unwrap();
        pixel_luma(&image, 40, 30)
    };
    let base = pixel_luma(&mid_gray(width, height), 40, 30);
    assert!(full > half && half > base, "不透明度应线性缩放效果");
}

#[test]
fn feathered_mask_has_soft_edge() {
    let width = 80;
    let height = 60;
    let original = mid_gray(width, height);
    let mut image = original.clone();
    let mask = rect_mask(width, height, 20, 15, 40, 30);
    let mut request = LocalAdjustRequest::new(
        &mask,
        LocalAdjustments {
            exposure: 60.0,
            ..LocalAdjustments::default()
        },
    );
    request.feather_px = 6;
    apply(&mut image, &request, &CancelToken::default()).unwrap();

    // 硬边中心变化最大，边界内侧变化明显更小（羽化生效）。
    let center = (pixel_luma(&image, 40, 30) - pixel_luma(&original, 40, 30)).abs();
    let edge = (pixel_luma(&image, 21, 30) - pixel_luma(&original, 21, 30)).abs();
    assert!(
        center > edge * 1.5,
        "羽化边缘应比中心弱：center={center}, edge={edge}"
    );
}

#[test]
fn empty_mask_is_explicit_noop() {
    let width = 60;
    let height = 40;
    let original = mid_gray(width, height);
    let mut image = original.clone();
    let mask = MaskBuffer::new(0, 0, 1, 1); // 空蒙版
    let request = LocalAdjustRequest::new(
        &mask,
        LocalAdjustments {
            exposure: 30.0,
            ..LocalAdjustments::default()
        },
    );
    let report = apply(&mut image, &request, &CancelToken::default()).unwrap();
    assert_eq!(report.applied_pixels, 0);
    assert!(report.skipped_reason.is_some(), "跳过必须给出原因");
    assert_eq!(image.get_pixel(30, 20).0, original.get_pixel(30, 20).0);
}

#[test]
fn neutral_request_is_noop() {
    let width = 60;
    let height = 40;
    let original = mid_gray(width, height);
    let mut image = original.clone();
    let mask = rect_mask(width, height, 10, 10, 20, 20);
    let request = LocalAdjustRequest::new(&mask, LocalAdjustments::default());
    let report = apply(&mut image, &request, &CancelToken::default()).unwrap();
    assert_eq!(report.applied_pixels, 0);
    assert_eq!(report.skipped_reason, Some("参数为中性，无需处理"));
    assert_eq!(image.get_pixel(15, 15).0, original.get_pixel(15, 15).0);
}
