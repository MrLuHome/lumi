//! 阶段 5：AI 追色真实照片前后对比（证据图，不做视觉质量断言）。
//!
//! 输出 `docs/assets/ai_suite/stage5/<源>_colormatch.png`（左原图 / 右追色）。
//! 参考图取真实人像，验证 LAB 统计匹配在真实照片上的方向与幅度是否合理。

use std::path::PathBuf;

use image::{Rgba, RgbaImage};
use lumi_retouch_lib::ai_engine::color_match::ColorMatchParams;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::pipeline;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn load(path: &std::path::Path) -> Option<Image16> {
    if !path.is_file() {
        return None;
    }
    let decoded = lumi_retouch_lib::image_engine::decoder::decode(path).ok()?;
    Some(fit_within(&decoded.image, 900))
}

fn side_by_side(left: &Image16, right: &Image16) -> RgbaImage {
    let width = left.width().min(right.width());
    let height = left.height().min(right.height());
    let mut out = RgbaImage::new(width * 2 + 8, height);
    for y in 0..height {
        for x in 0..width {
            let a = left.get_pixel(x, y);
            let b = right.get_pixel(x, y);
            out.put_pixel(
                x,
                y,
                Rgba([(a[0] >> 8) as u8, (a[1] >> 8) as u8, (a[2] >> 8) as u8, 255]),
            );
            out.put_pixel(
                width + 8 + x,
                y,
                Rgba([(b[0] >> 8) as u8, (b[1] >> 8) as u8, (b[2] >> 8) as u8, 255]),
            );
        }
    }
    for y in 0..height {
        for x in width..width + 8 {
            out.put_pixel(x, y, Rgba([24, 24, 24, 255]));
        }
    }
    out
}

#[test]
fn color_match_real_photo_before_after() {
    let root = repo_root();
    let cases = [
        (
            "test-assets/skin-v3/real/normal-frontal-01-rainer.jpg",
            "test-assets/ai-suite/teeth_smile_01.jpg",
            "rainer_warm_smile",
        ),
        (
            "test-assets/skin-v3/real/rough-texture-09-cheroot.jpg",
            "test-assets/ai-suite/sky_island_dusk_01.jpg",
            "cheroot_dusk",
        ),
    ];
    let out_dir = root.join("docs/assets/ai_suite/stage5");
    std::fs::create_dir_all(&out_dir).ok();
    let mut produced = 0usize;
    for (source_rel, reference_rel, name) in cases {
        let source_path = root.join(source_rel);
        let reference_path = root.join(reference_rel);
        let (Some(source), Some(_reference_probe)) = (load(&source_path), load(&reference_path))
        else {
            eprintln!("跳过 {name}：缺少素材");
            continue;
        };
        let params = lumi_retouch_lib::image_engine::params::EditParams {
            color_match: ColorMatchParams {
                enabled: true,
                reference_path: Some(reference_path.to_string_lossy().into_owned()),
                strength: 70.0,
                light_transfer: 60.0,
                protect_skin: true,
                protect_highlights: true,
            },
            ..Default::default()
        };
        let (rendered, report) = pipeline::render_with_report(
            &source,
            &params,
            &[],
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("render");
        let matched = report.color_match.expect("color match report");
        println!(
            "{name}: applied_px={} sampled={} skin_protected={} highlight_protected={} clamped={} src_lab={:?} ref_lab={:?}",
            matched.applied_pixels,
            matched.sampled_pixels,
            matched.protected_skin_pixels,
            matched.protected_highlight_pixels,
            matched.clamped_pixels,
            matched.source_mean_lab,
            matched.reference_mean_lab
        );
        let pair = side_by_side(&source, &rendered);
        let path = out_dir.join(format!("{name}_colormatch.png"));
        pair.save(&path).expect("save");
        assert!(pair.width() > 0 && pair.height() > 0);
        produced += 1;
    }
    eprintln!("生成 {produced} 组追色对比图");
}
