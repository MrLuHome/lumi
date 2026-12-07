//! 阶段 B 验收（一）：合成痘印真值。
//!
//! 为什么必须用合成真值：
//! `beauty-validation/` 的 16 张图是**同一次夜景 cosplay 拍摄**（粉发/蓝发两个角色、
//! 重度妆造、闪光灯直打、人脸占画面 3%–8%），目录名 `01-acne` / `02-rough-tone` /
//! `03-good-skin` 是标签而不是真实条件 —— 图里没有痘。
//! 在这批图上调祛痘参数，等于把「误伤好皮肤」当成优化目标。
//! 证据：docs/assets/v2_phase_b/contact_sheet.jpg
//!
//! 本测试把「已知位置/已知大小/已知强度」的痘印注入真实照片，得到像素级真值，
//! 于是可以同时回答两个问题：
//!   ① 真痘印有没有被修掉（相对无瑕疵原图的距离是否下降）
//!   ② 没痘的地方有没有被误伤（真值区域之外的像素变化量）
//!
//! 运行：`cargo test --test v2_phase_b_blemish_synthetic -- --nocapture`

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::retouch::blemish::{repair_blemishes, BlemishReport};
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, SkinMask};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16, CHANNEL_MAX};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::ManualMask;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

/// 1600px 预览素材缓存（tests/fixtures/v2_preview/，由 `v2_preview_cache` 测试生成）。
///
/// 直接解码 beauty-validation 的 7728×5152 原图单张要 ~9 秒，并且会把 16GB 机器的
/// 交换区打满（实测 swap 7.7GB/8GB），因此测试优先读预缩放版本。
fn preview_path(rel: &str) -> PathBuf {
    let cached = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v2_preview")
        .join(
            rel.replace('/', "_")
                .replace(".JPG", ".jpg")
                .replace(".jpeg", ".jpg"),
        );
    if cached.exists() {
        return cached;
    }
    repo_root().join("beauty-validation").join(rel)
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

fn luma(pixel: [u16; 4]) -> f32 {
    (0.299 * pixel[0] as f32 + 0.587 * pixel[1] as f32 + 0.114 * pixel[2] as f32) / CHANNEL_MAX
}

/// 一颗合成痘印的注入参数。
struct Blot {
    cx: f32,
    cy: f32,
    radius: f32,
    /// 亮度压暗比例（0.12 = 压暗 12%）。
    darken: f32,
}

/// 在蒙版内部、远离边界的皮肤像素中放置互不重叠的合成痘印。
///
/// 只选 `alpha > 0.92` 且 5x5 邻域也全为皮肤的点，避免把痘印画到发际线/蒙版边缘上
/// —— 那会测成「边缘修复」而不是「痘印修复」。
fn place_blots(image: &Image16, mask: &SkinMask, count: usize) -> Vec<Blot> {
    // 只允许把合成痘印放在「无五官结构、无纹理」的光滑纯皮肤上。
    //
    // 早先版本只用「alpha > 0.92」选点，结果 12 颗痘印里有一半被注入到眼线/眉毛/
    // 唇纹上 —— 检测器出于保护五官本来就该跳过它们，测试却把这算成「没修掉」，
    // 于是改善率被结构性地压低并掩盖了真实的检测灵敏度。
    use lumi_retouch_lib::ai_engine::retouch::filter::{box_mean, luma as filter_luma};

    let (w, h) = (mask.width as usize, mask.height as usize);
    if w < 16 || h < 16 {
        return Vec::new();
    }
    let mut luma_plane = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let pix = image.get_pixel((mask.x0 + x as i32) as u32, (mask.y0 + y as i32) as u32);
            luma_plane[y * w + x] = filter_luma(pix.0);
        }
    }
    // 用积分图 O(1) 求 11×11 窗口均值与方差，判断「光滑」。
    let mut sums = vec![0f64; (w + 1) * (h + 1)];
    let mut squares = vec![0f64; (w + 1) * (h + 1)];
    for y in 0..h {
        for x in 0..w {
            let v = luma_plane[y * w + x] as f64;
            sums[(y + 1) * (w + 1) + (x + 1)] =
                v + sums[y * (w + 1) + (x + 1)] + sums[(y + 1) * (w + 1) + x]
                    - sums[y * (w + 1) + x];
            squares[(y + 1) * (w + 1) + (x + 1)] =
                v * v + squares[y * (w + 1) + (x + 1)] + squares[(y + 1) * (w + 1) + x]
                    - squares[y * (w + 1) + x];
        }
    }
    let window = 5usize;
    let area = ((2 * window + 1) * (2 * window + 1)) as f64;
    let rect = |table: &Vec<f64>, x0: usize, y0: usize, x1: usize, y1: usize| -> f64 {
        table[y1 * (w + 1) + x1] - table[y0 * (w + 1) + x1] - table[y1 * (w + 1) + x0]
            + table[y0 * (w + 1) + x0]
    };
    let alpha_eroded = box_mean(&mask.alpha, mask.width, mask.height, 2);
    let base_big = box_mean(&luma_plane, mask.width, mask.height, 12);

    let mut total = 0usize;
    let mut after_alpha = 0usize;
    let mut after_smooth = 0usize;
    let mut candidates: Vec<(f32, f32)> = Vec::new();
    for y in window..h.saturating_sub(window) {
        for x in window..w.saturating_sub(window) {
            let index = y * w + x;
            total += 1;
            if alpha_eroded[index] < 0.90 {
                continue;
            }
            after_alpha += 1;
            let s = rect(
                &sums,
                x - window,
                y - window,
                x + window + 1,
                y + window + 1,
            );
            let q = rect(
                &squares,
                x - window,
                y - window,
                x + window + 1,
                y + window + 1,
            );
            let mean = s / area;
            let variance = (q / area - mean * mean).max(0.0);
            // 11×11 窗口标准差 < 0.018：无睫毛/唇纹/高光边缘这类五官纹理。
            if variance.sqrt() > 0.018 {
                continue;
            }
            // 低频亮度也必须贴近基底，排除眼白/眼线这类「平滑但极暗」的结构。
            if (luma_plane[index] - base_big[index]).abs() > 0.045 {
                continue;
            }
            after_smooth += 1;
            candidates.push((x as f32, y as f32));
        }
    }
    eprintln!(
        "  place_blots: 扫描 {} px，蒙版腐蚀后 {}，光滑纯皮肤 {}",
        total, after_alpha, after_smooth
    );
    if candidates.is_empty() {
        return Vec::new();
    }
    // 最远点贪心：让痘印尽量分散，避免互相干扰检测。
    let mut picked: Vec<(f32, f32)> = Vec::new();
    picked.push(candidates[candidates.len() / 2]);
    while picked.len() < count.min(candidates.len()) {
        let mut best = None;
        let mut best_distance = -1.0f32;
        for &(x, y) in &candidates {
            let mut nearest = f32::MAX;
            for &(px, py) in &picked {
                let d = (x - px) * (x - px) + (y - py) * (y - py);
                nearest = nearest.min(d);
            }
            if nearest > best_distance {
                best_distance = nearest;
                best = Some((x, y));
            }
        }
        match best {
            Some(point) => picked.push(point),
            None => break,
        }
    }
    let radii = [3.0f32, 4.5, 6.5];
    let darkens = [0.12f32, 0.18, 0.26];
    picked
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| Blot {
            cx: mask.x0 as f32 + x,
            cy: mask.y0 as f32 + y,
            radius: radii[i % radii.len()],
            darken: darkens[i % darkens.len()],
        })
        .collect()
}

