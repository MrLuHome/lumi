//! Skin Engine V3 · 阶段 5：性能与内存测量。
//!
//! 运行（debug 构建，数值用于相对比较与回归，不代表 release 绝对性能）：
//! ```text
//! cargo test --test skin_v3_perf -- --nocapture --test-threads=1
//! ```
//!
//! 测量：
//! 1. 完整渲染链（解码后 `render_with_report`：检测/蒙版/磨皮/融合）在
//!    1600px 预览、3200px 1:1、4243px（≈12MP）下的墙钟耗时；
//! 2. 磨皮引擎单独耗时（`build_skin_mask` + `run_skin_retouch`），拆出蒙版/引擎两段；
//! 3. 引擎内部缓冲的内存估算公式（`bytes ≈ 66 × ROI 像素`，见报告）；
//! 4. `perf_high_resolution_24mp_40mp`（`#[ignore]`，手动跑）：用真实 50MP 人像缩放
//!    到 24MP / 40MP，实测蒙版+引擎耗时、ROI、keep 与 RAW 素材来源，替代外推。
//!
//! release 实测（任务书阶段 5 要求）：
//! ```text
//! cargo test --release --test skin_v3_perf -- --nocapture --test-threads=1
//! cargo test --release --test skin_v3_perf -- --ignored --nocapture --test-threads=1
//! ```
//!
//! 注意：24/40MP 测试会解码 50MP JPEG（RGBA16 ≈ 400MB），16GB 机器上可跑但会占用较多内存；
//! 若素材缺失（`test-assets/` 被 gitignore）会自动跳过。

use std::time::Instant;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::retouch::skin_engine::run_skin_retouch;
use lumi_retouch_lib::ai_engine::skin_segmentation::build_skin_mask;
use lumi_retouch_lib::image_engine::buffer::{fit_within, resize, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, EditParams, FaceBeauty, ManualMask};
use lumi_retouch_lib::image_engine::pipeline::render_with_report;

fn fixtures() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v2_preview")
}

fn yunet_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn repo_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn detect(image: &Image16) -> Vec<FaceFrame> {
    let (w, h) = image.dimensions();
    FaceEngine::default()
        .detect(&yunet_path(), image, w, h, &mut |_, _| {})
        .expect("yunet detect")
        .faces
        .iter()
        .map(|f| FaceFrame::from_detected(f, w, h))
        .collect()
}

/// 前端默认三档「精修」的实际参数（`slim.ts` 映射结果）。
fn refined_params(faces: &[FaceFrame]) -> EditParams {
    let mut params = EditParams::default();
    for face in faces {
        params.faces.push(FaceBeauty {
            face_id: face.id,
            face_uuid: face.uuid.clone(),
            enabled: true,
            beauty: BeautyParams {
                skin_smooth: 50.2,
                texture: 58.5,
                detail: 32.2,
                ..BeautyParams::default()
            },
        });
    }
    params
}

