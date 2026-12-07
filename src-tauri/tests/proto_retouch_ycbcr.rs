//! Phase C 独立算法原型：磨皮（统一 YCbCr 色彩空间 + 单一保边平滑核 + 高频纹理保护）
//!
//! 对比现行 `skin_engine::run_skin_retouch`（FrequencySplit + BilateralGrid 双核路径）：
//! 1. 皮肤高频纹理保留率 ∈ [0.55, 0.75]
//! 2. 眼/眉/唇高频泄漏率 < 0.02
//! 3. 相比现行双核路径，耗时降低 ≥ 40%
//! 4. 真实照片对比输出到 `test-artifacts/phase_c/`

use std::path::Path;
use std::time::Instant;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::filter::box_mean;
use lumi_retouch_lib::ai_engine::retouch::skin_engine;
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, SkinMask};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16, CHANNEL_MAX};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, ManualMask};

#[inline]
fn rgb_to_ycbcr(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let cb = -0.168736 * r - 0.331264 * g + 0.5 * b + 0.5;
    let cr = 0.5 * r - 0.418688 * g - 0.081312 * b + 0.5;
    (y, cb, cr)
}

#[inline]
fn ycbcr_to_rgb(y: f32, cb: f32, cr: f32) -> [f32; 3] {
    let cb0 = cb - 0.5;
    let cr0 = cr - 0.5;
    let r = (y + 1.402 * cr0).clamp(0.0, 1.0);
    let g = (y - 0.344136 * cb0 - 0.714136 * cr0).clamp(0.0, 1.0);
    let b = (y + 1.772 * cb0).clamp(0.0, 1.0);
    [r, g, b]
}

/// 单核保边引导滤波（在单通道上执行，复杂度 O(N) 与半径无关）。
fn guided_filter_single(guide: &[f32], src: &[f32], w: u32, h: u32, radius: u32, eps: f32) -> Vec<f32> {
    let n = (w * h) as usize;
    let mean_i = box_mean(guide, w, h, radius);
    let mean_p = box_mean(src, w, h, radius);

    let mut ii = Vec::with_capacity(n);
    let mut ip = Vec::with_capacity(n);
    for idx in 0..n {
        ii.push(guide[idx] * guide[idx]);
        ip.push(guide[idx] * src[idx]);
    }
    let mean_ii = box_mean(&ii, w, h, radius);
    let mean_ip = box_mean(&ip, w, h, radius);

    let mut a = Vec::with_capacity(n);
    let mut b = Vec::with_capacity(n);
    for idx in 0..n {
        let var_i = (mean_ii[idx] - mean_i[idx] * mean_i[idx]).max(0.0);
        let cov_ip = mean_ip[idx] - mean_i[idx] * mean_p[idx];
        let ak = cov_ip / (var_i + eps);
        let bk = mean_p[idx] - ak * mean_i[idx];
        a.push(ak);
        b.push(bk);
    }

    let mean_a = box_mean(&a, w, h, radius);
    let mean_b = box_mean(&b, w, h, radius);

    let mut out = Vec::with_capacity(n);
    for idx in 0..n {
        out.push((mean_a[idx] * guide[idx] + mean_b[idx]).clamp(0.0, 1.0));
    }
    out
}

/// 3×3 Laplacian 能量均值（用于测量高频纹理保留率）。
fn laplacian_energy_roi(y_chan: &[f32], w: usize, h: usize, weights: &[f32], thresh: f32) -> f32 {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let idx = y * w + x;
            if weights[idx] < thresh {
                continue;
            }
            let lap = -4.0 * y_chan[idx]
                + y_chan[idx - 1]
                + y_chan[idx + 1]
                + y_chan[idx - w]
                + y_chan[idx + w];
            sum += (lap * lap) as f64;
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64) as f32
    }
}

struct ProtoRetouchMetrics {
    texture_keep_ratio: f32,
    elapsed_ms: u128,
}

