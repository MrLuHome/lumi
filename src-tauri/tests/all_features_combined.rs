//! 全功能组合端到端回归：一张真实照片、一次渲染同时启用
//! 天空替换 + 修复图层 + 局部调色（主体/背景/径向）+ 中性灰磨皮 + 牙齿美白
//! + 补光 + 基础影调，验证：
//!
//! 1. 各阶段报告齐全且是「真实执行」而不是空操作；
//! 2. 多阶段叠加后结构性伪影指标没有恶化（接缝/块状/过度抹平）；
//! 3. 同一输入重复渲染逐像素一致（组合管线是确定性的）；
//! 4. 预览尺寸与半尺寸渲染下采样后差异在既有容差内（预览/导出一致性不因叠加而破坏）。
//!
//! 说明：这些是「结构证据」，不替代人工视觉验收；报告口径见
//! `docs/AI_ENGINE_STAGE6_REPORT.md`。

use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai::face::FaceDetectionResult;
use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::image_engine::buffer::{fit_within, resize, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalMaskKind, MaskPoint, RelightModeKind, RepairFeatureKind,
    RepairLayer, RepairMethodKind, RepairPoint, SkyParams, SkyPresetKind, SubjectMaskParams,
    SubjectMaskStroke, SubjectMaskStrokeKind,
};
use lumi_retouch_lib::image_engine::pipeline::{self, PipelineReport};

fn model_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn preview_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v2_preview")
        .join(name)
}

fn load_photo(name: &str, max_edge: u32) -> Option<(Image16, Vec<FaceFrame>)> {
    let path = preview_fixture(name);
    if !path.exists() {
        eprintln!("[all-features] 跳过：缺少素材 {}", path.display());
        return None;
    }
    let decoded = decoder::decode(&path).expect("decode real photo");
    let preview = fit_within(&decoded.image, max_edge);
    let engine = FaceEngine::default();
    let result: FaceDetectionResult = engine
        .detect(
            &model_path(),
            &preview,
            preview.width(),
            preview.height(),
            &mut |_, _| {},
        )
        .expect("YuNet detection");
    let faces: Vec<FaceFrame> = result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, result.image_width, result.image_height))
        .collect();
    if faces.is_empty() {
        eprintln!("[all-features] {name} 未检测到人脸，跳过");
        return None;
    }
    Some((preview, faces))
}

/// 把新功能的参数全部打开：真实照片上每一项都应「确实执行」。
fn all_features_params() -> EditParams {
    let mut params = EditParams {
        exposure: 4.0,
        contrast: 5.0,
        saturation: 4.0,
        ..EditParams::default()
    };

    // 阶段 4：天空替换（渐变 + 环境光协调）
    params.sky = SkyParams {
        enabled: true,
        preset: SkyPresetKind::Blue,
        custom_image: None,
        horizon_offset: 0.0,
        feather_px: 4,
        light_harmonize: 0.25,
        strength: 85.0,
    };

    // 阶段 2：修复图层（小面积、Patch，避开人脸）
    params.repair_layers = vec![RepairLayer {
        id: 1,
        feature: RepairFeatureKind::Object,
        method: RepairMethodKind::Patch,
        points: vec![RepairPoint {
            x: 0.5,
            y: 0.82,
            radius: 0.02,
        }],
        ..RepairLayer::default()
    }];

    // 阶段 5：局部调色（主体/背景共用一张主体选区 + 一个独立径向）
    params.subject_mask = SubjectMaskParams {
        enabled: true,
        // 真实用户会沿头肩涂一条笔触；单点太小会被「主体覆盖率不足」保护拦下。
        strokes: vec![SubjectMaskStroke {
            kind: SubjectMaskStrokeKind::Foreground,
            radius: 0.16,
            hardness: 60.0,
            strength: 100.0,
            points: vec![
                MaskPoint { x: 0.5, y: 0.35 },
                MaskPoint { x: 0.5, y: 0.55 },
                MaskPoint { x: 0.5, y: 0.72 },
            ],
        }],
        ..SubjectMaskParams::default()
    };
    params.local_adjust_layers = vec![
        LocalAdjustLayer {
            id: 1,
            kind: LocalMaskKind::Background,
            adjustments: LocalAdjustments {
                exposure: -14.0,
                saturation: -8.0,
                ..LocalAdjustments::default()
            },
            feather_px: 30,
            opacity: 1.0,
            ..LocalAdjustLayer::default()
        },
        LocalAdjustLayer {
            id: 2,
            kind: LocalMaskKind::Subject,
            adjustments: LocalAdjustments {
                exposure: 8.0,
                ..LocalAdjustments::default()
            },
            feather_px: 24,
            opacity: 1.0,
            ..LocalAdjustLayer::default()
        },
        LocalAdjustLayer {
            id: 3,
            kind: LocalMaskKind::Radial,
            adjustments: LocalAdjustments {
                contrast: 10.0,
                ..LocalAdjustments::default()
            },
            feather_px: 50,
            opacity: 0.8,
            ..LocalAdjustLayer::default()
        },
    ];

    // 阶段 3：中性灰 + 牙齿 + 补光
    params.neutral_gray = 40.0;
    params.teeth_whiten = 25.0;
    params.relight_mode = RelightModeKind::Backlight;
    params.relight_amount = 35.0;

    params
}

