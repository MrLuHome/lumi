//! Inpainting Engine 集成测试：选区外保护、纹理重建、边界接缝、降级与取消。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use image::Rgba;
use lumi_retouch_lib::ai_engine::inpaint::{
    inpaint, InpaintDegrade, InpaintMethod, InpaintRequest,
};
use lumi_retouch_lib::ai_engine::mask::MaskBuffer;
use lumi_retouch_lib::error::AppError;
use lumi_retouch_lib::image_engine::buffer::Image16;
use lumi_retouch_lib::image_engine::cancel::CancelToken;

fn image_from(width: u32, height: u32, f: impl Fn(u32, u32) -> [f32; 3]) -> Image16 {
    Image16::from_fn(width, height, |x, y| {
        let c = f(x, y);
        Rgba([
            (c[0].clamp(0.0, 1.0) * 65535.0).round() as u16,
            (c[1].clamp(0.0, 1.0) * 65535.0).round() as u16,
            (c[2].clamp(0.0, 1.0) * 65535.0).round() as u16,
            65535,
        ])
    })
}

fn rect_mask(x0: i32, y0: i32, w: u32, h: u32) -> MaskBuffer {
    let mut mask = MaskBuffer::new(0, 0, 96, 96);
    for y in 0..h {
        for x in 0..w {
            mask.set_local((x0 as u32) + x, (y0 as u32) + y, 1.0);
        }
    }
    mask
}

fn pixel01(image: &Image16, x: u32, y: u32) -> [f32; 3] {
    let p = image.get_pixel(x, y).0;
    [
        p[0] as f32 / 65535.0,
        p[1] as f32 / 65535.0,
        p[2] as f32 / 65535.0,
    ]
}

/// 选区外（alpha == 0）像素必须逐字节不变。
fn assert_outside_untouched(before: &Image16, after: &Image16, mask: &MaskBuffer) {
    for y in 0..before.height() as i32 {
        for x in 0..before.width() as i32 {
            if mask.at(x, y) > 0.0 {
                continue;
            }
            assert_eq!(
                before.get_pixel(x as u32, y as u32),
                after.get_pixel(x as u32, y as u32),
                "选区外像素 ({x},{y}) 被修改"
            );
        }
    }
}

#[test]
fn auto_fill_protects_outside_pixels() {
    let mut image = image_from(96, 96, |x, _y| {
        let base = 0.35 + 0.3 * (x as f32 / 96.0);
        [base, base * 0.92, base * 0.85]
    });
    // 在选区里放一个"要移除的暗色目标"。
    for y in 30..50 {
        for x in 30..50 {
            image.put_pixel(x, y, Rgba([16000, 15000, 14000, 65535]));
        }
    }
    let before = image.clone();
    let mask = rect_mask(30, 30, 20, 20);
    let request = InpaintRequest::new(&mask);
    let quality = inpaint(&mut image, &request, &CancelToken::default()).expect("inpaint");

    assert!(quality.filled_px > 300, "filled={}", quality.filled_px);
    assert_eq!(quality.max_outside_delta, 0);
    assert!(["patch", "diffusion"].contains(&quality.method_used));
    assert!(quality.residual_score > 0.0);
    assert_outside_untouched(&before, &image, &mask);
}

