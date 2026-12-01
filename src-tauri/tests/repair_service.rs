//! 修复服务（阶段 2）集成测试。
//!
//! 用合成场景验证「选区 → 修复 → 选区外保护」的真实行为；这不是视觉验收，
//! 视觉验收需要真实照片（阶段 2 的真实照片样本在素材到位后补充）。

use lumi_retouch_lib::ai_engine::inpaint::InpaintMethod;
use lumi_retouch_lib::ai_engine::repair::{
    capabilities, repair, selection_from_points, selection_from_stroke, RepairFeature,
    RepairRequest, RepairSelection,
};
use lumi_retouch_lib::image_engine::buffer::Image16;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{MaskPoint, MaskStroke};

/// 周期纹理 + 一块暗色「物体」。
fn street_scene(width: u32, height: u32) -> (Image16, (u32, u32, u32, u32)) {
    let mut image = Image16::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let stripe = ((x / 6) % 2) as f32 * 0.08;
            let base = 0.55 + stripe;
            image.put_pixel(
                x,
                y,
                image::Rgba([
                    (base * 65535.0) as u16,
                    (base * 65535.0) as u16,
                    (base * 65535.0) as u16,
                    u16::MAX,
                ]),
            );
        }
    }
    // 一块 24×20 的暗色物体，中心 (62, 58)。
    let object = (50u32, 48u32, 24u32, 20u32);
    for y in object.1..object.1 + object.3 {
        for x in object.0..object.0 + object.2 {
            image.put_pixel(x, y, image::Rgba([6000, 6000, 7000, u16::MAX]));
        }
    }
    (image, object)
}

fn mean_luma(image: &Image16, x0: u32, y0: u32, width: u32, height: u32) -> f32 {
    let mut sum = 0.0f64;
    let mut count = 0u32;
    for y in y0..y0 + height {
        for x in x0..x0 + width {
            let p = image.get_pixel(x, y).0;
            sum += (p[0] as f64 + p[1] as f64 + p[2] as f64) / (3.0 * 65535.0);
            count += 1;
        }
    }
    (sum / count as f64) as f32
}

#[test]
fn capability_table_is_available_and_honest() {
    let capabilities = capabilities();
    assert_eq!(capabilities.len(), 4);
    let ids: Vec<&str> = capabilities.iter().map(|c| c.feature.id()).collect();
    assert_eq!(ids, vec!["passerby", "tattoo", "beard", "object"]);
    for capability in capabilities {
        assert!(!capability.auto_detect);
        assert!(capability.auto_reason.unwrap().contains("模型"));
        assert!(capability.methods.contains(&"patch"));
    }
}

#[test]
fn stroke_repair_removes_object_and_protects_outside() {
    let (width, height) = (240u32, 160u32);
    let (mut image, object) = street_scene(width, height);
    let (original, _) = street_scene(width, height);
    // 用一笔涂抹覆盖物体（小选区，保证补丁有可用示例纹理）。
    let selection = selection_from_stroke(
        &[
            (
                (object.0 as f32 + 4.0) / width as f32,
                (object.1 as f32 + 4.0) / height as f32,
            ),
            (
                (object.0 + object.2 - 4) as f32 / width as f32,
                (object.1 + object.3 - 4) as f32 / height as f32,
            ),
        ],
        0.045,
    );
    let request = RepairRequest {
        feature: RepairFeature::Passerby,
        selection: &selection,
        method: InpaintMethod::Patch,
        strength: 1.0,
        feather_px: 1,
    };
    let report = repair(&mut image, &request, &CancelToken::default()).expect("修复应成功");
    assert!(report.region_pixels > 100);
    assert!(report.quality.filled_px > 0);
    assert_eq!(report.quality.degraded, None, "补丁方法不应降级");
    assert!(
        report.quality.max_outside_delta == 0,
        "选区外像素不得变化，实际 {}",
        report.quality.max_outside_delta
    );

    // 物体中心应该被周边纹理填回（亮度接近背景，而不是原来的暗块）。
    let center_x = object.0 + object.2 / 2;
    let center_y = object.1 + object.3 / 2;
    let after = mean_luma(&image, center_x, center_y, 1, 1);
    let before = mean_luma(&original, center_x, center_y, 1, 1);
    let background = mean_luma(&original, 10, 10, 8, 8);
    assert!(
        after > before + 0.25,
        "物体中心应被修复成背景亮度：before={before}, after={after}"
    );
    assert!(
        (after - background).abs() < (before - background).abs(),
        "修复后应更接近背景亮度"
    );

    // 远离选区的像素严格不变。
    for (x, y) in [(2u32, 2u32), (235, 150), (10, 140)] {
        assert_eq!(
            image.get_pixel(x, y).0,
            original.get_pixel(x, y).0,
            "选区外 ({x},{y}) 被修改"
        );
    }
}

