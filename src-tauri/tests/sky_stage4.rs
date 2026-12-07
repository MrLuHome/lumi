//! 阶段 4 天空替换集成测试：真实渲染管线 + 真实照片（无模型时诚实降级）。
use lumi_retouch_lib::ai_engine::sky::{apply_sky, detect_sky};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{EditParams, SkyParams, SkyPresetKind};
use lumi_retouch_lib::image_engine::pipeline::render_with_report;

type Image16 = image::ImageBuffer<image::Rgba<u16>, Vec<u16>>;

fn synthetic_scene(width: u32, height: u32) -> Image16 {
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

fn render_params() -> EditParams {
    EditParams {
        sky: SkyParams {
            enabled: true,
            preset: SkyPresetKind::Blue,
            custom_image: None,
            horizon_offset: 0.0,
            feather_px: 3,
            light_harmonize: 0.0,
            strength: 100.0,
        },
        ..Default::default()
    }
}

fn render(
    image: &Image16,
    params: &EditParams,
) -> (
    Image16,
    lumi_retouch_lib::image_engine::pipeline::PipelineReport,
) {
    let mut progress = |_: f32, _: &str| {};
    let outcome = render_with_report(image, params, &[], &CancelToken::default(), &mut progress)
        .expect("render_with_report");
    (outcome.0, outcome.1)
}

#[test]
fn synthetic_sky_is_replaced_and_ground_is_untouched() {
    let image = synthetic_scene(320, 240);
    let (output, report) = render(&image, &render_params());
    let sky = report.sky.expect("天空报告");
    assert!(sky.applied, "应真实执行");
    assert_eq!(sky.mode, "gradient", "无模型时必须是颜色梯度降级模式");
    assert_eq!(sky.preset, "blue");
    assert!(sky.sky_pixels > 320 * 240 / 5, "天空像素应占可观比例");
    // 地面远离地平线与羽化带，应逐像素不变。
    for (x, y) in [(160u32, 225u32), (40, 230), (300, 210)] {
        assert_eq!(
            image.get_pixel(x, y),
            output.get_pixel(x, y),
            "地面像素 ({x},{y}) 不应被修改"
        );
    }
    // 顶部天空应变成预设蓝天的深色顶部。
    let top = output.get_pixel(160, 4).0;
    assert!(
        top[2] > 40000 && top[2] > top[0],
        "顶部应为蓝色天空，实际 {top:?}"
    );
}

#[test]
fn sky_report_explicitly_declares_degraded_mode() {
    let image = synthetic_scene(200, 140);
    let (_, report) = render(&image, &render_params());
    let sky = report.sky.expect("天空报告");
    assert_eq!(sky.provider, Some("gradient"));
    assert!(
        sky.warnings.iter().any(|w| w.contains("不是 AI")),
        "报告必须明确不是 AI 分割：{:?}",
        sky.warnings
    );
}

#[test]
fn custom_preset_without_asset_falls_back_with_warning() {
    let mut params = render_params();
    params.sky.preset = SkyPresetKind::Custom;
    let image = synthetic_scene(200, 140);
    let (_, report) = render(&image, &params);
    let sky = report.sky.expect("天空报告");
    assert!(sky.applied);
    assert!(!sky.custom_image_used);
    assert!(
        sky.warnings.iter().any(|w| w.contains("回退")),
        "{:?}",
        sky.warnings
    );
}

#[test]
fn disabled_sky_is_identity() {
    let image = synthetic_scene(160, 120);
    let params = EditParams::default();
    let (output, report) = render(&image, &params);
    assert!(report.sky.is_none());
    assert_eq!(image, output);
}

#[test]
fn pale_interior_is_not_mistaken_for_sky_after_guard() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let path = root.join("test-assets/ai-suite/cafe_interior_01.jpg");
    let Ok(meta) = std::fs::metadata(&path) else {
        eprintln!("跳过：缺少 {}（素材不入库）", path.display());
        return;
    };
    if meta.len() > 12 * 1024 * 1024 {
        eprintln!("跳过：素材过大（{} 字节）", meta.len());
        return;
    }
    let bytes = std::fs::read(&path).expect("read");
    let decoded = image::load_from_memory(&bytes).expect("decode");
    let fitted = lumi_retouch_lib::image_engine::buffer::fit_within(&decoded.to_rgba16(), 1600);
    let detection = detect_sky(&fitted, &CancelToken::default()).expect("detect_sky");
    let coverage = detection.mask.coverage();
    eprintln!(
        "pale interior: coverage={coverage:.3} occluded={}",
        detection.occluded
    );
    assert!(
        coverage < 0.25,
        "浅色室内不应被大面积判为天空（会整片替换墙面），coverage={coverage}"
    );
    let mut image = fitted.clone();
    let report = apply_sky(
        &mut image,
        &render_params().sky,
        None,
        &CancelToken::default(),
    )
    .expect("apply_sky");
    // 没有可靠天空时：要么没有应用，要么应用了但必须带降级/警告说明。
    if report.applied {
        assert!(
            !report.warnings.is_empty(),
            "室内浅色场景即使替换也应给出风险提示"
        );
    }
}

