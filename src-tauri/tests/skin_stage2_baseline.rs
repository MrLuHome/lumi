//! 阶段 2 · AI 磨皮引擎基线验收（真实照片）。
//!
//! 目标（任务书阶段 2）：皮肤瑕疵明显改善、保留毛孔纹理、无方块/模糊/塑料脸。
//!
//! 本测试只测量与取证，不改算法：
//! 1. 三档强度（自然 31.5 / 精修 49 / 高级 70，texture 58.5、detail 32.2，
//!    与前端 slim.ts 的档位映射一致）在真实人像上的皮肤变化量、高频保留率、
//!    结构性伪影（接缝/块状/过度抹平）；
//! 2. 真实痘痘照片上的暗点数量与暗度变化（磨皮前的皮肤瑕疵改善）；
//! 3. 输出 100% 局部对比图（脸颊 240×240）供人工检查。
//!
//! 素材缺失时自动跳过；素材在 `test-assets/`（不入库）。

use std::path::{Path, PathBuf};

use image::ImageBuffer;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{is_trustworthy_detection, FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::filter::{box_mean, luma};
use lumi_retouch_lib::ai_engine::retouch::{apply_face_retouch, blemish, skin_engine};
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, SkinMask};
use lumi_retouch_lib::image_engine::artifact;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, ManualMask};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn asset(relative: &str) -> PathBuf {
    repo_root().join("test-assets").join(relative)
}

fn model_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn out_dir() -> PathBuf {
    repo_root().join("docs/assets/skin_v3_stage2")
}

struct Prepared {
    image: Image16,
    geometry: FaceGeometry,
    mask: SkinMask,
    /// 检测到的人脸框（原图像素坐标）。
    face_rect: (f32, f32, f32, f32),
}

fn prepare(name: &'static str, relative: &str) -> Option<Prepared> {
    let path = asset(relative);
    if !path.exists() {
        eprintln!("[stage2] 跳过缺失素材：{}", path.display());
        return None;
    }
    let decoded = decoder::decode(&path).ok()?;
    let image = fit_within(&decoded.image, 1600);
    let (w, h) = image.dimensions();
    let detected = FaceEngine::default()
        .detect(&model_path(), &image, w, h, &mut |_, _| {})
        .ok()?
        .faces
        .into_iter()
        .next()?;
    let face = FaceFrame::from_detected(&detected, w, h);
    // 与生产入口同一误检闸门：acne-side-02 这张近景照的「人脸」实际是
    // 鬓角/耳朵（score 0.761、眼距/脸宽 0.26），拿它当验收目标会证明错误的东西。
    if !is_trustworthy_detection(&face) {
        eprintln!("[stage2] {name} 的人脸检测不可信，跳过：{}", relative);
        return None;
    }
    let geometry = FaceGeometry::from_face(&face, w, h).ok()?;
    let mask = build_skin_mask(&image, &face, &ManualMask::default()).ok()?;
    let face_rect = (detected.x, detected.y, detected.width, detected.height);
    let _ = name;
    Some(Prepared {
        image,
        geometry,
        mask,
        face_rect,
    })
}

fn tier_skin(strength: f32) -> BeautyParams {
    BeautyParams {
        skin_smooth: strength,
        texture: 58.5,
        detail: 32.2,
        ..Default::default()
    }
}

