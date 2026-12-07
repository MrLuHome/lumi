//! 阶段 E：结构性伪影扫描（接缝 / 块状 / 过度抹平）接入渲染管线的集成测试。
//!
//! 只验证「指标接上了管线、口径合理、真实照片上不误报大面积内容」，
//! 不用于替代人工视觉验收（报告里 `basis = structuralOnly`）。

use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::image_engine::artifact;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalMaskKind, MaskPoint, RepairFeatureKind, RepairLayer,
    RepairMethodKind, RepairPoint, SkyParams, SkyPresetKind, SubjectMaskParams, SubjectMaskStroke,
    SubjectMaskStrokeKind,
};

type Image16 = image::ImageBuffer<image::Rgba<u16>, Vec<u16>>;

fn gradient_scene(width: u32, height: u32) -> Image16 {
    let mut image = Image16::new(width, height);
    let horizon = (height as f32 * 0.45) as u32;
    for y in 0..height {
        for x in 0..width {
            let pixel = if y < horizon {
                let t = y as f32 / horizon.max(1) as f32;
                image::Rgba([
                    ((0.30 + 0.35 * t) * 65535.0) as u16,
                    ((0.52 + 0.30 * t) * 65535.0) as u16,
                    ((0.85 + 0.10 * t) * 65535.0) as u16,
                    65535,
                ])
            } else {
                let shade = 0.34 + 0.10 * ((x as f32 * 0.05).sin().abs());
                image::Rgba([
                    (shade * 65535.0) as u16,
                    (shade * 0.82 * 65535.0) as u16,
                    (shade * 0.55 * 65535.0) as u16,
                    65535,
                ])
            };
            image.put_pixel(x, y, pixel);
        }
    }
    image
}

fn real_photo(name: &str) -> Option<Image16> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    for base in ["test-assets/skin-v3/real", "test-assets/ai-suite"] {
        let path = root.join(base).join(name);
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(decoded) = image::load_from_memory(&bytes) {
                return Some(lumi_retouch_lib::image_engine::buffer::fit_within(
                    &decoded.to_rgba16(),
                    1200,
                ));
            }
        }
    }
    None
}

fn render(
    image: &Image16,
    params: &EditParams,
) -> (
    Image16,
    lumi_retouch_lib::image_engine::pipeline::PipelineReport,
) {
    let mut progress = |_: f32, _: &str| {};
    lumi_retouch_lib::image_engine::pipeline::render_with_report(
        image,
        params,
        &[],
        &CancelToken::default(),
        &mut progress,
    )
    .expect("render_with_report")
}

#[test]
fn neutral_params_do_not_produce_artifact_report() {
    let image = gradient_scene(160, 120);
    let (_, report) = render(&image, &EditParams::default());
    assert!(
        report.artifacts.is_none(),
        "中性参数不处理像素，不应产生伪影报告"
    );
}

#[test]
fn synthetic_sky_replacement_reports_structural_artifacts() {
    let image = gradient_scene(320, 240);
    let params = EditParams {
        sky: SkyParams {
            enabled: true,
            preset: SkyPresetKind::Sunset,
            custom_image: None,
            horizon_offset: 0.0,
            feather_px: 4,
            light_harmonize: 0.0,
            strength: 100.0,
        },
        ..Default::default()
    };
    let (_, report) = render(&image, &params);
    let artifacts = report.artifacts.expect("伪影扫描应执行");
    assert_eq!(artifacts.basis, "structuralOnly@320");
    assert!(artifacts.changed_pixels > 0);
    assert!(artifacts.changed_ratio > 0.05);
    assert!(artifacts.max_introduced_gradient.is_finite());
    assert!(artifacts.blockiness_ratio.is_finite());
    assert!(artifacts.flattened_ratio <= 1.0);
    // 结构指标不能静默超出物理范围。
    assert!(artifacts.changed_ratio <= 1.0);
}