#[test]
fn occluded_canopy_uses_color_edge_fallback_and_says_so() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let path = root.join("test-assets/ai-suite/sky_trees_01.jpg");
    let Ok(meta) = std::fs::metadata(&path) else {
        eprintln!("跳过：缺少 {}（素材不入库）", path.display());
        return;
    };
    if meta.len() > 12 * 1024 * 1024 {
        eprintln!("跳过：素材过大（{} 字节）", meta.len());
        return;
    }
    let bytes = std::fs::read(&path).expect("read");
    let decoded = image::load_from_memory(&bytes).expect("decode");
    let fitted = lumi_retouch_lib::image_engine::buffer::fit_within(&decoded.to_rgba16(), 1600);
    let detection = detect_sky(&fitted, &CancelToken::default()).expect("detect_sky");
    assert!(detection.occluded, "强遮挡场景应走辅助候选");
    let coverage = detection.mask.coverage();
    assert!(
        coverage > 0.05,
        "辅助候选应覆盖成片天空，coverage={coverage}"
    );
    assert!(coverage < 0.85, "不应把整张图当天空，coverage={coverage}");
    assert!(detection.notes.iter().any(|note| note.contains("强遮挡")));

    let mut image = fitted.clone();
    let params = SkyParams {
        enabled: true,
        preset: SkyPresetKind::Sunset,
        custom_image: None,
        horizon_offset: 0.0,
        feather_px: 2,
        // 关掉环境光协调：它本来就会给非天空像素（含枝条）加一层低幅度色调，
        // 这里要单独验证「枝条本身没有被当成天空替换」。
        light_harmonize: 0.0,
        strength: 80.0,
    };
    let report = apply_sky(&mut image, &params, None, &CancelToken::default()).expect("apply_sky");
    eprintln!(
        "occluded sky: coverage={:.3} horizon={} sky_pixels={} mode={} edge_risk={:.3}",
        coverage, report.horizon_y, report.sky_pixels, report.mode, report.edge_risk
    );
    assert!((0.0..=1.0).contains(&report.edge_risk));
    assert_eq!(report.mode, "occluded");
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("强遮挡") && w.contains("不是 AI")));
    // 枝条（暗部）不在候选内：最顶部中央的深色像素应基本保持原样。
    let top = fitted.height() / 20;
    let mut dark_kept = 0;
    let mut dark_total = 0;
    for x in 0..fitted.width() {
        let original = fitted.get_pixel(x, top).0;
        let luma =
            0.299 * original[0] as f32 + 0.587 * original[1] as f32 + 0.114 * original[2] as f32;
        if luma < 0.30 * 65535.0 {
            dark_total += 1;
            let after = image.get_pixel(x, top).0;
            let delta = (after[0] as i32 - original[0] as i32).abs()
                + (after[1] as i32 - original[1] as i32).abs()
                + (after[2] as i32 - original[2] as i32).abs();
            if delta < 3000 {
                dark_kept += 1;
            }
        }
    }
    if dark_total > 20 {
        assert!(
            dark_kept as f32 / dark_total as f32 > 0.7,
            "枝条/暗部应大部分保留：{dark_kept}/{dark_total}"
        );
    }
    // 局部检查（树枝边缘）：天空区内原图暗部像素（枝条）平均亮度不得被明显提亮，
    // 否则会出现浅色光晕——这是「树枝边缘必须局部检查」的可量化部分。
    let mut dark_luma_before = 0f64;
    let mut dark_luma_after = 0f64;
    let mut dark_n = 0u64;
    for y in 0..fitted.height() {
        for x in 0..fitted.width() {
            let alpha = detection.mask.at(x as i32, y as i32);
            if alpha <= 0.05 {
                continue;
            }
            let original = fitted.get_pixel(x, y).0;
            let luma = 0.299 * original[0] as f32
                + 0.587 * original[1] as f32
                + 0.114 * original[2] as f32;
            if luma < 0.25 * 65535.0 {
                dark_n += 1;
                dark_luma_before += luma as f64;
                let after = image.get_pixel(x, y).0;
                dark_luma_after += (0.299 * after[0] as f32
                    + 0.587 * after[1] as f32
                    + 0.114 * after[2] as f32) as f64;
            }
        }
    }
    if dark_n > 100 {
        let before_mean = dark_luma_before / dark_n as f64;
        let after_mean = dark_luma_after / dark_n as f64;
        let lift = (after_mean - before_mean) / 65535.0;
        eprintln!("sky-region dark structure: n={dark_n} mean lift={lift:.4}");
        assert!(
            lift < 0.055,
            "天空区内深色结构被提亮过多（光晕风险）：{lift}"
        );
    }
}

