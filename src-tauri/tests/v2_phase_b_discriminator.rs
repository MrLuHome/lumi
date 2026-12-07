//! 阶段 B 探针：找一个能区分「真痘印」和「普遍皮肤纹理」的判据。
//!
//! 背景：把阈值从 ×2.20 降回基准后，`good-skin` 样本的候选率（6.03%）与
//! `acne` 样本（7.61%）几乎一样 —— 说明「比局部均值暗」本身没有判别力，
//! 只是在下采样纹理上随处成立。必须先找到有判别力的特征，再改检测。
//!
//! 本探针在同一批图片上比较若干候选判据的触发率，用数据选判据。

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::retouch::filter::box_mean;
use lumi_retouch_lib::ai_engine::skin_segmentation::build_skin_mask;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16, CHANNEL_MAX};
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

#[test]
fn discriminator_probe() {
    let root = repo_root().join("beauty-validation");
    let samples = [
        ("acne", root.join("01-acne/DSCF0030.JPG")),
        ("rough", root.join("02-rough-tone/DSCF0053.JPG")),
        ("good", root.join("03-good-skin/DSCF0055.JPG")),
        ("tone", root.join("04-skin-tone/DSCF0029.JPG")),
        ("lighting", root.join("05-lighting/DSCF0060.JPG")),
        ("sideface", root.join("06-side-face/DSCF0052.JPG")),
    ];

    println!(
        "\n{:<9} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8}",
        "sample",
        "dark.043",
        "dark.065",
        "dark.086",
        "red+.01",
        "red+.02",
        "d+r.01",
        "d+r.02",
        "d2.086",
    );

    for (name, path) in samples {
        let decoded = match decoder::decode(&path) {
            Ok(d) => d,
            Err(err) => {
                eprintln!("跳过 {name}: {err}");
                continue;
            }
        };
        let working = fit_within(&decoded.image, 1600);
        let frame = match detect_first(&working) {
            Some(f) => f,
            None => continue,
        };
        let mask = match build_skin_mask(&working, &frame, &ManualMask::default()) {
            Ok(m) => m,
            Err(_) => continue,
        };

        let w = mask.width as usize;
        let h = mask.height as usize;
        let radius = ((w as f32 * 0.016).round() as u32).clamp(4, 16);
        let mut luma_plane = vec![0f32; w * h];
        let mut red_plane = vec![0f32; w * h];
        let mut skin = 0usize;
        for y in 0..h {
            for x in 0..w {
                let index = y * w + x;
                if mask.alpha[index] <= 0.6 {
                    continue;
                }
                let ix = mask.x0 + x as i32;
                let iy = mask.y0 + y as i32;
                if ix < 0 || iy < 0 || ix >= working.width() as i32 || iy >= working.height() as i32
                {
                    continue;
                }
                let pixel = working.get_pixel(ix as u32, iy as u32).0;
                let r = pixel[0] as f32 / CHANNEL_MAX;
                let g = pixel[1] as f32 / CHANNEL_MAX;
                let b = pixel[2] as f32 / CHANNEL_MAX;
                luma_plane[index] = 0.299 * r + 0.587 * g + 0.114 * b;
                // 红度：红相对绿蓝的超出部分（痘印的炎症特征）。
                red_plane[index] = r - (g + b) * 0.5;
                skin += 1;
            }
        }
        let base_l = box_mean(&luma_plane, w as u32, h as u32, radius);
        let base_r = box_mean(&red_plane, w as u32, h as u32, radius);

        let mut dark_043 = 0usize;
        let mut dark_065 = 0usize;
        let mut dark_086 = 0usize;
        let mut red_010 = 0usize;
        let mut red_020 = 0usize;
        let mut dark_red_01 = 0usize;
        let mut dark_red_02 = 0usize;
        let mut dark2_086 = 0usize;
        for index in 0..w * h {
            if mask.alpha[index] <= 0.6 {
                continue;
            }
            let dl = luma_plane[index] - base_l[index];
            let dr = red_plane[index] - base_r[index];
            if dl < -0.043 {
                dark_043 += 1;
            }
            if dl < -0.065 {
                dark_065 += 1;
            }
            if dl < -0.086 {
                dark_086 += 1;
            }
            if dr > 0.010 {
                red_010 += 1;
            }
            if dr > 0.020 {
                red_020 += 1;
            }
            if dl < -0.043 && dr > 0.010 {
                dark_red_01 += 1;
            }
            if dl < -0.043 && dr > 0.020 {
                dark_red_02 += 1;
            }
            if dl < -0.086 && dr > 0.010 {
                dark2_086 += 1;
            }
        }
        let pct = |n: usize| n as f32 / skin.max(1) as f32 * 100.0;
        println!(
            "{:<9} {:>7.2}% {:>7.2}% {:>7.2}% {:>7.2}% {:>7.2}% {:>7.2}% {:>7.2}% {:>7.2}%  (skin={skin})",
            name,
            pct(dark_043),
            pct(dark_065),
            pct(dark_086),
            pct(red_010),
            pct(red_020),
            pct(dark_red_01),
            pct(dark_red_02),
            pct(dark2_086),
        );
    }
}
