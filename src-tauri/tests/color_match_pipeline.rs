//! 阶段 5：AI 追色 2.0 集成测试。
//!
//! 验证：真实照片参考可驱动 LAB 统计匹配、参考图缺失时如实警告且不改像素、
//! 0 强度恒等、报告字段可供 UI 展示（camelCase）、肤色/高光保护计数。

use std::path::PathBuf;

use image::{ImageBuffer, Rgba};
use lumi_retouch_lib::ai_engine::color_match::ColorMatchParams;
use lumi_retouch_lib::image_engine::buffer::Image16;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::EditParams;
use lumi_retouch_lib::image_engine::pipeline;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v2_preview")
        .join(name)
}

fn load_fixture(name: &str) -> Option<Image16> {
    let path = fixture(name);
    if !path.is_file() {
        return None;
    }
    let decoded = lumi_retouch_lib::image_engine::decoder::decode(&path).ok()?;
    Some(lumi_retouch_lib::image_engine::buffer::fit_within(
        &decoded.image,
        800,
    ))
}

fn mean_rgb(image: &Image16) -> [f64; 3] {
    let mut sum = [0.0f64; 3];
    let mut count = 0u64;
    for pixel in image.pixels() {
        for channel in 0..3 {
            sum[channel] += pixel[channel] as f64 / 65535.0;
        }
        count += 1;
    }
    [
        sum[0] / count as f64,
        sum[1] / count as f64,
        sum[2] / count as f64,
    ]
}

fn params(reference: &str, strength: f32) -> EditParams {
    EditParams {
        color_match: ColorMatchParams {
            enabled: true,
            reference_path: Some(reference.to_string()),
            strength,
            light_transfer: 70.0,
            protect_skin: false,
            protect_highlights: false,
        },
        ..Default::default()
    }
}

#[test]
fn real_photo_reference_applies_and_reports() {
    let (Some(source), Some(_reference)) = (
        load_fixture("01-acne_DSCF0030.jpg"),
        load_fixture("03-good-skin_DSCF0055.jpg"),
    ) else {
        eprintln!("跳过：缺少真实照片夹具");
        return;
    };
    let reference_path = fixture("03-good-skin_DSCF0055.jpg");
    let before = mean_rgb(&source);
    let (rendered, report) = pipeline::render_with_report(
        &source,
        &params(&reference_path.to_string_lossy(), 80.0),
        &[],
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();
    let matched = report.color_match.expect("color match report");
    assert!(matched.applied);
    assert!(matched.sampled_pixels > 0);
    assert!(matched.applied_pixels > 0);
    let after = mean_rgb(&rendered);
    let shift = (0..3)
        .map(|index| (after[index] - before[index]).abs())
        .fold(0.0f64, f64::max);
    assert!(
        shift > 1e-4,
        "mean RGB should shift, before={before:?} after={after:?}"
    );
    // 参考图差异应被真实读取：LAB 均值来自参考照片而不是零。
    assert!(matched.reference_mean_lab[0] > 0.0);
}

#[test]
fn missing_reference_warns_and_keeps_pixels() {
    let Some(source) = load_fixture("01-acne_DSCF0030.jpg") else {
        eprintln!("跳过：缺少真实照片夹具");
        return;
    };
    let (rendered, report) = pipeline::render_with_report(
        &source,
        &params("/nonexistent/reference.png", 60.0),
        &[],
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();
    assert!(report.color_match.is_none());
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("参考图不可用")),
        "warnings = {:?}",
        report.warnings
    );
    // 其它阶段都没开，追色失败后整张图应保持原样。
    assert_eq!(rendered.as_raw(), source.as_raw());
}

#[test]
fn zero_strength_is_identity() {
    let Some(source) = load_fixture("01-acne_DSCF0030.jpg") else {
        eprintln!("跳过：缺少真实照片夹具");
        return;
    };
    let reference_path = fixture("03-good-skin_DSCF0055.jpg");
    let (rendered, report) = pipeline::render_with_report(
        &source,
        &params(&reference_path.to_string_lossy(), 0.0),
        &[],
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();
    assert!(report.color_match.is_none());
    assert_eq!(rendered.as_raw(), source.as_raw());
}

#[test]
fn synthetic_warm_reference_pulls_blue_source_warm() {
    let source = ImageBuffer::from_fn(64, 64, |x, _| {
        Rgba([30000u16 + (x as u16) * 20, 32000, 42000, 65535])
    });
    let reference_path = std::env::temp_dir().join("lumi_color_match_ref.png");
    ImageBuffer::from_fn(32, 32, |_, _| {
        Rgba([62000u16, 40000u16, 22000u16, 65535u16])
    })
    .save(&reference_path)
    .unwrap();
    let before = mean_rgb(&source);
    let (rendered, report) = pipeline::render_with_report(
        &source,
        &params(&reference_path.to_string_lossy(), 100.0),
        &[],
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();
    let matched = report.color_match.expect("report");
    assert!(matched.applied_pixels > 0);
    let after = mean_rgb(&rendered);
    assert!(
        (after[0] - after[2]) > (before[0] - before[2]),
        "should be warmer: before={before:?} after={after:?}"
    );
    let _ = std::fs::remove_file(reference_path);
}

#[test]
fn report_serializes_camel_case() {
    let Some(source) = load_fixture("01-acne_DSCF0030.jpg") else {
        eprintln!("跳过：缺少真实照片夹具");
        return;
    };
    let reference_path = fixture("03-good-skin_DSCF0055.jpg");
    let (_, report) = pipeline::render_with_report(
        &source,
        &params(&reference_path.to_string_lossy(), 50.0),
        &[],
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .unwrap();
    let json = serde_json::to_string(&report.color_match.expect("report")).unwrap();
    for key in [
        "appliedPixels",
        "referenceMeanLab",
        "lightTransfer",
        "protectedSkinPixels",
    ] {
        assert!(json.contains(key), "missing {key}: {json}");
    }
}
