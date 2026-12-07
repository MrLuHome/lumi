//! Render Pipeline 一致性测试（阶段 1 基础设施）。
//!
//! 验收点：
//! 1. 分辨率相同、参数相同时，预览目标与导出目标逐字节一致（同一渲染函数）；
//! 2. 只含「像素无关」调色参数时，预览路径（先缩图再渲染）与导出路径
//!    （全分辨率渲染再缩图）在缩放到同一尺寸后差异很小；
//! 3. 目标策略的工作尺寸与 `buffer::fit_within` 完全一致。

use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::image_engine::buffer::{resize, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalMaskKind, MaskPoint, MaskStroke, RelightModeKind,
    RepairFeatureKind, RepairLayer, RepairMethodKind, SkyParams, SkyPresetKind, SubjectMaskParams,
    SubjectMaskStroke, SubjectMaskStrokeKind,
};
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
fn default_params_are_byte_identical_and_emit_no_warnings() {
    // 回归护栏：所有新功能的默认值必须是「什么都不做」。
    // 任何新增参数若默认非中性，会在这里直接暴露（避免用户导入照片就被偷偷加效果）。
    use lumi_retouch_lib::image_engine::pipeline::render_with_report;

    let image = gradient_image(256, 192);
    let cancel = CancelToken::default();
    let (output, report) =
        render_with_report(&image, &EditParams::default(), &[], &cancel, &mut |_, _| {})
            .expect("默认参数渲染不应失败");

    assert_eq!(output.dimensions(), image.dimensions());
    for (a, b) in image.pixels().zip(output.pixels()) {
        assert_eq!(a, b, "默认参数不得改变任何像素");
    }
    assert!(report.warnings.is_empty(), "默认参数不应产生警告");
    assert!(report.repair.is_empty(), "默认参数不应执行修复");
    assert!(report.local_adjust.is_empty(), "默认参数不应执行局部调色");
    assert!(report.sky.is_none(), "默认参数不应执行换天空");
    assert!(report.relight.is_none(), "默认参数不应执行补光");
    assert!(report.artifacts.is_none(), "中性参数提前返回时不扫描伪影");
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

/// 阶段 4–6 新增的「分辨率相关」能力：天空替换、局部调色、补光。
/// 这些能力都带蒙版/羽化，预览（先缩图再渲染）与导出（全分辨率渲染再缩图）
/// 在缩放到同一尺寸后允许有小差异，但不能出现整体错位或强度差。
fn new_feature_params() -> EditParams {
    EditParams {
        sky: SkyParams {
            enabled: true,
            preset: SkyPresetKind::Sunset,
            feather_px: 6,
            light_harmonize: 25.0,
            strength: 100.0,
            ..SkyParams::default()
        },
        local_adjust_layers: vec![LocalAdjustLayer {
            id: 1,
            kind: LocalMaskKind::Linear,
            enabled: true,
            adjustments: LocalAdjustments {
                exposure: 20.0,
                ..LocalAdjustments::default()
            },
            ..LocalAdjustLayer::default()
        }],
        relight_mode: RelightModeKind::Natural,
        relight_amount: 35.0,
        ..EditParams::default()
    }
}

#[test]
fn new_feature_stages_are_identical_at_same_resolution() {
    let image = gradient_image(480, 320);
    let params = new_feature_params();
    let cancel = CancelToken::default();
    let preview = render_for_target(
        &image,
        &params,
        &[],
        RenderTarget::preview(640),
        &cancel,
        &mut |_, _| {},
    )
    .expect("preview render");
    let export = render_for_target(
        &image,
        &params,
        &[],
        RenderTarget::Export,
        &cancel,
        &mut |_, _| {},
    )
    .expect("export render");
    // 天空阶段必须真实执行（否则这条一致性测试没覆盖到新能力）。
    assert!(
        preview
            .report
            .sky
            .as_ref()
            .map(|sky| sky.applied)
            .unwrap_or(false),
        "天空替换未执行：{:?}",
        preview.report.sky
    );
    assert!(!preview.report.local_adjust.is_empty(), "局部调色未执行");
    assert_eq!(
        preview.image.as_raw(),
        export.image.as_raw(),
        "分辨率相同时预览与导出必须逐像素一致（含天空/局部调色/补光）"
    );
}

#[test]
fn new_feature_preview_matches_downscaled_export_within_tolerance() {
    let image = gradient_image(800, 600);
    let params = new_feature_params();
    let cancel = CancelToken::default();
    let preview = render_for_target(
        &image,
        &params,
        &[],
        RenderTarget::preview(400),
        &cancel,
        &mut |_, _| {},
    )
    .expect("preview render");
    let export = render_for_target(
        &image,
        &params,
        &[],
        RenderTarget::Export,
        &cancel,
        &mut |_, _| {},
    )
    .expect("export render");
    assert_eq!(preview.image.dimensions(), (400, 300));
    let preview_upscaled = resize(&preview.image, 800, 600);
    let delta = mean_abs_delta(&preview_upscaled, &export.image);
    assert!(
        delta < 0.03,
        "新增能力（天空/局部调色/补光）预览与导出差异过大：mean_abs_delta={delta}"
    );
}

/// 蒙版型新能力的参数：主体选区 + 主体/背景局部调色 + 修复图层。
/// 这些能力都依赖「按图像尺寸换算的笔触/羽化」，重点验证预览与导出没有结构错位。
fn masked_feature_params() -> EditParams {
    EditParams {
        subject_mask: SubjectMaskParams {
            enabled: true,
            strokes: vec![SubjectMaskStroke {
                kind: SubjectMaskStrokeKind::Paint,
                radius: 0.16,
                hardness: 100.0,
                strength: 100.0,
                points: vec![
                    MaskPoint { x: 0.10, y: 0.40 },
                    MaskPoint { x: 0.90, y: 0.40 },
                    MaskPoint { x: 0.90, y: 0.70 },
                    MaskPoint { x: 0.10, y: 0.70 },
                ],
            }],
            ..SubjectMaskParams::default()
        },
        local_adjust_layers: vec![
            LocalAdjustLayer {
                id: 1,
                kind: LocalMaskKind::Background,
                enabled: true,
                adjustments: LocalAdjustments {
                    exposure: 25.0,
                    ..LocalAdjustments::default()
                },
                ..LocalAdjustLayer::default()
            },
            LocalAdjustLayer {
                id: 2,
                kind: LocalMaskKind::Subject,
                enabled: true,
                adjustments: LocalAdjustments {
                    exposure: -20.0,
                    ..LocalAdjustments::default()
                },
                ..LocalAdjustLayer::default()
            },
        ],
        repair_layers: vec![RepairLayer {
            id: 1,
            feature: RepairFeatureKind::Object,
            method: RepairMethodKind::Fill,
            enabled: true,
            strokes: vec![MaskStroke {
                erase: false,
                radius: 0.05,
                points: vec![
                    MaskPoint { x: 0.35, y: 0.22 },
                    MaskPoint { x: 0.62, y: 0.22 },
                ],
            }],
            strength: 1.0,
            feather_px: 2,
            ..RepairLayer::default()
        }],
        ..EditParams::default()
    }
}

#[test]
fn masked_feature_stages_are_identical_at_same_resolution() {
    let image = gradient_image(480, 320);
    let params = masked_feature_params();
    let cancel = CancelToken::default();
    let preview = render_for_target(
        &image,
        &params,
        &[],
        RenderTarget::preview(640),
        &cancel,
        &mut |_, _| {},
    )
    .expect("preview render");
    let export = render_for_target(
        &image,
        &params,
        &[],
        RenderTarget::Export,
        &cancel,
        &mut |_, _| {},
    )
    .expect("export render");

    // 三个阶段都必须真实执行，否则一致性测试没有覆盖到它们。
    assert!(
        !preview.report.repair.is_empty() && preview.report.repair[0].filled_px > 0,
        "修复图层未执行：{:?}",
        preview.report.repair
    );
    let applied: Vec<_> = preview
        .report
        .local_adjust
        .iter()
        .map(|layer| (layer.kind, layer.applied_pixels))
        .collect();
    assert!(
        applied
            .iter()
            .any(|(kind, pixels)| *kind == "subject" && *pixels > 0),
        "主体图层未生效：{applied:?}"
    );
    assert!(
        applied
            .iter()
            .any(|(kind, pixels)| *kind == "background" && *pixels > 0),
        "背景图层未生效：{applied:?}"
    );
    assert_eq!(
        preview.image.as_raw(),
        export.image.as_raw(),
        "分辨率相同时预览与导出必须逐像素一致（含主体/背景局部调色与修复图层）"
    );
}

#[test]
fn masked_feature_preview_matches_downscaled_export_within_tolerance() {
    let image = gradient_image(800, 600);
    let params = masked_feature_params();
    let cancel = CancelToken::default();
    let preview = render_for_target(
        &image,
        &params,
        &[],
        RenderTarget::preview(400),
        &cancel,
        &mut |_, _| {},
    )
    .expect("preview render");
    let export = render_for_target(
        &image,
        &params,
        &[],
        RenderTarget::Export,
        &cancel,
        &mut |_, _| {},
    )
    .expect("export render");
    assert_eq!(preview.image.dimensions(), (400, 300));
    let preview_upscaled = resize(&preview.image, 800, 600);
    let delta = mean_abs_delta(&preview_upscaled, &export.image);
    assert!(
        delta < 0.04,
        "蒙版型能力（主体/背景调色、修复图层）预览与导出差异过大：mean_abs_delta={delta}"
    );
}