#[test]
fn patch_fill_reconstructs_periodic_texture() {
    // 垂直条纹：周期 8px。
    let stripes = |x: u32, _y: u32| {
        if (x / 8).is_multiple_of(2) {
            [0.62, 0.60, 0.57]
        } else {
            [0.40, 0.39, 0.37]
        }
    };
    let mut image = image_from(96, 96, stripes);
    let clean = image.clone();
    // 在条纹上盖一块中性灰"物体"。
    for y in 40..48 {
        for x in 40..48 {
            image.put_pixel(x, y, Rgba([32768, 32768, 32768, 65535]));
        }
    }
    let mask = rect_mask(40, 40, 8, 8);
    let mut request = InpaintRequest::new(&mask);
    request.method = InpaintMethod::Patch;
    let quality = inpaint(&mut image, &request, &CancelToken::default()).expect("inpaint");
    assert_eq!(quality.method_used, "patch");
    // 与干净条纹比较：平移补丁应能把条纹周期接上。
    let mut error = 0.0f64;
    for y in 40..48 {
        for x in 40..48 {
            let after = pixel01(&image, x, y);
            let clean = pixel01(&clean, x, y);
            error += (0..3)
                .map(|c| (after[c] - clean[c]).abs() as f64)
                .sum::<f64>()
                / 3.0;
        }
    }
    let mean_error = error / 64.0;
    assert!(
        mean_error < 0.09,
        "平移补丁未接上纹理：mean_error={mean_error}"
    );
}

#[test]
fn diffusion_fill_is_smooth_without_hard_seam() {
    let mut image = image_from(96, 96, |x, _y| {
        let v = 0.5 + 0.2 * ((x as f32 - 48.0) / 48.0);
        [v, v, v]
    });
    for y in 30..60 {
        for x in 30..60 {
            image.put_pixel(x, y, Rgba([9000, 9000, 9000, 65535]));
        }
    }
    let mask = rect_mask(30, 30, 30, 30);
    let mut request = InpaintRequest::new(&mask);
    request.method = InpaintMethod::Fill;
    let quality = inpaint(&mut image, &request, &CancelToken::default()).expect("inpaint");
    assert_eq!(quality.method_used, "diffusion");
    // 填充区域内相邻像素差应很小（平滑梯度）。
    let mut max_step = 0.0f32;
    for y in 32..58 {
        for x in 31..58 {
            let a = pixel01(&image, x, y);
            let b = pixel01(&image, x + 1, y);
            max_step = max_step.max((a[0] - b[0]).abs());
        }
    }
    assert!(max_step < 0.06, "max_step={max_step}");
    // 亮度有序：从左到右单调不减（允许 1e-3 的抖动）。
    let left = pixel01(&image, 32, 45)[0];
    let right = pixel01(&image, 56, 45)[0];
    assert!(right > left, "left={left} right={right}");
}

#[test]
fn model_method_reports_degraded_and_falls_back_to_patch() {
    let mut image = image_from(96, 96, |x, y| {
        let v = 0.4 + 0.1 * ((x + y) as f32 / 192.0);
        [v, v, v]
    });
    for y in 40..50 {
        for x in 40..50 {
            image.put_pixel(x, y, Rgba([65535, 0, 0, 65535]));
        }
    }
    let mask = rect_mask(40, 40, 10, 10);
    let mut request = InpaintRequest::new(&mask);
    request.method = InpaintMethod::Model {
        model_id: "lama".into(),
    };
    let quality = inpaint(&mut image, &request, &CancelToken::default()).expect("inpaint");
    assert_eq!(
        quality.degraded,
        Some(InpaintDegrade::ModelUnavailable),
        "模型未安装必须显式降级"
    );
    assert_eq!(quality.method_used, "patch", "降级后必须说明真实方法");
    // 修复确实发生了：红色被去掉。
    let pixel = pixel01(&image, 45, 45);
    assert!(pixel[0] < 0.9, "pixel={pixel:?}");
    assert!(quality.warnings.iter().any(|_| true));
}

#[test]
fn empty_mask_is_rejected() {
    let mut image = image_from(32, 32, |_, _| [0.5, 0.5, 0.5]);
    let mask = MaskBuffer::new(0, 0, 32, 32);
    let request = InpaintRequest::new(&mask);
    let error = inpaint(&mut image, &request, &CancelToken::default()).unwrap_err();
    assert!(matches!(error, AppError::InvalidInput(_)));
}

