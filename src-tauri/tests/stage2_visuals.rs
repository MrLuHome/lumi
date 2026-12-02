//! 阶段 2（AI 修复）真实照片视觉样本生成器。
//!
//! 运行：
//! ```text
//! cargo test --test stage2_visuals -- --nocapture --test-threads=1
//! ```
//!
//! 素材来自 `test-assets/ai-suite/`（.gitignore 排除，缺失时跳过）：
//! - `tattoo_back_01.jpg`：背部大面积纹身（手动选区 → Patch 修复）；
//! - `bearded_man_01.jpg`：胡渣（手动选区 → Patch 修复）；
//! - `clutter_object_01.jpg`：海滩杂物中的黄色浮标（小目标，Patch 应较自然）。
//!
//! 输出 `docs/assets/ai_suite/stage2/<名字>_<功能>_orig_vs_repair.png`（2 联图）并打印
//! 真实执行状态（方法、填充像素、覆盖率、降级原因）。本测试只做真实素材取证，
//! **不是**人工验收结论；大面积纹身/胡渣在无修复模型下效果有限，报告如实记录。

use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai_engine::repair::apply_repair_layers;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    RepairFeatureKind, RepairLayer, RepairMethodKind, RepairPoint,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/assets/ai_suite/stage2")
}

fn load(name: &str) -> Option<Image16> {
    let path = repo_root()
        .join("test-assets/ai-suite")
        .join(format!("{name}.jpg"));
    if !path.exists() {
        println!("跳过：缺少 {}", path.display());
        return None;
    }
    let decoded = decoder::decode(&path).ok()?;
    Some(fit_within(&decoded.image, 1600))
}

/// 输出 2 联对比条：原图 | 修复后，裁剪区域以归一化中心与半径决定大小。
fn save_strip(orig: &Image16, effect: &Image16, center: (f32, f32), radius: f32, path: &Path) {
    let (w, h) = orig.dimensions();
    let half = ((radius * w as f32) * 3.0).max(120.0) as i32;
    let cx = (center.0 * w as f32) as i32;
    let cy = (center.1 * h as f32) as i32;
    let x0 = (cx - half).clamp(0, w as i32 - 1);
    let y0 = (cy - half).clamp(0, h as i32 - 1);
    let x1 = (cx + half).clamp(0, w as i32);
    let y1 = (cy + half).clamp(0, h as i32);
    let crop_w = (x1 - x0).max(1) as u32;
    let crop_h = (y1 - y0).max(1) as u32;
    let mut strip: Image16 =
        image::ImageBuffer::from_pixel(crop_w * 2, crop_h, image::Rgba([0u16, 0, 0, 65535]));
    for y in 0..crop_h {
        for x in 0..crop_w {
            strip.put_pixel(x, y, *orig.get_pixel(x0 as u32 + x, y0 as u32 + y));
            strip.put_pixel(crop_w + x, y, *effect.get_pixel(x0 as u32 + x, y0 as u32 + y));
        }
    }
    image::DynamicImage::ImageRgba16(strip)
        .save(path)
        .expect("save strip");
}

fn run_case(
    name: &str,
    feature: RepairFeatureKind,
    points: &[(f32, f32, f32)],
    method: RepairMethodKind,
    crop: (f32, f32, f32),
) {
    let Some(mut image) = load(name) else {
        return;
    };
    let original = image.clone();
    let layer = RepairLayer {
        id: 1,
        feature,
        method,
        enabled: true,
        strokes: Vec::new(),
        points: points
            .iter()
            .map(|(x, y, radius)| RepairPoint {
                x: *x,
                y: *y,
                radius: *radius,
            })
            .collect(),
        invert: false,
        strength: 1.0,
        feather_px: 3,
    };
    let reports = apply_repair_layers(&mut image, &[layer], &CancelToken::default())
        .expect("apply repair layers");
    let Some(report) = reports.first() else {
        panic!("缺少修复报告");
    };
    println!(
        "{}: feature={} method_used={:?} filled={} region={} coverage={:.3} degraded={:?} note={:?}",
        name,
        report.feature,
        report.method_used,
        report.filled_px,
        report.region_pixels,
        report.coverage,
        report.degraded,
        report.note
    );
    assert!(report.region_pixels > 0, "选区不应为空");
    assert!(report.filled_px > 0, "修复应产生填充像素");
    std::fs::create_dir_all(out_dir()).expect("mkdir");
    let file = out_dir().join(format!("{name}_{}_orig_vs_repair.png", report.feature));
    save_strip(&original, &image, (crop.0, crop.1), crop.2, &file);
    println!("  -> {}", file.display());
}

#[test]
fn stage2_real_photo_visual_samples() {
    // 背部纹身：单点覆盖纹身主体（大面积）。
    run_case(
        "tattoo_back_01",
        RepairFeatureKind::Tattoo,
        &[(0.545, 0.545, 0.075)],
        RepairMethodKind::Patch,
        (0.545, 0.545, 0.075),
    );
    // 胡渣：下颌两侧两点。
    run_case(
        "bearded_man_01",
        RepairFeatureKind::Beard,
        &[(0.46, 0.73, 0.05), (0.545, 0.73, 0.05)],
        RepairMethodKind::Patch,
        (0.50, 0.73, 0.05),
    );
    // 杂物：小目标（黄色浮标），Patch 应较自然。
    run_case(
        "clutter_object_01",
        RepairFeatureKind::Object,
        &[(0.505, 0.555, 0.022)],
        RepairMethodKind::Patch,
        (0.505, 0.555, 0.022),
    );
}
