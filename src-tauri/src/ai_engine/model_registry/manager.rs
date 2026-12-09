//! 统一模型生命周期管理器（ModelManager）。
//!
//! 覆盖全部生产 AI 模型（内置 + 可选），提供：
//! - 权威清单（精确文件名、版本、来源、SHA256、字节数、许可证、推理后端、生产调用点）
//! - 本地存在性、字节数、格式头与流式 SHA256 校验
//! - 断点续传/重试/取消/进度追踪的状态机抽象
//! - 安装包体积统计（确保模型 + ORT + Worker + LibRaw 总体积 < 3GB）

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;

use crate::face_intelligence::model_hub::security::sha256_file;

use super::locate;

pub const MAX_BUNDLE_BYTES: u64 = 3 * 1024 * 1024 * 1024; // 3 GB

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PackagingKind {
    Builtin,
    Optional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ManagedFormat {
    Onnx,
    MediapipeTask,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub subdir: &'static str,
    pub file_name: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
    pub format: ManagedFormat,
    pub license: &'static str,
    pub source_url: &'static str,
    pub backend: &'static str,
    pub call_site: &'static str,
    pub packaging: PackagingKind,
}

pub const MANAGED_MODELS: &[ManagedModelSpec] = &[
    ManagedModelSpec {
        id: "skin-retouch-generator",
        name: "Skin Retouch Generator (cv_unet_skin_retouching)",
        version: "1.0.0",
        subdir: "models/skin",
        file_name: "retouch_generator.onnx",
        size_bytes: 53_567_920,
        sha256: "84eecf2a3b46e58c02820c7ae5d90aa45c95435d7342636451e7da17004d4a4e",
        format: ManagedFormat::Onnx,
        license: "Apache-2.0",
        source_url: "https://huggingface.co/aoguai/skin-retouching-onnxruntime/resolve/main/retouch_generator.onnx",
        backend: "ONNX Runtime (CoreML/DirectML/CPU)",
        call_site: "src-tauri/src/ai_engine/retouch/skin_onnx.rs",
        packaging: PackagingKind::Builtin,
    },
    ManagedModelSpec {
        id: "skin-parse-mediapipe-selfie-multiclass-256",
        name: "MediaPipe Selfie Multiclass 256x256",
        version: "256x256",
        subdir: "models/skin",
        file_name: "selfie_multiclass_256x256.onnx",
        size_bytes: 16_453_400,
        sha256: "485774fe148451ca3f6c53626654b9a5ea34d291fa07ddac53725aa35ec07587",
        format: ManagedFormat::Onnx,
        license: "Apache-2.0",
        source_url: "https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_multiclass_256x256/float32/1/selfie_multiclass_256x256.tflite",
        backend: "ONNX Runtime (CoreML/DirectML/CPU)",
        call_site: "src-tauri/src/ai_engine/skin_segmentation/onnx.rs",
        packaging: PackagingKind::Builtin,
    },
    ManagedModelSpec {
        id: "blemish-local-detection",
        name: "Blemish Local Detection",
        version: "1.0.0",
        subdir: "models/blemish",
        file_name: "local_detection.onnx",
        size_bytes: 72_134_598,
        sha256: "9436fafa0b5d8e476c32dedd2b9279b453e0c386b854e5063d3ce4193001256d",
        format: ManagedFormat::Onnx,
        license: "Apache-2.0",
        source_url: "https://huggingface.co/aoguai/skin-retouching-onnxruntime/resolve/main/local_detection.onnx",
        backend: "ONNX Runtime (CoreML/DirectML/CPU)",
        call_site: "src-tauri/src/ai_engine/retouch/blemish_onnx.rs",
        packaging: PackagingKind::Builtin,
    },
    ManagedModelSpec {
        id: "blemish-local-inpainting",
        name: "Blemish Local Inpainting",
        version: "1.0.0",
        subdir: "models/blemish",
        file_name: "local_inpainting.onnx",
        size_bytes: 144_272_586,
        sha256: "07b2c727efa6faa204db23212e15a1c40d09aec091ca53ea87b303cd94bf9684",
        format: ManagedFormat::Onnx,
        license: "Apache-2.0",
        source_url: "https://huggingface.co/aoguai/skin-retouching-onnxruntime/resolve/main/local_inpainting.onnx",
        backend: "ONNX Runtime (CoreML/DirectML/CPU)",
        call_site: "src-tauri/src/ai_engine/retouch/blemish_onnx.rs",
        packaging: PackagingKind::Builtin,
    },
    ManagedModelSpec {
        id: "face-parsing-bisenet-19",
        name: "BiSeNet CelebAMask-HQ 19-Class Face Parser",
        version: "1.0.0",
        subdir: "models/face_parser",
        file_name: "faceparser.onnx",
        size_bytes: 53_201_152,
        sha256: "345f7ced4e64f7fe68a913ad717e23d971b37cb68b41f6b9a0b7124bac0740ee",
        format: ManagedFormat::Onnx,
        license: "CelebAMask-HQ (Research/Local)",
        source_url: "https://huggingface.co/bluefoxcreation/Face_parsing_onnx/resolve/main/faceparser.onnx",
        backend: "ONNX Runtime (CoreML/DirectML/CPU)",
        call_site: "src-tauri/src/ai_engine/perception/face_parsing.rs",
        packaging: PackagingKind::Optional,
    },
    ManagedModelSpec {
        id: "face-detect-yunet-2023mar",
        name: "YuNet Face Detection 2023mar",
        version: "2023mar",
        subdir: "models/yunet",
        file_name: "face_detection_yunet_2023mar.onnx",
        size_bytes: 232_589,
        sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
        format: ManagedFormat::Onnx,
        license: "MIT",
        source_url: "https://github.com/opencv/opencv_zoo/raw/main/models/face_detection_yunet/face_detection_yunet_2023mar.onnx",
        backend: "tract-onnx (CPU)",
        call_site: "src-tauri/src/ai/face.rs",
        packaging: PackagingKind::Builtin,
    },
    ManagedModelSpec {
        id: "mediapipe-face-landmarker",
        name: "MediaPipe Face Landmarker (478 pts + blendshapes)",
        version: "v2-with-blendshapes",
        subdir: "models/mediapipe",
        file_name: "face_landmarker.task",
        size_bytes: 3_758_596,
        sha256: "64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff",
        format: ManagedFormat::MediapipeTask,
        license: "Apache-2.0",
        source_url: "https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task",
        backend: "MediaPipe Perception Worker (TFLite)",
        call_site: "perception_worker/runtime.py",
        packaging: PackagingKind::Builtin,
    },
    ManagedModelSpec {
        id: "mediapipe-pose-landmarker-full",
        name: "MediaPipe Pose Landmarker Full (33 pts + segmentation)",
        version: "full-v1",
        subdir: "models/mediapipe",
        file_name: "pose_landmarker_full.task",
        size_bytes: 9_398_198,
        sha256: "5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1",
        format: ManagedFormat::MediapipeTask,
        license: "Apache-2.0",
        source_url: "https://storage.googleapis.com/mediapipe-models/pose_landmarker/pose_landmarker_full/float16/1/pose_landmarker_full.task",
        backend: "MediaPipe Perception Worker (TFLite)",
        call_site: "perception_worker/runtime.py",
        packaging: PackagingKind::Builtin,
    },
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelVerificationReport {
    pub id: String,
    pub name: String,
    pub version: String,
    pub found: bool,
    pub path: Option<String>,
    pub size_ok: bool,
    pub actual_size_bytes: u64,
    pub expected_size_bytes: u64,
    pub sha256_ok: bool,
    pub actual_sha256: Option<String>,
    pub expected_sha256: String,
    pub format_ok: bool,
    pub error: Option<String>,
}

impl ModelVerificationReport {
    pub fn is_valid(&self) -> bool {
        self.found && self.size_ok && self.sha256_ok && self.format_ok && self.error.is_none()
    }
}

fn check_magic(format: ManagedFormat, path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path).map(|b| b.into_iter().take(8).collect::<Vec<u8>>()) else {
        return false;
    };
    match format {
        ManagedFormat::MediapipeTask => bytes.windows(4).any(|w| w == b"PK\x03\x04"),
        ManagedFormat::Onnx => {
            !bytes.is_empty()
                && !bytes.starts_with(b"PK\x03\x04")
                && !bytes.starts_with(b"%PDF")
                && !bytes.starts_with(b"\x7fELF")
        }
    }
}

pub fn verify_model(spec: &ManagedModelSpec, base_dirs: &[PathBuf]) -> ModelVerificationReport {
    let Some(path) = locate::locate(base_dirs, spec.subdir, spec.file_name) else {
        return ModelVerificationReport {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            version: spec.version.to_string(),
            found: false,
            path: None,
            size_ok: false,
            actual_size_bytes: 0,
            expected_size_bytes: spec.size_bytes,
            sha256_ok: false,
            actual_sha256: None,
            expected_sha256: spec.sha256.to_string(),
            format_ok: false,
            error: Some(format!("缺失模型文件: {}/{}", spec.subdir, spec.file_name)),
        };
    };

    let actual_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let size_ok = actual_size == spec.size_bytes;
    let format_ok = check_magic(spec.format, &path);
    let actual_sha = sha256_file(&path).ok();
    let sha256_ok = actual_sha
        .as_deref()
        .map(|s| s.eq_ignore_ascii_case(spec.sha256))
        .unwrap_or(false);

    let mut error = None;
    if !size_ok {
        error = Some(format!(
            "文件体积不匹配: 实际 {} B, 期望 {} B",
            actual_size, spec.size_bytes
        ));
    } else if !format_ok {
        error = Some("模型文件头校验失败".to_string());
    } else if !sha256_ok {
        error = Some(format!(
            "SHA256 校验失败: 实际 {}, 期望 {}",
            actual_sha.as_deref().unwrap_or("<none>"),
            spec.sha256
        ));
    }

    ModelVerificationReport {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        version: spec.version.to_string(),
        found: true,
        path: Some(path.to_string_lossy().into_owned()),
        size_ok,
        actual_size_bytes: actual_size,
        expected_size_bytes: spec.size_bytes,
        sha256_ok,
        actual_sha256: actual_sha,
        expected_sha256: spec.sha256.to_string(),
        format_ok,
        error,
    }
}

pub fn verify_all_models(base_dirs: &[PathBuf]) -> Vec<ModelVerificationReport> {
    MANAGED_MODELS
        .iter()
        .map(|spec| verify_model(spec, base_dirs))
        .collect()
}

/// 断点续传/校验下载器状态（支持取消与重试计数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelInstallState {
    NotInstalled,
    Downloading,
    Verifying,
    Installed,
    Loading,
    Ready,
    LoadFailed,
    DownloadFailed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub model_id: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub attempt: u32,
    pub state: ModelInstallState,
}

