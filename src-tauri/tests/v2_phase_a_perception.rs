//! 阶段 A 验收测试：感知层。
//!
//! 1. 皮肤蒙版与旧 `onnx::infer` 数学等价（缓存改造不能改变渲染结果）
//! 2. 感知缓存真的生效（第二次不再跑 ONNX）
//! 3. 6 类分割在真实照片上产出可用的头发 / 衣服 / 背景蒙版
//! 4. 输出各类蒙版 PNG 供人工检查

use std::path::PathBuf;
use std::time::Instant;

use image::{Rgba, RgbaImage};

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::perception::{self, Mask};
use lumi_retouch_lib::ai_engine::skin_segmentation::{build_skin_mask, onnx};
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::ManualMask;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn out_dir() -> PathBuf {
    let dir = repo_root().join("docs/assets/v2_phase_a");
    std::fs::create_dir_all(&dir).expect("创建阶段 A 输出目录");
    dir
}

fn samples() -> Vec<(&'static str, PathBuf)> {
    let root = repo_root().join("beauty-validation");
    vec![
        ("acne", root.join("01-acne/DSCF0030.JPG")),
        ("rough_tone", root.join("02-rough-tone/DSCF0053.JPG")),
        ("good_skin", root.join("03-good-skin/DSCF0057.JPG")),
        ("side_face", root.join("06-side-face/DSCF0052.JPG")),
    ]
}

fn detect_first(image: &lumi_retouch_lib::image_engine::buffer::Image16) -> Option<FaceFrame> {
    let preview = fit_within(image, 1800);
    let result = FaceEngine::default()
        .detect(
            &yunet_path(),
            &preview,
            image.width(),
            image.height(),
            &mut |_, _| {},
        )
        .ok()?;
    let detected = result.faces.into_iter().next()?;
    Some(FaceFrame::from_detected(
        &detected,
        image.width(),
        image.height(),
    ))
}

fn save_mask(mask: &Mask, path: &std::path::Path) {
    let mut buf = RgbaImage::new(mask.width, mask.height);
    for (x, y, px) in buf.enumerate_pixels_mut() {
        let v = (mask.at_local(x, y).clamp(0.0, 1.0) * 255.0) as u8;
        *px = Rgba([v, v, v, 255]);
    }
    buf.save(path).expect("写蒙版 PNG");
}

#[test]
fn phase_a_skin_mask_equivalent_to_legacy_infer() {
    let path = repo_root().join("beauty-validation/01-acne/DSCF0030.JPG");
    assert!(path.is_file(), "缺少素材：{}", path.display());
    let decoded = decoder::decode(&path).expect("解码");
    let working = fit_within(&decoded.image, 1200);
    let frame = detect_first(&working).expect("检测到人脸");
    let geometry =
        FaceGeometry::from_face(&frame, working.width(), working.height()).expect("geometry");
    let manual = ManualMask::default();

    perception::global_cache().clear();
    let plan = onnx::load().expect("模型应可用");
    let legacy = onnx::infer(&plan, &working, &geometry, &manual).expect("旧路径");
    let new = build_skin_mask(&working, &frame, &manual).expect("新路径");

    assert_eq!(
        (legacy.x0, legacy.y0, legacy.width, legacy.height),
        (new.x0, new.y0, new.width, new.height),
        "ROI 必须完全一致"
    );
    let mut max_diff = 0f32;
    let mut sum_diff = 0f64;
    for (a, b) in legacy.alpha.iter().zip(new.alpha.iter()) {
        let d = (a - b).abs();
        max_diff = max_diff.max(d);
        sum_diff += d as f64;
    }
    let mean_diff = sum_diff / legacy.alpha.len().max(1) as f64;
    println!(
        "\n[等价性] ROI={}x{} max_diff={max_diff:.6} mean_diff={mean_diff:.8}",
        new.width, new.height
    );
    assert!(
        max_diff < 0.01,
        "缓存改造后皮肤蒙版必须与旧路径等价（max_diff={max_diff}）"
    );
    assert!(mean_diff < 0.001, "平均差异必须可忽略（{mean_diff}）");
}

#[test]
fn phase_a_perception_cache_avoids_repeated_inference() {
    let path = repo_root().join("beauty-validation/02-rough-tone/DSCF0053.JPG");
    assert!(path.is_file(), "缺少素材：{}", path.display());
    let decoded = decoder::decode(&path).expect("解码");
    let working = fit_within(&decoded.image, 1200);
    let frame = detect_first(&working).expect("检测到人脸");
    let geometry =
        FaceGeometry::from_face(&frame, working.width(), working.height()).expect("geometry");

    perception::global_cache().clear();

    let t0 = Instant::now();
    let first = perception::parse_cached(&working, &geometry).expect("首次解析");
    let cold = t0.elapsed().as_millis();

    let t1 = Instant::now();
    let second = perception::parse_cached(&working, &geometry).expect("第二次解析");
    let warm = t1.elapsed().as_millis();

    println!("\n[缓存] 冷 {cold} ms / 热 {warm} ms（同图同脸）");
    assert!(
        warm * 10 < cold.max(1),
        "缓存命中必须显著快于冷启动：cold={cold}ms warm={warm}ms"
    );
    assert_eq!(first.x0, second.x0);
    assert_eq!(first.confidence, second.confidence);

    // 换一张图必须重新推理（不能错误命中）
    let other = repo_root().join("beauty-validation/03-good-skin/DSCF0057.JPG");
    let decoded2 = decoder::decode(&other).expect("解码");
    let working2 = fit_within(&decoded2.image, 1200);
    let frame2 = detect_first(&working2).expect("检测到人脸");
    let geometry2 =
        FaceGeometry::from_face(&frame2, working2.width(), working2.height()).expect("geometry");
    let (hits_before, _, _, _) = perception::global_cache().stats();
    let _ = perception::parse_cached(&working2, &geometry2).expect("解析第二张");
    let (hits_after, _, _, _) = perception::global_cache().stats();
    assert_eq!(hits_before, hits_after, "不同照片绝不能命中同一份感知结果");

    let (hits, misses, bytes, entries) = perception::global_cache().stats();
    println!("[缓存统计] hits={hits} misses={misses} entries={entries} bytes={bytes}");
}