/// 注入痘印，返回每颗痘印的真值像素集合。
fn inject(image: &Image16, blots: &[Blot]) -> (Image16, Vec<Vec<u32>>) {
    let mut out = image.clone();
    let mut truth: Vec<Vec<u32>> = Vec::new();
    for blot in blots {
        let mut pixels = Vec::new();
        let reach = blot.radius * 1.6;
        let x_start = (blot.cx - reach).floor().max(0.0) as u32;
        let y_start = (blot.cy - reach).floor().max(0.0) as u32;
        let x_end = ((blot.cx + reach).ceil() as u32).min(image.width().saturating_sub(1));
        let y_end = ((blot.cy + reach).ceil() as u32).min(image.height().saturating_sub(1));
        for y in y_start..=y_end {
            for x in x_start..=x_end {
                let dx = x as f32 - blot.cx;
                let dy = y as f32 - blot.cy;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > blot.radius {
                    continue;
                }
                // 中心最强，边缘平滑衰减（模拟真实痘印的软边）。
                let t = 1.0 - (dist / blot.radius).powi(2);
                let falloff = t * t * (3.0 - 2.0 * t);
                // 保色相压暗：三通道同步乘性衰减，绿蓝再多衰减一点使其偏红。
                // 归一化后 0.299×0.55 + 0.701×1.18 ≈ 1，因此亮度下降量 ≈ darken×falloff，
                // 不会被「叠加式红色偏移」抵消（早先版本就是这样把注入的对比度抵消掉的）。
                let fall = blot.darken * falloff;
                let red_factor = 1.0 - fall * 0.55;
                let green_blue_factor = 1.0 - fall * 1.18;
                let pixel = out.get_pixel_mut(x, y);
                pixel.0[0] = (pixel.0[0] as f32 * red_factor)
                    .clamp(0.0, CHANNEL_MAX)
                    .round() as u16;
                pixel.0[1] = (pixel.0[1] as f32 * green_blue_factor)
                    .clamp(0.0, CHANNEL_MAX)
                    .round() as u16;
                pixel.0[2] = (pixel.0[2] as f32 * green_blue_factor)
                    .clamp(0.0, CHANNEL_MAX)
                    .round() as u16;
                pixels.push(y * image.width() + x);
                if dist <= blot.radius * 0.7 {
                    pixels.push(y * image.width() + x);
                }
            }
        }
        pixels.sort_unstable();
        pixels.dedup();
        truth.push(pixels);
    }
    (out, truth)
}

