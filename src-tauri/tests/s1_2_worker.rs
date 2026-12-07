//! S1.2 验收：打包后的 MediaPipe perception worker 真实推理 / 并发隔离 / 离线 /
//! 打包产物自检。
//!
//! 测试对象是 **PyInstaller 冻结产物**（`src-tauri/resources/perception_worker`），
//! 不是源码模式、不是 mock：
//! - hello/ready 握手必须回显模型 SHA256 与 protocol=1；
//! - 真实人像：Face 478 landmarks + 52 blendshapes + 16 元素变换矩阵；
//! - 真实全身照：Pose 33 landmarks + world landmarks + f32le 分割 mask（0..1）；
//! - 2 worker 并发 + request_id 隔离：同一张图并发结果与单线程基线一致；
//! - 坏图片只让当次请求失败，worker 进程继续服务下一次请求；
//! - 网络审计：开启 `LUMI_WORKER_NETWORK_AUDIT=1` 后 stderr 不得出现 `[net-audit]`；
//! - 打包产物：BUILD_INFO.json 的模型 SHA/版本与 `--version` 一致。
//!
//! 照片素材在 `.gitignore` 中（隐私原因），缺失时跳过照片部分但保留产物自检。
//! 冻结产物同样不入库，由 `scripts/build_perception_worker.sh` 生成；缺失时
//! 测试以明确提示跳过（CI 打包任务会先构建再跑）。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use image::GenericImageView;
use serde::Serialize;
use serde_json::Value;

use lumi_retouch_lib::ai_engine::perception_worker::{
    FaceOptions, PerceptionWorkerPool, PoseOptions, PreparedImage, WorkerCommand, WorkerConfig,
    WorkerProcess, E_WORKER_REQUEST, PROTOCOL_VERSION,
};
use lumi_retouch_lib::image_engine::buffer::from_dynamic;

