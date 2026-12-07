//! 真实照片天空盲扫（阶段 4 补充证据）。
//!
//! 目的：把「哪些真实场景该替换、哪些必须拒绝」用可复跑的数据固定下来，
//! 而不是只靠少数精选样张。所有照片都来自 `test-assets/`（不入库），
//! 输出 2 联图到 `docs/assets/ai_suite/stage4/sweep/`，断言只覆盖
//! 「行为边界」（不冒充视觉验收）。

use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai_engine::sky::{apply_sky, detect_sky};
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{SkyParams, SkyPresetKind};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn collect_photos() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut push_dir = |dir: PathBuf| {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                let ext = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                matches!(ext.as_str(), "jpg" | "jpeg" | "png")
            })
            .collect();
        paths.sort();
        for path in paths {
            let name = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("photo")
                .to_string();
            out.push((name, path));
        }
    };
    push_dir(root().join("test-assets/ai-suite"));
    push_dir(root().join("test-assets/skin-v3/real"));
    push_dir(root().join("src-tauri/tests/fixtures/v2_preview"));
    out
}

fn save_pair(name: &str, before: &image::RgbaImage, after: &image::RgbaImage, directory: &Path) {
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
        .expect("save sky sweep pair");
}

struct Row {
    name: String,
    coverage: f32,
    mode: &'static str,
    edge_risk: f32,
    applied: bool,
    warnings: Vec<String>,
}

#[test]
#[ignore = "真实照片盲扫约 6 分钟（39 张 1600px），手动运行：cargo test --test sky_real_photo_sweep -- --ignored"]
fn real_photo_sky_sweep_is_honest_and_bounded() {
    let directory = root().join("docs/assets/ai_suite/stage4/sweep");
    let mut rows: Vec<Row> = Vec::new();

    for (name, path) in collect_photos() {
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        // 跳过超大原图（40MP 解码慢，预览 fixtures 已覆盖这类场景）。
        if metadata.len() > 12 * 1024 * 1024 {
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
            light_harmonize: 0.0,
            strength: 100.0,
        };
        let report =
            apply_sky(&mut image, &params, None, &CancelToken::default()).expect("apply_sky");
        let after = image::DynamicImage::ImageRgba16(image).to_rgba8();

        let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&name);
        save_pair(stem, &before, &after, &directory);
        println!(
            "{name}: coverage={coverage:.4} mode={} sky_px={} applied={} edge_risk={:.3} warnings={}",
            report.mode,
            report.sky_pixels,
            report.applied,
            report.edge_risk,
            report.warnings.len()
        );
        rows.push(Row {
            name,
            coverage,
            mode: report.mode,
            edge_risk: report.edge_risk,
            applied: report.applied,
            warnings: report.warnings,
        });
    }

    assert!(
        rows.len() >= 12,
        "真实素材不足（当前 {} 张），无法构成盲扫证据集",
        rows.len()
    );

    // 1) 明确的天空照片：必须检出并走 gradient 模式。
    let island = rows
        .iter()
        .find(|row| row.name.starts_with("sky_island_dusk"))
        .expect("需要 sky_island_dusk_01.jpg 作为正例");
    assert!(island.applied, "开阔天空照片应发生替换");
    assert!(
        island.coverage > 0.15,
        "开阔天空覆盖率过低：{}",
        island.coverage
    );
    assert_eq!(island.mode, "gradient");

    // 2) 室内浅色墙面：不允许被整幅替换（遮挡兜底门控专治这个）。
    let cafe = rows
        .iter()
        .find(|row| row.name.starts_with("cafe_interior"))
        .expect("需要 cafe_interior_01.jpg 作为反例");
    assert!(
        cafe.coverage < 0.35,
        "室内浅色墙面被当成大片天空：{}",
        cafe.coverage
    );

    // 3) 每张都必须在报告里说明「不是 AI 语义分割」，不允许静默冒充。
    for row in &rows {
        assert!(
            row.warnings.iter().any(|w| w.contains("不是 AI 语义分割")),
            "{} 缺少诚实说明：{:?}",
            row.name,
            row.warnings
        );
        assert!(
            row.applied || row.warnings.iter().any(|w| w.contains("未检测到天空")),
            "{} 未应用却没说原因：{:?}",
            row.name,
            row.warnings
        );
        assert!(
            (0.0..=1.0).contains(&row.edge_risk),
            "{} edge_risk 越界：{}",
            row.name,
            row.edge_risk
        );
    }
}