#[allow(dead_code)] // 保留：修复路径的独立入口，供后续对照实验复用
fn run_repair(image: &Image16, mask: &SkinMask) -> BlemishReport {
    let mut working = image.clone();
    // 与前端一致：ITEM_PROFILE.blemish = {blemish:90, spots:60, blackheads:35}
    // × MODE_FACTOR.natural(0.45) × strength(1.0)
    repair_blemishes(
        &mut working,
        mask,
        40.5,
        27.0,
        15.75,
        &[],
        &CancelToken::default(),
    )
    .expect("祛痘")
}

fn apply_and_measure(image: &Image16, mask: &SkinMask) -> (Image16, BlemishReport) {
    let mut working = image.clone();
    let report = repair_blemishes(
        &mut working,
        mask,
        40.5,
        27.0,
        15.75,
        &[],
        &CancelToken::default(),
    )
    .expect("祛痘");
    (working, report)
}

/// 蒙版内「非真值」像素上注入前后的平均变化量（误伤指标）。
fn collateral(
    image: &Image16,
    repaired: &Image16,
    mask: &SkinMask,
    truth: &[Vec<u32>],
) -> (f32, usize) {
    let mut marked = vec![false; (image.width() * image.height()) as usize];
    for blob in truth {
        for &index in blob {
            let x = index % image.width();
            let y = index / image.width();
            // 连真值周围 3px 也算「允许变化」，避免把软边算成误伤。
            for dy in -3i32..=3 {
                for dx in -3i32..=3 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= image.width() as i32 || ny >= image.height() as i32
                    {
                        continue;
                    }
                    marked[(ny as u32 * image.width() + nx as u32) as usize] = true;
                }
            }
        }
    }
    let mut sum = 0f64;
    let mut count = 0usize;
    for y in 0..mask.height {
        for x in 0..mask.width {
            let index = (y * mask.width + x) as usize;
            if mask.alpha[index] < 0.6 {
                continue;
            }
            let ix = (mask.x0 + x as i32) as u32;
            let iy = (mask.y0 + y as i32) as u32;
            if ix >= image.width() || iy >= image.height() {
                continue;
            }
            if marked[(iy * image.width() + ix) as usize] {
                continue;
            }
            let before = luma(image.get_pixel(ix, iy).0);
            let after = luma(repaired.get_pixel(ix, iy).0);
            sum += (after - before).abs() as f64;
            count += 1;
        }
    }
    (
        if count > 0 {
            (sum / count as f64) as f32
        } else {
            0.0
        },
        count,
    )
}

