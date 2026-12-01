//! 阶段 B 诊断：祛痘为什么只修几十个像素。
//!
//! 阶段 0 实测「仅祛痘：皮肤区平均 |ΔRGB| = 0.0003，高频保留 0.990，只修 26–30 px」。
//! `BlemishReport` 只有 detected/repaired，无法定位损失发生在哪一环；
//! 本测试用 `diagnose_blemishes` 的分步计数把每一环的丢弃量打印出来。
//!
//! 运行：`cargo test --test v2_phase_b_blemish_diag -- --nocapture`

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::retouch::blemish::diagnose_blemishes;
use lumi_retouch_lib::ai_engine::skin_segmentation::build_skin_mask;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::ManualMask;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

/// 在给定的工作图上检测，返回与工作图同尺寸的人脸几何。
fn detect_first(working: &Image16) -> Option<FaceFrame> {
    let preview = fit_within(working, 1800);
    let result = FaceEngine::default()
        .detect(
            &yunet_path(),
            &preview,
            working.width(),
            working.height(),
            &mut |_, _| {},
        )
        .ok()?;
    let detected = result.faces.into_iter().next()?;
    Some(FaceFrame::from_detected(
        &detected,
        working.width(),
        working.height(),
    ))
}

struct Row {
    label: &'static str,
    blemish: f32,
    spots: f32,
    blackheads: f32,
}

#[test]
fn blemish_bottleneck() {
    let root = repo_root().join("beauty-validation");
    let samples = [
        ("acne", root.join("01-acne/DSCF0030.JPG")),
        ("rough", root.join("02-rough-tone/DSCF0053.JPG")),
        ("good", root.join("03-good-skin/DSCF0055.JPG")),
        ("tone", root.join("04-skin-tone/DSCF0029.JPG")),
        ("lighting", root.join("05-lighting/DSCF0060.JPG")),
        ("sideface", root.join("06-side-face/DSCF0052.JPG")),
    ];

    // 与前端 ITEM_PROFILE.blemish = {blemish:90, spots:60, blackheads:35}
    // × MODE_FACTOR（natural .45 / refined .7 / advanced 1.0）× strength(1.0)
    let rows = [Row {
        label: "natural",
        blemish: 40.5,
        spots: 27.0,
        blackheads: 15.75,
    }];

    for (name, path) in samples {
        let decoded = match decoder::decode(&path) {
            Ok(d) => d,
            Err(err) => {
                eprintln!("跳过 {name}: 解码失败 {err}");
                continue;
            }
        };
        let full = decoded.image;
        println!(
            "\n=== {name}  原图 {}x{} ===",
            full.width(),
            full.height()
        );

        for edge in [1600u32] {
            let working = fit_within(&full, edge);
            let frame = match detect_first(&working) {
                Some(f) => f,
                None => {
                    eprintln!("{name} {edge}: 未检出人脸");
                    continue;
                }
            };
            let mask = match build_skin_mask(&working, &frame, &ManualMask::default()) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("{name} {edge}: 蒙版失败 {err}");
                    continue;
                }
            };
            let roi_w = mask.width;
            let roi_h = mask.height;
            let max_area_preview = ((roi_w as f32 * 0.045).powi(2).max(24.0)) as usize;
            println!(
                "\n[{name} @{edge}px] ROI {roi_w}x{roi_h}  max_area(blemish)={max_area_preview}px \
                 max_area(blackheads)=48px  box_radius={}",
                ((roi_w as f32 * 0.010).round() as u32).clamp(3, 12)
            );

            for row in &rows {
                let (report, stats) = diagnose_blemishes(
                    &working,
                    &mask,
                    row.blemish,
                    row.spots,
                    row.blackheads,
                    &[],
                )
                .expect("诊断");
                println!(
                    "{:>9} b={:.1} s={:.1} bh={:.1} | skin={} cand={} ({:.2}%) steps={} x{:.2} \
                     | conn={} drop[小{} 大{} 形{} 对比{}] pass={}({}px) trunc={} sel={} rep={}/{}px{}",
                    row.label,
                    row.blemish,
                    row.spots,
                    row.blackheads,
                    stats.skin_pixels,
                    stats.candidate_pixels,
                    stats.candidate_ratio * 100.0,
                    stats.threshold_steps,
                    stats.threshold_multiplier,
                    stats.raw_components,
                    stats.dropped_too_small,
                    stats.dropped_too_large,
                    stats.dropped_shape,
                    stats.dropped_contrast,
                    stats.passed_components,
                    stats.passed_pixels,
                    stats.truncated,
                    stats.selected,
                    stats.repaired_pixels,
                    report.repaired,
                    report
                        .skipped_reason
                        .as_ref()
                        .map(|r| format!("  skip={r}"))
                        .unwrap_or_default()
                );
            }
        }
    }
}
