//! 阶段 6 性能优化：磨皮引擎内部耗时定位（引导滤波 vs 双边网格各阶段）。

use std::time::Instant;

use lumi_retouch_lib::ai_engine::retouch::bilateral_grid::{
    bilateral_grid_smooth_with_stats, params_from_strength,
};
use lumi_retouch_lib::image_engine::cancel::CancelToken;

fn synth_rgb(width: u32, height: u32) -> Vec<f32> {
    let mut rgb = vec![0f32; (width * height * 3) as usize];
    for y in 0..height {
        for x in 0..width {
            let px = ((y * width + x) * 3) as usize;
            let base = 0.55 + 0.05 * ((x / 7 + y / 5) % 3) as f32;
            let grain = ((x as f32 * 12.9898 + y as f32 * 78.233).sin() * 0.5 + 0.5) * 0.02;
            rgb[px] = (base + grain).clamp(0.0, 1.0);
            rgb[px + 1] = (base * 0.96 + grain).clamp(0.0, 1.0);
            rgb[px + 2] = (base * 0.92 + grain).clamp(0.0, 1.0);
        }
    }
    rgb
}

#[test]
#[ignore = "性能定位：cargo test --release --test stage6_grid_profile -- --ignored --nocapture"]
fn grid_stage_profile() {
    let (width, height) = (761u32, 1111u32);
    let mask: Vec<f32> = (0..(width as usize * height as usize))
        .map(|index| {
            let x = index % width as usize;
            let y = index / width as usize;
            let inside = x > 40 && x + 40 < width as usize && y > 40 && y + 40 < height as usize;
            if inside {
                1.0
            } else {
                0.0
            }
        })
        .collect();
    let params = params_from_strength(40.0, 58.5, 32.2);
    println!(
        "params: sigma_s={:.2} sigma_r={:.4} levels={} strength={:.3}",
        params.sigma_s, params.sigma_r, params.levels, params.strength
    );

    let mut rgb = synth_rgb(width, height);
    let started = Instant::now();
    let stats = bilateral_grid_smooth_with_stats(
        &mut rgb,
        width,
        height,
        Some(&mask),
        &params,
        &CancelToken::default(),
    )
    .expect("grid");
    println!(
        "grid total: {}ms splat={}ms blur={}ms slice={}ms cells={} grid_bytes={}",
        started.elapsed().as_millis(),
        stats.splat_ms,
        stats.blur_ms,
        stats.slice_ms,
        stats.max_cells,
        stats.max_grid_bytes
    );
    for (level, down_ms, grid_ms, up_ms) in &stats.level_ms {
        println!("  level {level}: down={down_ms}ms grid={grid_ms}ms up={up_ms}ms");
    }

    // 引导滤波（频率分离）：单独测 3 通道。
    let image = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(width, height, |x, y| {
        let px = ((y * width + x) * 3) as usize;
        image::Rgba([
            (rgb[px] * 65535.0) as u16,
            (rgb[px + 1] * 65535.0) as u16,
            (rgb[px + 2] * 65535.0) as u16,
            65535,
        ])
    });
    let mask16 = lumi_retouch_lib::ai_engine::skin_segmentation::SkinMask {
        x0: 0,
        y0: 0,
        width,
        height,
        alpha: mask.clone(),
    };
    let started = Instant::now();
    let split = lumi_retouch_lib::ai_engine::retouch::frequency::split(
        &image,
        &mask16,
        14,
        0.0123,
        &CancelToken::default(),
    )
    .expect("split");
    println!(
        "split(total incl guided): {}ms",
        started.elapsed().as_millis()
    );
    std::hint::black_box(split);
}
