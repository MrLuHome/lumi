use lumi_retouch_lib::ai_engine::sky::detect_sky;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;

#[test]
#[ignore]
fn probe_sky_coverage_all_assets() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut dirs = vec![
        root.join("test-assets/skin-v3/real"),
        root.join("test-assets/ai-suite"),
    ];
    dirs.push(root.join("src-tauri/tests/fixtures/v2_preview"));
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png") {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if meta.len() > 3 * 1024 * 1024 {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(decoded) = image::load_from_memory(&bytes) else {
                continue;
            };
            let fitted = fit_within(&decoded.to_rgba16(), 1280);
            let detection = detect_sky(&fitted, &CancelToken::default()).expect("detect");
            println!(
                "{:>7.3} horizon={:>4} {}",
                detection.mask.coverage(),
                detection.horizon_y,
                path.file_name().unwrap().to_string_lossy()
            );
        }
    }
}
