//! 阶段 E 验收测试：统一管线与质量控制。
//!
//! 覆盖三件事：
//! 1. 管线进度**单调**（真实预览素材 + 全阶段参数，进度序列不倒退）；
//! 2. 统一 QC 报告的结构与口径（只含结构指标/代理指标，明确"非视觉质量"局限）；
//! 3. 同一 image + geometry 二次渲染复用感知缓存（第二次不再跑 ONNX，显著变快，
//!    且像素结果完全一致）。
//!
//! 只用 `tests/fixtures/v2_preview/*.jpg`（1600px 预览素材，解码快、内存友好），
//! 不碰 40MP 原图。用 `--test-threads=1` 运行：
//!
//! ```text
//! cargo test --test v2_phase_e_pipeline -- --nocapture --test-threads=1
//! ```

use std::path::PathBuf;
use std::time::Instant;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::perception;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    BackgroundMode, BackgroundParams, BeautyParams, BodyAdjust, BodyShape, EditParams, FaceBeauty,
    FaceReshape, FaceShape, MaskPoint, SubjectMaskParams, SubjectMaskStroke, SubjectMaskStrokeKind,
};
use lumi_retouch_lib::image_engine::pipeline;
use lumi_retouch_lib::image_engine::qc::{QcBasis, QcMetricClass};
use lumi_retouch_lib::image_engine::Image16;

/// 好皮肤素材：皮肤自带细腻纹理，适合观察"磨皮强度 → 纹理保留率"的结构关系。
const GOOD_SKIN: &str = "03-good-skin_DSCF0055.jpg";

fn preview_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v2_preview")
        .join(name)
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

/// 解码 1600px 预览素材。fixture 本身已是 1600px 预览，再做一次 `fit_within`
/// 只是为了和 `commands/render.rs` 的预览路径保持一致。
fn load_preview(name: &str) -> Image16 {
    let path = preview_path(name);
    assert!(path.is_file(), "缺少预览素材：{}", path.display());
    let decoded = decoder::decode(&path).expect("解码预览素材");
    fit_within(&decoded.image, 1600)
}

/// 用仓库里的 YuNet 权重检测人脸；失败直接 panic（这属于环境问题，不是被测逻辑）。
fn detect_faces(image: &Image16) -> Vec<FaceFrame> {
    let preview = fit_within(image, 1800);
    let result = FaceEngine::default()
        .detect(
            &yunet_path(),
            &preview,
            image.width(),
            image.height(),
            &mut |_, _| {},
        )
        .expect("YuNet 检测");
    result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, image.width(), image.height()))
        .filter(|face| face.is_usable())
        .collect()
}

/// 单脸美肤参数：`texture` 越大越保留纹理，`skin_smooth` 是低频平滑强度。
fn beauty_params(face: &FaceFrame, skin_smooth: f32, texture: f32, detail: f32) -> EditParams {
    EditParams {
        faces: vec![FaceBeauty {
            face_id: face.id,
            face_uuid: face.uuid.clone(),
            enabled: true,
            beauty: BeautyParams {
                skin_smooth,
                texture,
                detail,
                ..Default::default()
            },
        }],
        ..Default::default()
    }
}

/// 覆盖管线全部阶段（人物蒙版 / 身材 / 背景 / 美肤 / 塑形 / 调色 / 清晰 / 锐化 /
/// 颗粒 / 暗角 / 编码）的参数集，用于进度单调性验收。
fn full_stage_params(face: &FaceFrame) -> EditParams {
    EditParams {
        exposure: 10.0,
        contrast: 10.0,
        clarity: 30.0,
        sharpness: 30.0,
        grain: 10.0,
        vignette: 20.0,
        faces: vec![FaceBeauty {
            face_id: face.id,
            face_uuid: face.uuid.clone(),
            enabled: true,
            beauty: BeautyParams {
                skin_smooth: 70.0,
                texture: 55.0,
                detail: 28.0,
                blemish: 90.0,
                spots: 60.0,
                blackheads: 40.0,
                tone_even: 50.0,
                whitening: 30.0,
                redness: 20.0,
                dark_circles: 30.0,
                eye_lines: 20.0,
                nasolabial: 20.0,
                forehead_lines: 10.0,
                ..Default::default()
            },
        }],
        subject_mask: SubjectMaskParams {
            enabled: true,
            feather: 0.0,
            smooth: 0.0,
            hair_protect: 0.0,
            strokes: vec![SubjectMaskStroke {
                kind: SubjectMaskStrokeKind::Paint,
                radius: 0.45,
                hardness: 100.0,
                strength: 100.0,
                points: vec![MaskPoint { x: 0.5, y: 0.45 }],
            }],
            ..Default::default()
        },
        body: vec![BodyAdjust {
            subject_id: "subject-1".into(),
            enabled: true,
            shape: BodyShape {
                waist: -60.0,
                ..Default::default()
            },
            anchors: Vec::new(),
            strokes: Vec::new(),
            mask_strokes: Vec::new(),
        }],
        background: BackgroundParams {
            enabled: true,
            mode: BackgroundMode::SolidColor,
            color: "#FF0000".into(),
            decontaminate: 0.0,
            ..Default::default()
        },
        reshape: vec![FaceReshape {
            face_id: face.id,
            face_uuid: face.uuid.clone(),
            enabled: true,
            face: FaceShape {
                slim: 30.0,
                ..Default::default()
            },
            eyes: Default::default(),
            nose: Default::default(),
            mouth: Default::default(),
            chin: Default::default(),
            manual: Default::default(),
        }],
        ..Default::default()
    }
}