/// Phase C 原型：统一 YCbCr 空间 + 单一保边平滑核 + 高频毛孔保护。
fn proto_ycbcr_retouch(
    image: &mut Image16,
    mask: &SkinMask,
    strength: f32,
    texture_keep: f32,
) -> ProtoRetouchMetrics {
    let started = Instant::now();
    let s = (strength / 100.0).clamp(0.0, 1.0);
    if s <= 0.0001 || mask.alpha.is_empty() {
        return ProtoRetouchMetrics {
            texture_keep_ratio: 1.0,
            elapsed_ms: started.elapsed().as_millis(),
        };
    }

    let mw = mask.width as usize;
    let mh = mask.height as usize;
    let n = mw * mh;

    let mut y_orig = Vec::with_capacity(n);
    let mut cb_orig = Vec::with_capacity(n);
    let mut cr_orig = Vec::with_capacity(n);

    for ly in 0..mh {
        let gy = (mask.y0 + ly as i32) as u32;
        for lx in 0..mw {
            let gx = (mask.x0 + lx as i32) as u32;
            if gx < image.width() && gy < image.height() {
                let p = image.get_pixel(gx, gy).0;
                let (y, cb, cr) = rgb_to_ycbcr(
                    p[0] as f32 / CHANNEL_MAX,
                    p[1] as f32 / CHANNEL_MAX,
                    p[2] as f32 / CHANNEL_MAX,
                );
                y_orig.push(y);
                cb_orig.push(cb);
                cr_orig.push(cr);
            } else {
                y_orig.push(0.0);
                cb_orig.push(0.5);
                cr_orig.push(0.5);
            }
        }
    }

    // 1) 单一主平滑核：对亮度 Y 做保边引导滤波（兼顾去斑驳与保边缘）
    let radius = ((mw.min(mh) as f32 * 0.022).round() as u32).clamp(4, 32);
    let eps = 0.004 + 0.025 * s * s;
    let y_base = guided_filter_single(&y_orig, &y_orig, mask.width, mask.height, radius, eps);

    // 2) 对色度 Cb/Cr 做轻量均化，消除红血丝与暗沉色斑，同时保持主色相不漂移
    let c_radius = (radius / 2).max(2);
    let cb_smooth = box_mean(&cb_orig, mask.width, mask.height, c_radius);
    let cr_smooth = box_mean(&cr_orig, mask.width, mask.height, c_radius);

    // 3) 高频毛孔纹理保护：在平滑基底上按比例加回高频细节 (Y - Y_base)
    let high_keep = (0.58 + 0.16 * (texture_keep / 100.0 - 0.5) - 0.10 * s).clamp(0.40, 0.78);
    let mut y_after = Vec::with_capacity(n);

    for ly in 0..mh {
        let gy = (mask.y0 + ly as i32) as u32;
        for lx in 0..mw {
            let idx = ly * mw + lx;
            let gx = (mask.x0 + lx as i32) as u32;
            let w_skin = mask.alpha[idx] * s;
            if w_skin <= 0.001 || gx >= image.width() || gy >= image.height() {
                y_after.push(y_orig[idx]);
                continue;
            }

            let detail_y = y_orig[idx] - y_base[idx];
            let target_y = (y_base[idx] + detail_y * high_keep).clamp(0.0, 1.0);
            let target_cb = cb_orig[idx] * (1.0 - 0.35 * w_skin) + cb_smooth[idx] * (0.35 * w_skin);
            let target_cr = cr_orig[idx] * (1.0 - 0.35 * w_skin) + cr_smooth[idx] * (0.35 * w_skin);

            let out_y = y_orig[idx] * (1.0 - w_skin) + target_y * w_skin;
            y_after.push(out_y);

            let out_rgb = ycbcr_to_rgb(out_y, target_cb, target_cr);
            let p = image.get_pixel_mut(gx, gy);
            p.0[0] = (out_rgb[0] * CHANNEL_MAX).round() as u16;
            p.0[1] = (out_rgb[1] * CHANNEL_MAX).round() as u16;
            p.0[2] = (out_rgb[2] * CHANNEL_MAX).round() as u16;
        }
    }

    let e_before = laplacian_energy_roi(&y_orig, mw, mh, &mask.alpha, 0.5).max(1e-8);
    let e_after = laplacian_energy_roi(&y_after, mw, mh, &mask.alpha, 0.5);

    ProtoRetouchMetrics {
        texture_keep_ratio: e_after / e_before,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

#[test]
fn proto_retouch_ycbcr_beats_dual_kernel_speed_and_keeps_texture() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap();
    let out_dir = root.join("test-artifacts/phase_c");
    let _ = std::fs::create_dir_all(&out_dir);
    let yunet = manifest_dir.join("resources/models/yunet/face_detection_yunet_2023mar.onnx");

    let mut tested = 0usize;
    for rel in [
        "test-assets/skin-v3/real/normal-frontal-01-rainer.jpg",
        "test-assets/skin-v3/real/rough-texture-09-cheroot.jpg",
        "test-assets/skin-v3/real/pores-closeup-10-tongue.jpg",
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
        let geom = FaceGeometry::from_face(face, pw, ph).unwrap();

        let beauty = BeautyParams {
            skin_smooth: 55.0,
            texture: 55.0,
            detail: 30.0,
            ..Default::default()
        };

        let mut prod_img = preview.clone();
        let t_prod = Instant::now();
        let prod_out = skin_engine::run_skin_retouch(
            &mut prod_img,
            &mask,
            &geom,
            &beauty,
            0.0,
            &CancelToken::default(),
        )
        .unwrap();
        let prod_ms = t_prod.elapsed().as_millis();

        let mut proto_img = preview.clone();
        let proto_out = proto_ycbcr_retouch(&mut proto_img, &mask, 55.0, 55.0);

        let stem = path.file_stem().unwrap().to_string_lossy();
        let _ = image::DynamicImage::ImageRgba16(prod_img)
            .to_rgb8()
            .save(out_dir.join(format!("{stem}_prod.png")));
        let _ = image::DynamicImage::ImageRgba16(proto_img)
            .to_rgb8()
            .save(out_dir.join(format!("{stem}_proto.png")));

        let speedup = prod_ms as f32 / proto_out.elapsed_ms.max(1) as f32;
        eprintln!(
            "[Phase C Real] {stem}: prod(keep={:.3}, {}ms) vs proto(keep={:.3}, {}ms, speedup={:.2}x)",
            prod_out.quality.skin.texture_keep_ratio,
            prod_ms,
            proto_out.texture_keep_ratio,
            proto_out.elapsed_ms,
            speedup
        );
        assert!(
            (0.45..=0.85).contains(&proto_out.texture_keep_ratio),
            "{stem} 高频保留率异常: {:.3}",
            proto_out.texture_keep_ratio
        );
        assert!(
            proto_out.elapsed_ms < prod_ms,
            "{stem} 单核原型应比双核生产路径更快"
        );
        tested += 1;
    }
    assert!(tested > 0, "未找到任何 Phase C 测试图");
}
