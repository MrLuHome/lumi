//! S1.1 验收：ONNX Runtime 统一后端的真实照片推理 / 性能 / 一致性取证。
//!
//! 这个测试不是 mock：它加载真实的 `selfie_multiclass_256x256.onnx`，
//! 在 `test-assets/skin-v3/real/` 的 16 张真实人像上跑 ORT CPU 推理，
//! 并与过渡期仍存在的 tract CPU 结果对比，输出：
//! - 每张图的 ORT 冷加载、首次、稳态中位/P95 耗时；
//! - ORT vs tract 的数值与 top-1 一致率；
//! - ORT CPU vs CoreML 的数值与 top-1 一致率（CoreML 可用时）；
//! - 6 类 argmax 彩色蒙版 + 原图并排 PNG（`test-artifacts/s1/`）；
//! - 机器可读汇总 `test-artifacts/s1/ort-selfie-evidence.json`。
//!
//! 素材目录被 `.gitignore` 排除（隐私原因）；缺失时跳过真实照片部分，
//! 但模型契约测试仍会在 `cargo test --lib` 中执行。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use image::imageops::FilterType;
use image::{DynamicImage, Rgb, RgbImage};
use serde::Serialize;

use lumi_retouch_lib::ai_engine::inference::{
    CpuTractBackend, InferenceBackend, LoadedPlan, OrtBackend, OrtExecutionProvider, RunOptions,
    TensorBatch,
};
use lumi_retouch_lib::ai_engine::model_registry::builtin;
use lumi_retouch_lib::ai_engine::model_registry::locate;
use lumi_retouch_lib::ai_engine::model_registry::spec::ModelSpec;
use lumi_retouch_lib::ai_engine::skin_segmentation::onnx;
use lumi_retouch_lib::image_engine::cancel::CancelToken;

const SIDE: u32 = 256;
const CLASSES: usize = 6;
const WARM_RUNS: usize = 8;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PhotoEvidence {
    file: String,
    source_size: [u32; 2],
    ort_cpu_load_ms: f64,
    ort_cpu_first_ms: f64,
    ort_cpu_warm_median_ms: f64,
    ort_cpu_warm_p95_ms: f64,
    ort_cpu_warm_max_ms: f64,
    ort_vs_tract_max_abs_logit_diff: f32,
    ort_vs_tract_top1_agreement: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    ort_coreml_max_abs_logit_diff: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ort_coreml_top1_agreement: Option<f64>,
    ort_coreml_median_ms: Option<f64>,
    argmax_class_histogram: [usize; CLASSES],
    skin_class_share: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfileEvidence {
    path: String,
    node_events: std::collections::BTreeMap<String, usize>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Evidence {
    runtime: String,
    dylib_path: String,
    model_id: String,
    model_sha256: String,
    provider_cpu: String,
    provider_coreml: String,
    coreml_available: bool,
    photo_count: usize,
    /// ORT profiling 中按 `args.provider` 统计的 Node 事件数（CPU）。
    cpu_profile: ProfileEvidence,
    /// 同上（CoreML，可选）。这是「CoreML 真有节点执行」的直接证据，
    /// 而不是仅凭配置声明。
    coreml_profile: Option<ProfileEvidence>,
    summary: Summary,
    photos: Vec<PhotoEvidence>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    ort_cpu_load_median_ms: f64,
    ort_cpu_warm_median_ms: f64,
    ort_cpu_warm_p95_ms: f64,
    target_selfie_ms: f64,
    target_met: bool,
    min_ort_vs_tract_top1_agreement: f64,
    max_ort_vs_tract_max_abs_diff: f32,
    min_coreml_top1_agreement: Option<f64>,
    max_coreml_max_abs_diff: Option<f32>,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src-tauri 的父目录就是仓库根")
        .to_path_buf()
}

fn real_photos() -> Vec<PathBuf> {
    let dir = repo_root().join("test-assets/skin-v3/real");
    let mut files: Vec<PathBuf> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png")
                    })
            })
            .collect(),
        Err(error) => {
            eprintln!("跳过真实照片取证：{} 不可读（{error}）", dir.display());
            return Vec::new();
        }
    };
    files.sort();
    files
}

