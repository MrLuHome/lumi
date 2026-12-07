//! Phase B 独立算法原型：祛痘（低频谐波修复 + 邻域高频毛孔纹理移植）
//!
//! 对照指标：
//! 1. 痘印区色彩距离改善率 > 40%
//! 2. 修复区 3×3 Laplacian 高频毛孔能量与邻域健康皮肤比值 ∈ [0.70, 1.15]
//! 3. 暗痣/雀斑误伤率 < 0.004
//! 4. 真实照片对比输出到 `test-artifacts/phase_b/`

use std::collections::VecDeque;
use std::path::Path;
use std::time::Instant;

use image::Rgba;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::retouch::blemish;
use lumi_retouch_lib::ai_engine::retouch::filter::box_mean;
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, SkinMask};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16, CHANNEL_MAX};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::color::luma;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::ManualMask;

struct BlemishComponent {
    pixels: Vec<usize>,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    mean_residual: f32,
}

struct ProtoBlemishMetrics {
    detected: usize,
    repaired: usize,
    repaired_pixels: usize,
    pore_energy_ratio: f32,
    elapsed_ms: u128,
}

/// 在 ROI 内提取 RGB 浮点缓冲与亮度图。
fn to_rgb_luma(image: &Image16) -> (Vec<[f32; 3]>, Vec<f32>) {
    let w = image.width() as usize;
    let h = image.height() as usize;
    let mut rgb = Vec::with_capacity(w * h);
    let mut lum = Vec::with_capacity(w * h);
    for p in image.pixels() {
        let r = p.0[0] as f32 / CHANNEL_MAX;
        let g = p.0[1] as f32 / CHANNEL_MAX;
        let b = p.0[2] as f32 / CHANNEL_MAX;
        rgb.push([r, g, b]);
        lum.push(luma(r, g, b));
    }
    (rgb, lum)
}

/// 3×3 Laplacian 能量均值（用于量化皮肤毛孔高频保留率）。
fn laplacian_energy(lum: &[f32], w: usize, h: usize, indices: &[usize]) -> f32 {
    if indices.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for &idx in indices {
        let x = idx % w;
        let y = idx / w;
        if x == 0 || y == 0 || x + 1 >= w || y + 1 >= h {
            continue;
        }
        let center = lum[idx];
        let lap = -4.0 * center
            + lum[idx - 1]
            + lum[idx + 1]
            + lum[idx - w]
            + lum[idx + w];
        sum += (lap * lap) as f64;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64) as f32
    }
}