#[test]
fn real_photos_run_detection_without_fabricating_ai() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let candidates = [
        root.join("test-assets/ai-suite/street_scene_01.jpg"),
        root.join("test-assets/ai-suite/passerby_street_01.jpg"),
        root.join("test-assets/ai-suite/clutter_object_01.jpg"),
        root.join("test-assets/ai-suite/cafe_interior_01.jpg"),
    ];
    let mut checked = 0;
    for path in candidates {
        // 调试构建下解码超大原图会极慢（8384×5612 曾挂起 >30min），只取中小图。
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() > 8 * 1024 * 1024 {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(decoded) = image::load_from_memory(&bytes) else {
            continue;
        };
        checked += 1;
        let fitted = lumi_retouch_lib::image_engine::buffer::fit_within(&decoded.to_rgba16(), 1600);
        let detection = detect_sky(&fitted, &CancelToken::default()).expect("detect_sky");
        assert!(detection.confidence >= 0.0 && detection.confidence <= 1.0);
        let coverage = detection.mask.coverage();
        assert!(
            (0.0..=1.0).contains(&coverage),
            "{path:?} coverage={coverage}"
        );
        let mut image = fitted.clone();
        let params = EditParams {
            sky: SkyParams {
                enabled: true,
                preset: SkyPresetKind::Sunset,
                custom_image: None,
                horizon_offset: 0.0,
                feather_px: 2,
                light_harmonize: 30.0,
                strength: 80.0,
            },
            ..Default::default()
        };
        let report =
            apply_sky(&mut image, &params.sky, None, &CancelToken::default()).expect("apply_sky");
        assert_eq!(report.mode, "gradient");
        assert!(report.warnings.iter().any(|w| w.contains("不是 AI")));
    }
    assert!(checked >= 2, "至少应可读取两张真实照片用于天空流程");
}

#[test]
fn edge_feather_scales_with_resolution_for_preview_export_consistency() {
    // 预览与导出的羽化必须按同一相对宽度：用户看到的软边不应在导出放大后变硬。
    let cancel = CancelToken::default();
    let mut small = synthetic_scene(800, 600);
    let mut large = synthetic_scene(3200, 2400);
    let mut params = render_params();
    params.sky.feather_px = 6;

    let small_report = apply_sky(&mut small, &params.sky, None, &cancel).expect("小图 apply_sky");
    let large_report = apply_sky(&mut large, &params.sky, None, &cancel).expect("大图 apply_sky");

    // 800 长边 → 0.5 倍；3200 → 2 倍。
    assert_eq!(small_report.edge_feather_px, 3);
    assert_eq!(large_report.edge_feather_px, 12);

    // 比例应接近分辨率比例（允许取整误差）。
    let ratio = large_report.edge_feather_px as f32 / small_report.edge_feather_px as f32;
    assert!(
        (ratio - 4.0).abs() <= 0.5,
        "羽化应随分辨率等比放大：ratio={ratio}"
    );
}

#[test]
fn zero_feather_stays_zero_at_any_resolution() {
    let cancel = CancelToken::default();
    let mut image = synthetic_scene(1600, 1200);
    let mut params = render_params();
    params.sky.feather_px = 0;
    let report = apply_sky(&mut image, &params.sky, None, &cancel).expect("apply_sky");
    assert_eq!(report.edge_feather_px, 0);
}

#[test]
fn sky_replacement_on_portrait_adds_face_caution() {
    // 人像 + 亮色/虚化背景：颜色梯度启发式可能把背景当天空。
    // 行为约定：替换照常执行（用户明确启用），但只要画面里有人脸，
    // 就必须给出可见提示，避免人像背景被静默替换。
    use lumi_retouch_lib::ai::face::FaceDetectionResult;
    use lumi_retouch_lib::ai::model::MODEL_FILE;
    use lumi_retouch_lib::ai::FaceEngine;
    use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;

    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../test-assets/skin-v3/real/normal-frontal-01-rainer.jpg");
    let Ok(decoded) = lumi_retouch_lib::image_engine::decoder::decode(&fixture) else {
        eprintln!("跳过：缺少素材 {fixture:?}");
        return;
    };
    let fitted = lumi_retouch_lib::image_engine::buffer::fit_within(&decoded.image, 1600);

    let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE);
    let engine = FaceEngine::default();
    let result: FaceDetectionResult = engine
        .detect(
            &model,
            &fitted,
            fitted.width(),
            fitted.height(),
            &mut |_, _| {},
        )
        .expect("YuNet detection");
    let faces: Vec<FaceFrame> = result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, result.image_width, result.image_height))
        .collect();
    if faces.is_empty() {
        eprintln!("跳过：素材未检测到人脸");
        return;
    }

    let mut params = render_params();
    params.sky.preset = SkyPresetKind::Sunset;
    let mut progress = |_: f32, _: &str| {};
    let (_, report) = render_with_report(
        &fitted,
        &params,
        &faces,
        &CancelToken::default(),
        &mut progress,
    )
    .expect("render_with_report");
    let sky = report.sky.expect("sky report");
    if !sky.applied {
        eprintln!("该照片未检测到天空候选，跳过人脸提示断言");
        return;
    }
    let caution = report
        .warnings
        .iter()
        .find(|warning| warning.contains("张人脸"))
        .expect("换天空发生在有人脸的照片上时必须给出人脸提示");
    assert!(
        caution.contains("查看选区"),
        "人脸提示应引导用户先确认选区：{caution}"
    );
}
