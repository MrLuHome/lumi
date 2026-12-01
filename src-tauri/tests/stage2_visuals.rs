//! 阶段 2 真实照片前后对比：街景去路人（手动选区 + 统一修复引擎）。
//!
//! 素材：`test-assets/ai-suite/street_scene_01.jpg`（Wikimedia Commons，CC BY-SA 2.0，
//! Adam Jones）。画面右侧有一名行走路人，背景为大面积黄色墙面。
//! 用归一化笔触圈选路人 → `repair()`（Auto=补丁平移合成）→ 输出前后 2 联图
//! 到 `docs/assets/ai_suite/stage2/street_scene_01_remove_passerby.png`。
//!
//! 注意：自动检测路人仍不可用（无模型），本用例验证的是「手动选区 + 真实修复 +
//! 选区保护」这条产品链路，不宣称 AI 自动识别。

use std::path::PathBuf;

use lumi_retouch_lib::ai_engine::inpaint::InpaintMethod;
use lumi_retouch_lib::ai_engine::repair::{repair, RepairFeature, RepairRequest, RepairSelection};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{MaskPoint, MaskStroke, RepairPoint};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn stroke(points: &[(f32, f32)], radius: f32) -> MaskStroke {
    MaskStroke {
        erase: false,
        radius,
        points: points.iter().map(|&(x, y)| MaskPoint { x, y }).collect(),
    }
}

#[test]
fn remove_passerby_from_real_street_photo() {
    let path = repo_root().join("test-assets/ai-suite/street_scene_01.jpg");
    if !path.exists() {
        println!("跳过：素材不存在（{}）", path.display());
        return;
    }
    let decoded = decoder::decode(&path).expect("decode");
    let before = fit_within(&decoded.image, 1600);
    let (w, h) = before.dimensions();
    let mut after = before.clone();

    // 归一化坐标圈选左侧行走路人（头部圆点 + 躯干/腿部两条竖向笔触）。
    let selection = RepairSelection {
        strokes: vec![
            // 躯干（含格子衬衫与手臂）
            stroke(&[(0.692, 0.585), (0.700, 0.640), (0.706, 0.690), (0.712, 0.735)], 0.058),
            // 下半身/裤子
            stroke(&[(0.706, 0.780), (0.700, 0.840), (0.706, 0.890)], 0.055),
            // 向左伸出的手臂
            stroke(&[(0.668, 0.730), (0.700, 0.735)], 0.040),
            // 双脚
            stroke(&[(0.688, 0.905), (0.730, 0.915)], 0.042),
        ],
        points: vec![RepairPoint { x: 0.706, y: 0.552, radius: 0.055 }],
        invert: false,
    };
    let region = lumi_retouch_lib::ai_engine::repair::build_region_mask(w, h, &selection);
    let region_px = region.active_pixels(0.5);
    let request = RepairRequest {
        feature: RepairFeature::Passerby,
        selection: &selection,
        method: InpaintMethod::Auto,
        strength: 1.0,
        feather_px: 3,
    };
    let started = std::time::Instant::now();
    let outcome = repair(&mut after, &request, &CancelToken::default()).expect("repair");
    println!(
        "image={w}x{h} region_px={region_px} filled={} method={} degraded={:?} elapsed={}ms",
        outcome.quality.filled_px,
        outcome.quality.method_used,
        outcome.quality.degraded,
        started.elapsed().as_millis()
    );

    // 选区外逐像素保护（用同一 region 蒙版断言）。
    // 修复服务会把选区羽化 expand 若干像素，保护断言针对「羽化带以外」。
    let protected = region.dilate(6);
    let mut outside_changed = 0u32;
    for y in 0..h {
        for x in 0..w {
            if protected.at(x as i32, y as i32) <= 0.02 {
                let a = before.get_pixel(x, y).0;
                let b = after.get_pixel(x, y).0;
                if a != b {
                    outside_changed += 1;
                }
            }
        }
    }
    println!(
        "羽化带外变化像素={outside_changed} max_outside_delta={} warnings={:?}",
        outcome.quality.max_outside_delta, outcome.quality.warnings
    );
    assert_eq!(outside_changed, 0, "羽化带外像素必须逐字节不变");
    assert_eq!(outcome.quality.max_outside_delta, 0);
    assert!(outcome.quality.filled_px > 2000);

    // 输出 2 联图（原图 | 修复后）。
    let out = repo_root().join("docs/assets/ai_suite/stage2");
    std::fs::create_dir_all(&out).unwrap();
    let mut strip: Image16 = image::ImageBuffer::from_pixel(w * 2, h, image::Rgba([0u16, 0, 0, 65535]));
    for y in 0..h {
        for x in 0..w {
            strip.put_pixel(x, y, *before.get_pixel(x, y));
            strip.put_pixel(w + x, y, *after.get_pixel(x, y));
        }
    }
    image::DynamicImage::ImageRgba16(strip)
        .to_rgba8()
        .save(out.join("street_scene_01_remove_passerby.png"))
        .unwrap();
    println!("输出：{}", out.join("street_scene_01_remove_passerby.png").display());
}