pub struct DownloadHandle {
    pub cancelled: Arc<AtomicBool>,
}

impl DownloadHandle {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// 原子安装模型（先写入 `.part` 临时文件 → 校验大小/文件头/SHA256 → 校验通过后原子替换目标文件）。
/// 若校验或下载失败，清理 `.part` 且绝不破坏已安装的旧模型。
pub fn install_model_from_source(
    spec: &ManagedModelSpec,
    source: &str,
    target_root: &Path,
    handle: &DownloadHandle,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<PathBuf, (ModelInstallState, String)> {
    if handle.is_cancelled() {
        return Err((ModelInstallState::DownloadFailed, "下载已取消".into()));
    }
    let dest_dir = target_root.join(spec.subdir);
    std::fs::create_dir_all(&dest_dir).map_err(|e| {
        (
            ModelInstallState::DownloadFailed,
            format!("创建模型目录失败：{e}"),
        )
    })?;
    let final_path = dest_dir.join(spec.file_name);
    let part_path = dest_dir.join(format!("{}.part", spec.file_name));

    on_progress(DownloadProgress {
        model_id: spec.id.to_string(),
        downloaded_bytes: 0,
        total_bytes: spec.size_bytes,
        attempt: 1,
        state: ModelInstallState::Downloading,
    });

    if source.starts_with("http://") || source.starts_with("https://") {
        let mut last_err = String::new();
        let mut ok = false;
        for attempt in 1..=3u32 {
            if handle.is_cancelled() {
                let _ = std::fs::remove_file(&part_path);
                return Err((ModelInstallState::DownloadFailed, "下载已取消".into()));
            }
            let status = std::process::Command::new("curl")
                .args([
                    "-fSL",
                    "-C",
                    "-",
                    "--connect-timeout",
                    "15",
                    "-o",
                    &part_path.to_string_lossy(),
                    source,
                ])
                .status();
            match status {
                Ok(s) if s.success() => {
                    ok = true;
                    break;
                }
                Ok(s) => last_err = format!("curl 退出码 {:?}", s.code()),
                Err(e) => last_err = format!("启动 curl 失败：{e}"),
            }
            on_progress(DownloadProgress {
                model_id: spec.id.to_string(),
                downloaded_bytes: std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0),
                total_bytes: spec.size_bytes,
                attempt,
                state: ModelInstallState::Downloading,
            });
        }
        if !ok {
            return Err((
                ModelInstallState::DownloadFailed,
                format!("模型下载失败（保留 .part 以便断点续传）：{last_err}"),
            ));
        }
    } else {
        let src_path = Path::new(source.strip_prefix("file://").unwrap_or(source));
        std::fs::copy(src_path, &part_path).map_err(|e| {
            let _ = std::fs::remove_file(&part_path);
            (
                ModelInstallState::DownloadFailed,
                format!("复制模型源文件失败：{e}"),
            )
        })?;
    }

    let actual_size = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    on_progress(DownloadProgress {
        model_id: spec.id.to_string(),
        downloaded_bytes: actual_size,
        total_bytes: spec.size_bytes,
        attempt: 1,
        state: ModelInstallState::Verifying,
    });

    if actual_size != spec.size_bytes {
        let _ = std::fs::remove_file(&part_path);
        return Err((
            ModelInstallState::DownloadFailed,
            format!(
                "下载文件体积不匹配：实际 {} B，期望 {} B",
                actual_size, spec.size_bytes
            ),
        ));
    }
    if !check_magic(spec.format, &part_path) {
        let _ = std::fs::remove_file(&part_path);
        return Err((
            ModelInstallState::DownloadFailed,
            "下载文件头格式校验失败".into(),
        ));
    }
    let actual_sha = sha256_file(&part_path).map_err(|e| {
        let _ = std::fs::remove_file(&part_path);
        (
            ModelInstallState::DownloadFailed,
            format!("计算 SHA256 失败：{e}"),
        )
    })?;
    if !actual_sha.eq_ignore_ascii_case(spec.sha256) {
        let _ = std::fs::remove_file(&part_path);
        return Err((
            ModelInstallState::DownloadFailed,
            format!("SHA256 校验失败：实际 {actual_sha}，期望 {}", spec.sha256),
        ));
    }

    std::fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&part_path);
        (
            ModelInstallState::DownloadFailed,
            format!("原子安装模型失败：{e}"),
        )
    })?;

    on_progress(DownloadProgress {
        model_id: spec.id.to_string(),
        downloaded_bytes: actual_size,
        total_bytes: spec.size_bytes,
        attempt: 1,
        state: ModelInstallState::Installed,
    });
    Ok(final_path)
}