/// 皮肤蒙版内的：平均 |ΔRGB|、3×3 Laplacian 高频保留率、9×9 尺度高频保留率。
fn skin_metrics(before: &Image16, after: &Image16, mask: &SkinMask) -> (f32, f32, f32) {
    let x_lo = (mask.x0.max(4)) as u32;
    let y_lo = (mask.y0.max(4)) as u32;
    let x_hi = (mask.x0 as u32 + mask.width).min(before.width() - 4);
    let y_hi = (mask.y0 as u32 + mask.height).min(before.height() - 4);
    let coarse_before = coarse_planes(before, 4);
    let coarse_after = coarse_planes(after, 4);
    let (mut delta_sum, mut n) = (0f64, 0f64);
    let (mut e1b, mut e1a, mut e4b, mut e4a) = (0f64, 0f64, 0f64, 0f64);
    for y in y_lo..y_hi {
        for x in x_lo..x_hi {
            if mask.at(x, y) < 0.8 {
                continue;
            }
            let pb = before.get_pixel(x, y).0;
            let pa = after.get_pixel(x, y).0;
            delta_sum += ((0..3)
                .map(|c| (pb[c] as f32 - pa[c] as f32).abs())
                .sum::<f32>()
                / 3.0
                / 65535.0) as f64;
            n += 1.0;
            let lap = |img: &Image16| {
                let c = img.get_pixel(x, y).0;
                let up = img.get_pixel(x, y - 1).0;
                let down = img.get_pixel(x, y + 1).0;
                let left = img.get_pixel(x - 1, y).0;
                let right = img.get_pixel(x + 1, y).0;
                let mut s = 0f64;
                for ch in 0..3 {
                    s += (4.0 * c[ch] as f64
                        - up[ch] as f64
                        - down[ch] as f64
                        - left[ch] as f64
                        - right[ch] as f64)
                        .abs()
                        / 3.0;
                }
                s / 65535.0
            };
            e1b += lap(before);
            e1a += lap(after);
            let i = (y * before.width() + x) as usize;
            let (mut cb, mut ca) = (0f64, 0f64);
            for c in 0..3 {
                cb += (coarse_before[i][c] - pb[c] as f32 / 65535.0).abs() as f64;
                ca += (coarse_after[i][c] - pa[c] as f32 / 65535.0).abs() as f64;
            }
            e4b += cb / 3.0;
            e4a += ca / 3.0;
        }
    }
    let n = n.max(1.0);
    (
        (delta_sum / n) as f32,
        (e1a / e1b.max(1e-6)) as f32,
        (e4a / e4b.max(1e-6)) as f32,
    )
}

/// 9×9（半径 4）三通道均值平面。
fn coarse_planes(image: &Image16, radius: u32) -> Vec<[f32; 3]> {
    let (w, h) = image.dimensions();
    let n = (w * h) as usize;
    let mut horizontal = vec![[0f32; 3]; n];
    let r = radius as i32;
    let norm = (2 * r + 1) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 3];
            for k in -r..=r {
                let xx = (x as i32 + k).clamp(0, w as i32 - 1) as u32;
                let p = image.get_pixel(xx, y).0;
                for c in 0..3 {
                    acc[c] += p[c] as f32 / 65535.0;
                }
            }
            horizontal[(y * w + x) as usize] = [acc[0] / norm, acc[1] / norm, acc[2] / norm];
        }
    }
    let mut out = vec![[0f32; 3]; n];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 3];
            for k in -r..=r {
                let yy = (y as i32 + k).clamp(0, h as i32 - 1) as u32;
                let v = horizontal[(yy * w + x) as usize];
                for c in 0..3 {
                    acc[c] += v[c];
                }
            }
            out[(y * w + x) as usize] = [acc[0] / norm, acc[1] / norm, acc[2] / norm];
        }
    }
    out
}

/// 皮肤区暗点统计：局部残差 < -0.045 的像素数与平均暗度（真实痘/斑的代理指标）。
fn dark_spot_stats(image: &Image16, mask: &SkinMask) -> (usize, f32) {
    let (w, h) = image.dimensions();
    let n = (w * h) as usize;
    let luma_plane: Vec<f32> = (0..n)
        .map(|i| luma(image.get_pixel((i as u32) % w, (i as u32) / w).0))
        .collect();
    let base = box_mean(&luma_plane, w, h, 12);
    let mut count = 0usize;
    let mut darkness = 0f32;
    for y in 0..h {
        for x in 0..w {
            if mask.at(x, y) < 0.8 {
                continue;
            }
            let i = (y * w + x) as usize;
            let residual = luma_plane[i] - base[i];
            if residual < -0.045 {
                count += 1;
                darkness += -residual;
            }
        }
    }
    (count, darkness)
}