/// 真值区域相对「无瑕疵原图」的平均亮度距离。
fn truth_distance(clean: &Image16, image: &Image16, truth: &[Vec<u32>]) -> (f32, usize) {
    let mut sum = 0f64;
    let mut count = 0usize;
    for blob in truth {
        for &index in blob {
            let x = index % clean.width();
            let y = index / clean.width();
            sum += (luma(clean.get_pixel(x, y).0) - luma(image.get_pixel(x, y).0)).abs() as f64;
            count += 1;
        }
    }
    (
        if count > 0 {
            (sum / count as f64) as f32
        } else {
            0.0
        },
        count,
    )
}

#[test]
fn synthetic_blemish_acceptance() {
    let cases = [
        ("acne", preview_path("01-acne/DSCF0030.JPG")),
        ("good", preview_path("03-good-skin/DSCF0055.JPG")),
        ("sideface", preview_path("06-side-face/DSCF0052.JPG")),
    ];

    let mut total_truth = 0usize;
    let mut total_repaired = 0usize;
    let mut improvement_sum = 0f64;
    let mut improvement_cases = 0usize;
    let mut collateral_sum = 0f64;
    let mut collateral_cases = 0usize;

    for (name, path) in cases {
        let decoded = match decoder::decode(&path) {
            Ok(d) => d,
            Err(err) => {
                eprintln!("跳过 {name}: {err}");
                continue;
            }
        };
        let clean = fit_within(&decoded.image, 1600);
        let frame = match detect_first(&clean) {
            Some(f) => f,
            None => {
                eprintln!("跳过 {name}: 未检出人脸");
                continue;
            }
        };
        let mask = match build_skin_mask(&clean, &frame, &ManualMask::default()) {
            Ok(m) => m,
            Err(err) => {
                eprintln!("跳过 {name}: 蒙版失败 {err}");
                continue;
            }
        };

        // ① 干净图的误检基线：这批素材本身是妆造好皮肤，应该几乎不修。
        let (clean_repaired, clean_report) = apply_and_measure(&clean, &mask);
        let (clean_collateral, _) = collateral(&clean, &clean_repaired, &mask, &[]);
        let skin_pixels = mask.active_pixels().max(1);

        // ② 注入痘印后修复。
        let blots = place_blots(&clean, &mask, 12);
        if blots.is_empty() {
            eprintln!("跳过 {name}: 找不到足够大的纯皮肤区域");
            continue;
        }
        let (dirty, truth) = inject(&clean, &blots);
        let (fixed, report) = apply_and_measure(&dirty, &mask);

        let (before, truth_pixels) = truth_distance(&clean, &dirty, &truth);
        let (after, _) = truth_distance(&clean, &fixed, &truth);
        let improvement = if before > 1e-6 {
            1.0 - after / before
        } else {
            0.0
        };
        let (collateral_mean, collateral_pixels) = collateral(&dirty, &fixed, &mask, &[]);

        println!(
            "\n[{name}] 皮肤 {}px | 注入 {} 颗 / {}px | 修复 detected={} repaired={}\n  真值距离 {:.5} → {:.5}（改善 {:.1}%）\n  干净图误检 repaired={} px（{:.2}% 皮肤）| 干净图误伤 {:.5}\n  注入图蒙版内非真值像素 {:.5}（{}px）",
            skin_pixels,
            blots.len(),
            truth_pixels,
            report.detected,
            report.repaired,
            before,
            after,
            improvement * 100.0,
            clean_report.repaired,
            clean_report.repaired as f32 / skin_pixels as f32 * 100.0,
            clean_collateral,
            collateral_mean,
            collateral_pixels,
        );
        let _ = clean_collateral;

        total_truth += blots.len();
        total_repaired += report.repaired;
        improvement_sum += improvement as f64;
        improvement_cases += 1;
        collateral_sum += collateral_mean as f64;
        collateral_cases += 1;
    }

    let mean_improvement = improvement_sum / improvement_cases.max(1) as f64;
    let mean_collateral = collateral_sum / collateral_cases.max(1) as f64;
    println!(
        "\n合计：注入 {total_truth} 颗，修复 {total_repaired} 处，平均改善 {:.1}%，平均误伤 {:.5}",
        mean_improvement * 100.0,
        mean_collateral
    );

    assert!(improvement_cases >= 3, "至少要有 3 个样本跑通");
    assert!(
        mean_improvement > 0.35,
        "合成痘印的平均修复改善率只有 {:.1}%，祛痘仍然近乎无效",
        mean_improvement * 100.0
    );
    assert!(
        mean_collateral < 0.006,
        "非痘印区域平均变化 {:.4} 过大，说明修复在误伤健康皮肤",
        mean_collateral
    );
}

