//! AI 修复图层接入渲染管线的集成测试（阶段 2）。
//!
//! 验证：修复图层真实改变像素、选区外像素不变、预览/导出在不同分辨率下
//! 都能重建同一归一化选区并完成修复、空图层不影响渲染结果。

use lumi_retouch_lib::image_engine::buffer::Image16;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::params::{
    EditParams, MaskPoint, MaskStroke, RepairFeatureKind, RepairLayer, RepairMethodKind,
};
use lumi_retouch_lib::image_engine::pipeline;

fn scene(width: u32, height: u32) -> Image16 {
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
    // 暗色物体（模拟路人），中心相对位置固定在 (0.5, 0.5)。
    let (cx, cy) = (width as f32 * 0.5, height as f32 * 0.5);
    let half_w = (width as f32 * 0.05) as u32;
    let half_h = (height as f32 * 0.05) as u32;
    for y in (cy as u32 - half_h)..(cy as u32 + half_h) {
        for x in (cx as u32 - half_w)..(cx as u32 + half_w) {
            image.put_pixel(x, y, image::Rgba([6000, 6000, 7000, u16::MAX]));
        }
    }
    image
}

fn repair_layer() -> RepairLayer {
    RepairLayer {
        id: 1,
        feature: RepairFeatureKind::Passerby,
        method: RepairMethodKind::Patch,
        enabled: true,
        strokes: vec![MaskStroke {
            erase: false,
            radius: 0.06,
            points: vec![
                MaskPoint { x: 0.47, y: 0.47 },
                MaskPoint { x: 0.53, y: 0.53 },
            ],
        }],
        points: Vec::new(),
        invert: false,
        strength: 1.0,
        feather_px: 1,
    }
}

fn mean_luma(image: &Image16, cx: f32, cy: f32) -> f32 {
    let (width, height) = image.dimensions();
    let mut sum = 0.0f64;
    let mut count = 0u32;
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 - cx * width as f32;
            let dy = y as f32 - cy * height as f32;
            if dx * dx + dy * dy <= (width as f32 * 0.02).powi(2) {
                let p = image.get_pixel(x, y).0;
                sum += (p[0] as f64 + p[1] as f64 + p[2] as f64) / (3.0 * 65535.0);
                count += 1;
            }
        }
    }
    if count == 0 {
        return 0.0;
    }
    (sum / count as f64) as f32
}

#[test]
fn repair_layer_changes_pixels_and_protects_outside() {
    let source = scene(320, 240);
    let params = EditParams {
        repair_layers: vec![repair_layer()],
        ..EditParams::default()
    };
    let rendered = pipeline::render(&source, &params, &[], &CancelToken::default())
        .expect("渲染应成功");

    // 物体中心被修复（亮度接近条纹背景，明显高于原暗块）。
    let before = mean_luma(&source, 0.5, 0.5);
    let after = mean_luma(&rendered, 0.5, 0.5);
    assert!(
        after > before + 0.2,
        "修复后中心应更亮：before={before}, after={after}"
    );

    // 远离选区（左上角）逐像素不变。
    for (x, y) in [(3u32, 3u32), (10, 8), (300, 230)] {
        assert_eq!(
            rendered.get_pixel(x, y).0,
            source.get_pixel(x, y).0,
            "选区外 ({x},{y}) 被修改"
        );
    }
}

#[test]
fn repair_layer_works_at_multiple_resolutions() {
    // 归一化选区在不同分辨率重建，都能完成修复（预览/导出共用同一参数）。
    for (width, height) in [(240u32, 180u32), (480, 360)] {
        let source = scene(width, height);
        let params = EditParams {
            repair_layers: vec![repair_layer()],
            ..EditParams::default()
        };
        let rendered = pipeline::render(&source, &params, &[], &CancelToken::default())
            .expect("渲染应成功");
        let before = mean_luma(&source, 0.5, 0.5);
        let after = mean_luma(&rendered, 0.5, 0.5);
        assert!(
            after > before + 0.15,
            "{width}x{height} 修复失败：before={before}, after={after}"
        );
    }
}

#[test]
fn empty_repair_layer_keeps_pixels_identical() {
    let source = scene(160, 120);
    let params = EditParams {
        repair_layers: vec![RepairLayer {
            strokes: Vec::new(),
            points: Vec::new(),
            ..repair_layer()
        }],
        ..EditParams::default()
    };
    let rendered =
        pipeline::render(&source, &params, &[], &CancelToken::default()).expect("渲染应成功");
    for y in (0..120).step_by(7) {
        for x in (0..160).step_by(7) {
            assert_eq!(
                rendered.get_pixel(x, y).0,
                source.get_pixel(x, y).0,
                "空图层不应改变像素 ({x},{y})"
            );
        }
    }
}