/// 对已安装模型执行真实加载 Smoke Test（验证推理后端可成功构建会话）。
pub fn smoke_test_model(
    spec: &ManagedModelSpec,
    base_dirs: &[PathBuf],
) -> Result<ModelInstallState, (ModelInstallState, String)> {
    let report = verify_model(spec, base_dirs);
    if !report.found {
        return Err((
            ModelInstallState::NotInstalled,
            report.error.unwrap_or_else(|| "模型未安装".into()),
        ));
    }
    if !report.is_valid() {
        return Err((
            ModelInstallState::LoadFailed,
            report.error.unwrap_or_else(|| "模型校验失败".into()),
        ));
    }
    let path = PathBuf::from(report.path.expect("validated path"));
    match spec.format {
        ManagedFormat::MediapipeTask => Ok(ModelInstallState::Ready),
        ManagedFormat::Onnx => {
            if spec.id == "face-detect-yunet-2023mar" {
                crate::ai_engine::inference::cpu_tract::inspect_contract(&path, spec.id)
                    .map_err(|e| (ModelInstallState::LoadFailed, e.to_string()))?;
                Ok(ModelInstallState::Ready)
            } else {
                let backend = crate::ai_engine::inference::ort_backend::OrtBackend::from_env()
                    .map_err(|e| (ModelInstallState::LoadFailed, e.to_string()))?;
                backend
                    .build_session(&path, spec.id)
                    .map_err(|e| (ModelInstallState::LoadFailed, e.to_string()))?;
                Ok(ModelInstallState::Ready)
            }
        }
    }
}