/// 调试：逐颗痘印对照修复前后的亮度，并打印检测/修复统计。
///
/// 运行：`cargo test --test v2_phase_b_blemish_synthetic debug_blot_repair -- --nocapture`
#[test]
fn debug_blot_repair() {
    use lumi_retouch_lib::ai_engine::retouch::blemish::diagnose_blemishes;

    let path = preview_path("01-acne/DSCF0030.JPG");
    let decoded = decoder::decode(&path).expect("解码");
    let clean = fit_within(&decoded.image, 1600);
    let frame = detect_first(&clean).expect("人脸");
    let mask = build_skin_mask(&clean, &frame, &ManualMask::default()).expect("蒙版");
    let blots = place_blots(&clean, &mask, 12);
    let (dirty, truth) = inject(&clean, &blots);
    let (fixed, report) = apply_and_measure(&dirty, &mask);
    let (_, stats) = diagnose_blemishes(&dirty, &mask, 40.5, 27.0, 15.75, &[]).expect("诊断");

    // 差异包围盒：修复到底改了哪一片？
    let mut changed = 0usize;
    let (mut minx, mut miny, mut maxx, mut maxy) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for y in 0..clean.height() {
        for x in 0..clean.width() {
            if (luma(dirty.get_pixel(x, y).0) - luma(fixed.get_pixel(x, y).0)).abs() > 1.0 / 255.0 {
                changed += 1;
                minx = minx.min(x);
                miny = miny.min(y);
                maxx = maxx.max(x);
                maxy = maxy.max(y);
            }
        }
    }
    println!(
        "\n变化像素 {} 个，包围盒 ({minx},{miny})-({maxx},{maxy})",
        changed
    );
    // 变化像素到最近痘印中心的距离分布
    let mut near = [0usize; 6];
    let mut samples: Vec<(u32, u32)> = Vec::new();
    for y in 0..clean.height() {
        for x in 0..clean.width() {
            if (luma(dirty.get_pixel(x, y).0) - luma(fixed.get_pixel(x, y).0)).abs() > 1.0 / 255.0 {
                if samples.len() < 12 {
                    samples.push((x, y));
                }
                let mut best = f32::MAX;
                for blot in &blots {
                    best = best
                        .min(((x as f32 - blot.cx).powi(2) + (y as f32 - blot.cy).powi(2)).sqrt());
                }
                let slot = if best < 3.0 {
                    0
                } else if best < 6.0 {
                    1
                } else if best < 10.0 {
                    2
                } else if best < 20.0 {
                    3
                } else if best < 40.0 {
                    4
                } else {
                    5
                };
                near[slot] += 1;
            }
        }
    }
    println!(
        "到最近痘印中心距离: <3px={} <6={} <10={} <20={} <40={} >=40={}",
        near[0], near[1], near[2], near[3], near[4], near[5]
    );
    println!("变化样本: {:?}", samples);
    println!(
        "mask ROI origin=({},{}) size={}x{} image={}x{}",
        mask.x0,
        mask.y0,
        mask.width,
        mask.height,
        clean.width(),
        clean.height()
    );

    println!("\n=== 统计 ===");
    println!(
        "ROI {}x{} skin={} base_r={} sigma={:.5}",
        mask.width, mask.height, stats.skin_pixels, stats.base_radius, stats.noise_sigma
    );
    println!(
        "cand={} ({:.2}%) conn={} 小={} 大={} 形={} 对比={} pass={}({}px) sel={} rep_px={}",
        stats.candidate_pixels,
        stats.candidate_ratio * 100.0,
        stats.raw_components,
        stats.dropped_too_small,
        stats.dropped_too_large,
        stats.dropped_shape,
        stats.dropped_contrast,
        stats.passed_components,
        stats.passed_pixels,
        stats.selected,
        stats.repaired_pixels
    );
    println!(
        "report detected={} repaired={}",
        report.detected, report.repaired
    );

    println!("\n=== 中心点残差 vs 门限 ===");
    for (i, blot) in blots.iter().enumerate() {
        let cx = blot.cx as i32;
        let cy = blot.cy as i32;
        let mut sum = 0f32;
        let mut n = 0f32;
        for dy in -10..=10i32 {
            for dx in -10..=10i32 {
                let px = cx + dx;
                let py = cy + dy;
                if px < 0 || py < 0 || px as u32 >= dirty.width() || py as u32 >= dirty.height() {
                    continue;
                }
                sum += luma(dirty.get_pixel(px as u32, py as u32).0);
                n += 1.0;
            }
        }
        let base = sum / n.max(1.0);
        let center = luma(dirty.get_pixel(cx as u32, cy as u32).0);
        let residual = center - base;
        let lx = cx - mask.x0;
        let ly = cy - mask.y0;
        let alpha = mask.alpha[(ly as u32 * mask.width + lx as u32) as usize];
        let luma_scale = (0.45 + 0.55 * (base / 0.55).clamp(0.40, 1.30)).clamp(0.60, 1.25);
        let thresh = 0.030 + 0.022 * (1.0 - 40.5f32 / 100.0);
        println!(
            "#{i:2} alpha={:.2} luma={:.3} base10={:.3} residual={:+.4} | 需 < {:+.4} (thr {:.4}×{:.2}) 且 > {:+.4}",
            alpha, center, base, residual, -(thresh * luma_scale), thresh, luma_scale,
            -0.22f32 * (base / 0.55).clamp(0.45, 1.25)
        );
    }

    println!("\n=== 组件（图像坐标） ===");
    for (i, box_) in stats.component_boxes.iter().enumerate() {
        println!(
            "cmp#{i:2} ({},{})-({},{}) size {}x{}",
            mask.x0 + box_.0,
            mask.y0 + box_.1,
            mask.x0 + box_.2,
            mask.y0 + box_.3,
            box_.2 - box_.0 + 1,
            box_.3 - box_.1 + 1
        );
    }
    println!(
        "修复的组件: {:?}",
        stats
            .repaired_boxes
            .iter()
            .map(|b| (mask.x0 + b.0, mask.y0 + b.1))
            .collect::<Vec<_>>()
    );

    println!("\n=== 逐颗 ===");
    for (i, blot) in blots.iter().enumerate() {
        let pixels = &truth[i];
        let mut c = 0f64;
        let mut d = 0f64;
        let mut f = 0f64;
        for &index in pixels {
            let x = index % clean.width();
            let y = index / clean.width();
            c += luma(clean.get_pixel(x, y).0) as f64;
            d += luma(dirty.get_pixel(x, y).0) as f64;
            f += luma(fixed.get_pixel(x, y).0) as f64;
        }
        let n = pixels.len() as f64;
        println!(
            "#{i:2} r={:.1} darken={:.2} 中心=({:.0},{:.0}) | 干净 {:.4} 脏 {:.4} 修复后 {:.4}",
            blot.radius,
            blot.darken,
            blot.cx,
            blot.cy,
            c / n,
            d / n,
            f / n
        );
    }
}

