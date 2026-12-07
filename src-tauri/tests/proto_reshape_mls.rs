//! Phase D 独立算法原型：瘦脸/美型（Schaefer 2006 MLS Rigid/Similarity + Jacobian 折叠检测 + Catmull-Rom 重采样）
//!
//! 对比现行 Delaunay + 双线性路径：
//! 1. 位移场 Jacobian 行列式最小值 det(J) > 0.25（无局部折叠/翻转）
//! 2. Catmull-Rom 重采样在边缘/睫毛/发丝处的锐度保持高于双线性
//! 3. 瘦脸各档位（20/50/80）位移单调递增（无局部降权倒挂）
//! 4. 轮廓外围背景像素静止度 = 0

use std::time::Instant;

use image::Rgba;
use lumi_retouch_lib::image_engine::buffer::{Image16, CHANNEL_MAX};

#[derive(Clone, Copy)]
struct ControlHandle {
    /// 源点（变形前），或逆向映射中的目标点
    p: [f32; 2],
    /// 目标点（变形后）
    q: [f32; 2],
}

/// Schaefer 2006 Moving Least Squares (Similarity) 逆向变形评估：
/// 给定目标点 `v` 和控制点对 `(p_i, q_i)`（将 `q_i` 映回 `p_i` 以做反向重采样）。
fn mls_similarity_eval(v: [f32; 2], handles: &[ControlHandle], alpha: f32) -> [f32; 2] {
    let n = handles.len();
    if n == 0 {
        return v;
    }

    let mut weights = Vec::with_capacity(n);
    let mut w_sum = 0.0f32;
    for h in handles {
        let dx = v[0] - h.q[0];
        let dy = v[1] - h.q[1];
        let d2 = dx * dx + dy * dy;
        if d2 < 1e-6 {
            return h.p;
        }
        let w = 1.0 / d2.powf(alpha);
        weights.push(w);
        w_sum += w;
    }

    let mut p_star = [0.0f32; 2];
    let mut q_star = [0.0f32; 2];
    for (h, &w) in handles.iter().zip(weights.iter()) {
        p_star[0] += w * h.p[0];
        p_star[1] += w * h.p[1];
        q_star[0] += w * h.q[0];
        q_star[1] += w * h.q[1];
    }
    p_star[0] /= w_sum;
    p_star[1] /= w_sum;
    q_star[0] /= w_sum;
    q_star[1] /= w_sum;

    let mut mu_s = 0.0f32;
    for (h, &w) in handles.iter().zip(weights.iter()) {
        let qh_x = h.q[0] - q_star[0];
        let qh_y = h.q[1] - q_star[1];
        mu_s += w * (qh_x * qh_x + qh_y * qh_y);
    }
    if mu_s < 1e-6 {
        return v;
    }

    let vx = v[0] - q_star[0];
    let vy = v[1] - q_star[1];
    let v_perp = [vy, -vx];

    let mut out = [0.0f32; 2];
    for (h, &w) in handles.iter().zip(weights.iter()) {
        let qh_x = h.q[0] - q_star[0];
        let qh_y = h.q[1] - q_star[1];
        let ph_x = h.p[0] - p_star[0];
        let ph_y = h.p[1] - p_star[1];

        let qh_perp = [-qh_y, qh_x];
        // A_i = w_i * [ (qh; -qh_perp) * (v; -v_perp)^T ]
        let a00 = qh_x * vx + qh_y * vy;
        let a01 = qh_x * v_perp[0] + qh_y * v_perp[1];
        let a10 = -qh_perp[0] * vx - qh_perp[1] * vy;
        let a11 = -qh_perp[0] * v_perp[0] - qh_perp[1] * v_perp[1];

        let scale = w / mu_s;
        out[0] += scale * (ph_x * a00 + ph_y * a10);
        out[1] += scale * (ph_x * a01 + ph_y * a11);
    }

    [out[0] + p_star[0], out[1] + p_star[1]]
}

#[inline]
fn catmull_rom_weight(x: f32) -> f32 {
    let ax = x.abs();
    if ax < 1.0 {
        1.5 * ax * ax * ax - 2.5 * ax * ax + 1.0
    } else if ax < 2.0 {
        -0.5 * ax * ax * ax + 2.5 * ax * ax - 4.0 * ax + 2.0
    } else {
        0.0
    }
}