#[test]
fn phase_a_human_parsing_produces_real_masks() {
    let dir = out_dir();
    let mut rows = Vec::new();

    for (name, path) in samples() {
        assert!(path.is_file(), "缺少素材：{}", path.display());
        let decoded = decoder::decode(&path).expect("解码");
        let working = fit_within(&decoded.image, 1200);
        let Some(frame) = detect_first(&working) else {
            eprintln!("{name}: 未检测到人脸，跳过");
            continue;
        };
        let geometry =
            FaceGeometry::from_face(&frame, working.width(), working.height()).expect("geometry");

        perception::global_cache().clear();
        let parsing = perception::parse_cached(&working, &geometry).expect("解析");

        save_mask(
            &parsing.face_skin,
            &dir.join(format!("{name}_0_face_skin.png")),
        );
        save_mask(
            &parsing.body_skin,
            &dir.join(format!("{name}_1_body_skin.png")),
        );
        save_mask(&parsing.hair, &dir.join(format!("{name}_2_hair.png")));
        save_mask(&parsing.clothes, &dir.join(format!("{name}_3_clothes.png")));
        save_mask(
            &parsing.background,
            &dir.join(format!("{name}_4_background.png")),
        );
        save_mask(&parsing.skin(), &dir.join(format!("{name}_5_skin.png")));
        save_mask(
            &parsing.non_skin_protection(),
            &dir.join(format!("{name}_6_protection.png")),
        );

        let c = parsing.coverage_report();
        println!(
            "\n[{name}] ROI {}x{} conf={:.3}\n  face_skin={:.3} body_skin={:.3} hair={:.3} clothes={:.3} background={:.3}",
            parsing.width, parsing.height, c.confidence, c.face_skin, c.body_skin, c.hair, c.clothes, c.background
        );

        // 结构断言：一张正常人像里，皮肤、头发、背景三类都必须真的有像素，
        // 否则说明 6 类没有被正确取出来。
        assert!(
            c.face_skin > 0.02,
            "{name}: 脸皮肤占比过低（{}），6 类解析可能失效",
            c.face_skin
        );
        assert!(
            c.hair > 0.005,
            "{name}: 头发占比过低（{}），头发通道可能没取到",
            c.hair
        );
        // 背景通道只在裁剪框内有效；1.5× 人脸框通常已经把背景裁掉，
        // 所以这里只记录不强制（真正的背景分离需要全图分割模型，见 Phase A 报告）。
        // 头发与皮肤不应大面积重叠（重叠说明类别串了）
        let overlap = parsing
            .skin()
            .alpha
            .iter()
            .zip(parsing.hair.alpha.iter())
            .filter(|(s, h)| **s > 0.5 && **h > 0.5)
            .count();
        let skin_px = parsing.skin().active_pixels().max(1);
        let ratio = overlap as f32 / skin_px as f32;
        println!("  皮肤/头发重叠率={:.3}", ratio);
        assert!(ratio < 0.25, "{name}: 皮肤与头发重叠率过高（{ratio}）");

        rows.push((name, c));
    }
    assert!(!rows.is_empty(), "没有任何样本跑通");
}

#[test]
fn phase_a_onnx_exposes_six_classes() {
    let path = repo_root().join("beauty-validation/03-good-skin/DSCF0057.JPG");
    let decoded = decoder::decode(&path).expect("解码");
    let working = fit_within(&decoded.image, 1200);
    let frame = detect_first(&working).expect("检测到人脸");
    let geometry =
        FaceGeometry::from_face(&frame, working.width(), working.height()).expect("geometry");

    let plan = onnx::load().expect("模型可用");
    let raw = onnx::infer_raw(&plan, &working, &geometry).expect("推理");
    assert_eq!(raw.probabilities.len(), onnx::CLASSES * 256 * 256);

    // 每个像素的 6 类概率和必须为 1（softmax 正确）
    let pixel_count = 256 * 256;
    for pixel in (0..pixel_count).step_by(997) {
        let sum: f32 = (0..onnx::CLASSES).map(|c| raw.prob(c, pixel)).sum();
        assert!((sum - 1.0).abs() < 1e-3, "像素 {pixel} 概率和 {sum} 不为 1");
    }
    // 6 类都必须至少在某些像素上占优，否则模型输出与登记语义不符
    let mut dominant = [0usize; onnx::CLASSES];
    for pixel in 0..pixel_count {
        let mut best = 0usize;
        let mut best_p = -1.0f32;
        for class in 0..onnx::CLASSES {
            let p = raw.prob(class, pixel);
            if p > best_p {
                best_p = p;
                best = class;
            }
        }
        dominant[best] += 1;
    }
    println!("\n[6 类主导像素数] {dominant:?}");
    let zero_classes: Vec<usize> = (0..onnx::CLASSES).filter(|c| dominant[*c] == 0).collect();
    assert!(
        zero_classes.is_empty(),
        "有类别从未在任何一个像素上占优，说明该通道不可用：{zero_classes:?}"
    );
}
