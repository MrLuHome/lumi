//! Skin Engine V3 · 阶段 3 验收：质量检测（过度平滑）与局部纹理恢复。
//!
//! 任务书要求「质量检测必须真实触发，自动局部降级不能只存在于测试里」。
//! 本测试验证：
//! 1. 极端「全量抹平」参数下，生产路径（`run_skin_retouch`）真实触发纹理恢复，
//!    且恢复量落在设计区间（≤0.5、只作用于原本有纹理的皮肤）；
//! 2. 正常三档不误触发（避免把正常磨皮当成过度平滑，反而不磨）；
//! 3. 恢复结果进入 `FaceRetouchReport`（`apply_face_retouch` 生产链路），不是测试私有。

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::apply_face_retouch;
use lumi_retouch_lib::ai_engine::retouch::skin_engine::run_skin_retouch;
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, SkinMask};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, ManualMask, RepairPoint};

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

/// 给整块皮肤注入大幅度颗粒纹（模拟极粗糙皮肤/强降质），让「全量磨皮」必然抹平它。
fn roughen_skin(image: &mut Image16, mask: &SkinMask, amplitude: f32) {
    for y in mask.y0..mask.y0 + mask.height as i32 {
        for x in mask.x0..mask.x0 + mask.width as i32 {
            let i = (y - mask.y0) as usize * mask.width as usize + (x - mask.x0) as usize;
            if mask.alpha[i] < 0.9 {
                continue;
            }
            let cell = ((x as u32 / 2).wrapping_mul(73_856_093))
                ^ ((y as u32 / 2).wrapping_mul(19_349_663));
            let v01 = (cell % 401) as f32 / 400.0 - 0.5;
            let offset = (v01 * amplitude * 2.0 * 65535.0) as i32;
            let p = image.get_pixel_mut(x as u32, y as u32);
            for c in 0..3 {
                p.0[c] = ((p.0[c] as i32 + offset).clamp(0, 65_535)) as u16;
            }
        }
    }
}

#[allow(dead_code)]
fn luma_of(pixel: [u16; 4]) -> f32 {
    0.299 * (pixel[0] as f32 / 65535.0)
        + 0.587 * (pixel[1] as f32 / 65535.0)
        + 0.114 * (pixel[2] as f32 / 65535.0)
}

#[test]
fn extreme_smoothing_triggers_local_texture_recovery() {
    let mut p = prepare("02-rough-tone_DSCF0053.jpg");
    roughen_skin(&mut p.image, &p.mask, 0.10);

    let mut out = p.image.clone();
    let beauty = BeautyParams {
        skin_smooth: 100.0,
        texture: 0.0,
        detail: 0.0,
        ..BeautyParams::default()
    };
    let res = run_skin_retouch(
        &mut out,
        &p.mask,
        &p.geometry,
        &beauty,
        0.0,
        &CancelToken::default(),
    )
    .expect("skin engine");
    println!(
        "extreme: recovered={} mean_recovery={:.4} keep={:.4} risk={:.4} fused={}",
        res.texture_recovered,
        res.mean_recovery,
        res.quality.skin.texture_keep_ratio,
        res.quality.over_smooth_risk,
        res.fused_pixels
    );
    assert!(
        res.fused_pixels > 1000,
        "极端案例应有实质处理 fused={}",
        res.fused_pixels
    );
    assert!(
        res.texture_recovered > 0,
        "极端全量磨皮应触发局部纹理恢复 recovered={}",
        res.texture_recovered
    );
    assert!(
        res.mean_recovery > 0.02 && res.mean_recovery <= 0.5,
        "恢复量应在设计区间 mean_recovery={:.4}",
        res.mean_recovery
    );
}

#[test]
fn normal_tiers_do_not_trigger_recovery() {
    let p = prepare("02-rough-tone_DSCF0053.jpg");
    for s in [31.5f32, 49.0] {
        let mut out = p.image.clone();
        let beauty = BeautyParams {
            skin_smooth: s,
            texture: 58.5,
            detail: 32.2,
            ..BeautyParams::default()
        };
        let res = run_skin_retouch(
            &mut out,
            &p.mask,
            &p.geometry,
            &beauty,
            0.0,
            &CancelToken::default(),
        )
        .expect("skin engine");
        println!(
            "normal s={s}: recovered={} keep={:.4} risk={:.4}",
            res.texture_recovered,
            res.quality.skin.texture_keep_ratio,
            res.quality.over_smooth_risk
        );
        assert_eq!(
            res.texture_recovered, 0,
            "正常档位不应触发降级 s={s} recovered={}",
            res.texture_recovered
        );
    }
}

#[test]
fn recovery_is_exposed_in_face_retouch_report() {
    let mut p = prepare("02-rough-tone_DSCF0053.jpg");
    roughen_skin(&mut p.image, &p.mask, 0.10);
    let beauty = BeautyParams {
        skin_smooth: 100.0,
        texture: 0.0,
        detail: 0.0,
        ..BeautyParams::default()
    };
    let report = apply_face_retouch(
        &mut p.image,
        &p.mask,
        &p.geometry,
        &beauty,
        0.0,
        &[] as &[RepairPoint],
        0.0,
        0.0,
        &CancelToken::default(),
    )
    .expect("face retouch");
    println!(
        "report: recovered={} mean_recovery={:.4} risk={:.4} keep={:.4}",
        report.texture_recovered,
        report.mean_recovery,
        report.over_smooth_risk,
        report.skin_keep_ratio
    );
    assert!(report.skin_engine_ran);
    assert!(
        report.texture_recovered > 0,
        "报告中应能看到局部恢复（生产链路可见）"
    );
}