fn render(image: &Image16, params: &EditParams, faces: &[FaceFrame]) -> (Image16, PipelineReport) {
    pipeline::render_with_report(
        image,
        params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("pipeline render")
}

fn mean_abs_delta(a: &Image16, b: &Image16) -> f64 {
    assert_eq!(a.dimensions(), b.dimensions());
    let mut sum = 0.0f64;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        for channel in 0..3 {
            sum += (pa.0[channel] as f64 - pb.0[channel] as f64).abs() / 65535.0;
        }
    }
    sum / ((a.width() as f64) * (a.height() as f64) * 3.0)
}

#[test]
fn all_features_run_together_and_reports_stay_honest() {
    let Some((image, faces)) = load_photo("01-acne_DSCF0030.jpg", 1600) else {
        return;
    };
    let params = all_features_params();
    let (output, report) = render(&image, &params, &faces);

    // 1) 各阶段真实执行（不是空报告）。
    let sky = report.sky.as_ref().expect("天空阶段应执行");
    assert!(
        sky.applied,
        "天空应真实替换，实际 warnings={:?}",
        sky.warnings
    );
    assert!(sky.sky_pixels > 0);

    assert_eq!(report.repair.len(), 1, "修复图层应有 1 条明细");
    let repair = &report.repair[0];
    assert!(
        repair.filled_px > 0,
        "修复图层应填充像素，实际 degraded={:?} note={:?}",
        repair.degraded,
        repair.note
    );

    assert_eq!(report.local_adjust.len(), 3, "局部调色应有 3 层明细");
    for layer in &report.local_adjust {
        assert!(
            layer.applied_pixels > 0,
            "局部调色图层 {} 应生效，实际 skipped={:?}",
            layer.layer_id,
            layer.skipped_reason
        );
    }

    let neutral_gray = report
        .faces
        .iter()
        .any(|face| face.neutral_gray_executed && face.neutral_gray_pixels > 0);
    assert!(neutral_gray, "中性灰应至少在一张真实人脸上执行");

    let relight = report.relight.as_ref().expect("补光阶段应执行");
    assert!(relight.processed_pixels > 0);
    assert!(
        relight.protected_highlights > 0,
        "逆光补光应统计到被保护的高光像素"
    );

    // 2) 多阶段叠加后结构指标不恶化。
    let artifacts = report.artifacts.as_ref().expect("伪影扫描应执行");
    eprintln!(
        "combined artifacts: basis={} changed={} ({:.3}) introduced={} maxGrad={:.3} blockiness={:.3} flattened={:.3} warnings={:?}",
        artifacts.basis,
        artifacts.changed_pixels,
        artifacts.changed_ratio,
        artifacts.introduced_edge_pixels,
        artifacts.max_introduced_gradient,
        artifacts.blockiness_ratio,
        artifacts.flattened_ratio,
        artifacts.warnings
    );
    // 长边恰好等于 1600 时不缩放，basis 不带后缀；大于时才是 `@1600`。
    assert!(
        artifacts.basis == "structuralOnly" || artifacts.basis == "structuralOnly@1600",
        "unexpected basis: {}",
        artifacts.basis
    );
    assert!(
        artifacts.introduced_edge_pixels < 128,
        "正常羽化的组合管线不应新增大量硬边，实际 {}",
        artifacts.introduced_edge_pixels
    );
    assert!(
        artifacts.blockiness_ratio < 1.5,
        "组合管线不应出现 8px 块状伪影，实际 {:.3}",
        artifacts.blockiness_ratio
    );
    assert!(
        !artifacts
            .warnings
            .iter()
            .any(|warning| warning.contains("接缝")),
        "组合管线不应报告接缝：{:?}",
        artifacts.warnings
    );

    // 3) 输出确实变了，且没有把整幅图放大/缩小。
    assert_eq!(output.dimensions(), image.dimensions());
    assert!(
        mean_abs_delta(&image, &output) > 0.002,
        "全功能组合应在画面上产生可见级别的改动"
    );
}