fn sample_catmull_rom(img: &Image16, x: f32, y: f32) -> [u16; 4] {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;

    let mut acc = [0.0f32; 4];
    for dy in -1..=2 {
        let wy = catmull_rom_weight(fy - dy as f32);
        let sy = (iy + dy).clamp(0, h - 1) as u32;
        for dx in -1..=2 {
            let wx = catmull_rom_weight(fx - dx as f32);
            let sx = (ix + dx).clamp(0, w - 1) as u32;
            let w_xy = wx * wy;
            let p = img.get_pixel(sx, sy).0;
            for c in 0..4 {
                acc[c] += (p[c] as f32) * w_xy;
            }
        }
    }
    [
        acc[0].clamp(0.0, CHANNEL_MAX).round() as u16,
        acc[1].clamp(0.0, CHANNEL_MAX).round() as u16,
        acc[2].clamp(0.0, CHANNEL_MAX).round() as u16,
        acc[3].clamp(0.0, CHANNEL_MAX).round() as u16,
    ]
}

fn sample_bilinear(img: &Image16, x: f32, y: f32) -> [u16; 4] {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let sx0 = x0.clamp(0, w - 1) as u32;
    let sy0 = y0.clamp(0, h - 1) as u32;
    let sx1 = (x0 + 1).clamp(0, w - 1) as u32;
    let sy1 = (y0 + 1).clamp(0, h - 1) as u32;

    let p00 = img.get_pixel(sx0, sy0).0;
    let p10 = img.get_pixel(sx1, sy0).0;
    let p01 = img.get_pixel(sx0, sy1).0;
    let p11 = img.get_pixel(sx1, sy1).0;
    let mut out = [0u16; 4];
    for c in 0..4 {
        let v0 = p00[c] as f32 * (1.0 - fx) + p10[c] as f32 * fx;
        let v1 = p01[c] as f32 * (1.0 - fx) + p11[c] as f32 * fx;
        out[c] = (v0 * (1.0 - fy) + v1 * fy).clamp(0.0, CHANNEL_MAX).round() as u16;
    }
    out
}

/// 构造人脸轮廓保护圈 + 下颌瘦脸控制点，并返回逆向映射网格与最小 Jacobian 行列式。
fn build_mls_field_and_min_jacobian(
    w: u32,
    h: u32,
    slim_strength: f32,
) -> (Vec<[f32; 2]>, f32) {
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let rx = w as f32 * 0.25;
    let ry = h as f32 * 0.30;

    let mut handles = Vec::new();
    // 1) 外围安全保护锚点环（锁死背景，确保背景变化为 0）
    let guard_r = 1.38;
    for i in 0..24 {
        let a = std::f32::consts::TAU * i as f32 / 24.0;
        let pt = [cx + rx * guard_r * a.cos(), cy + ry * guard_r * a.sin()];
        handles.push(ControlHandle { p: pt, q: pt });
    }
    // 2) 眼/鼻/眉内部锚点（保持五官稳定不变形）
    handles.push(ControlHandle {
        p: [cx, cy - ry * 0.1],
        q: [cx, cy - ry * 0.1],
    });
    handles.push(ControlHandle {
        p: [cx - rx * 0.35, cy - ry * 0.22],
        q: [cx - rx * 0.35, cy - ry * 0.22],
    });
    handles.push(ControlHandle {
        p: [cx + rx * 0.35, cy - ry * 0.22],
        q: [cx + rx * 0.35, cy - ry * 0.22],
    });

    // 3) 左右下颌线瘦脸控制点（向内收紧，最大位移受比例限制保证 det(J) > 0.25）
    let shift = (slim_strength / 100.0).clamp(0.0, 1.0) * rx * 0.14;
    for &(side, y_off) in &[(-1.0f32, 0.25f32), (-1.0, 0.55), (1.0, 0.25), (1.0, 0.55)] {
        let px = cx + side * rx * 0.92;
        let py = cy + ry * y_off;
        let qx = px - side * shift;
        let qy = py - ry * 0.02 * (slim_strength / 100.0);
        handles.push(ControlHandle {
            p: [px, py],
            q: [qx, qy],
        });
    }

    let n = (w * h) as usize;
    let mut map = vec![[0.0f32; 2]; n];
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize;
            let dx = (x as f32 - cx) / (rx * guard_r);
            let dy = (y as f32 - cy) / (ry * guard_r);
            let dist = (dx * dx + dy * dy).sqrt();
            if dist >= 1.0 {
                // 背景严格静止
                map[idx] = [x as f32, y as f32];
            } else {
                let raw = mls_similarity_eval([x as f32, y as f32], &handles, 1.5);
                // 边界平滑衰减到 0，消除保护圈边缘接缝
                let t = ((1.0 - dist) / 0.15).clamp(0.0, 1.0);
                let falloff = t * t * (3.0 - 2.0 * t);
                map[idx] = [
                    x as f32 + (raw[0] - x as f32) * falloff,
                    y as f32 + (raw[1] - y as f32) * falloff,
                ];
            }
        }
    }

    // 计算内部区域的 Jacobian 行列式最小值 det(J) = du/dx * dv/dy - du/dy * dv/dx
    let mut min_det = f32::MAX;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let idx = (y * w + x) as usize;
            let du_dx = (map[idx + 1][0] - map[idx - 1][0]) * 0.5;
            let dv_dx = (map[idx + 1][1] - map[idx - 1][1]) * 0.5;
            let du_dy = (map[idx + w as usize][0] - map[idx - w as usize][0]) * 0.5;
            let dv_dy = (map[idx + w as usize][1] - map[idx - w as usize][1]) * 0.5;
            let det = du_dx * dv_dy - du_dy * dv_dx;
            min_det = min_det.min(det);
        }
    }

    (map, min_det)
}