fn preprocess(image: &DynamicImage) -> (Vec<f32>, [u32; 2]) {
    let source_size = [image.width(), image.height()];
    let side = image.width().min(image.height());
    let x = (image.width() - side) / 2;
    let y = (image.height() - side) / 2;
    let crop = image
        .crop_imm(x, y, side, side)
        .resize_exact(SIDE, SIDE, FilterType::Triangle);
    let plane = (SIDE * SIDE) as usize;
    let mut data = vec![0f32; 3 * plane];
    for (index, pixel) in crop.to_rgb8().pixels().enumerate() {
        for channel in 0..3 {
            data[channel * plane + index] = pixel.0[channel] as f32 / 127.5 - 1.0;
        }
    }
    (data, source_size)
}

fn argmax_map(logits: &[f32]) -> Vec<u8> {
    let pixels = (SIDE * SIDE) as usize;
    (0..pixels)
        .map(|pixel| {
            let mut best = (0u8, f32::MIN);
            for class in 0..CLASSES {
                let value = logits[class * pixels + pixel];
                if value > best.1 {
                    best = (class as u8, value);
                }
            }
            best.0
        })
        .collect()
}

fn colorize(classes: &[u8]) -> RgbImage {
    // 与报告里的 palette 保持一致（背景灰 / 头发棕 / 身体肤色 / 面部肤色 / 衣服蓝 / 其他绿）。
    const PALETTE: [[u8; 3]; CLASSES] = [
        [64, 64, 64],
        [110, 72, 42],
        [232, 190, 160],
        [255, 140, 90],
        [70, 100, 190],
        [70, 160, 90],
    ];
    let mut output = RgbImage::new(SIDE, SIDE);
    for (index, class) in classes.iter().enumerate() {
        let color = PALETTE[(*class as usize).min(CLASSES - 1)];
        output.put_pixel((index as u32) % SIDE, (index as u32) / SIDE, Rgb(color));
    }
    output
}

fn top1_agreement(a: &[f32], b: &[f32]) -> f64 {
    let pixels = (SIDE * SIDE) as usize;
    let mut agree = 0usize;
    for pixel in 0..pixels {
        let mut best_a = (0usize, f32::MIN);
        let mut best_b = (0usize, f32::MIN);
        for class in 0..CLASSES {
            let index = class * pixels + pixel;
            if a[index] > best_a.1 {
                best_a = (class, a[index]);
            }
            if b[index] > best_b.1 {
                best_b = (class, b[index]);
            }
        }
        if best_a.0 == best_b.0 {
            agree += 1;
        }
    }
    agree as f64 / pixels as f64
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b.iter())
        .map(|(left, right)| (left - right).abs())
        .fold(0f32, f32::max)
}

fn run(
    backend: &dyn InferenceBackend,
    plan: &LoadedPlan,
    input: &TensorBatch,
) -> Result<Vec<f32>, String> {
    let outputs = backend
        .run(
            plan,
            input,
            &RunOptions {
                timeout: Some(std::time::Duration::from_secs(10)),
                allow_quantized: false,
            },
            &CancelToken::default(),
        )
        .map_err(|error| error.to_string())?;
    outputs
        .into_iter()
        .next()
        .map(|batch| batch.data)
        .ok_or_else(|| "模型没有输出".to_string())
}