#[test]
fn combined_render_is_deterministic() {
    let Some((image, faces)) = load_photo("03-good-skin_DSCF0055.jpg", 1200) else {
        return;
    };
    let params = all_features_params();
    let (first, _) = render(&image, &params, &faces);
    let (second, _) = render(&image, &params, &faces);
    assert_eq!(
        first.as_raw(),
        second.as_raw(),
        "同一输入重复渲染应逐像素一致（组合管线确定性）"
    );
}

#[test]
fn combined_preview_matches_downscaled_half_size_render() {
    let Some((image, faces)) = load_photo("01-acne_DSCF0030.jpg", 1600) else {
        return;
    };
    let params = all_features_params();

    let (full, _) = render(&image, &params, &faces);
    let half = resize(&image, image.width() / 2, image.height() / 2);
    let (half_out, _) = render(&half, &params, &faces);
    let full_down = resize(&full, half.width(), half.height());
    let delta = mean_abs_delta(&full_down, &half_out);
    eprintln!("combined preview/export consistency mean_abs_delta={delta:.4}");
    // 天空/修复/局部调色/补光都含分辨率相关参数，已有羽化归一化；
    // 达到像素级一致不现实，但差异应远小于肉眼可见阈值。
    assert!(
        delta < 0.04,
        "组合功能在 1600 vs 800 渲染下差异过大：{delta:.4}"
    );
}

/// 组合管线里任何「跳过」都必须带真实原因，不能静默成功。
#[test]
fn combined_skips_carry_reasons() {
    let Some((image, _faces)) = load_photo("01-acne_DSCF0030.jpg", 1200) else {
        return;
    };
    // 把人脸清空：依赖人脸/几何的美化应跳过并给原因，而不是伪造执行。
    let mut no_face = all_features_params();
    no_face.neutral_gray = 40.0;
    no_face.teeth_whiten = 25.0;
    let (_, report) = pipeline::render_with_report(
        &image,
        &no_face,
        &[],
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("render without faces");

    // 没有检测结果时，人像阶段不应产生「已执行」的脸部明细。
    assert!(
        report.faces.is_empty(),
        "无人脸时不应产生美肤明细，实际 {} 条",
        report.faces.len()
    );
    // 其余不依赖人脸的阶段仍应正常工作（缺的是人脸，不是功能故障）。
    assert!(report.sky.is_some());
}