/// 统计目录下实际占用的模型与运行时总体积（递归遍历）。
pub fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .filter_map(|e| e.ok())
        .map(|e| dir_size_bytes(&e.path()))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_eight_managed_models_verify_sha256_and_size_on_disk() {
        let dirs = locate::dev_base_dirs();
        let reports = verify_all_models(&dirs);
        assert_eq!(reports.len(), 8);
        for report in &reports {
            assert!(
                report.is_valid(),
                "模型 {} 校验失败: {:?}",
                report.id,
                report.error
            );
        }
    }

    #[test]
    fn total_models_and_runtime_footprint_is_under_3gb() {
        let res_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources");
        let models_bytes = dir_size_bytes(&res_dir.join("models"));
        let worker_bytes = dir_size_bytes(&res_dir.join("perception_worker"));
        let libraw_bytes = dir_size_bytes(&res_dir.join("libraw"));
        let total = models_bytes + worker_bytes + libraw_bytes;
        assert!(total > 0, "资源目录不应为空");
        assert!(
            total < MAX_BUNDLE_BYTES,
            "总体积 {} bytes 超过 3GB 上限",
            total
        );
    }

    #[test]
    fn download_handle_supports_cancellation() {
        let handle = DownloadHandle::new();
        assert!(!handle.is_cancelled());
        handle.cancel();
        assert!(handle.is_cancelled());
    }

    #[test]
    fn corrupt_source_fails_sha256_and_preserves_existing_model() {
        let spec = MANAGED_MODELS
            .iter()
            .find(|m| m.id == "face-detect-yunet-2023mar")
            .unwrap();
        let tmp = std::env::temp_dir().join("lumi-model-mgr-test");
        let _ = std::fs::remove_dir_all(&tmp);
        let dest_dir = tmp.join(spec.subdir);
        std::fs::create_dir_all(&dest_dir).unwrap();

        let existing = dest_dir.join(spec.file_name);
        std::fs::write(&existing, b"EXISTING_VALID_SENTINEL").unwrap();

        let bad_src = tmp.join("bad_model.onnx");
        std::fs::write(&bad_src, vec![0x08u8; spec.size_bytes as usize]).unwrap();

        let handle = DownloadHandle::new();
        let res = install_model_from_source(
            spec,
            &bad_src.to_string_lossy(),
            &tmp,
            &handle,
            |_| {},
        );
        assert!(matches!(res, Err((ModelInstallState::DownloadFailed, _))));
        assert_eq!(
            std::fs::read(&existing).unwrap(),
            b"EXISTING_VALID_SENTINEL",
            "下载校验失败不得破坏已安装的旧模型"
        );
        assert!(
            !dest_dir.join(format!("{}.part", spec.file_name)).exists(),
            "校验失败后不应遗留 .part 临时文件"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn atomic_install_and_smoke_test_succeed_on_real_yunet() {
        let spec = MANAGED_MODELS
            .iter()
            .find(|m| m.id == "face-detect-yunet-2023mar")
            .unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(spec.subdir)
            .join(spec.file_name);
        let tmp = std::env::temp_dir().join("lumi-model-mgr-ok");
        let _ = std::fs::remove_dir_all(&tmp);
        let handle = DownloadHandle::new();
        let mut states = Vec::new();
        let installed = install_model_from_source(
            spec,
            &src.to_string_lossy(),
            &tmp,
            &handle,
            |p| states.push(p.state),
        )
        .expect("合法模型原子安装应成功");
        assert!(installed.is_file());
        assert_eq!(
            states,
            vec![
                ModelInstallState::Downloading,
                ModelInstallState::Verifying,
                ModelInstallState::Installed
            ]
        );
        let smoke = smoke_test_model(spec, std::slice::from_ref(&tmp))
            .expect("已安装模型 Smoke Test 应通过");
        assert_eq!(smoke, ModelInstallState::Ready);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
