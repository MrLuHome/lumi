//! 阶段 3「人像美化」真实照片集成测试：中性灰磨皮 / 牙齿美白 / 四种补光。
//!
//! 使用仓库内 YuNet 权重检测真人脸、真实照片跑统一管线，断言报告里的真实
//! 执行状态（执行/跳过/原因/像素数），不使用任何伪造的检测结果或假实现。

use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai::face::FaceDetectionResult;
use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{EditParams, RelightModeKind};
use lumi_retouch_lib::image_engine::pipeline;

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

fn prepare(name: &str) -> Option<(Image16, Vec<FaceFrame>)> {
    let path = preview_fixture(name);
    if !path.exists() {
        eprintln!("[stage3] 跳过硬编码外的素材：{}", path.display());
        return None;
    }
    let decoded = decoder::decode(&path).expect("decode real photo");
    let preview = fit_within(&decoded.image, 1600);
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
        eprintln!("[stage3] {name} 未检测到人脸，跳过该用例");
        return None;
    }
    Some((preview, faces))
}

fn render(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
) -> (Image16, pipeline::PipelineReport) {
    pipeline::render_with_report(
        image,
        params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("pipeline render")
}

fn mean_luma(image: &Image16) -> f64 {
    let mut sum = 0.0f64;
    let mut count = 0.0f64;
    for pixel in image.pixels() {
        let p = pixel.0;
        let luma = 0.299 * p[0] as f64 / 65535.0
            + 0.587 * p[1] as f64 / 65535.0
            + 0.114 * p[2] as f64 / 65535.0;
        sum += luma;
        count += 1.0;
    }
    sum / count.max(1.0)
}

fn clipped_pixels(image: &Image16) -> usize {
    image
        .pixels()
        .filter(|pixel| pixel.0[0] == 65535 && pixel.0[1] == 65535 && pixel.0[2] == 65535)
        .count()
}

#[test]
fn neutral_gray_runs_on_real_face_and_keeps_pixels_elsewhere() {
    let Some((image, faces)) = prepare("01-acne_DSCF0030.jpg") else {
        return;
    };
    let neutral_params = EditParams {
        neutral_gray: 80.0,
        ..Default::default()
    };
    let (neutral, neutral_report) = render(&image, &neutral_params, &faces);
    let baseline_params = EditParams::default();
    let (baseline, _) = render(&image, &baseline_params, &faces);
    assert!(
        !neutral_report.faces.is_empty(),
        "中性灰磨皮应至少处理一张脸"
    );
    let face_report = &neutral_report.faces[0];
    assert!(
        face_report.neutral_gray_executed,
        "真实照片上应执行中性灰磨皮：{face_report:?}"
    );
    assert!(
        face_report.neutral_gray_pixels > 500,
        "处理像素过少：{face_report:?}"
    );
    // 中性灰只做小幅度低频匀化，不应造成整图平均亮度的大幅漂移。
    let delta = (mean_luma(&neutral) - mean_luma(&baseline)).abs();
    assert!(delta < 0.02, "中性灰不应明显改变整图亮度：{delta:.4}");
}

#[test]
fn teeth_whitening_is_gated_by_real_detection() {
    let Some((image, faces)) = prepare("01-acne_DSCF0030.jpg") else {
        return;
    };
    let params = EditParams {
        teeth_whiten: 80.0,
        ..Default::default()
    };
    let (_, report) = render(&image, &params, &faces);
    let face_report = report.faces.first().expect("应至少有一张人脸报告");
    if face_report.teeth_detected {
        assert!(
            face_report.teeth_pixels > 0,
            "detected=true 时必须有真实美白像素：{face_report:?}"
        );
    } else {
        assert!(
            face_report.teeth_skipped.is_some(),
            "未识别到牙齿时必须给出跳过原因，不允许静默：{face_report:?}"
        );
        assert_eq!(face_report.teeth_pixels, 0);
    }
}

#[test]
fn relight_patterns_change_tonality_and_protect_highlights() {
    let Some((image, faces)) = prepare("03-good-skin_DSCF0055.jpg") else {
        return;
    };
    let baseline_params = EditParams::default();
    let (baseline, _) = render(&image, &baseline_params, &faces);
    let baseline_clipped = clipped_pixels(&baseline);

    let natural = EditParams {
        relight_mode: RelightModeKind::Natural,
        relight_amount: 70.0,
        ..Default::default()
    };
    let (natural_image, natural_report) = render(&image, &natural, &faces);
    let report = natural_report.relight.expect("补光报告缺失");
    assert_eq!(report.mode, "natural");
    assert!(report.processed_pixels > 0);
    assert!(
        mean_luma(&natural_image) > mean_luma(&baseline),
        "自然补光应提亮整体（阴影提亮主导）"
    );
    assert!(
        clipped_pixels(&natural_image) <= baseline_clipped,
        "补光不得增加高光溢出像素"
    );
    assert!(
        report.protected_highlights > 0,
        "真实照片上应有高光保护命中"
    );
    // 检测到人脸时管线必须提供皮肤蒙版：自然补光也要保护肤色（任务书 §4 阶段 3）。
    assert!(
        report.skin_mean_delta > 0.0 && report.skin_mean_delta <= 0.06,
        "自然补光的皮肤修正应在肤色保护限幅内，实际 {}",
        report.skin_mean_delta
    );
    assert!(
        !report
            .notes
            .iter()
            .any(|note| note.contains("未提供皮肤蒙版")),
        "检测到人脸时不应退化为无蒙版全图限幅：{:?}",
        report.notes
    );

    let dramatic = EditParams {
        relight_mode: RelightModeKind::Dramatic,
        relight_amount: 70.0,
        ..Default::default()
    };
    let (dramatic_image, dramatic_report) = render(&image, &dramatic, &faces);
    let dramatic_report = dramatic_report.relight.expect("戏剧光报告缺失");
    assert_eq!(dramatic_report.mode, "dramatic");
    assert!(
        clipped_pixels(&dramatic_image) <= baseline_clipped,
        "戏剧光不得增加高光溢出像素"
    );

    let soft = EditParams {
        relight_mode: RelightModeKind::Soft,
        relight_amount: 70.0,
        ..Default::default()
    };
    let (soft_image, soft_report) = render(&image, &soft, &faces);
    assert_eq!(soft_report.relight.expect("柔光报告缺失").mode, "soft");
    assert!(clipped_pixels(&soft_image) <= baseline_clipped);

    let backlight = EditParams {
        relight_mode: RelightModeKind::Backlight,
        relight_amount: 70.0,
        ..Default::default()
    };
    let (_, backlight_report) = render(&image, &backlight, &faces);
    let backlight_report = backlight_report.relight.expect("逆光报告缺失");
    assert_eq!(backlight_report.mode, "backlight");
    assert!(
        backlight_report.skin_mean_delta <= 0.06,
        "逆光必须保护皮肤（实测 {:.4}）",
        backlight_report.skin_mean_delta
    );
}

#[test]
fn zero_relight_is_identity() {
    let Some((image, faces)) = prepare("01-acne_DSCF0030.jpg") else {
        return;
    };
    let zero = EditParams {
        relight_mode: RelightModeKind::Dramatic,
        relight_amount: 0.0,
        ..Default::default()
    };
    let (zero_image, zero_report) = render(&image, &zero, &faces);
    let baseline = EditParams::default();
    let (baseline_image, _) = render(&image, &baseline, &faces);
    assert!(zero_report.relight.is_none(), "强度为 0 时不应有补光报告");
    assert_eq!(
        zero_image.into_raw(),
        baseline_image.into_raw(),
        "强度为 0 的补光必须与原图一致"
    );
}

#[test]
fn stage3_params_serde_is_backward_compatible_and_camel_case() {
    // 旧项目文件没有阶段 3 字段：必须能解析并落到默认值。
    let old_json =
        r#"{"exposure":12.0,"faces":[],"reshape":[],"body":[],"manualMask":{},"repairPoints":[]}"#;
    let parsed: EditParams = serde_json::from_str(old_json).expect("旧项目文件应可解析");
    assert_eq!(parsed.neutral_gray, 0.0);
    assert_eq!(parsed.teeth_whiten, 0.0);
    assert_eq!(parsed.relight_mode, RelightModeKind::Natural);
    assert_eq!(parsed.relight_amount, 0.0);

    // 新字段使用 camelCase 键名。
    let params = EditParams {
        neutral_gray: 40.0,
        teeth_whiten: 55.0,
        relight_mode: RelightModeKind::Backlight,
        relight_amount: 66.0,
        ..Default::default()
    };
    let json = serde_json::to_string(&params).expect("序列化");
    assert!(json.contains("\"neutralGray\":40"));
    assert!(json.contains("\"teethWhiten\":55"));
    assert!(json.contains("\"relightMode\":\"backlight\""));
    assert!(json.contains("\"relightAmount\":66"));
    let roundtrip: EditParams = serde_json::from_str(&json).expect("反序列化");
    assert_eq!(roundtrip.neutral_gray, 40.0);
    assert_eq!(roundtrip.relight_mode, RelightModeKind::Backlight);
    // 越界值被收敛。
    let clamped = EditParams {
        neutral_gray: 500.0,
        teeth_whiten: -20.0,
        relight_amount: 999.0,
        ..Default::default()
    }
    .clamped();
    assert_eq!(clamped.neutral_gray, 100.0);
    assert_eq!(clamped.teeth_whiten, 0.0);
    assert_eq!(clamped.relight_amount, 100.0);
    // 中性判定包含阶段 3 参数。
    assert!(!EditParams {
        teeth_whiten: 10.0,
        ..Default::default()
    }
    .is_neutral());
}
