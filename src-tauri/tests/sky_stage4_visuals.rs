//! 阶段 4 天空替换真实照片取证（仅产出对比图 + 真实统计，不做视觉验收）。
use lumi_retouch_lib::ai_engine::sky::{apply_sky, detect_sky};
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{SkyParams, SkyPresetKind};

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn save_pair(
    name: &str,
    before: &image::RgbaImage,
    after: &image::RgbaImage,
    directory: &std::path::Path,
) {
    let width = before.width();
    let height = before.height();
    let mut canvas = image::RgbaImage::new(width * 2 + 8, height);
    for (x, y, pixel) in before.enumerate_pixels() {
        canvas.put_pixel(x, y, *pixel);
    }
    for (x, y, pixel) in after.enumerate_pixels() {
        canvas.put_pixel(x + width + 8, y, *pixel);
    }
    std::fs::create_dir_all(directory).unwrap();
    canvas
        .save(directory.join(format!("{name}.png")))
        .expect("save sky pair");
}

#[test]
fn real_photo_sky_replacement_visuals() {
    let directory = root().join("docs/assets/ai_suite/stage4");
    let candidates = [
        "sky_trees_01.jpg",
        "sky_island_dusk_01.jpg",
        "street_scene_01.jpg",
        "passerby_street_01.jpg",
        "cafe_interior_01.jpg",
    ];
    let mut produced = 0;
    for file in candidates {
        let path = root().join("test-assets/ai-suite").join(file);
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
        let fitted = fit_within(&decoded.to_rgba16(), 1600);
        let before = image::DynamicImage::ImageRgba16(fitted.clone()).to_rgba8();
        let detection = detect_sky(&fitted, &CancelToken::default()).expect("detect_sky");
        let coverage = detection.mask.coverage();
        let mut image = fitted.clone();
        let params = SkyParams {
            enabled: true,
            preset: SkyPresetKind::Sunset,
            custom_image: None,
            horizon_offset: 0.0,
            feather_px: 3,
            light_harmonize: 25.0,
            strength: 85.0,
        };
        let report =
            apply_sky(&mut image, &params, None, &CancelToken::default()).expect("apply_sky");
        let after = image::DynamicImage::ImageRgba16(image).to_rgba8();
        let stem = file.trim_end_matches(".jpg");
        save_pair(&format!("{stem}_sky_sunset"), &before, &after, &directory);
        println!(
            "{file}: coverage={coverage:.4} horizon={} sky_px={} applied={} harmonized={} warnings={:?}",
            detection.horizon_y, report.sky_pixels, report.applied, report.harmonized, report.warnings
        );
        produced += 1;
    }
    assert!(produced >= 1, "至少应产出一张真实照片天空对比图");
}

/// 六预设补齐（雷雨）后的真实照片样张：同一张素材分别渲染 sunset / storm，
/// 用于确认两个预设的视觉差异真实存在（不是换了标签的同一个渐变）。
#[test]
fn storm_preset_has_real_photo_sample() {
    let directory = root().join("docs/assets/ai_suite/stage4");
    let mut produced = 0;
    for file in ["sky_trees_01.jpg", "sky_island_dusk_01.jpg"] {
        let path = root().join("test-assets/ai-suite").join(file);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(decoded) = image::load_from_memory(&bytes) else {
            continue;
        };
        let fitted = fit_within(&decoded.to_rgba16(), 1600);
        let before = image::DynamicImage::ImageRgba16(fitted.clone()).to_rgba8();
        let mut image = fitted.clone();
        let params = SkyParams {
            enabled: true,
            preset: SkyPresetKind::Storm,
            custom_image: None,
            horizon_offset: 0.0,
            feather_px: 3,
            light_harmonize: 25.0,
            strength: 85.0,
        };
        let report =
            apply_sky(&mut image, &params, None, &CancelToken::default()).expect("apply_sky");
        assert_eq!(report.preset, "storm");
        assert!(report.sky_pixels > 0, "雷雨预设必须真实替换天空像素");
        let after = image::DynamicImage::ImageRgba16(image).to_rgba8();
        let stem = file.trim_end_matches(".jpg");
        save_pair(&format!("{stem}_sky_storm"), &before, &after, &directory);
        println!(
            "{file}: storm sky_px={} harmonized={} edge_risk={:.3}",
            report.sky_pixels, report.harmonized, report.edge_risk
        );
        produced += 1;
    }
    assert!(produced >= 1, "雷雨预设应至少产出一张真实照片样张");
}