#[test]
fn combined_masked_stages_on_real_photo_report_sane_metrics() {
    let Some(image) = real_photo("normal-frontal-01-rainer.jpg") else {
        eprintln!("跳过：缺少真实照片素材（test-assets 不入库）");
        return;
    };
    let (width, height) = image.dimensions();
    let mut params = EditParams {
        sky: SkyParams {
            enabled: true,
            preset: SkyPresetKind::Blue,
            custom_image: None,
            horizon_offset: 0.0,
            feather_px: 3,
            light_harmonize: 0.25,
            strength: 80.0,
        },
        ..Default::default()
    };
    let mut repair = RepairLayer {
        id: 1,
        feature: RepairFeatureKind::Object,
        method: RepairMethodKind::Fill,
        points: vec![RepairPoint {
            x: 0.5,
            y: 0.85,
            radius: 0.02,
        }],
        ..RepairLayer::default()
    };
    repair.feature = RepairFeatureKind::Object;
    params.repair_layers = vec![repair];
    params.local_adjust_layers = vec![LocalAdjustLayer {
        kind: LocalMaskKind::Linear,
        adjustments: LocalAdjustments {
            exposure: -12.0,
            ..LocalAdjustments::default()
        },
        feather_px: 40,
        opacity: 1.0,
        ..LocalAdjustLayer::default()
    }];
    params.subject_mask = SubjectMaskParams {
        enabled: true,
        strokes: vec![SubjectMaskStroke {
            kind: SubjectMaskStrokeKind::Foreground,
            radius: 0.10,
            hardness: 60.0,
            strength: 100.0,
            points: vec![MaskPoint { x: 0.5, y: 0.5 }],
        }],
        ..SubjectMaskParams::default()
    };
    let (_, report) = render(&image, &params);
    let artifacts = report.artifacts.expect("伪影扫描应执行");
    eprintln!(
        "artifacts: changed={} ({:.3}) introduced={} maxGrad={:.3} blockiness={:.3} flattened={:.3} warnings={:?}",
        artifacts.changed_pixels,
        artifacts.changed_ratio,
        artifacts.introduced_edge_pixels,
        artifacts.max_introduced_gradient,
        artifacts.blockiness_ratio,
        artifacts.flattened_ratio,
        artifacts.warnings
    );
    assert!(artifacts.changed_pixels > 0, "多阶段组合应修改像素");
    assert!(artifacts.changed_ratio <= 1.0);
    assert!(
        artifacts.introduced_edge_pixels <= (width as u64 * height as u64) / 10,
        "正常组合管线不应产生海量硬边像素"
    );
    assert!(
        artifacts.blockiness_ratio <= 2.5,
        "正常管线不应出现明显 8px 块状伪影，实际 {}",
        artifacts.blockiness_ratio
    );
}

#[test]
fn hard_synthetic_seam_is_flagged() {
    // 人为制造一条硬边（把右半边整体提亮），验证扫描器能报出来——这是扫描器的
    // 正样本；正常管线不会产生这种输入。
    let image = gradient_scene(240, 180);
    let mut after = image.clone();
    for y in 0..180u32 {
        for x in 120..240u32 {
            let p = after.get_pixel(x, y).0;
            after.put_pixel(
                x,
                y,
                image::Rgba([
                    (p[0] as f32 * 1.4).min(65535.0) as u16,
                    (p[1] as f32 * 1.4).min(65535.0) as u16,
                    (p[2] as f32 * 1.4).min(65535.0) as u16,
                    p[3],
                ]),
            );
        }
    }
    let report =
        lumi_retouch_lib::image_engine::artifact::scan(&image, &after, &CancelToken::default())
            .expect("scan");
    eprintln!(
        "seam scan: changed={} introduced={} maxGrad={:.3} blockiness={:.3} flattened={:.3} warnings={:?}",
        report.changed_pixels,
        report.introduced_edge_pixels,
        report.max_introduced_gradient,
        report.blockiness_ratio,
        report.flattened_ratio,
        report.warnings
    );
    assert!(report.introduced_edge_pixels >= 64);
    assert!(report
        .warnings
        .iter()
        .any(|warning| warning.contains("接缝")));
}