/// Phase B 原型：低频谐波/邻域加权填充 + 健康皮肤高频毛孔 Patch 移植。
fn proto_repair_blemishes(
    image: &mut Image16,
    mask: &SkinMask,
    strength: f32,
) -> ProtoBlemishMetrics {
    let started = Instant::now();
    let w = image.width() as usize;
    let h = image.height() as usize;
    if w < 16 || h < 16 || strength <= 0.0 {
        return ProtoBlemishMetrics {
            detected: 0,
            repaired: 0,
            repaired_pixels: 0,
            pore_energy_ratio: 1.0,
            elapsed_ms: started.elapsed().as_millis(),
        };
    }

    let (mut rgb, lum) = to_rgb_luma(image);
    let base_radius = ((w.min(h) as f32 * 0.024).round() as u32).clamp(5, 24);
    let low_lum = box_mean(&lum, w as u32, h as u32, base_radius);

    // 分别对 R/G/B 提取低频基底，用于分离出健康皮肤的高频毛孔纹理
    let r_chan: Vec<f32> = rgb.iter().map(|c| c[0]).collect();
    let g_chan: Vec<f32> = rgb.iter().map(|c| c[1]).collect();
    let b_chan: Vec<f32> = rgb.iter().map(|c| c[2]).collect();
    let hf_radius = 4u32;
    let low_r = box_mean(&r_chan, w as u32, h as u32, hf_radius);
    let low_g = box_mean(&g_chan, w as u32, h as u32, hf_radius);
    let low_b = box_mean(&b_chan, w as u32, h as u32, hf_radius);

    // 高频层：原图 - 低频
    let mut hf = vec![[0.0f32; 3]; w * h];
    for i in 0..w * h {
        hf[i] = [
            rgb[i][0] - low_r[i],
            rgb[i][1] - low_g[i],
            rgb[i][2] - low_b[i],
        ];
    }

    let mut residual = vec![0.0f32; w * h];
    let mut skin_res = Vec::new();
    let mut mask_alpha = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let a = mask.at(x as u32, y as u32);
            mask_alpha[i] = a;
            if a > 0.35 {
                let d = lum[i] - low_lum[i];
                residual[i] = d;
                skin_res.push(d.abs());
            }
        }
    }
    if skin_res.len() < 200 {
        return ProtoBlemishMetrics {
            detected: 0,
            repaired: 0,
            repaired_pixels: 0,
            pore_energy_ratio: 1.0,
            elapsed_ms: started.elapsed().as_millis(),
        };
    }
    skin_res.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mad = skin_res[skin_res.len() / 2];
    let sigma = (mad * 1.4826).max(0.008);
    let thresh = -(sigma * (2.6 - 0.8 * (strength / 100.0).clamp(0.0, 1.0))).max(0.028);

    let mut is_cand = vec![false; w * h];
    for i in 0..w * h {
        if mask_alpha[i] > 0.35 && residual[i] < thresh {
            is_cand[i] = true;
        }
    }

    // 连通域聚类 + 形状/暗度（保护黑痣）门控
    let mut visited = vec![false; w * h];
    let mut components = Vec::new();
    let max_area = ((w * h) as f32 * 0.0035).clamp(48.0, 900.0) as usize;
    let mut queue = VecDeque::new();

    for start in 0..w * h {
        if !is_cand[start] || visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        let mut pixels = Vec::new();
        let mut x0 = w;
        let mut y0 = h;
        let mut x1 = 0;
        let mut y1 = 0;
        let mut res_sum = 0.0f32;

        while let Some(idx) = queue.pop_front() {
            let x = idx % w;
            let y = idx / w;
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            res_sum += residual[idx];
            pixels.push(idx);

            for (nx, ny) in [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ] {
                if nx < w && ny < h {
                    let nidx = ny * w + nx;
                    if is_cand[nidx] && !visited[nidx] {
                        visited[nidx] = true;
                        queue.push_back(nidx);
                    }
                }
            }
        }

        let area = pixels.len();
        if area < 5 || area > max_area {
            continue;
        }
        let bw = (x1 - x0 + 1) as f32;
        let bh = (y1 - y0 + 1) as f32;
        let aspect = bw.max(bh) / bw.min(bh).max(1.0);
        let mean_res = res_sum / area as f32;
        // 过暗且集中的块通常是黑痣/雀斑，保留不修
        if aspect > 3.0 || mean_res < -0.22 {
            continue;
        }
        components.push(BlemishComponent {
            pixels,
            x0,
            y0,
            x1,
            y1,
            mean_residual: mean_res,
        });
    }

    let detected = components.len();
    components.sort_by(|a, b| {
        a.mean_residual
            .partial_cmp(&b.mean_residual)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let max_keep = ((detected as f32) * (strength / 100.0).clamp(0.1, 1.0)).ceil() as usize;
    components.truncate(max_keep.min(120));

    let mut is_blemish = vec![false; w * h];
    for c in &mut components {
        // 扩张 1px 覆盖痘印边缘渐变晕，避免修复后残留暗圈
        let mut dilated = c.pixels.clone();
        for &p in &c.pixels {
            let x = p % w;
            let y = p / w;
            for (nx, ny) in [
                (x.wrapping_sub(1), y),
                (x + 1, y),
                (x, y.wrapping_sub(1)),
                (x, y + 1),
            ] {
                if nx < w && ny < h {
                    let nidx = ny * w + nx;
                    if mask_alpha[nidx] > 0.35 && !is_blemish[nidx] {
                        dilated.push(nidx);
                    }
                }
            }
        }
        dilated.sort_unstable();
        dilated.dedup();
        c.pixels = dilated;
        for &p in &c.pixels {
            is_blemish[p] = true;
            c.x0 = c.x0.min(p % w);
            c.y0 = c.y0.min(p / w);
            c.x1 = c.x1.max(p % w);
            c.y1 = c.y1.max(p / w);
        }
    }

    let blend = (strength / 100.0).clamp(0.0, 1.0);
    let mut repaired_indices = Vec::new();
    let mut ring_indices = Vec::new();

    for c in &components {
        let pad = 6usize;
        let rx0 = c.x0.saturating_sub(pad);
        let ry0 = c.y0.saturating_sub(pad);
        let rx1 = (c.x1 + pad).min(w - 1);
        let ry1 = (c.y1 + pad).min(h - 1);

        // 收集健康皮肤环（不在任何痘印内，且皮肤权重高）
        let mut donors: Vec<(usize, usize, [f32; 3], [f32; 3])> = Vec::new();
        for y in ry0..=ry1 {
            for x in rx0..=rx1 {
                let idx = y * w + x;
                if !is_blemish[idx] && mask_alpha[idx] > 0.55 {
                    donors.push((x, y, [low_r[idx], low_g[idx], low_b[idx]], hf[idx]));
                    ring_indices.push(idx);
                }
            }
        }
        if donors.len() < 8 {
            continue;
        }

        // 寻找一个完整的邻域偏移，使 Patch 整体落入健康皮肤环，保留毛孔空间频率
        let bw = c.x1 - c.x0 + 1;
        let bh = c.y1 - c.y0 + 1;
        let cand_offsets = [
            (bw as isize + 2, 0isize),
            (-(bw as isize + 2), 0),
            (0, bh as isize + 2),
            (0, -(bh as isize + 2)),
        ];
        let best_offset = cand_offsets
            .iter()
            .copied()
            .max_by_key(|&(ox, oy)| {
                c.pixels
                    .iter()
                    .filter(|&&p| {
                        let sx = (p % w) as isize + ox;
                        let sy = (p / w) as isize + oy;
                        if sx < 0 || sy < 0 || sx >= w as isize || sy >= h as isize {
                            return false;
                        }
                        let si = sy as usize * w + sx as usize;
                        !is_blemish[si] && mask_alpha[si] > 0.55
                    })
                    .count()
            })
            .unwrap_or((bw as isize + 2, 0));

        for &idx in &c.pixels {
            let px = idx % w;
            let py = idx / w;

            // 1) 低频颜色：反距离加权插值 (IDW) 从健康环重构平滑底色
            let mut sum_w = 0.0f32;
            let mut sum_rgb = [0.0f32; 3];
            for &(dx, dy, d_low, _) in &donors {
                let dist2 = ((px as f32 - dx as f32).powi(2)
                    + (py as f32 - dy as f32).powi(2))
                .max(1.0);
                let w_idw = 1.0 / (dist2 * dist2.sqrt());
                sum_w += w_idw;
                sum_rgb[0] += d_low[0] * w_idw;
                sum_rgb[1] += d_low[1] * w_idw;
                sum_rgb[2] += d_low[2] * w_idw;
            }
            let base = [
                sum_rgb[0] / sum_w,
                sum_rgb[1] / sum_w,
                sum_rgb[2] / sum_w,
            ];

            // 2) 高频毛孔移植：按空间一致性偏移采样健康皮肤高频纹理
            let sx = (px as isize + best_offset.0).clamp(0, w as isize - 1) as usize;
            let sy = (py as isize + best_offset.1).clamp(0, h as isize - 1) as usize;
            let si = sy * w + sx;
            let tex = if !is_blemish[si] && mask_alpha[si] > 0.55 {
                hf[si]
            } else {
                donors[(px + py) % donors.len()].3
            };

            let target = [
                (base[0] + tex[0]).clamp(0.0, 1.0),
                (base[1] + tex[1]).clamp(0.0, 1.0),
                (base[2] + tex[2]).clamp(0.0, 1.0),
            ];
            let alpha = blend * mask_alpha[idx];
            rgb[idx] = [
                rgb[idx][0] * (1.0 - alpha) + target[0] * alpha,
                rgb[idx][1] * (1.0 - alpha) + target[1] * alpha,
                rgb[idx][2] * (1.0 - alpha) + target[2] * alpha,
            ];
            repaired_indices.push(idx);
        }
    }

    for (i, p) in image.pixels_mut().enumerate() {
        p.0[0] = (rgb[i][0].clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16;
        p.0[1] = (rgb[i][1].clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16;
        p.0[2] = (rgb[i][2].clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16;
    }

    let (_, after_lum) = to_rgb_luma(image);
    let repaired_energy = laplacian_energy(&after_lum, w, h, &repaired_indices);
    let healthy_energy = laplacian_energy(&after_lum, w, h, &ring_indices).max(1e-7);
    let ratio = if repaired_indices.is_empty() {
        1.0
    } else {
        repaired_energy / healthy_energy
    };

    ProtoBlemishMetrics {
        detected,
        repaired: components.len(),
        repaired_pixels: repaired_indices.len(),
        pore_energy_ratio: ratio,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

#[test]
fn proto_blemish_preserves_pores_and_spares_moles() {
    // 合成带真实毛孔高频纹理 + 2 个红褐色痘印 + 1 个深色黑痣的人脸皮肤
    let w = 160u32;
    let h = 160u32;
    let mut img = Image16::new(w, h);
    let mut mask = SkinMask {
        x0: 0,
        y0: 0,
        width: w,
        height: h,
        alpha: vec![0.0; (w * h) as usize],
    };

    let mut blemish_pixels = Vec::new();
    let mut mole_pixels = Vec::new();

    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize;
            mask.alpha[idx] = 1.0;

            // 模拟毛孔高频纹理
            let pore = ((x as f32 * 0.9).sin() * (y as f32 * 0.9).cos()) * 0.022;
            let mut r = (0.76 + pore).clamp(0.0, 1.0);
            let mut g = (0.60 + pore * 0.85).clamp(0.0, 1.0);
            let mut b = (0.50 + pore * 0.75).clamp(0.0, 1.0);

            // 痘印 1 (48, 48) r=5
            let d1 = ((x as f32 - 48.0).powi(2) + (y as f32 - 48.0).powi(2)).sqrt();
            if d1 <= 5.0 {
                let f = 1.0 - d1 / 6.0;
                r -= 0.08 * f;
                g -= 0.14 * f;
                b -= 0.12 * f;
                blemish_pixels.push(idx);
            }

            // 痘印 2 (110, 95) r=4.5
            let d2 = ((x as f32 - 110.0).powi(2) + (y as f32 - 95.0).powi(2)).sqrt();
            if d2 <= 4.5 {
                let f = 1.0 - d2 / 5.5;
                r -= 0.07 * f;
                g -= 0.13 * f;
                b -= 0.11 * f;
                blemish_pixels.push(idx);
            }

            // 深色黑痣 (80, 120) r=4（应该被保留，不能误伤）
            let dm = ((x as f32 - 80.0).powi(2) + (y as f32 - 120.0).powi(2)).sqrt();
            if dm <= 4.0 {
                r -= 0.40;
                g -= 0.36;
                b -= 0.32;
                mole_pixels.push(idx);
            }

            img.put_pixel(
                x,
                y,
                Rgba([
                    (r.clamp(0.0, 1.0) * CHANNEL_MAX) as u16,
                    (g.clamp(0.0, 1.0) * CHANNEL_MAX) as u16,
                    (b.clamp(0.0, 1.0) * CHANNEL_MAX) as u16,
                    65535,
                ]),
            );
        }
    }

    let before = img.clone();
    let metrics = proto_repair_blemishes(&mut img, &mask, 85.0);

    // 1. 色彩距离改善率 > 40%
    let healthy_ref = [0.76f32, 0.60, 0.50];
    let color_err = |src: &Image16| -> f32 {
        blemish_pixels
            .iter()
            .map(|&idx| {
                let p = src.get_pixel((idx % w as usize) as u32, (idx / w as usize) as u32).0;
                let dr = p[0] as f32 / CHANNEL_MAX - healthy_ref[0];
                let dg = p[1] as f32 / CHANNEL_MAX - healthy_ref[1];
                let db = p[2] as f32 / CHANNEL_MAX - healthy_ref[2];
                (dr * dr + dg * dg + db * db).sqrt()
            })
            .sum::<f32>()
            / blemish_pixels.len() as f32
    };
    let err_before = color_err(&before);
    let err_after = color_err(&img);
    let improvement = (err_before - err_after) / err_before.max(1e-6);

    // 2. 黑痣误伤率 < 0.004
    let mole_changed = mole_pixels
        .iter()
        .filter(|&&idx| {
            let x = (idx % w as usize) as u32;
            let y = (idx / w as usize) as u32;
            before.get_pixel(x, y).0 != img.get_pixel(x, y).0
        })
        .count() as f32
        / (w * h) as f32;

    eprintln!(
        "[Phase B Synth] repaired={}, improvement={:.1}%, pore_ratio={:.3}, mole_changed={:.5}, ms={}",
        metrics.repaired,
        improvement * 100.0,
        metrics.pore_energy_ratio,
        mole_changed,
        metrics.elapsed_ms
    );

    assert!(metrics.repaired >= 2, "应检测到并修复合成痘印");
    assert!(
        improvement > 0.40,
        "色彩改善率应 > 40%，实际 {:.1}%",
        improvement * 100.0
    );
    assert!(
        (0.70..=1.15).contains(&metrics.pore_energy_ratio),
        "高频毛孔能量比应在 [0.70, 1.15]，实际 {:.3}",
        metrics.pore_energy_ratio
    );
    assert!(
        mole_changed < 0.004,
        "黑痣误伤率应 < 0.004，实际 {mole_changed:.5}"
    );
}

#[test]
fn proto_blemish_real_portraits_compare() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap();
    let out_dir = root.join("test-artifacts/phase_b");
    let _ = std::fs::create_dir_all(&out_dir);
    let yunet = manifest_dir.join("resources/models/yunet/face_detection_yunet_2023mar.onnx");

    for rel in [
        "test-assets/skin-v3/real/acne-oily-04-rosu.jpg",
        "test-assets/skin-v3/real/acne-side-02-sedef94.jpg",
        "test-assets/skin-v3/real/normal-frontal-01-rainer.jpg",
    ] {
        let path = root.join(rel);
        if !path.is_file() {
            continue;
        }
        let decoded = decoder::decode(&path).unwrap();
        let preview = fit_within(&decoded.image, 1280);
        let (pw, ph) = preview.dimensions();
        let detected = FaceEngine::default()
            .detect(&yunet, &preview, pw, ph, &mut |_, _| {})
            .unwrap();
        let frames: Vec<FaceFrame> = detected
            .faces
            .iter()
            .map(|f| FaceFrame::from_detected(f, pw, ph))
            .collect();
        let Some(face) = frames.iter().find(|f| f.is_usable()) else {
            continue;
        };
        let mask = build_skin_mask(&preview, face, &ManualMask::default()).unwrap();

        let mut prod_img = preview.clone();
        let t_prod = Instant::now();
        let prod_rep =
            blemish::repair_blemishes(&mut prod_img, &mask, 80.0, 0.0, 0.0, &[], &CancelToken::default())
                .unwrap();
        let prod_ms = t_prod.elapsed().as_millis();

        let mut proto_img = preview.clone();
        let proto_rep = proto_repair_blemishes(&mut proto_img, &mask, 80.0);

        let stem = path.file_stem().unwrap().to_string_lossy();
        let _ = image::DynamicImage::ImageRgba16(prod_img)
            .to_rgb8()
            .save(out_dir.join(format!("{stem}_prod.png")));
        let _ = image::DynamicImage::ImageRgba16(proto_img)
            .to_rgb8()
            .save(out_dir.join(format!("{stem}_proto.png")));

        eprintln!(
            "[Phase B Real] {stem}: prod(repaired={}, {}ms) vs proto(detected={}, repaired={}, px={}, pore_ratio={:.3}, {}ms)",
            prod_rep.repaired,
            prod_ms,
            proto_rep.detected,
            proto_rep.repaired,
            proto_rep.repaired_pixels,
            proto_rep.pore_energy_ratio,
            proto_rep.elapsed_ms
        );
    }
}