fn percent(value: f32) -> f32 {
    (value * 1000.0).round() / 10.0
}

fn millis(started: Instant) -> u128 {
    started.elapsed().as_millis()
}

#[test]
fn progress_is_monotonic_for_full_stage_set_on_real_preview() {
    let image = load_preview(GOOD_SKIN);
    let faces = detect_faces(&image);
    assert!(!faces.is_empty(), "预览素材应能检测到人脸");
    let params = full_stage_params(&faces[0]);

    let mut samples: Vec<(f32, &'static str)> = Vec::new();
    let started = Instant::now();
    let (_, report) = pipeline::render_with_report(
        &image,
        &params,
        &faces,
        &CancelToken::default(),
        &mut |value, stage| samples.push((value, stage)),
    )
    .expect("全阶段渲染");
    let elapsed = millis(started);

    println!("\n=== 阶段 E · 全阶段进度序列（1600px 预览，{elapsed} ms）===");
    for (value, stage) in &samples {
        println!("  {:>6.1}%  {stage}", percent(*value));
    }
    println!("  美肤人脸报告数：{}", report.faces.len());

    // 1) 任意两次回调的进度必须非递减。
    for pair in samples.windows(2) {
        assert!(
            pair[1].0 >= pair[0].0,
            "进度回退：{} ({}) -> {} ({})",
            pair[0].0,
            pair[0].1,
            pair[1].0,
            pair[1].1
        );
    }
    // 2) 所有进度值落在 [0, 1]。
    assert!(samples.iter().all(|(value, _)| (0.0..=1.0).contains(value)));
    // 3) 各阶段确实被走到（标签齐全），避免"没执行所以单调"的假通过。
    for want in [
        "人物蒙版",
        "身材调整",
        "背景处理",
        "皮肤分割",
        "自然磨皮",
        "面部塑形",
        "调色",
        "清晰度",
        "锐化",
        "颗粒",
        "暗角",
        "编码",
    ] {
        assert!(
            samples.iter().any(|(_, stage)| *stage == want),
            "缺少阶段 {want}：{:?}",
            samples.iter().map(|(_, stage)| *stage).collect::<Vec<_>>()
        );
    }
    // 4) 美肤链路必须真的产出报告，否则进度测试没有覆盖到真实阶段。
    assert!(!report.faces.is_empty(), "全阶段参数应产出美肤报告");
    assert!(report.qc.is_some(), "美肤执行后应携带统一 QC 报告");
}

#[test]
fn unified_qc_report_is_structural_only_with_limits() {
    let image = load_preview(GOOD_SKIN);
    let faces = detect_faces(&image);
    assert!(!faces.is_empty(), "预览素材应能检测到人脸");
    let params = beauty_params(&faces[0], 40.0, 60.0, 20.0);

    let (_, report) = pipeline::render_with_report(
        &image,
        &params,
        &faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染");
    let qc = report.qc.as_ref().expect("美肤执行后应产出 QC 报告");

    println!("\n=== 阶段 E · 统一 QC 报告（结构指标）===");
    println!("  口径 basis             : {:?}", qc.basis);
    println!(
        "  视觉质量可用           : {}（必须为 false）",
        qc.visual_quality_available
    );
    println!("  人脸数                 : {}", qc.summary.faces);
    println!("  皮肤像素               : {}", qc.summary.skin_pixels);
    println!("  融合像素               : {}", qc.summary.fused_pixels);
    println!(
        "  纹理保留率(加权/最小)  : {:.4} / {:.4}",
        qc.summary.mean_skin_keep_ratio, qc.summary.min_skin_keep_ratio
    );
    println!(
        "  |ΔRGB|(加权)           : {:.4}",
        qc.summary.mean_skin_mean_delta
    );
    println!(
        "  over_smooth_risk(最大) : {:.4}  ← retouch 透传值，当前标定不可靠",
        qc.summary.max_over_smooth_risk
    );
    for face in &qc.faces {
        println!(
            "    face #{} skin_px={} keep={:.4} dRGB={:.4} risk={:.4} leak={:.4}",
            face.face_id,
            face.skin_pixels,
            face.skin_keep_ratio,
            face.skin_mean_delta,
            face.over_smooth_risk,
            face.protected_leak
        );
    }
    for limit in &qc.known_limits {
        println!("  · {limit}");
    }

    // 口径必须是"只有结构指标"，绝不冒充视觉质量。
    assert_eq!(qc.basis, QcBasis::StructuralOnly);
    assert!(!qc.visual_quality_available);
    assert!(qc.is_measured());
    assert_eq!(qc.summary.faces, report.faces.len());
    // 已知局限必须显式写出"非视觉质量"。
    assert!(
        qc.known_limits
            .iter()
            .any(|line| line.contains("非视觉质量")),
        "known_limits 必须明确声明非视觉质量：{:?}",
        qc.known_limits
    );
    // 指标口径表必须同时标注结构指标与视觉质量代理指标。
    let class_of = |key: &str| {
        qc.metrics
            .iter()
            .find(|info| info.key == key)
            .map(|info| info.class)
            .unwrap_or_else(|| panic!("指标口径表缺少 {key}"))
    };
    assert_eq!(class_of("skinKeepRatio"), QcMetricClass::Structural);
    assert_eq!(class_of("skinMeanDelta"), QcMetricClass::Structural);
    assert_eq!(class_of("overSmoothRisk"), QcMetricClass::VisualProxy);
    // 透传一致性：QC 里的数值必须与美肤报告逐个相等，不做二次加工。
    for (qc_face, raw_face) in qc.faces.iter().zip(report.faces.iter()) {
        assert_eq!(qc_face.face_id, raw_face.face_id);
        assert_eq!(qc_face.skin_pixels, raw_face.skin_pixels);
        assert_eq!(qc_face.skin_keep_ratio, raw_face.skin_keep_ratio);
        assert_eq!(qc_face.skin_mean_delta, raw_face.skin_mean_delta);
        assert_eq!(qc_face.over_smooth_risk, raw_face.over_smooth_risk);
        assert_eq!(qc_face.protected_leak, raw_face.protected_leak);
    }
}

#[test]
fn qc_report_tracks_smoothing_strength_structurally() {
    let image = load_preview(GOOD_SKIN);
    let faces = detect_faces(&image);
    assert!(!faces.is_empty(), "预览素材应能检测到人脸");

    // 轻磨皮：强纹理保护 + 少量细节回注。
    let light = beauty_params(&faces[0], 15.0, 90.0, 40.0);
    // 重磨皮：无纹理保护 + 无细节回注（合成"过度磨皮"输入）。
    let heavy = beauty_params(&faces[0], 100.0, 0.0, 0.0);

    let render = |params: &EditParams| {
        pipeline::render_with_report(
            &image,
            params,
            &faces,
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("渲染")
        .1
    };
    let light_report = render(&light);
    let heavy_report = render(&heavy);
    let light_qc = light_report.qc.as_ref().expect("轻磨皮 QC");
    let heavy_qc = heavy_report.qc.as_ref().expect("重磨皮 QC");

    println!("\n=== 阶段 E · 磨皮强度 vs 结构指标（好皮肤素材）===");
    println!(
        "  轻磨皮(smooth=15,texture=90,detail=40): keep={:.4} dRGB={:.4} risk={:.4} coverage={:.4} fused={}",
        light_qc.summary.mean_skin_keep_ratio,
        light_qc.summary.mean_skin_mean_delta,
        light_qc.summary.max_over_smooth_risk,
        light_qc.summary.mean_process_coverage,
        light_qc.summary.fused_pixels
    );
    println!(
        "  重磨皮(smooth=100,texture=0,detail=0) : keep={:.4} dRGB={:.4} risk={:.4} coverage={:.4} fused={}",
        heavy_qc.summary.mean_skin_keep_ratio,
        heavy_qc.summary.mean_skin_mean_delta,
        heavy_qc.summary.max_over_smooth_risk,
        heavy_qc.summary.mean_process_coverage,
        heavy_qc.summary.fused_pixels
    );

    // 结构指标必须能区分"轻/重磨皮"：重磨皮保留的皮肤高频纹理更少。
    // 这是纯结构性结论（纹理保留率下降），不代表视觉质量好坏。
    assert!(
        heavy_qc.summary.fused_pixels > 0,
        "重磨皮应真正写回像素（fused={}）",
        heavy_qc.summary.fused_pixels
    );
    assert!(
        heavy_qc.summary.mean_skin_keep_ratio < light_qc.summary.mean_skin_keep_ratio,
        "重磨皮的纹理保留率应低于轻磨皮：heavy={:.4} light={:.4}",
        heavy_qc.summary.mean_skin_keep_ratio,
        light_qc.summary.mean_skin_keep_ratio
    );
    // 且差异要"显著"：至少 10% 的纹理保留率差距，避免把测量噪声当结论。
    assert!(
        light_qc.summary.mean_skin_keep_ratio - heavy_qc.summary.mean_skin_keep_ratio >= 0.10,
        "轻/重磨皮的纹理保留率差距不足 0.10：heavy={:.4} light={:.4}",
        heavy_qc.summary.mean_skin_keep_ratio,
        light_qc.summary.mean_skin_keep_ratio
    );
    // QC 中的 over_smooth_risk 只透传；此处仅记录其数值，不做"能区分"的断言
    // （当前实现恒 0 的标定问题归阶段 B 重建，证据见阶段 E 报告）。
    assert_eq!(
        heavy_qc.summary.max_over_smooth_risk,
        heavy_report.faces[0].over_smooth_risk
    );
}

#[test]
fn second_render_reuses_perception_cache_and_keeps_pixels() {
    let image = load_preview(GOOD_SKIN);
    let faces = detect_faces(&image);
    assert!(!faces.is_empty(), "预览素材应能检测到人脸");
    let params = beauty_params(&faces[0], 60.0, 55.0, 20.0);

    // 清空进程级感知缓存，保证第一次渲染是"冷"的。
    let cache = perception::global_cache();
    cache.clear();
    let (hits_before, misses_before, _, _) = cache.stats();

    let render = || {
        pipeline::render_with_report(
            &image,
            &params,
            &faces,
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .expect("渲染")
    };

    let started = Instant::now();
    let (first_image, _) = render();
    let first_ms = millis(started);
    let (hits_after_first, misses_after_first, bytes, entries) = cache.stats();

    let started = Instant::now();
    let (second_image, _) = render();
    let second_ms = millis(started);
    let (hits_after_second, misses_after_second, _, _) = cache.stats();

    let ratio = first_ms as f64 / second_ms.max(1) as f64;
    println!("\n=== 阶段 E · 同一 image+geometry 二次渲染（感知缓存复用）===");
    println!("  第一次渲染（冷，含 ONNX 推理） : {first_ms:>6} ms");
    println!("  第二次渲染（热，命中级解析缓存）: {second_ms:>6} ms");
    println!("  加速比                         : {ratio:.2}×");
    println!(
        "  缓存统计 首次: 命中+{} 未命中+{}（占 {} 字节 / {} 条）",
        hits_after_first - hits_before,
        misses_after_first - misses_before,
        bytes,
        entries
    );
    println!(
        "  缓存统计 二次: 命中+{} 未命中+{}",
        hits_after_second - hits_after_first,
        misses_after_second - misses_after_first
    );

    // 1) 第一次渲染必须真的发生过一次解析（未命中），否则测试没有意义。
    assert!(
        misses_after_first > misses_before,
        "第一次渲染应触发感知解析（未命中计数没有增长）"
    );
    // 2) 第二次渲染必须命中缓存、不再跑 ONNX。
    assert!(
        hits_after_second > hits_after_first,
        "第二次渲染应命中感知缓存"
    );
    assert_eq!(
        misses_after_second, misses_after_first,
        "第二次渲染不应再触发新的感知解析"
    );
    // 3) 二次渲染必须显著变快（debug 构建下 ONNX 推理占大头，留足余量）。
    assert!(
        second_ms * 2 < first_ms,
        "二次渲染应显著变快：first={first_ms}ms second={second_ms}ms"
    );
    // 4) 缓存复用不得改变像素结果。
    assert_eq!(first_image.into_raw(), second_image.into_raw());
}
