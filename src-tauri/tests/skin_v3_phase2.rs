//! Skin Engine V3 · 阶段 2 验收：区域/纹理自适应磨皮。
//!
//! 运行：
//! ```text
//! cargo test --test skin_v3_phase2 -- --nocapture --test-threads=1
//! ```
//!
//! 目的：真实照片本身（本项目可用素材）皮肤较干净，无法区分「该磨的粗糙区」与
//! 「不该动的干净区」。因此本测试在真实照片的**一块脸颊**上注入已知强度的高频
//! 粗糙纹理（模拟毛孔/细纹），再用**对照区**（另一侧脸颊、同等尺寸）衡量：
//! 1. 粗糙区被处理的程度应显著高于干净区（证明自适应生效，而不是全脸一刀切）；
//! 2. 干净区的变化应接近 0（证明没有把好皮肤磨平）；
//! 3. 三档（自然/精修/高级）在粗糙区上保留率应单调且彼此可区分。
//!
//! 注意：注入纹理只用于**度量自适应是否正确**，不作为视觉验收素材；
//! 视觉验收必须使用真实照片（见 `SKIN_ENGINE_V3_VISUAL_QA.md`）。

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::skin_engine::run_skin_retouch;
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, SkinMask};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, ManualMask};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v2_preview")
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

struct Prepared {
    image: Image16,
    geometry: FaceGeometry,
    mask: SkinMask,
}

fn prepare(rel: &str) -> Prepared {
    let decoded = decoder::decode(&fixtures().join(rel)).expect("decode");
    let image = fit_within(&decoded.image, 1600);
    let (w, h) = image.dimensions();
    let preview = fit_within(&image, 1800);
    let detected = FaceEngine::default()
        .detect(&yunet_path(), &preview, w, h, &mut |_, _| {})
        .expect("yunet detect")
        .faces
        .into_iter()
        .next()
        .expect("应检测到人脸");
    let face = FaceFrame::from_detected(&detected, w, h);
    let geometry = FaceGeometry::from_face(&face, w, h).expect("geometry");
    let mask = build_skin_mask(&image, &face, &ManualMask::default()).expect("mask");
    Prepared {
        image,
        geometry,
        mask,
    }
}

fn rgb01(pixel: [u16; 4]) -> [f32; 3] {
    [
        pixel[0] as f32 / 65535.0,
        pixel[1] as f32 / 65535.0,
        pixel[2] as f32 / 65535.0,
    ]
}

fn luma_of(pixel: [u16; 4]) -> f32 {
    let [r, g, b] = rgb01(pixel);
    0.299 * r + 0.587 * g + 0.114 * b
}

/// 9×9（Pairwise 半径 4）均值 luma 平面，快速实现（分离式方框）。
fn box_luma(image: &Image16, radius: u32) -> (Vec<f32>, u32, u32) {
    let (w, h) = image.dimensions();
    let n = (w * h) as usize;
    let mut l = vec![0f32; n];
    for y in 0..h {
        for x in 0..w {
            l[(y * w + x) as usize] = luma_of(image.get_pixel(x, y).0);
        }
    }
    let r = radius as i64;
    let mut out = vec![0f32; n];
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let mut s = 0.0f32;
            let mut c = 0.0f32;
            for dy in -r..=r {
                let yy = y + dy;
                if yy < 0 || yy >= h as i64 {
                    continue;
                }
                for dx in -r..=r {
                    let xx = x + dx;
                    if xx < 0 || xx >= w as i64 {
                        continue;
                    }
                    s += l[(yy as usize) * w as usize + xx as usize];
                    c += 1.0;
                }
            }
            out[(y as usize) * w as usize + x as usize] = s / c.max(1.0);
        }
    }
    (out, w, h)
}

/// 高频能量（|luma - 9×9 均值|）在矩形区域的均值。
fn high_freq(image: &Image16, rect: (i32, i32, i32, i32), mask: &SkinMask) -> f32 {
    let (base, w, _h) = box_luma(image, 4);
    let mut s = 0.0f64;
    let mut c = 0.0f64;
    for y in rect.1..rect.3 {
        for x in rect.0..rect.2 {
            let gx = x as i64;
            let gy = y as i64;
            if gx < mask.x0 as i64
                || gy < mask.y0 as i64
                || gx >= (mask.x0 as i64 + mask.width as i64)
                || gy >= (mask.y0 as i64 + mask.height as i64)
            {
                continue;
            }
            let i = (gy - mask.y0 as i64) as usize * mask.width as usize
                + (gx - mask.x0 as i64) as usize;
            if mask.alpha[i] < 0.9 {
                continue;
            }
            let g = (gy as usize) * w as usize + gx as usize;
            s += (luma_of(image.get_pixel(gx as u32, gy as u32).0) - base[g]).abs() as f64;
            c += 1.0;
        }
    }
    (s / c.max(1.0)) as f32
}