const FACE_SHA: &str = "64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff";
const POSE_SHA: &str = "5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1";
const FACE_PHOTOS: &[&str] = &[
    "test-assets/skin-v3/real/normal-frontal-01-rainer.jpg",
    "test-assets/skin-v3/real/glasses-frontal-11-bangladesh.jpg",
    "test-assets/skin-v3/real/hardlight-06-rice.jpg",
];
const POSE_PHOTOS: &[&str] = &[
    "test-assets/ai-suite/body_standing_01.jpg",
    "test-assets/ai-suite/body_rice_planting_01.jpg",
];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FacePhotoEvidence {
    file: String,
    source_size: [u32; 2],
    sent_size: [u32; 2],
    elapsed_ms: f64,
    face_count: usize,
    landmark_count: usize,
    blendshape_count: usize,
    matrix_len: usize,
    confidence: f32,
    bbox: [f32; 4],
    first_landmark: [f32; 3],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PosePhotoEvidence {
    file: String,
    source_size: [u32; 2],
    sent_size: [u32; 2],
    elapsed_ms: f64,
    pose_count: usize,
    landmark_count: usize,
    world_landmark_count: usize,
    confidence: f32,
    mask: Option<MaskEvidence>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MaskEvidence {
    width: u32,
    height: u32,
    pixel_count: usize,
    min: f32,
    max: f32,
    mean: f32,
    high_share: f64,
    low_share: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConcurrencyEvidence {
    workers: usize,
    requests_per_thread: usize,
    baseline_landmarks: Vec<[f32; 3]>,
    concurrent_landmarks: Vec<[f32; 3]>,
    max_abs_diff: f32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PackageEvidence {
    executable: String,
    dir_bytes: u64,
    dir_mib: f64,
    build_info: Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Evidence {
    protocol: u32,
    mediapipe_version: Option<String>,
    cold_start_ms: Option<f64>,
    face_model_sha256: String,
    pose_model_sha256: String,
    packaged_worker_size_mib: f64,
    frozen_version: Value,
    face_warm_median_ms: f64,
    face_warm_p95_ms: f64,
    pose_warm_median_ms: f64,
    pose_warm_p95_ms: f64,
    face_photos: Vec<FacePhotoEvidence>,
    pose_photos: Vec<PosePhotoEvidence>,
    concurrency: ConcurrencyEvidence,
    bad_image_error_code: String,
    bad_image_kept_process_alive: bool,
    network_audit_lines: usize,
    package: PackageEvidence,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src-tauri 有父目录")
        .to_path_buf()
}

fn worker_binary() -> Option<PathBuf> {
    if let Ok(value) = std::env::var("LUMI_PERCEPTION_WORKER_BIN") {
        let path = PathBuf::from(value);
        return path.is_file().then_some(path);
    }
    let path = repo_root().join("src-tauri/resources/perception_worker/perception_worker");
    path.is_file().then_some(path)
}

fn model_dir() -> PathBuf {
    if let Ok(value) = std::env::var("LUMI_PERCEPTION_MODEL_DIR") {
        return PathBuf::from(value);
    }
    repo_root().join("src-tauri/resources/models/mediapipe")
}

fn config(workers: usize) -> WorkerConfig {
    let binary = worker_binary().expect("冻结 worker 已构建");
    WorkerConfig::new(WorkerCommand::Frozen { executable: binary }, model_dir())
        .with_workers(workers)
        .with_warmup(true)
        .with_audit_network(false)
}

fn prepare(photo: &Path) -> PreparedImage {
    let image = image::open(photo).expect("照片可解码");
    let (width, height) = image.dimensions();
    assert!(width > 0 && height > 0);
    let buffer16 = from_dynamic(&image);
    PreparedImage::from_image16(&buffer16, 2048).expect("准备推理图像")
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}

fn p95(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let index = ((sorted.len() as f64 - 1.0) * 0.95).round() as usize;
    sorted[index]
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(entry.path());
            } else {
                total += metadata.len();
            }
        }
    }
    total
}

/// 独立验证 `--version` 与 BUILD_INFO.json（不经过 pool）。
#[test]
fn frozen_worker_version_and_build_info_are_consistent() {
    let Some(binary) = worker_binary() else {
        eprintln!("跳过：未找到冻结 worker（先运行 scripts/build_perception_worker.sh）");
        return;
    };
    let output = Command::new(&binary)
        .arg("--version")
        .output()
        .expect("执行 worker --version");
    assert!(
        output.status.success(),
        "worker --version 失败：{:?}",
        output
    );
    let version: Value = serde_json::from_slice(&output.stdout).expect("--version 是 JSON");
    assert_eq!(version["worker"], "lumi-perception-worker");
    assert_eq!(version["protocol"], PROTOCOL_VERSION);
    assert_eq!(version["frozen"], true);

    let build_info_path = binary.parent().unwrap().join("BUILD_INFO.json");
    let build_info: Value =
        serde_json::from_slice(&std::fs::read(&build_info_path).expect("BUILD_INFO.json 存在"))
            .expect("BUILD_INFO.json 合法");
    assert_eq!(build_info["schema"], "lumi.perception_worker.build_info/1");
    assert_eq!(build_info["frozen"], true);
    let models = build_info["models"].as_array().expect("models 数组");
    let face = models
        .iter()
        .find(|model| model["file"] == "face_landmarker.task")
        .expect("face 模型记录");
    let pose = models
        .iter()
        .find(|model| model["file"] == "pose_landmarker_full.task")
        .expect("pose 模型记录");
    assert_eq!(face["sha256"], FACE_SHA);
    assert_eq!(pose["sha256"], POSE_SHA);
    assert_eq!(
        version["build"]["mediapipe_version"],
        build_info["mediapipe_version"]
    );
    assert_eq!(
        build_info["models"], version["build"]["models"],
        "--version 与磁盘 BUILD_INFO 应一致"
    );
    eprintln!(
        "[s1.2] version={} mediapipe={} built_at={}",
        version["version"], build_info["mediapipe_version"], build_info["built_at"]
    );
}

/// 主验收：真实照片 + 并发 + 离线 + 错误隔离，并写 `test-artifacts/s1/` 证据。
#[test]
fn s1_2_worker_acceptance() {
    let Some(_binary) = worker_binary() else {
        eprintln!("跳过：未找到冻结 worker（先运行 scripts/build_perception_worker.sh）");
        return;
    };
    let root = repo_root();
    let started = Instant::now();
    let pool = PerceptionWorkerPool::new(config(2)).expect("启动 2 worker");
    let startup_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!("[s1.2] pool 启动（含 2 进程 warmup）：{startup_ms:.0}ms");

    let self_test = pool.self_test().expect("self_test");
    assert_eq!(self_test["worker"]["protocol"], PROTOCOL_VERSION);
    assert_eq!(self_test["worker"]["frozen"], true);
    let capabilities = &self_test["capabilities"];
    assert_eq!(capabilities["face_landmark_count"], 478);
    assert_eq!(capabilities["face_blendshape_count"], 52);
    assert_eq!(capabilities["pose_landmark_count"], 33);
    eprintln!(
        "[s1.2] self_test: worker={} mediapipe={} models={}",
        self_test["worker"]["version"],
        self_test["mediapipe_version"],
        self_test["models"]
            .as_object()
            .map(|models| models.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
            .join(",")
    );

    let runtime = pool.runtime_info();
    let face_model = runtime.face_model.as_ref().expect("face 模型身份");
    let pose_model = runtime.pose_model.as_ref().expect("pose 模型身份");
    assert_eq!(face_model.sha256, FACE_SHA);
    assert_eq!(pose_model.sha256, POSE_SHA);
    eprintln!(
        "[s1.2] ready: cold_start_ms={:?} mediapipe={:?}",
        runtime.slots[0].cold_start_ms, runtime.slots[0].mediapipe_version
    );

    // ---- 真实人像：Face 478 / 52 / 16 --------------------------------------
    let mut face_photos = Vec::new();
    let mut face_latencies = Vec::new();
    for relative in FACE_PHOTOS {
        let path = root.join(relative);
        if !path.is_file() {
            eprintln!("跳过缺失照片：{relative}");
            continue;
        }
        let prepared = prepare(&path);
        let source = prepared.source_size();
        let sent = [prepared.width(), prepared.height()];
        // 预热一次 + 5 次计时（同一进程，文件已准备）。
        let warmup = pool
            .face_landmarks(&prepared, FaceOptions::default())
            .expect("face 推理");
        assert!(!warmup.faces.is_empty(), "{relative} 应检测到人脸");
        let mut elapsed = Vec::new();
        let mut last = None;
        for _ in 0..5 {
            let started = Instant::now();
            let results = pool
                .face_landmarks(&prepared, FaceOptions::default())
                .expect("face 推理");
            elapsed.push(started.elapsed().as_secs_f64() * 1000.0);
            last = Some(results);
        }
        let results = last.expect("至少一次");
        let face = results.faces.first().expect("至少一张脸");
        assert_eq!(face.landmarks.len(), 478, "{relative} landmarks");
        assert_eq!(face.blendshapes.len(), 52, "{relative} blendshapes");
        assert_eq!(face.transformation_matrix.len(), 16, "{relative} 变换矩阵");
        let bbox = [face.bbox.x, face.bbox.y, face.bbox.width, face.bbox.height];
        assert!(bbox[2] > 0.0 && bbox[3] > 0.0, "bbox 应非空");
        face_latencies.extend(elapsed.iter().copied());
        face_photos.push(FacePhotoEvidence {
            file: relative.to_string(),
            source_size: [source.0, source.1],
            sent_size: sent,
            elapsed_ms: *elapsed.last().unwrap(),
            face_count: results.faces.len(),
            landmark_count: face.landmarks.len(),
            blendshape_count: face.blendshapes.len(),
            matrix_len: face.transformation_matrix.len(),
            confidence: face.confidence,
            bbox,
            first_landmark: [
                face.landmarks[0].x,
                face.landmarks[0].y,
                face.landmarks[0].z,
            ],
        });
        eprintln!(
            "[s1.2] face {relative}: faces={} lm={} bs={} matrix={} conf={:.4} last={:.1}ms",
            results.faces.len(),
            face.landmarks.len(),
            face.blendshapes.len(),
            face.transformation_matrix.len(),
            face.confidence,
            elapsed.last().unwrap()
        );
    }
    assert!(!face_photos.is_empty(), "至少需要一张真实人脸照片");

    // ---- 真实全身照：Pose 33 + world + mask -------------------------------
    let mut pose_photos = Vec::new();
    let mut pose_latencies = Vec::new();
    for relative in POSE_PHOTOS {
        let path = root.join(relative);
        if !path.is_file() {
            eprintln!("跳过缺失照片：{relative}");
            continue;
        }
        let prepared = prepare(&path);
        let source = prepared.source_size();
        let sent = [prepared.width(), prepared.height()];
        let warmup = pool
            .pose_landmarks(&prepared, PoseOptions::default())
            .expect("pose 推理");
        let mut elapsed = Vec::new();
        let mut last = None;
        for _ in 0..5 {
            let started = Instant::now();
            let results = pool
                .pose_landmarks(&prepared, PoseOptions::default())
                .expect("pose 推理");
            elapsed.push(started.elapsed().as_secs_f64() * 1000.0);
            last = Some(results);
        }
        let results = last.expect("至少一次");
        let mask_evidence = if let Some(pose) = results.poses.first() {
            assert_eq!(pose.landmarks.len(), 33, "{relative} pose landmarks");
            assert_eq!(pose.world_landmarks.len(), 33, "{relative} world landmarks");
            let mask = pose.read_mask().expect("读取并校验 f32le 分割 mask");
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            let mut sum = 0.0f64;
            let mut high = 0usize;
            let mut low = 0usize;
            for value in &mask {
                assert!(value.is_finite(), "mask 含非有限值");
                assert!((0.0..=1.0).contains(value), "mask 越界：{value}");
                min = min.min(*value);
                max = max.max(*value);
                sum += *value as f64;
                if *value >= 0.9 {
                    high += 1;
                }
                if *value <= 0.1 {
                    low += 1;
                }
            }
            let count = mask.len();
            let evidence = MaskEvidence {
                width: pose.mask_width.unwrap(),
                height: pose.mask_height.unwrap(),
                pixel_count: count,
                min,
                max,
                mean: if count == 0 {
                    0.0
                } else {
                    (sum / count as f64) as f32
                },
                high_share: high as f64 / count.max(1) as f64,
                low_share: low as f64 / count.max(1) as f64,
            };
            assert!(
                evidence.high_share > 0.01 && evidence.low_share > 0.01,
                "{relative} 分割 mask 应同时包含前景/背景：{evidence:?}"
            );
            eprintln!(
                "[s1.2] pose {relative}: poses={} mask {}x{} mean={:.3} high={:.1}% low={:.1}% last={:.1}ms",
                results.poses.len(),
                evidence.width,
                evidence.height,
                evidence.mean,
                evidence.high_share * 100.0,
                evidence.low_share * 100.0,
                elapsed.last().unwrap()
            );
            Some(evidence)
        } else {
            assert_eq!(
                warmup.poses.len(),
                0,
                "{relative} warmup 无检测时后续也应无检测"
            );
            None
        };
        pose_latencies.extend(elapsed.iter().copied());
        let pose = results.poses.first();
        pose_photos.push(PosePhotoEvidence {
            file: relative.to_string(),
            source_size: [source.0, source.1],
            sent_size: sent,
            elapsed_ms: *elapsed.last().unwrap(),
            pose_count: results.poses.len(),
            landmark_count: pose.map(|pose| pose.landmarks.len()).unwrap_or(0),
            world_landmark_count: pose.map(|pose| pose.world_landmarks.len()).unwrap_or(0),
            confidence: pose.map(|pose| pose.confidence).unwrap_or(0.0),
            mask: mask_evidence,
        });
    }
    assert!(
        pose_photos.iter().any(|photo| photo.pose_count > 0),
        "至少需要一张检测到人体的真实照片"
    );
    let face_warm_median = median(&mut face_latencies.clone());
    let pose_warm_median = median(&mut pose_latencies.clone());
    let face_warm_p95 = p95(&face_latencies);
    let pose_warm_p95 = p95(&pose_latencies);
    assert!(
        face_warm_median < 100.0,
        "face 稳态中位耗时异常：{face_warm_median:.1}ms"
    );
    assert!(
        pose_warm_median < 300.0,
        "pose 稳态中位耗时异常：{pose_warm_median:.1}ms"
    );

    // ---- 并发隔离 ---------------------------------------------------------
    let first_path = root.join(FACE_PHOTOS[0]);
    let second_path = root.join(FACE_PHOTOS[1]);
    assert!(first_path.is_file() && second_path.is_file());
    let image_a = prepare(&first_path);
    let image_b = prepare(&second_path);
    let baseline_a = pool
        .face_landmarks(&image_a, FaceOptions::default())
        .expect("baseline a");
    let baseline_b = pool
        .face_landmarks(&image_b, FaceOptions::default())
        .expect("baseline b");
    let baseline_landmark_a = baseline_a.faces[0].landmarks[0];
    let baseline_landmark_b = baseline_b.faces[0].landmarks[0];
    let pool_ref = Arc::new(pool);
    let handles: Vec<_> = [
        (Arc::clone(&pool_ref), image_a, baseline_landmark_a),
        (Arc::clone(&pool_ref), image_b, baseline_landmark_b),
    ]
    .into_iter()
    .map(|(pool, image, baseline)| {
        thread::spawn(move || {
            let mut results = Vec::new();
            for _ in 0..3 {
                let results_one = pool
                    .face_landmarks(&image, FaceOptions::default())
                    .expect("并发 face 推理");
                assert!(!results_one.faces.is_empty(), "并发请求不应丢检测");
                results.push(results_one.faces[0].landmarks[0]);
            }
            let max_diff = results
                .iter()
                .map(|landmark| {
                    (landmark.x - baseline.x)
                        .abs()
                        .max((landmark.y - baseline.y).abs())
                        .max((landmark.z - baseline.z).abs())
                })
                .fold(0.0f32, f32::max);
            (results, max_diff)
        })
    })
    .collect();
    let mut concurrent_landmarks = Vec::new();
    let mut max_abs_diff = 0.0f32;
    let mut requests_per_thread = 0usize;
    for handle in handles {
        let (results, max_diff) = handle.join().expect("并发线程结束");
        requests_per_thread = requests_per_thread.max(results.len());
        concurrent_landmarks.push(results[0]);
        max_abs_diff = max_abs_diff.max(max_diff);
    }
    assert!(
        max_abs_diff < 1e-5,
        "并发结果与单线程基线不一致：{max_abs_diff:e}（request_id 串线？）"
    );
    eprintln!("[s1.2] 并发 2 worker × 3 请求/线程：max|Δ|={max_abs_diff:e}");

    // ---- 错误隔离：坏图不应杀进程 -----------------------------------------
    let prepared = prepare(&first_path);
    let path = prepared.path().to_path_buf();
    std::fs::remove_file(&path).expect("删除临时图像");
    let error = pool_ref
        .face_landmarks(&prepared, FaceOptions::default())
        .expect_err("坏图必须返回错误");
    let bad_image_error_code = error.code.clone();
    assert_eq!(error.code, E_WORKER_REQUEST, "坏图应是请求级错误");
    assert!(!error.fatal, "坏图不应标记为 fatal");
    let after_error = pool_ref.self_test().expect("坏图之后 worker 仍应存活");
    assert_eq!(after_error["worker"]["protocol"], PROTOCOL_VERSION);
    eprintln!("[s1.2] 坏图错误码={bad_image_error_code}，进程继续可用");

    // ---- 网络审计（独立进程，避免污染池）---------------------------------
    let mut audited =
        WorkerProcess::spawn(&config(1).with_audit_network(true), 90).expect("启动审计 worker");
    let audit_image = prepare(&first_path);
    let results = audited
        .face_landmarks(&audit_image, FaceOptions::default())
        .expect("审计 worker face 推理");
    assert!(!results.faces.is_empty());
    let _ = audited.self_test().expect("审计 worker self_test");
    thread::sleep(Duration::from_millis(300));
    let stderr = audited.stderr_tail(200);
    let network_audit_lines = stderr
        .lines()
        .filter(|line| line.contains("[net-audit]"))
        .count();
    assert_eq!(
        network_audit_lines, 0,
        "worker 出现网络访问（违反离线约束）：{stderr}"
    );
    audited.shutdown();
    eprintln!("[s1.2] 网络审计：0 条 [net-audit]（离线）");

    // ---- 打包产物证据 ------------------------------------------------------
    let binary = worker_binary().unwrap();
    let package_dir = binary.parent().unwrap().to_path_buf();
    let build_info: Value = serde_json::from_slice(
        &std::fs::read(package_dir.join("BUILD_INFO.json")).expect("BUILD_INFO.json"),
    )
    .expect("BUILD_INFO.json 合法");
    let bytes = dir_size(&package_dir);
    let mib = bytes as f64 / (1024.0 * 1024.0);
    assert!(
        bytes > 50 * 1024 * 1024 && bytes < 300 * 1024 * 1024,
        "打包产物体积异常：{mib:.1}MiB"
    );
    eprintln!("[s1.2] 打包产物：{mib:.1}MiB（{}）", package_dir.display());
    let frozen_version: Value = serde_json::from_slice(
        &Command::new(&binary)
            .arg("--version")
            .output()
            .expect("worker --version")
            .stdout,
    )
    .expect("--version JSON");

    let evidence = Evidence {
        protocol: PROTOCOL_VERSION,
        mediapipe_version: runtime.slots[0].mediapipe_version.clone(),
        cold_start_ms: runtime.slots[0].cold_start_ms,
        face_model_sha256: face_model.sha256.clone(),
        pose_model_sha256: pose_model.sha256.clone(),
        packaged_worker_size_mib: mib,
        frozen_version,
        face_warm_median_ms: face_warm_median,
        face_warm_p95_ms: face_warm_p95,
        pose_warm_median_ms: pose_warm_median,
        pose_warm_p95_ms: pose_warm_p95,
        face_photos,
        pose_photos,
        concurrency: ConcurrencyEvidence {
            workers: 2,
            requests_per_thread,
            baseline_landmarks: vec![
                [
                    baseline_landmark_a.x,
                    baseline_landmark_a.y,
                    baseline_landmark_a.z,
                ],
                [
                    baseline_landmark_b.x,
                    baseline_landmark_b.y,
                    baseline_landmark_b.z,
                ],
            ],
            concurrent_landmarks: concurrent_landmarks
                .iter()
                .map(|landmark| [landmark.x, landmark.y, landmark.z])
                .collect(),
            max_abs_diff,
        },
        bad_image_error_code,
        bad_image_kept_process_alive: true,
        network_audit_lines,
        package: PackageEvidence {
            executable: binary.display().to_string(),
            dir_bytes: bytes,
            dir_mib: mib,
            build_info,
        },
    };
    let out_dir = root.join("test-artifacts/s1");
    std::fs::create_dir_all(&out_dir).expect("创建证据目录");
    let out_path = out_dir.join("perception-worker-evidence.json");
    std::fs::write(
        &out_path,
        serde_json::to_string_pretty(&evidence).expect("证据可序列化"),
    )
    .expect("写证据");
    eprintln!(
        "[s1.2] 证据已写入 {}（face_median={face_warm_median:.1}ms pose_median={pose_warm_median:.1}ms）",
        out_path.display()
    );

    drop(pool_ref);
}