#[test]
fn feathered_masked_features_do_not_introduce_hard_edges() {
    // 天空羽化 / 修复羽化 / 局部调色软边都应该是「软过渡」，不应产生硬边像素；
    // 这是验收第 9 条的结构回归：一旦羽化逻辑被破坏，本测试会立刻失败。
    let Some(image) = real_photo("normal-frontal-01-rainer.jpg") else {
        eprintln!("跳过：缺少真实照片素材（test-assets 不入库）");
        return;
    };
    let base = EditParams::default();
    let mut variants: Vec<(&str, EditParams)> = Vec::new();

    let mut sky = base.clone();
    sky.sky = SkyParams {
        enabled: true,
        preset: SkyPresetKind::Golden,
        custom_image: None,
        horizon_offset: 0.0,
        feather_px: 6,
        light_harmonize: 0.2,
        strength: 100.0,
    };
    variants.push(("sky", sky));

    let mut repair = base.clone();
    repair.repair_layers = vec![RepairLayer {
        id: 1,
        feature: RepairFeatureKind::Object,
        method: RepairMethodKind::Patch,
        points: vec![RepairPoint {
            x: 0.5,
            y: 0.85,
            radius: 0.02,
        }],
        ..RepairLayer::default()
    }];
    variants.push(("repair", repair));

    let mut local = base.clone();
    local.local_adjust_layers = vec![LocalAdjustLayer {
        kind: LocalMaskKind::Radial,
        adjustments: LocalAdjustments {
            exposure: 10.0,
            ..LocalAdjustments::default()
        },
        feather_px: 60,
        opacity: 1.0,
        ..LocalAdjustLayer::default()
    }];
    variants.push(("local", local));

    for (name, params) in variants {
        let (_, report) = render(&image, &params);
        let artifacts = report.artifacts.expect("伪影扫描应执行");
        eprintln!(
            "{name}: changed={:.3} introduced={} blockiness={:.3} flattened={:.3}",
            artifacts.changed_ratio,
            artifacts.introduced_edge_pixels,
            artifacts.blockiness_ratio,
            artifacts.flattened_ratio
        );
        assert!(
            artifacts.introduced_edge_pixels < 64,
            "{name} 是羽化过渡，不应产生硬边像素，实际 {}",
            artifacts.introduced_edge_pixels
        );
        assert!(
            !artifacts
                .warnings
                .iter()
                .any(|warning| warning.contains("接缝")),
            "{name} 不应报接缝警告：{:?}",
            artifacts.warnings
        );
    }
}

#[test]
fn export_scan_is_bounded_to_preview_scale_and_catches_seam() {
    // 导出路径在大图上扫描：必须先缩到预览等效分辨率，否则阈值口径与预览不一致，
    // 40MP 导出还会多付一次全图遍历。
    let before = gradient_scene(3200, 2400);
    let mut after = before.clone();
    for y in 1000..1120 {
        for x in 1400..1620 {
            after.put_pixel(x, y, image::Rgba([39321, 39321, 39321, 65535]));
        }
    }
    let cancel = CancelToken::default();

    let bounded = artifact::scan_scaled(&before, &after, 1600, &cancel).expect("缩放扫描失败");
    assert_eq!(
        bounded.basis, "structuralOnly@1600",
        "大图必须标注为缩放后扫描"
    );
    assert!(
        bounded.introduced_edge_pixels > 0,
        "贴入的硬边必须被识别为新增接缝：{}",
        bounded.introduced_edge_pixels
    );

    let full = artifact::scan(&before, &after, &cancel).expect("全图扫描失败");
    assert!(full.introduced_edge_pixels > 0, "全图扫描同样应识别硬边");

    // 小于上限的图不被缩放，保持原始口径。
    let small_before = gradient_scene(320, 240);
    let mut small_after = small_before.clone();
    for y in 100..140 {
        for x in 120..160 {
            small_after.put_pixel(x, y, image::Rgba([39321, 39321, 39321, 65535]));
        }
    }
    let small = artifact::scan_scaled(&small_before, &small_after, 1600, &cancel).unwrap();
    assert_eq!(small.basis, "structuralOnly");
    assert!(small.introduced_edge_pixels > 0);
}

#[test]
fn export_scan_rejects_mismatched_dimensions() {
    let a = gradient_scene(64, 48);
    let b = gradient_scene(32, 24);
    let cancel = CancelToken::default();
    assert!(artifact::scan_scaled(&a, &b, 1600, &cancel).is_err());
}