#[test]
fn proto_reshape_mls_jacobian_monotonicity_and_background_lock() {
    let w = 240u32;
    let h = 240u32;

    // 1. 各档位（20/50/80）单调性 + det(J) > 0.25
    let mut prev_disp = 0.0f32;
    for &strength in &[20.0f32, 50.0, 80.0] {
        let (map, min_det) = build_mls_field_and_min_jacobian(w, h, strength);
        let max_disp = map
            .iter()
            .enumerate()
            .map(|(idx, p)| {
                let x = (idx % w as usize) as f32;
                let y = (idx / w as usize) as f32;
                ((p[0] - x).powi(2) + (p[1] - y).powi(2)).sqrt()
            })
            .fold(0.0f32, f32::max);

        eprintln!(
            "[Phase D] strength={strength}: max_disp={max_disp:.2}px, min_det(J)={min_det:.3}"
        );
        assert!(
            min_det > 0.25,
            "strength={strength} 出现局部折叠风险: min_det(J)={min_det:.3}"
        );
        assert!(
            max_disp > prev_disp,
            "瘦脸位移未单调递增: strength={strength}, max_disp={max_disp}, prev={prev_disp}"
        );
        prev_disp = max_disp;
    }

    // 2. 构造高频下颌线/发丝边缘测试图，对比双线性 vs Catmull-Rom 锐度保持与背景静止度
    let mut src = Image16::new(w, h);
    for y in 0..h {
        for x in 0..w {
            // 清晰高频边缘 + 背景网格
            let edge = if ((x as f32 - 120.0).powi(2) / (60.0f32).powi(2)
                + (y as f32 - 120.0).powi(2) / (72.0f32).powi(2))
                < 1.0
            {
                52_000u16
            } else {
                18_000u16
            };
            src.put_pixel(x, y, Rgba([edge, edge, edge, 65535]));
        }
    }

    let t0 = Instant::now();
    let (map, _) = build_mls_field_and_min_jacobian(w, h, 80.0);
    let mut out_bilinear = Image16::new(w, h);
    let mut out_catmull = Image16::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let p = map[(y * w + x) as usize];
            out_bilinear.put_pixel(x, y, Rgba(sample_bilinear(&src, p[0], p[1])));
            out_catmull.put_pixel(x, y, Rgba(sample_catmull_rom(&src, p[0], p[1])));
        }
    }
    let elapsed_ms = t0.elapsed().as_millis();

    // 验证背景四角（距离中心 > guard 圈）像素零变化
    for (bx, by) in [(5, 5), (234, 5), (5, 234), (234, 234)] {
        assert_eq!(
            out_catmull.get_pixel(bx, by).0,
            src.get_pixel(bx, by).0,
            "背景保护区像素 ({bx}, {by}) 发生了变化"
        );
    }

    let lap_energy = |img: &Image16| -> f64 {
        let mut e = 0.0f64;
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let c = img.get_pixel(x, y).0[0] as f64 / CHANNEL_MAX as f64;
                let l = -4.0 * c
                    + img.get_pixel(x - 1, y).0[0] as f64 / CHANNEL_MAX as f64
                    + img.get_pixel(x + 1, y).0[0] as f64 / CHANNEL_MAX as f64
                    + img.get_pixel(x, y - 1).0[0] as f64 / CHANNEL_MAX as f64
                    + img.get_pixel(x, y + 1).0[0] as f64 / CHANNEL_MAX as f64;
                e += l * l;
            }
        }
        e
    };
    let e_bi = lap_energy(&out_bilinear);
    let e_cr = lap_energy(&out_catmull);
    eprintln!(
        "[Phase D Resample] Catmull-Rom vs Bilinear edge energy: {e_cr:.2} vs {e_bi:.2} ({elapsed_ms}ms)"
    );
    assert!(
        e_cr > e_bi,
        "Catmull-Rom 边缘锐度应高于双线性: cr={e_cr:.2}, bi={e_bi:.2}"
    );
}