fn region_delta(
    before: &Image16,
    after: &Image16,
    rect: (i32, i32, i32, i32),
    mask: &SkinMask,
) -> f32 {
    let mut s = 0.0f64;
    let mut c = 0.0f64;
    for y in rect.1..rect.3 {
        for x in rect.0..rect.2 {
            let gx = x as i64;
            let gy = y as i64;
            if gx < mask.x0 as i64
                || gy < mask.y0 as i64
                || gx >= (mask.x0 as i64 + mask.width as i64)
                || gy >= (mask.y0 as i64 + mask.height as i64)
            {
                continue;
            }
            let i = (gy - mask.y0 as i64) as usize * mask.width as usize
                + (gx - mask.x0 as i64) as usize;
            if mask.alpha[i] < 0.9 {
                continue;
            }
            let a = rgb01(before.get_pixel(gx as u32, gy as u32).0);
            let b = rgb01(after.get_pixel(gx as u32, gy as u32).0);
            s += ((a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs()) as f64 / 3.0;
            c += 1.0;
        }
    }
    (s / c.max(1.0)) as f32
}

/// 在指定局部坐标矩形内注入高频粗糙纹理（只作用于蒙版内 alpha>0.9 的像素）。
fn inject_roughness(
    image: &mut Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    patch: (f32, f32, f32, f32),
) -> (i32, i32, i32, i32) {
    let (u, v, hu, hv) = patch;
    let (gx0, gy0) = geometry.from_local(u - hu, v - hv);
    let (gx1, gy1) = geometry.from_local(u + hu, v + hv);
    let rect = (
        gx0.max(0.0) as i32,
        gy0.max(0.0) as i32,
        gx1.max(0.0) as i32,
        gy1.max(0.0) as i32,
    );
    for y in rect.1..rect.3 {
        for x in rect.0..rect.2 {
            let (gx, gy) = (x, y);
            if gx < mask.x0
                || gy < mask.y0
                || gx >= mask.x0 + mask.width as i32
                || gy >= mask.y0 + mask.height as i32
            {
                continue;
            }
            let i = (gy - mask.y0) as usize * mask.width as usize + (gx - mask.x0) as usize;
            if mask.alpha[i] < 0.9 {
                continue;
            }
            // 2×2 细胞伪随机纹理（模拟毛孔/细纹），零均值，幅度 ±0.06 luma
            // （必须明显高于真实照片自身的噪声/JPEG 纹理，否则「粗糙 vs 干净」没有对比度）。
            let cell = ((gx as u32 / 2).wrapping_mul(73_856_093))
                ^ ((gy as u32 / 2).wrapping_mul(19_349_663));
            let v01 = (cell % 401) as f32 / 400.0 - 0.5;
            let offset = (v01 * 0.12 * 65535.0) as i32;
            let p = image.get_pixel_mut(gx as u32, gy as u32);
            for c in 0..3 {
                p.0[c] = ((p.0[c] as i32 + offset).clamp(0, 65_535)) as u16;
            }
        }
    }
    rect
}

fn tier(strength: f32) -> BeautyParams {
    BeautyParams {
        skin_smooth: strength,
        texture: 58.5,
        detail: 32.2,
        ..BeautyParams::default()
    }
}

fn render(
    image: &Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    beauty: &BeautyParams,
) -> Image16 {
    let mut out = image.clone();
    let cancel = CancelToken::default();
    run_skin_retouch(&mut out, mask, geometry, beauty, 0.0, &cancel).expect("skin engine");
    out
}

fn mean_keep(
    before: &Image16,
    after: &Image16,
    rect: (i32, i32, i32, i32),
    mask: &SkinMask,
) -> f32 {
    let hb = high_freq(before, rect, mask);
    let ha = high_freq(after, rect, mask);
    ha / hb.max(1e-6)
}

#[test]
fn adaptive_smoothing_acts_on_rough_patch_and_spares_clean_skin() {
    // 同一块皮肤上做「有注入 / 无注入」对照：若自适应生效，注入的粗糙纹理应被大幅
    // 抹除，而同一块干净皮肤的纹理应几乎不动（避免用「两块不同区域」比较带来的结构偏差）。
    let p = prepare("01-acne_DSCF0030.jpg");
    let patch = (-0.85, 0.45, 0.50, 0.32); // 左脸颊
    let rect = rect_from_local(&p.geometry, patch);
    let clean_keep = mean_keep(
        &p.image,
        &render(&p.image, &p.mask, &p.geometry, &tier(31.5)),
        rect,
        &p.mask,
    );
    let clean_removed = 1.0 - clean_keep;

    let mut injected = p.image.clone();
    let injected_rect = inject_roughness(&mut injected, &p.mask, &p.geometry, patch);
    let injected_before = high_freq(&injected, injected_rect, &p.mask);
    let out = render(&injected, &p.mask, &p.geometry, &tier(31.5));
    let injected_keep = mean_keep(&injected, &out, injected_rect, &p.mask);
    let injected_removed = 1.0 - injected_keep;
    let delta = region_delta(&injected, &out, injected_rect, &p.mask);
    let clean_hf = high_freq(&p.image, rect, &p.mask);
    let clean_abs = clean_hf * clean_removed;
    let injected_abs = injected_before * injected_removed;
    println!(
        "adaptive@sweep: clean hf={clean_hf:.4} removed_abs={clean_abs:.5} (rel {clean_removed:.4}) | injected hf={injected_before:.4} removed_abs={injected_abs:.5} (rel {injected_removed:.4}, keep {injected_keep:.4}, Δ {delta:.5}) rect={injected_rect:?}"
    );
    assert!(
        injected_abs > clean_abs * 2.0,
        "粗糙区被抹除的高频能量应≥干净区 2 倍 clean_abs={clean_abs:.5} injected_abs={injected_abs:.5}"
    );
    assert!(
        clean_abs < 0.004,
        "干净皮肤应基本不动 clean_abs={clean_abs:.5}"
    );
    assert!(
        injected_abs > 0.004,
        "注入的粗糙纹理应被实质抹除 injected_abs={injected_abs:.5}"
    );
    assert!(delta > 0.004, "注入区应有可见处理量 Δ={delta:.5}");
}

/// 由局部坐标矩形算出全局像素矩形（clamp 到图像内）。
fn rect_from_local(geometry: &FaceGeometry, patch: (f32, f32, f32, f32)) -> (i32, i32, i32, i32) {
    let (u, v, hu, hv) = patch;
    let (gx0, gy0) = geometry.from_local(u - hu, v - hv);
    let (gx1, gy1) = geometry.from_local(u + hu, v + hv);
    (
        gx0.max(0.0) as i32,
        gy0.max(0.0) as i32,
        gx1.max(0.0) as i32,
        gy1.max(0.0) as i32,
    )
}

#[test]
fn three_tiers_are_ordered_on_rough_patch() {
    let mut p = prepare("02-rough-tone_DSCF0053.jpg");
    let rect = inject_roughness(
        &mut p.image,
        &p.mask,
        &p.geometry,
        (-0.55, 0.20, 0.26, 0.18),
    );
    let mut keeps = Vec::new();
    for (name, s) in [("natural", 31.5f32), ("refined", 49.0), ("advanced", 70.0)] {
        let out = render(&p.image, &p.mask, &p.geometry, &tier(s));
        let keep = mean_keep(&p.image, &out, rect, &p.mask);
        let delta = region_delta(&p.image, &out, rect, &p.mask);
        println!("tier {name}: keep={keep:.4} Δ={delta:.5}");
        keeps.push((name, keep, delta));
    }
    let (_, kn, dn) = keeps[0];
    let (_, kr, dr) = keeps[1];
    let (_, ka, da) = keeps[2];
    assert!(
        kn > kr && kr > ka,
        "三档纹理保留应单调递减 natural={kn:.4} refined={kr:.4} advanced={ka:.4}"
    );
    assert!(
        kn - kr >= 0.02 && kr - ka >= 0.02,
        "相邻档位差异应可见（≥2pp） nat-ref={:.4} ref-adv={:.4}",
        kn - kr,
        kr - ka
    );
    assert!(
        dn < dr && dr < da,
        "三档处理量应单调递增 nat={dn:.5} ref={dr:.5} adv={da:.5}"
    );
}