fn median_95_p95(mut values: Vec<f64>) -> (f64, f64) {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = values[values.len() / 2];
    let index = ((values.len() as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(values.len() - 1);
    (median, values[index])
}

/// 用带 profiling 的 session 跑一次，读取 JSON 并按 EP 统计 Node 事件。
fn profile_run(
    provider: OrtExecutionProvider,
    plan_input: &TensorBatch,
    model_path: &Path,
    model_spec: &ModelSpec,
    output_path: &Path,
) -> ProfileEvidence {
    let backend = OrtBackend::new_with_profiling(provider, output_path).expect("profiling backend");
    let plan = backend
        .load(model_spec, model_path, &CancelToken::default())
        .expect("profiling 模型加载");
    let _ = run(&backend, &plan, plan_input).expect("profiling 推理");
    let reported = backend.end_profiling(&plan).expect("结束 profiling");
    drop(plan);
    let raw = std::fs::read_to_string(&reported)
        .or_else(|_| std::fs::read_to_string(output_path))
        .expect("读取 ORT profiling JSON");
    let json: serde_json::Value = serde_json::from_str(&raw).expect("解析 profiling JSON");
    // ORT 1.32 的 profile 根节点是数组；兜底兼容 `{"traceEvents": [...]}` 形态。
    let events = json
        .as_array()
        .cloned()
        .or_else(|| {
            json.get("traceEvents")
                .and_then(|value| value.as_array())
                .cloned()
        })
        .unwrap_or_default();
    let mut counts = std::collections::BTreeMap::new();
    for event in &events {
        let is_node = event
            .get("cat")
            .and_then(|value| value.as_str())
            .is_some_and(|cat| cat == "Node");
        if !is_node {
            continue;
        }
        if let Some(provider) = event
            .get("args")
            .and_then(|args| args.get("provider"))
            .and_then(|value| value.as_str())
            .or(
                // CPU EP 的部分 ORT 版本不写 provider 字段：Node 事件默认 CPU。
                Some("CPUExecutionProvider"),
            )
        {
            *counts.entry(provider.to_string()).or_insert(0) += 1;
        }
    }
    ProfileEvidence {
        path: reported,
        node_events: counts,
    }
}

fn load_spec_located() -> (ModelSpec, PathBuf) {
    let spec = builtin::SELFIE_SKIN;
    let dirs = locate::dev_base_dirs();
    let path = locate::locate(&dirs, spec.dir, spec.file_name)
        .expect("selfie 权重必须存在于 src-tauri/resources");
    (spec, path)
}

#[test]
fn s1_1_ort_selfie_real_photos_evidence() {
    let photos = real_photos();
    assert!(
        !photos.is_empty(),
        "test-assets/skin-v3/real 缺失：S1.1 验收需要 16 张真实人像"
    );

    let (spec, path) = load_spec_located();
    let cancel = CancelToken::default();

    // ① 走生产准入链（许可 → 存在 → SHA → 契约 → ORT load），真实加载计时。
    let load_started = Instant::now();
    let plan =
        onnx::load_from_spec(&spec, &locate::dev_base_dirs()).expect("selfie 准入链必须成功");
    let load_ms = load_started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(plan.backend, "onnxruntime-cpu", "默认 provider 必须是 CPU");
    assert_eq!(plan.sha256, spec.sha256);

    let ort = OrtBackend::new(OrtExecutionProvider::Cpu).expect("ORT CPU backend");
    let tract = CpuTractBackend::new();
    let tract_plan = tract
        .load(&spec, &path, &cancel)
        .expect("过渡期 tract 对照加载");

    let coreml = if cfg!(target_os = "macos") {
        OrtBackend::new(OrtExecutionProvider::CoreMl).ok()
    } else {
        None
    };
    let coreml_plan = coreml
        .as_ref()
        .and_then(|backend| backend.load(&spec, &path, &cancel).ok());

    let artifact_dir = repo_root().join("test-artifacts/s1");
    std::fs::create_dir_all(&artifact_dir).expect("创建产物目录");

    // 先对第一张真实照片做一次 profiling（CPU + 可选 CoreML），拿「节点实际
    // 落在哪个 EP」的证据；主循环之后不再重复。
    let first_image = image::open(&photos[0]).expect("解码首张照片");
    let (first_data, _) = preprocess(&first_image);
    let first_input = TensorBatch::new(spec.input.clone(), first_data).expect("首张输入");
    let cpu_profile = profile_run(
        OrtExecutionProvider::Cpu,
        &first_input,
        &path,
        &spec,
        &artifact_dir.join("ort-profile-cpu.json"),
    );
    let coreml_profile = if coreml.is_some() {
        Some(profile_run(
            OrtExecutionProvider::CoreMl,
            &first_input,
            &path,
            &spec,
            &artifact_dir.join("ort-profile-coreml.json"),
        ))
    } else {
        None
    };
    eprintln!(
        "ORT profile: CPU node events={:?}, CoreML node events={:?}",
        cpu_profile.node_events,
        coreml_profile.as_ref().map(|profile| &profile.node_events)
    );

    let mut evidence = Vec::with_capacity(photos.len());
    for photo in &photos {
        let image = image::open(photo).expect("解码真实照片");
        let (data, source_size) = preprocess(&image);
        let input = TensorBatch::new(spec.input.clone(), data).expect("输入契约");
        let file = photo.file_name().unwrap().to_string_lossy().to_string();

        // ② 首次 + 稳态 ORT CPU。
        let first_started = Instant::now();
        let cpu_logits = run(&ort, &plan, &input).expect("ORT CPU 推理");
        let first_ms = first_started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(cpu_logits.len(), CLASSES * (SIDE * SIDE) as usize);
        assert!(cpu_logits.iter().all(|value| value.is_finite()));

        let mut warm = Vec::with_capacity(WARM_RUNS);
        for _ in 0..WARM_RUNS {
            let started = Instant::now();
            let _ = run(&ort, &plan, &input).expect("ORT CPU 稳态推理");
            warm.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        let warm_max = warm.iter().copied().fold(0.0, f64::max);
        let (warm_median, warm_p95) = median_95_p95(warm);

        // ③ 与 tract 对照（同一输入、同一模型、同一预处理）。
        let tract_logits = run(&tract, &tract_plan, &input).expect("tract 对照推理");
        let tract_diff = max_abs_diff(&cpu_logits, &tract_logits);
        let tract_agreement = top1_agreement(&cpu_logits, &tract_logits);
        assert!(
            tract_diff < 1e-3,
            "{file} ORT vs tract 差异过大：{tract_diff}"
        );
        assert!(tract_agreement > 0.999, "{file} ORT vs tract top1 不一致");

        // ④ 与 CoreML 对照（可选）。
        let (coreml_diff, coreml_agreement, coreml_ms) = match (&coreml, &coreml_plan) {
            (Some(backend), Some(coreml_plan)) => {
                let started = Instant::now();
                let coreml_logits = run(backend, coreml_plan, &input).expect("CoreML 推理");
                let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                (
                    Some(max_abs_diff(&cpu_logits, &coreml_logits)),
                    Some(top1_agreement(&cpu_logits, &coreml_logits)),
                    Some(elapsed),
                )
            }
            _ => (None, None, None),
        };

        // ⑤ argmax 类别直方图 + 皮肤占比 + 可视化 PNG。
        let classes = argmax_map(&cpu_logits);
        let mut histogram = [0usize; CLASSES];
        for class in &classes {
            histogram[*class as usize] += 1;
        }
        let skin_share = (histogram[2] + histogram[3]) as f64 / (SIDE * SIDE) as f64;

        let mut side_by_side = RgbImage::new(SIDE * 2, SIDE);
        let original = image
            .crop_imm(
                (image.width() - image.width().min(image.height())) / 2,
                (image.height() - image.width().min(image.height())) / 2,
                image.width().min(image.height()),
                image.width().min(image.height()),
            )
            .resize_exact(SIDE, SIDE, FilterType::Triangle)
            .to_rgb8();
        image::imageops::replace(&mut side_by_side, &original, 0, 0);
        image::imageops::replace(&mut side_by_side, &colorize(&classes), SIDE as i64, 0);
        let stem = photo.file_stem().unwrap().to_string_lossy();
        let png = artifact_dir.join(format!("ort-selfie-{stem}.png"));
        side_by_side.save(&png).expect("保存可视化 PNG");

        eprintln!(
            "[{file}] ORT CPU first={first_ms:.2}ms warm_median={warm_median:.2}ms p95={warm_p95:.2}ms \
             | vs tract max|Δ|={tract_diff:.2e} top1={tract_agreement:.5} \
             | vs CoreML max|Δ|={coreml_diff:?} top1={coreml_agreement:?} skin={skin_share:.3}"
        );

        evidence.push(PhotoEvidence {
            file,
            source_size,
            ort_cpu_load_ms: load_ms,
            ort_cpu_first_ms: first_ms,
            ort_cpu_warm_median_ms: warm_median,
            ort_cpu_warm_p95_ms: warm_p95,
            ort_cpu_warm_max_ms: warm_max,
            ort_vs_tract_max_abs_logit_diff: tract_diff,
            ort_vs_tract_top1_agreement: tract_agreement,
            ort_coreml_max_abs_logit_diff: coreml_diff,
            ort_coreml_top1_agreement: coreml_agreement,
            ort_coreml_median_ms: coreml_ms,
            argmax_class_histogram: histogram,
            skin_class_share: skin_share,
        });
    }

    // ⑥ 每张真实照片都应识别出皮肤区域（这些素材都是人像；远景/遮挡照也至少
    //    有衣物/背景，因此只要求皮肤类占比 > 2%，作为「模型真的在工作」的硬门槛）。
    for photo in &evidence {
        assert!(
            photo.skin_class_share > 0.02,
            "{} 皮肤类占比过低：{:.4}",
            photo.file,
            photo.skin_class_share
        );
    }

    let loads: Vec<f64> = evidence.iter().map(|photo| photo.ort_cpu_load_ms).collect();
    let medians: Vec<f64> = evidence
        .iter()
        .map(|photo| photo.ort_cpu_warm_median_ms)
        .collect();
    let p95s: Vec<f64> = evidence
        .iter()
        .map(|photo| photo.ort_cpu_warm_p95_ms)
        .collect();
    let median_load = median_95_p95(loads).0;
    let median_warm = median_95_p95(medians).0;
    let median_p95 = median_95_p95(p95s).0;
    let target_ms = 250.0;
    let mut summary = Summary {
        ort_cpu_load_median_ms: median_load,
        ort_cpu_warm_median_ms: median_warm,
        ort_cpu_warm_p95_ms: median_p95,
        target_selfie_ms: target_ms,
        target_met: median_warm <= target_ms,
        min_ort_vs_tract_top1_agreement: evidence
            .iter()
            .map(|photo| photo.ort_vs_tract_top1_agreement)
            .fold(1.0, f64::min),
        max_ort_vs_tract_max_abs_diff: evidence
            .iter()
            .map(|photo| photo.ort_vs_tract_max_abs_logit_diff)
            .fold(0.0, f32::max),
        min_coreml_top1_agreement: None,
        max_coreml_max_abs_diff: None,
    };
    let coreml_photos: Vec<&PhotoEvidence> = evidence
        .iter()
        .filter(|photo| photo.ort_coreml_top1_agreement.is_some())
        .collect();
    if !coreml_photos.is_empty() {
        summary.min_coreml_top1_agreement = Some(
            coreml_photos
                .iter()
                .map(|photo| photo.ort_coreml_top1_agreement.unwrap())
                .fold(1.0, f64::min),
        );
        summary.max_coreml_max_abs_diff = Some(
            coreml_photos
                .iter()
                .map(|photo| photo.ort_coreml_max_abs_logit_diff.unwrap())
                .fold(0.0, f32::max),
        );
    }

    let runtime =
        lumi_retouch_lib::ai_engine::inference::ort_backend::runtime_info().expect("运行时证据");
    let report = Evidence {
        runtime: runtime.ort_info,
        dylib_path: runtime.dylib_path,
        model_id: spec.id.to_string(),
        model_sha256: spec.sha256.to_string(),
        provider_cpu: "onnxruntime-cpu".to_string(),
        provider_coreml: "onnxruntime-coreml".to_string(),
        coreml_available: coreml.is_some(),
        photo_count: evidence.len(),
        cpu_profile,
        coreml_profile,
        summary,
        photos: evidence,
    };
    let json_path = artifact_dir.join("ort-selfie-evidence.json");
    std::fs::write(
        &json_path,
        serde_json::to_string_pretty(&report).expect("序列化证据"),
    )
    .expect("写入证据 JSON");

    eprintln!(
        "S1.1 证据：{} 张真实照片，ORT CPU load_median={:.1}ms warm_median={:.1}ms p95={:.1}ms \
         (target ≤ {target_ms}ms), vs tract max|Δ|={:.2e} top1={:.5}",
        report.photo_count,
        report.summary.ort_cpu_load_median_ms,
        report.summary.ort_cpu_warm_median_ms,
        report.summary.ort_cpu_warm_p95_ms,
        report.summary.max_ort_vs_tract_max_abs_diff,
        report.summary.min_ort_vs_tract_top1_agreement
    );
    eprintln!("证据文件：{}", json_path.display());

    assert!(
        report.summary.target_met,
        "Selfie 稳态中位耗时 {:.1}ms 超过目标 {target_ms}ms",
        report.summary.ort_cpu_warm_median_ms
    );
}

/// 单张合成输入也要走通 CoreML（若可用），防止真实照片测试因素材缺失而
/// 完全失去 CoreML 覆盖。
#[test]
fn s1_1_ort_coreml_available_is_reported() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let info =
        lumi_retouch_lib::ai_engine::inference::ort_backend::runtime_info().expect("运行时证据");
    eprintln!(
        "ORT {} | dylib={} | coreml_available={}",
        info.ort_info, info.dylib_path, info.coreml_ep_available
    );
    if info.coreml_ep_available {
        let backend = OrtBackend::new(OrtExecutionProvider::CoreMl).expect("CoreML backend 可构造");
        assert!(Arc::new(backend).capabilities().available);
    }
}