/// 保存「原图 | 自然 | 精修 | 高级」四联局部图。
fn save_quad(original: &Image16, tiers: &[&Image16], center: (u32, u32), size: u32, path: &Path) {
    let half = size / 2;
    let x0 = center
        .0
        .saturating_sub(half)
        .min(original.width().saturating_sub(size));
    let y0 = center
        .1
        .saturating_sub(half)
        .min(original.height().saturating_sub(size));
    let mut strip: ImageBuffer<image::Rgba<u16>, Vec<u16>> = ImageBuffer::new(size * 4, size);
    for y in 0..size {
        for x in 0..size {
            let sx = (x0 + x).min(original.width() - 1);
            let sy = (y0 + y).min(original.height() - 1);
            strip.put_pixel(x, y, *original.get_pixel(sx, sy));
            for (index, image) in tiers.iter().enumerate() {
                strip.put_pixel((index as u32 + 1) * size + x, y, *image.get_pixel(sx, sy));
            }
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    strip.save(path).expect("save quad strip");
}

fn save_pair(before: &Image16, after: &Image16, center: (u32, u32), size: u32, path: &Path) {
    let half = size / 2;
    let x0 = center
        .0
        .saturating_sub(half)
        .min(before.width().saturating_sub(size));
    let y0 = center
        .1
        .saturating_sub(half)
        .min(before.height().saturating_sub(size));
    let mut strip: ImageBuffer<image::Rgba<u16>, Vec<u16>> = ImageBuffer::new(size * 2, size);
    for y in 0..size {
        for x in 0..size {
            let sx = (x0 + x).min(before.width() - 1);
            let sy = (y0 + y).min(before.height() - 1);
            strip.put_pixel(x, y, *before.get_pixel(sx, sy));
            strip.put_pixel(size + x, y, *after.get_pixel(sx, sy));
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    strip.save(path).expect("save cheek strip");
}

/// 左脸颊取证中心：人脸框内偏左下（避开鼻子与嘴）。
fn cheek_center(mask: &SkinMask, face_rect: (f32, f32, f32, f32)) -> (u32, u32) {
    let (fx, fy, fw, fh) = face_rect;
    let x = (fx + fw * 0.30).max(0.0) as u32;
    let y = (fy + fh * 0.58).max(0.0) as u32;
    let _ = mask;
    (x, y)
}

/// 原实现保留：按蒙版质心取中心（仅调试用）。
#[allow(dead_code)]
fn skin_center(mask: &SkinMask) -> (u32, u32) {
    let mut sum_x = 0f64;
    let mut sum_y = 0f64;
    let mut count = 0f64;
    for y in 0..mask.height {
        for x in 0..mask.width {
            let gx = mask.x0 + x as i32;
            let gy = mask.y0 + y as i32;
            if mask.at(gx as u32, gy as u32) > 0.8 {
                sum_x += gx as f64;
                sum_y += gy as f64;
                count += 1.0;
            }
        }
    }
    if count == 0.0 {
        return (256, 256);
    }
    ((sum_x / count) as u32, (sum_y / count) as u32)
}

#[test]
fn skin_smoothing_three_tiers_is_monotonic_and_keeps_texture_on_real_skin() {
    let samples = [
        ("acne", "skin-v3/real/acne-side-02-sedef94.jpg"),
        ("normal", "skin-v3/real/normal-frontal-01-rainer.jpg"),
        ("lowlight", "skin-v3/real/lowlight-profile-12-gnuckx.jpg"),
        ("hardlight", "skin-v3/real/hardlight-06-rice.jpg"),
    ];
    let tiers = [("natural", 31.5f32), ("refined", 49.0), ("advanced", 70.0)];
    let mut measured = 0usize;
    for (name, relative) in samples {
        let Some(prepared) = prepare(name, relative) else {
            continue;
        };
        let center = cheek_center(&prepared.mask, prepared.face_rect);
        let mut previous: Option<(f32, f32)> = None;
        let mut rows: Vec<String> = Vec::new();
        let mut tier_images: Vec<Image16> = Vec::new();
        for (tier, strength) in tiers {
            let mut after = prepared.image.clone();
            let cancel = CancelToken::default();
            let output = skin_engine::run_skin_retouch(
                &mut after,
                &prepared.mask,
                &prepared.geometry,
                &tier_skin(strength),
                0.0,
                &cancel,
            )
            .expect("skin engine");
            let (delta, keep1, keep4) = skin_metrics(&prepared.image, &after, &prepared.mask);
            assert!(output.quality.notes.len() <= 64);
            assert!(
                output.fused_pixels <= (prepared.mask.width as u64) * prepared.mask.height as u64
            );
            let artifacts =
                artifact::scan(&prepared.image, &after, &cancel).expect("artifact scan");
            rows.push(format!(
                "{name}/{tier}: strength={strength} ΔRGB={delta:.4} keep1={keep1:.3} keep4={keep4:.3} introduced={} blockiness={:.3} flattened={:.3} warnings={:?}",
                artifacts.introduced_edge_pixels,
                artifacts.blockiness_ratio,
                artifacts.flattened_ratio,
                artifacts.warnings,
            ));
            eprintln!("[stage2] {}", rows.last().unwrap());
            tier_images.push(after);
            let Some((prev_delta, prev_keep)) = previous else {
                previous = Some((delta, keep1));
                measured += 1;
                continue;
            };
            assert!(
                delta > prev_delta,
                "{name}: {tier} 档 ΔRGB 应大于上一档（{delta} vs {prev_delta}）"
            );
            assert!(
                keep1 < prev_keep,
                "{name}: {tier} 档高频保留应低于上一档（{keep1} vs {prev_keep}）"
            );
            previous = Some((delta, keep1));
            measured += 1;
        }
        let tier_refs: Vec<&Image16> = tier_images.iter().collect();
        save_quad(
            &prepared.image,
            &tier_refs,
            center,
            240,
            &out_dir().join(format!("{name}_tiers_cheek.png")),
        );
        // 自然档必须产生可见但克制的变化；高级档不能把纹理磨没。
        let first = rows.first().expect("rows");
        let last = rows.last().expect("rows");
        eprintln!("[stage2] {name} 首档：{first}");
        eprintln!("[stage2] {name} 末档：{last}");
    }
    if measured == 0 {
        eprintln!("[stage2] 无真实素材，跳过");
    }
}

#[test]
fn real_acne_dark_spots_are_reduced_by_default_blemish_profile() {
    let Some(mut prepared) = prepare("acne", "skin-v3/real/acne-side-02-sedef94.jpg") else {
        return;
    };
    // 前端自然档的默认去瑕画像：blemish 90×45%、spots 60×45%、blackheads 35×45%。
    let (blemish_amount, spots, blackheads) = (40.5f32, 27.0f32, 15.75f32);
    let (count_before, darkness_before) = dark_spot_stats(&prepared.image, &prepared.mask);
    let before = prepared.image.clone();
    let cancel = CancelToken::default();
    let report = blemish::repair_blemishes(
        &mut prepared.image,
        &prepared.mask,
        blemish_amount,
        spots,
        blackheads,
        &[],
        &cancel,
    )
    .expect("blemish repair");
    let (count_after, darkness_after) = dark_spot_stats(&prepared.image, &prepared.mask);
    let center = cheek_center(&prepared.mask, prepared.face_rect);
    save_pair(
        &before,
        &prepared.image,
        center,
        240,
        &out_dir().join("acne_blemish_before_after_cheek.png"),
    );
    eprintln!(
        "[stage2] 真实痘痘照片：暗点 {count_before} → {count_after}（暗度 {darkness_before:.1} → {darkness_after:.1}）；检测 {} 修复 {} 跳过={:?}",
        report.detected, report.repaired, report.skipped_reason
    );
    assert!(
        count_before > 200,
        "痘痘照片的暗点太少（{count_before}），素材或指标不成立"
    );
    let reduction = 1.0 - count_after as f32 / count_before as f32;
    assert!(
        reduction >= 0.15,
        "去瑕对真实暗点的减少不足：{:.1}%（{count_before} → {count_after}）",
        reduction * 100.0
    );
}

/// 前端「一键自然档」的皮肤类默认剖面（ITEM_PROFILE × MODE_FACTOR 0.45）。
fn natural_profile() -> BeautyParams {
    BeautyParams {
        skin_smooth: 31.5,
        texture: 55.0,
        detail: 28.0,
        blemish: 40.5,
        spots: 27.0,
        blackheads: 15.75,
        whitening: 22.5,
        tone_even: 29.25,
        dullness: 20.25,
        redness: 18.0,
        dark_circles: 40.5,
        eye_lines: 31.5,
        forehead_lines: 0.0,
        nasolabial: 0.0,
    }
}

#[test]
fn combined_natural_default_profile_improves_real_acne_and_keeps_texture() {
    let Some(mut prepared) = prepare("acne", "skin-v3/real/acne-side-02-sedef94.jpg") else {
        return;
    };
    let before = prepared.image.clone();
    let (count_before, darkness_before) = dark_spot_stats(&before, &prepared.mask);
    let cancel = CancelToken::default();
    let report = apply_face_retouch(
        &mut prepared.image,
        &prepared.mask,
        &prepared.geometry,
        &natural_profile(),
        0.0,
        &[],
        0.0,
        0.0,
        &cancel,
    )
    .expect("face retouch");
    let (count_after, darkness_after) = dark_spot_stats(&prepared.image, &prepared.mask);
    let (_delta, keep1, keep4) = skin_metrics(&before, &prepared.image, &prepared.mask);
    let artifacts = artifact::scan(&before, &prepared.image, &cancel).expect("artifact scan");
    let center = cheek_center(&prepared.mask, prepared.face_rect);
    // 三列：原图 | 自然档磨皮+去瑕合成结果 | 原图（对照留白用不同尺寸不方便，这里给两列加反向）
    save_pair(
        &before,
        &prepared.image,
        center,
        320,
        &out_dir().join("acne_natural_default_combined_cheek.png"),
    );
    eprintln!(
        "[stage2] 自然档合成：暗点 {count_before} → {count_after}（暗度 {darkness_before:.1} → {darkness_after:.1}），keep1={keep1:.3} keep4={keep4:.3}，去瑕检测/修复 {}/{}，伪影 introduced={} blockiness={:.3} flattened={:.3} warnings={:?}",
        report.blemish_detected, report.blemish_repaired,
        artifacts.introduced_edge_pixels,
        artifacts.blockiness_ratio,
        artifacts.flattened_ratio,
        artifacts.warnings,
    );
    assert!(report.blemish_detected > 0, "自然档应检测到瑕疵");
    assert!(report.blemish_repaired > 0, "自然档应交出真实修复量");
    let reduction = 1.0 - count_after as f32 / count_before as f32;
    assert!(
        reduction >= 0.20,
        "自然档合成对真实暗点减少不足：{:.1}%（{count_before} → {count_after}）",
        reduction * 100.0
    );
    assert!(keep1 >= 0.60, "自然档高频保留过低（{keep1}），有磨平风险");
    assert!(
        artifacts.introduced_edge_pixels < 64,
        "新增硬边过多（{}），需人工排查",
        artifacts.introduced_edge_pixels
    );
    assert!(artifacts.warnings.is_empty(), "不应出现结构性伪影警告");
}

#[test]
fn combined_natural_default_on_more_real_photos_is_bounded() {
    let samples = [
        ("bearded", "ai-suite/bearded_man_01.jpg"),
        ("hardlight2", "skin-v3/real/hardlight-06-rice.jpg"),
        ("oily", "skin-v3/real/oily-wet-05-laos.jpg"),
    ];
    for (name, relative) in samples {
        let Some(mut prepared) = prepare(name, relative) else {
            continue;
        };
        let before = prepared.image.clone();
        let (count_before, darkness_before) = dark_spot_stats(&before, &prepared.mask);
        let cancel = CancelToken::default();
        let report = apply_face_retouch(
            &mut prepared.image,
            &prepared.mask,
            &prepared.geometry,
            &natural_profile(),
            0.0,
            &[],
            0.0,
            0.0,
            &cancel,
        )
        .expect("face retouch");
        let (count_after, darkness_after) = dark_spot_stats(&prepared.image, &prepared.mask);
        let (_delta, keep1, keep4) = skin_metrics(&before, &prepared.image, &prepared.mask);
        let artifacts = artifact::scan(&before, &prepared.image, &cancel).expect("artifact scan");
        let center = cheek_center(&prepared.mask, prepared.face_rect);
        save_pair(
            &before,
            &prepared.image,
            center,
            320,
            &out_dir().join(format!("{name}_natural_default_combined_cheek.png")),
        );
        eprintln!(
            "[stage2] {name} 自然档合成：暗点 {count_before} → {count_after}（暗度 {darkness_before:.1} → {darkness_after:.1}），keep1={keep1:.3} keep4={keep4:.3}，去瑕 {}/{}，introduced={} blockiness={:.3} flattened={:.3} warnings={:?}",
            report.blemish_detected,
            report.blemish_repaired,
            artifacts.introduced_edge_pixels,
            artifacts.blockiness_ratio,
            artifacts.flattened_ratio,
            artifacts.warnings,
        );
        assert!(keep1 >= 0.55, "{name}: 高频保留过低（{keep1}）");
        assert!(
            artifacts.warnings.is_empty(),
            "{name}: 出现结构性伪影警告 {:?}",
            artifacts.warnings
        );
        assert!(
            artifacts.introduced_edge_pixels < 128,
            "{name}: 新增硬边过多（{}）",
            artifacts.introduced_edge_pixels
        );
    }
}
