//! Render Pipeline 一致性测试（阶段 1 基础设施）。
//!
//! 验收点：
//! 1. 分辨率相同、参数相同时，预览目标与导出目标逐字节一致（同一渲染函数）；
//! 2. 只含「像素无关」调色参数时，预览路径（先缩图再渲染）与导出路径
//!    （全分辨率渲染再缩图）在缩放到同一尺寸后差异很小；
//! 3. 目标策略的工作尺寸与 `buffer::fit_within` 完全一致。

use lumi_retouch_lib::image_engine::buffer::{resize, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::EditParams;
use lumi_retouch_lib::image_engine::render_target::{render_for_target, RenderTarget};

/// 彩色渐变 + 局部亮斑，避免纯色图掩盖重采样误差。
fn gradient_image(width: u32, height: u32) -> Image16 {
    let mut image = Image16::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let u = x as f32 / width as f32;
            let v = y as f32 / height as f32;
            let spot = if (u - 0.35).abs() < 0.12 && (v - 0.4).abs() < 0.15 {
                0.25
            } else {
                0.0
            };
            let pixel = image::Rgba([
                ((0.15 + u * 0.6 + spot) * 65535.0) as u16,
                ((0.2 + v * 0.5 + spot * 0.5) * 65535.0) as u16,
                ((0.35 + (1.0 - u) * 0.4) * 65535.0) as u16,
                u16::MAX,
            ]);
            image.put_pixel(x, y, pixel);
        }
    }
    image
}

fn pixel_independent_params() -> EditParams {
    EditParams {
        exposure: 18.0,
        contrast: 12.0,
        highlights: -8.0,
        shadows: 10.0,
        saturation: -15.0,
        temperature: 22.0,
        tint: -6.0,
        ..EditParams::default()
    }
}

fn mean_abs_delta(a: &Image16, b: &Image16) -> f32 {
    assert_eq!(a.dimensions(), b.dimensions());
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        for channel in 0..3 {
            sum += ((pa.0[channel] as f32 - pb.0[channel] as f32) / 65535.0).abs() as f64;
            count += 1;
        }
    }
    (sum / count as f64) as f32
}

fn render(image: &Image16, params: &EditParams, target: RenderTarget) -> Image16 {
    let cancel = CancelToken::default();
    render_for_target(image, params, &[], target, &cancel, &mut |_, _| {})
        .expect("render should succeed")
        .image
}

#[test]
fn preview_and_export_are_identical_at_same_resolution() {
    let image = gradient_image(320, 240);
    let params = pixel_independent_params();
    let preview = render(&image, &params, RenderTarget::preview(640)); // 640 > 320，不缩小
    let export = render(&image, &params, RenderTarget::Export);
    assert_eq!(preview.dimensions(), image.dimensions());
    assert_eq!(
        preview.as_raw(),
        export.as_raw(),
        "分辨率相同时预览与导出必须逐像素一致"
    );
}

#[test]
fn preview_render_matches_downscaled_export() {
    let image = gradient_image(800, 600);
    let params = pixel_independent_params();
    let export = render(&image, &params, RenderTarget::Export);

    let preview_outcome = {
        let cancel = CancelToken::default();
        render_for_target(
            &image,
            &params,
            &[],
            RenderTarget::preview(400),
            &cancel,
            &mut |_, _| {},
        )
        .unwrap()
    };
    assert_eq!(preview_outcome.image.dimensions(), (400, 300));
    // 把预览结果放大回全分辨率，再与导出结果比较。
    let preview_upscaled = resize(&preview_outcome.image, 800, 600);
    let export_downscaled_back = export;
    let delta = mean_abs_delta(&preview_upscaled, &export_downscaled_back);
    assert!(
        delta < 0.02,
        "像素无关参数的预览/导出差异过大：mean_abs_delta={delta}"
    );
}

#[test]
fn working_size_never_upscales() {
    let image = gradient_image(200, 100);
    let cancel = CancelToken::default();
    let outcome = render_for_target(
        &image,
        &pixel_independent_params(),
        &[],
        RenderTarget::preview(1800),
        &cancel,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(outcome.image.dimensions(), (200, 100));
    assert_eq!(outcome.scale, 1.0);
}

#[test]
fn interactive_preview_flag_is_visible() {
    assert!(RenderTarget::interactive_preview(1800).is_interactive());
    assert!(!RenderTarget::preview(1800).is_interactive());
    assert!(!RenderTarget::Export.is_preview());
}