/// 可视化：皮肤蒙版 / 候选像素 / 检测组件，输出到 docs/assets/v2_phase_b/。
///
/// 运行：`cargo test --test v2_phase_b_blemish_synthetic debug_dump_maps -- --nocapture`
#[test]
fn debug_dump_maps() {
    use image::{Rgba, RgbaImage};
    use lumi_retouch_lib::ai_engine::retouch::filter::{box_mean, luma as filter_luma};

    let path = preview_path("01-acne/DSCF0030.JPG");
    let decoded = decoder::decode(&path).expect("解码");
    let clean = fit_within(&decoded.image, 1600);
    let frame = detect_first(&clean).expect("人脸");
    let mask = build_skin_mask(&clean, &frame, &ManualMask::default()).expect("蒙版");
    let out = repo_root().join("docs/assets/v2_phase_b");
    std::fs::create_dir_all(&out).expect("目录");

    let (w, h) = (mask.width as usize, mask.height as usize);
    let mut luma_plane = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let ix = (mask.x0 + x as i32) as u32;
            let iy = (mask.y0 + y as i32) as u32;
            luma_plane[y * w + x] = filter_luma(clean.get_pixel(ix, iy).0);
        }
    }
    // 蒙版腐蚀：与 blemish.rs 的 skin_confidence 保持一致。
    let alpha_plane: Vec<f32> = mask.alpha.iter().map(|a| a.clamp(0.0, 1.0)).collect();
    let skin_confidence = box_mean(&alpha_plane, mask.width, mask.height, 3);
    let r_large = ((mask.width as f32 * 0.075).round() as u32).clamp(10, 48);
    let base = box_mean(&luma_plane, mask.width, mask.height, r_large);
    let threshold = 0.030 + 0.022 * (1.0 - 40.5f32 / 100.0);

    let mut overlay = RgbaImage::new(mask.width, mask.height);
    let mut candidates = 0usize;
    for y in 0..h {
        for x in 0..w {
            let index = y * w + x;
            let alpha = mask.alpha[index];
            let base_v = base[index];
            let luma_scale = (0.45 + 0.55 * (base_v / 0.55).clamp(0.40, 1.30)).clamp(0.60, 1.25);
            let local_thresh = threshold * luma_scale;
            let local_dark_cut = -0.22 * (base_v / 0.55).clamp(0.45, 1.25);
            let residual = luma_plane[index] - base_v;
            let is_candidate = skin_confidence[index] > 0.85
                && residual < -local_thresh
                && residual > local_dark_cut
                && luma_plane[index] > 0.04;
            if is_candidate {
                candidates += 1;
            }
            let skin = (alpha * 255.0) as u8;
            let px = if is_candidate {
                Rgba([255, 0, 0, 255])
            } else if alpha > 0.35 {
                Rgba([
                    luma_plane[index].clamp(0.0, 1.0).mul_add(160.0, 40.0) as u8,
                    160,
                    skin,
                    255,
                ])
            } else {
                Rgba([0, 0, 0, 255])
            };
            overlay.put_pixel(x as u32, y as u32, px);
        }
    }
    overlay.save(out.join("roi_candidates.png")).expect("写图");

    // 原图 ROI 放大 3 倍（便于看清皮肤纹理）。
    let mut crop = RgbaImage::new(mask.width * 3, mask.height * 3);
    for y in 0..mask.height * 3 {
        for x in 0..mask.width * 3 {
            let sx = (mask.x0 + (x / 3) as i32) as u32;
            let sy = (mask.y0 + (y / 3) as i32) as u32;
            let p = clean.get_pixel(sx, sy).0;
            crop.put_pixel(
                x,
                y,
                Rgba([
                    (p[0] / 257) as u8,
                    (p[1] / 257) as u8,
                    (p[2] / 257) as u8,
                    255,
                ]),
            );
        }
    }
    crop.save(out.join("roi_face_3x.png")).expect("写图");

    println!(
        "ROI {}x{} r_large={} threshold={:.4} candidates={} ({:.2}%)",
        mask.width,
        mask.height,
        r_large,
        threshold,
        candidates,
        candidates as f32 / mask.active_pixels().max(1) as f32 * 100.0
    );
}