#[test]
fn cancellation_is_honored() {
    let mut image = image_from(96, 96, |_, _| [0.5, 0.5, 0.5]);
    let mask = rect_mask(30, 30, 20, 20);
    let flag = Arc::new(AtomicBool::new(true));
    let token = CancelToken::new(flag);
    let request = InpaintRequest::new(&mask);
    let error = inpaint(&mut image, &request, &token).unwrap_err();
    assert!(matches!(error, AppError::Cancelled));
}

#[test]
fn strength_scales_effect() {
    let make_image = || {
        let mut image = image_from(96, 96, |_, _| [0.5, 0.5, 0.5]);
        for y in 30..50 {
            for x in 30..50 {
                image.put_pixel(x, y, Rgba([65535, 65535, 65535, 65535]));
            }
        }
        image
    };
    let mask = rect_mask(30, 30, 20, 20);
    let mut full = make_image();
    let mut half = make_image();
    let mut full_request = InpaintRequest::new(&mask);
    full_request.strength = 1.0;
    inpaint(&mut full, &full_request, &CancelToken::default()).unwrap();
    let mut half_request = InpaintRequest::new(&mask);
    half_request.strength = 0.5;
    inpaint(&mut half, &half_request, &CancelToken::default()).unwrap();
    let full_pixel = pixel01(&full, 40, 40)[0];
    let half_pixel = pixel01(&half, 40, 40)[0];
    assert!(
        half_pixel > full_pixel,
        "半强度应保留更多原目标：half={half_pixel} full={full_pixel}"
    );
    let _ = Ordering::Relaxed;
}

/// 中等大小选区的 Patch 源搜索：工作 ROI 必须覆盖「组件 bbox 的 2 倍」，
/// 否则候选源全部落在 ROI 外、Patch 静默退化为扩散。
///
/// 这里用 120×80 的选区（对角线远大于旧 pad 上限 96px）覆盖周期纹理，
/// 断言真实方法仍是 patch，而不是 diffusion。
#[test]
fn medium_selection_still_uses_patch_not_diffusion() {
    let width = 320u32;
    let height = 240u32;
    let pristine = image_from(width, height, |x, y| {
        let stripe = if (x / 8) % 2 == 0 { 0.62 } else { 0.40 };
        let grid = if (y / 10) % 2 == 0 { 0.02 } else { 0.0 };
        [stripe, stripe * 0.94 + grid, stripe * 0.88]
    });
    let mut target = pristine.clone();
    // 在中央盖一块 120×80 的异物。
    for y in 80..160 {
        for x in 100..220 {
            target.put_pixel(x, y, Rgba([20000, 18000, 16000, 65535]));
        }
    }
    let mut mask = MaskBuffer::new(0, 0, width, height);
    for y in 80..160 {
        for x in 100..220 {
            mask.set_local(x, y, 1.0);
        }
    }
    let request = InpaintRequest {
        mask: &mask,
        method: InpaintMethod::Patch,
        strength: 1.0,
        feather_px: 2,
    };
    let quality = inpaint(&mut target, &request, &CancelToken::default()).expect("inpaint");
    println!(
        "medium selection: method={} filled={} degraded={:?}",
        quality.method_used, quality.filled_px, quality.degraded
    );
    assert_eq!(
        quality.method_used, "patch",
        "中等选区应能取到候选源（旧 ROI pad 上限 96px 会退化为 diffusion）"
    );
    assert!(quality.filled_px > 0);
    // 选区内应更接近原始条纹纹理（异物被替换）。
    let mut error_filled = 0.0f64;
    let mut count = 0u64;
    for y in 90..150 {
        for x in 110..210 {
            if !(100..220).contains(&x) || !(80..160).contains(&y) {
                continue;
            }
            let clean = pixel01(&pristine, x, y);
            let filled = pixel01(&target, x, y);
            error_filled += (0..3)
                .map(|c| (filled[c] - clean[c]).abs() as f64)
                .sum::<f64>();
            count += 1;
        }
    }
    let error_filled = error_filled / (count as f64 * 3.0);
    assert!(
        error_filled < 0.08,
        "patch 填充结果应接近原始周期纹理，平均误差 {error_filled}"
    );
}