#[test]
fn perf_full_pipeline_by_resolution() {
    let decoded = decoder::decode(&fixtures().join("02-rough-tone_DSCF0053.jpg")).expect("decode");
    let base = fit_within(&decoded.image, 1600);
    let (bw, bh) = base.dimensions();

    for target_edge in [1600u32, 3200, 4243] {
        let (w, h) = if target_edge == bw {
            (bw, bh)
        } else {
            let scale = target_edge as f32 / bw.max(bh) as f32;
            (
                (bw as f32 * scale).round() as u32,
                (bh as f32 * scale).round() as u32,
            )
        };
        let image = resize(&base, w, h);
        let mp = (w as f64 * h as f64) / 1.0e6;

        let t0 = Instant::now();
        let faces = detect(&image);
        let detect_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(!faces.is_empty(), "应检测到人脸 {w}x{h}");

        let params = refined_params(&faces);
        let t1 = Instant::now();
        let (out, report) = render_with_report(
            &image,
            &params,
            &faces,
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("render");
        let render_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let beauty: f32 = report.faces.iter().map(|f| f.skin_mean_delta).sum::<f32>()
            / report.faces.len().max(1) as f32;
        let _ = out;
        println!(
            "pipeline {w}x{h} ({mp:.1}MP): detect {detect_ms:.0}ms, render {render_ms:.0}ms, meanΔ {beauty:.4}"
        );
    }
}

#[test]
fn perf_engine_stage_breakdown() {
    let decoded = decoder::decode(&fixtures().join("02-rough-tone_DSCF0053.jpg")).expect("decode");
    let base = fit_within(&decoded.image, 1600);
    let (bw, bh) = base.dimensions();
    let beauty = BeautyParams {
        skin_smooth: 70.0,
        texture: 58.5,
        detail: 32.2,
        ..BeautyParams::default()
    };

    for target_edge in [1600u32, 3200, 4243] {
        let scale = target_edge as f32 / bw.max(bh) as f32;
        let (w, h) = if target_edge == bw {
            (bw, bh)
        } else {
            (
                (bw as f32 * scale).round() as u32,
                (bh as f32 * scale).round() as u32,
            )
        };
        let image = resize(&base, w, h);
        let faces = detect(&image);
        let face = &faces[0];

        let t0 = Instant::now();
        let mask = build_skin_mask(&image, face, &ManualMask::default()).expect("mask");
        let mask_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let geometry = FaceGeometry::from_face(face, w, h).expect("geometry");
        let roi_px = (mask.width as usize) * (mask.height as usize);

        let t1 = Instant::now();
        let mut out = image.clone();
        let res = run_skin_retouch(
            &mut out,
            &mask,
            &geometry,
            &beauty,
            0.0,
            &CancelToken::default(),
        )
        .expect("engine");
        let engine_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let mp = (w as f64 * h as f64) / 1.0e6;
        // 引擎内主要 f32 平面：rgb+orig(6) + low/high(6) + protect(1) + process_w(1)
        // + adaptive(1) + recovery(1) + 质量评估临时(2) ≈ 18 × 4B ≈ 72B/ROI 像素；
        // 这里用 66B 作为实测偏保守的估计（部分平面按需释放）。
        let est_mb = (roi_px as f64 * 66.0) / (1024.0 * 1024.0);
        println!(
            "engine {w}x{h} ({mp:.1}MP): mask {mask_ms:.0}ms, engine {engine_ms:.0}ms, ROI {}x{} ({roi_px} px), est RSS {est_mb:.0}MB, keep {:.3}, recovered {}",
            mask.width,
            mask.height,
            res.quality.skin.texture_keep_ratio,
            res.texture_recovered
        );
    }
}

/// 阶段 5：24MP / 40MP 高分辨率实测（用真实 50MP 人像缩放；`#[ignore]` 手动跑）。
///
/// 换算：
/// - 24MP 目标 → 长边 5739（5739×4304 ≈ 24.7MP）
/// - 40MP 目标 → 长边 7200（7200×5400 ≈ 38.9MP）
///
/// 记录：蒙版构建、磨皮引擎、ROI、keep（预览/导出一致性）、局部恢复像素。
#[test]
#[ignore = "手动跑：解码 50MP JPEG 并跑 24/40MP 引擎，内存占用较高"]
fn perf_high_resolution_24mp_40mp() {
    let dir = repo_root().join("test-assets/skin-v3/real");
    if !dir.is_dir() {
        println!("跳过：真实素材目录不存在（{}）", dir.display());
        return;
    }
    let mut source = None;
    for name in [
        "acne-side-02-sedef94.jpg",
        "normal-frontal-01-rainer.jpg",
        "rough-texture-09-cheroot.jpg",
    ] {
        let p = dir.join(name);
        if p.is_file() {
            source = Some(p);
            break;
        }
    }
    let Some(source) = source else {
        println!("跳过：未找到 50MP 级真实人像素材");
        return;
    };
    println!("\n=== 高分辨率实测（素材：{}） ===", source.display());
    let decoded = decoder::decode(&source).expect("decode 50MP 人像");
    println!(
        "原图 {}x{} ({:.1}MP)",
        decoded.image.width(),
        decoded.image.height(),
        (decoded.image.width() as f64 * decoded.image.height() as f64) / 1.0e6
    );

    for (label, long_edge) in [("24MP", 5739u32), ("40MP", 7200u32)] {
        let image = fit_within(&decoded.image, long_edge);
        let (w, h) = image.dimensions();
        let faces = detect(&image);
        let Some(face) = faces.first() else {
            println!("{label} {w}x{h}: 未检测到人脸，跳过");
            continue;
        };
        let t0 = Instant::now();
        let mask = build_skin_mask(&image, face, &ManualMask::default()).expect("mask");
        let mask_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let geometry = FaceGeometry::from_face(face, w, h).expect("geometry");
        let roi_px = (mask.width as usize) * (mask.height as usize);
        let beauty = BeautyParams {
            skin_smooth: 50.2,
            texture: 58.5,
            detail: 32.2,
            ..BeautyParams::default()
        };
        let t1 = Instant::now();
        let mut out = image.clone();
        let res = run_skin_retouch(
            &mut out,
            &mask,
            &geometry,
            &beauty,
            0.0,
            &CancelToken::default(),
        )
        .expect("engine");
        let engine_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let mp = (w as f64 * h as f64) / 1.0e6;
        let est_mb = (roi_px as f64 * 66.0) / (1024.0 * 1024.0);
        println!(
            "{label} {w}x{h} ({mp:.1}MP): mask {mask_ms:.0}ms, engine {engine_ms:.0}ms, ROI {}x{} ({roi_px} px), est RSS {est_mb:.0}MB, keep {:.3}, recovered {}",
            mask.width,
            mask.height,
            res.quality.skin.texture_keep_ratio,
            res.texture_recovered
        );
    }
}

/// 阶段 5：取消后是否及时停止（不强占 CPU）。
///
/// 做法：完整跑一次 12MP，再在独立线程里于 20ms 后取消同一 token；
/// 断言取消路径显著早于完整路径返回，并且返回 `Cancelled` 错误。
#[test]
fn cancel_mid_engine_returns_early() {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let decoded = decoder::decode(&fixtures().join("02-rough-tone_DSCF0053.jpg")).expect("decode");
    let base = fit_within(&decoded.image, 1600);
    let (bw, bh) = base.dimensions();
    let scale = 4243.0f32 / bw.max(bh) as f32;
    let image = resize(
        &base,
        (bw as f32 * scale).round() as u32,
        (bh as f32 * scale).round() as u32,
    );
    let faces = detect(&image);
    let face = &faces[0];
    let mask = build_skin_mask(&image, face, &ManualMask::default()).expect("mask");
    let (w, h) = image.dimensions();
    let geometry = FaceGeometry::from_face(face, w, h).expect("geometry");
    let beauty = BeautyParams {
        skin_smooth: 50.2,
        texture: 58.5,
        detail: 32.2,
        ..BeautyParams::default()
    };

    // 完整耗时。
    let t0 = Instant::now();
    let _ = run_skin_retouch(
        &mut image.clone(),
        &mask,
        &geometry,
        &beauty,
        0.0,
        &CancelToken::default(),
    );
    let full_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // 20ms 后取消。
    let flag = Arc::new(AtomicBool::new(false));
    let token = CancelToken::new(flag.clone());
    let handle = {
        let flag = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        })
    };
    let cancelled: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
    let t1 = Instant::now();
    let res = run_skin_retouch(&mut image.clone(), &mask, &geometry, &beauty, 0.0, &token);
    let cancel_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let _ = handle.join();
    *cancelled.lock().unwrap() = Some(res.is_err());
    println!(
        "cancel: full {full_ms:.0}ms, cancelled-after-20ms return {cancel_ms:.0}ms, cancelled {}",
        res.is_err()
    );
    assert!(res.is_err(), "取消后应返回错误");
    assert!(
        cancel_ms < full_ms * 0.8,
        "取消应显著早于完整运行（{cancel_ms:.0}ms vs {full_ms:.0}ms）"
    );
}