#[test]
fn point_selection_repairs_small_object() {
    let (mut image, object) = street_scene(160, 120);
    let center_x = object.0 + object.2 / 2;
    let center_y = object.1 + object.3 / 2;
    let selection = selection_from_points(&[(
        center_x as f32 / 160.0,
        center_y as f32 / 120.0,
        0.10,
    )]);
    let request = RepairRequest {
        feature: RepairFeature::Object,
        selection: &selection,
        method: InpaintMethod::Fill,
        strength: 1.0,
        feather_px: 0,
    };
    let outcome = repair(&mut image, &request, &CancelToken::default()).unwrap();
    assert!(outcome.region_pixels > 50);
    assert!(outcome.quality.filled_px > 0);
}

#[test]
fn erase_stroke_removes_area_from_selection() {
    // 全身涂抹后擦掉中间，选区应只剩两侧。
    let selection = RepairSelection {
        strokes: vec![
            MaskStroke {
                erase: false,
                radius: 0.1,
                points: vec![MaskPoint { x: 0.3, y: 0.5 }, MaskPoint { x: 0.7, y: 0.5 }],
            },
            MaskStroke {
                erase: true,
                radius: 0.06,
                points: vec![MaskPoint { x: 0.5, y: 0.5 }],
            },
        ],
        ..RepairSelection::default()
    };
    let (mut image, _) = street_scene(200, 140);
    let request = RepairRequest {
        feature: RepairFeature::Tattoo,
        selection: &selection,
        method: InpaintMethod::Auto,
        strength: 1.0,
        feather_px: 0,
    };
    let outcome = repair(&mut image, &request, &CancelToken::default()).unwrap();
    // 有选区且执行成功；擦除效果由蒙版构建测试覆盖（选区像素数小于未擦除版本）。
    let mut selection_without_erase = selection.clone();
    selection_without_erase.strokes.pop();
    let mut other = street_scene(200, 140).0;
    let other_request = RepairRequest {
        feature: RepairFeature::Tattoo,
        selection: &selection_without_erase,
        method: InpaintMethod::Auto,
        strength: 1.0,
        feather_px: 0,
    };
    let without = repair(&mut other, &other_request, &CancelToken::default()).unwrap();
    assert!(
        outcome.region_pixels < without.region_pixels,
        "擦除后选区像素应更少：{} vs {}",
        outcome.region_pixels,
        without.region_pixels
    );
}

#[test]
fn all_four_features_run_through_same_engine() {
    for feature in [
        RepairFeature::Passerby,
        RepairFeature::Tattoo,
        RepairFeature::Beard,
        RepairFeature::Object,
    ] {
        let (mut image, _) = street_scene(160, 120);
        let selection = selection_from_points(&[(0.5, 0.5, 0.08)]);
        let request = RepairRequest {
            feature,
            selection: &selection,
            method: InpaintMethod::Auto,
            strength: 1.0,
            feather_px: 0,
        };
        let outcome = repair(&mut image, &request, &CancelToken::default()).unwrap();
        assert_eq!(outcome.feature, feature);
        assert!(outcome.quality.filled_px > 0, "{feature:?} 未填充像素");
    }
}
