//! MediaPipe Face Landmarker 人脸 Provider（S1.3）。
//!
//! 这是正式调用链的**稠密**人脸 Provider：
//! - 跑在随包 perception worker 进程里（`face_landmarker.task`，Apache-2.0），
//!   Rust 只走 stdin/stdout JSONL 协议，不联网、不上传图像；
//! - 输出 478 点 3D 归一化 landmarks（含 z）+ 52 维 blendshapes + 4×4
//!   facial transformation matrix（列主序）；
//! - 478 点按官方连接表切成 9 个语义分区（脸缘/双眼/双眉/鼻/外唇/内唇/虹膜），
//!   见 `mediapipe_topology.rs`（生成脚本 `scripts/gen_face_topology.py`）；
//! - 取代旧的 YuNet ONNX 检测链（该旧链已在本轮删除）。
//!
//! 失败语义：worker 未就绪 / 推理失败都返回 `Err`，**绝不静默降级**。

use std::time::Instant;

use crate::ai_engine::perception_worker::{FaceOptions, PerceptionRuntime, PreparedImage};
use crate::face_intelligence::capability::{
    CapabilityEvidence, EvidenceLevel, LicenseInfo, LicenseState, ProviderCapabilities,
    ProviderDescriptor, ProviderKind, ProviderState,
};
use crate::face_intelligence::provider::{
    sanitize_result, AnalysisOptions, FaceError, FaceInput, FaceProvider, ProviderHealth,
};
use crate::face_intelligence::providers::mediapipe_topology::{build_regions, LANDMARK_COUNT};
use crate::face_intelligence::topology::MEDIAPIPE_478;
use crate::face_intelligence::types::{BoundingBox, FaceAnalysisResult, FaceResult};
use crate::image_engine::cancel::CancelToken;
use std::sync::Arc;

pub const PROVIDER_ID: &str = "mediapipe-face";
pub const PROVIDER_VERSION: &str = "1.2.3";

/// worker 的 `FaceOptions` 里 num_faces 的上限，避免把 max_faces 无脑透传。
const MAX_FACES_CAP: u32 = 8;

pub struct MediaPipeFaceProvider {
    runtime: Arc<PerceptionRuntime>,
}

impl MediaPipeFaceProvider {
    pub fn new(runtime: Arc<PerceptionRuntime>) -> Self {
        Self { runtime }
    }

    pub fn base_descriptor() -> ProviderDescriptor {
        let capabilities = ProviderCapabilities {
            face_detection: true,
            sparse_landmarks: true,
            dense_landmarks: true,
            eye_landmarks: true,
            eyelid_landmarks: true,
            nose_landmarks: true,
            lip_landmarks: true,
            face_mesh: true,
            face_parsing: false,
            skin_segmentation: false,
            hair_segmentation: false,
            face_matting: false,
            multi_face: true,
            offline_inference: true,
            static_image: true,
            max_input_resolution: None,
        };
        let evidence = vec![
            CapabilityEvidence::new(
                "face_detection",
                EvidenceLevel::Verified,
                "MediaPipe Face Landmarker 返回每人脸 bbox 与 presence 置信度，静态照片实测覆盖正/侧/遮挡",
            ),
            CapabilityEvidence::new(
                "dense_landmarks",
                EvidenceLevel::Verified,
                "每张脸返回 478 个归一化关键点，按官方连接表切成 9 个语义分区",
            ),
            CapabilityEvidence::new(
                "eye_landmarks",
                EvidenceLevel::Verified,
                "左右眼各 16 点闭环 + 各 5 点虹膜（含中心）",
            ),
            CapabilityEvidence::new(
                "eyelid_landmarks",
                EvidenceLevel::Verified,
                "眼睑为眼闭环真实轮廓点，非插值",
            ),
            CapabilityEvidence::new(
                "nose_landmarks",
                EvidenceLevel::Verified,
                "鼻部 24 点，含鼻翼外侧实际点",
            ),
            CapabilityEvidence::new(
                "lip_landmarks",
                EvidenceLevel::Verified,
                "外唇 20 点 + 内唇 20 点闭环",
            ),
            CapabilityEvidence::new(
                "face_mesh",
                EvidenceLevel::Verified,
                "返回 478 点三维坐标（x/y/z 归一化）与 4×4 facial transformation matrix",
            ),
            CapabilityEvidence::new(
                "face_parsing",
                EvidenceLevel::Unsupported,
                "Face Landmarker 不输出逐像素语义分割（S1.5 Selfie Segmentation 另行接入）",
            ),
            CapabilityEvidence::new(
                "face_matting",
                EvidenceLevel::Unsupported,
                "Face Landmarker 不输出头发/皮肤 Matting",
            ),
            CapabilityEvidence::new(
                "skin_segmentation",
                EvidenceLevel::Unsupported,
                "Face Landmarker 不输出皮肤分割",
            ),
        ];
        ProviderDescriptor {
            id: PROVIDER_ID.into(),
            display_name: "MediaPipe Face Landmarker".into(),
            version: PROVIDER_VERSION.into(),
            kind: ProviderKind::Builtin,
            state: ProviderState::Idle,
            available: true,
            enabled: true,
            license: LicenseInfo {
                name: "MediaPipe Face Landmarker（face_landmarker.task）".into(),
                url: Some(
                    "https://ai.google.dev/edge/mediapipe/solutions/vision/face_landmarker".into(),
                ),
                state: LicenseState::VerifiedCommercial,
                note: "随包权重 Apache-2.0，允许商用；本地推理，不联网、不上传图像。".into(),
            },
            capabilities,
            verified_capabilities: capabilities.verified_only(&evidence),
            evidence,
            topology_id: Some(MEDIAPIPE_478.id.into()),
            note: "随包 MediaPipe worker 进程推理；478 点 3D + 52 blendshapes + 4×4 matrix".into(),
        }
    }

    /// 单张 worker 人脸 → 统一 `FaceResult`。
    fn map_face(
        raw: crate::ai_engine::perception_worker::FaceLandmarkResult,
        min_confidence: f32,
    ) -> FaceResult {
        let bbox = BoundingBox {
            x: raw.bbox.x,
            y: raw.bbox.y,
            width: raw.bbox.width,
            height: raw.bbox.height,
        }
        .clamp_unit();

        // 478 点 → (x, y, z)，交给拓扑拆成语义分区 + 全量关键点。
        let points: Vec<(f32, f32, f32)> = raw
            .landmarks
            .iter()
            .map(|point| (point.x, point.y, point.z))
            .collect();
        let (landmarks, regions) = if points.len() == LANDMARK_COUNT {
            build_regions(&points, raw.confidence.clamp(0.0, 1.0))
        } else {
            (Vec::new(), Vec::new())
        };

        let blendshapes = raw
            .blendshapes
            .into_iter()
            .map(|item| crate::face_intelligence::types::Blendshape::new(item.name, item.score))
            .collect();

        let transformation_matrix: Option<[f32; 16]> = if raw.transformation_matrix.len() == 16 {
            let mut matrix = [0.0f32; 16];
            matrix.copy_from_slice(&raw.transformation_matrix);
            Some(matrix)
        } else {
            None
        };

        let valid = raw.confidence >= min_confidence
            && landmarks.len() == LANDMARK_COUNT
            && landmarks.iter().all(|point| point.is_finite())
            && !regions.is_empty();

        FaceResult {
            face_uuid: raw.face_id,
            bounding_box: bbox,
            confidence: raw.confidence.clamp(0.0, 1.0),
            landmarks,
            regions,
            masks: Vec::new(),
            mesh: None,
            blendshapes,
            transformation_matrix,
            valid,
        }
    }
}

impl FaceProvider for MediaPipeFaceProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn descriptor(&self) -> ProviderDescriptor {
        Self::base_descriptor()
    }

    fn analyze(
        &self,
        input: &FaceInput<'_>,
        options: &AnalysisOptions,
        cancel: &CancelToken,
    ) -> Result<FaceAnalysisResult, FaceError> {
        if input.image.width() == 0 || input.image.height() == 0 {
            return Err(FaceError::InvalidInput("输入图像为空".into()));
        }
        if cancel.is_cancelled() {
            return Err(FaceError::Cancelled);
        }
        let pool = self
            .runtime
            .pool()
            .map_err(|error| FaceError::Unavailable(format!("MediaPipe worker 未就绪：{error}")))?;

        let started = Instant::now();
        let prepared = PreparedImage::from_image16(input.image, options.max_edge)
            .map_err(|error| FaceError::InvalidInput(format!("图像准备失败：{error}")))?;

        let face_options = FaceOptions {
            num_faces: (options.max_faces.max(1) as u32).min(MAX_FACES_CAP),
            min_face_detection_confidence: options.min_confidence,
            min_face_presence_confidence: options.min_confidence,
            output_blendshapes: true,
            output_transformation_matrix: true,
        };

        if cancel.is_cancelled() {
            return Err(FaceError::Cancelled);
        }
        let raw = pool
            .face_landmarks(&prepared, face_options)
            .map_err(|error| FaceError::Inference(format!("MediaPipe 推理失败：{error}")))?;

        if cancel.is_cancelled() {
            return Err(FaceError::Cancelled);
        }

        let mut faces: Vec<FaceResult> = raw
            .faces
            .into_iter()
            .map(|face| Self::map_face(face, options.min_confidence))
            .collect();
        // 固定排序，避免 worker 返回顺序抖动影响“重复分析”比较。
        faces.sort_by(|a, b| {
            let (ax, ay) = a.bounding_box.center();
            let (bx, by) = b.bounding_box.center();
            ax.partial_cmp(&bx)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(ay.partial_cmp(&by).unwrap_or(std::cmp::Ordering::Equal))
        });

        let mut result = FaceAnalysisResult {
            faces,
            provider_id: PROVIDER_ID.into(),
            provider_version: PROVIDER_VERSION.into(),
            model_version: Some(format!("face_landmarker.task@{PROVIDER_VERSION}")),
            topology_id: MEDIAPIPE_478.id.into(),
            processing_time_ms: started.elapsed().as_millis() as u64,
            image_width: input.image.width(),
            image_height: input.image.height(),
            warnings: Vec::new(),
        };
        result = sanitize_result(result, options);
        Ok(result)
    }

    fn health_check(&self) -> ProviderHealth {
        match self.runtime.pool() {
            Ok(pool) if pool.worker_count() > 0 => ProviderHealth::Ready,
            Ok(_) => ProviderHealth::Degraded,
            Err(_) => ProviderHealth::Unavailable,
        }
    }

    fn unload(&self) {
        // worker 池由 PerceptionRuntime 统一生命周期管理，这里不单独杀进程。
    }

    fn loaded(&self) -> bool {
        self.runtime.ready()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_declares_face_mesh_and_offline() {
        let descriptor = MediaPipeFaceProvider::base_descriptor();
        assert_eq!(descriptor.id, PROVIDER_ID);
        assert_eq!(descriptor.topology_id.as_deref(), Some(MEDIAPIPE_478.id));
        assert!(descriptor.capabilities.dense_landmarks);
        assert!(descriptor.capabilities.face_mesh);
        assert!(descriptor.capabilities.offline_inference);
        assert!(descriptor.capabilities.multi_face);
        assert_eq!(descriptor.license.state, LicenseState::VerifiedCommercial);
    }

    #[test]
    fn topology_validates_478_feature_counts() {
        assert_eq!(MEDIAPIPE_478.point_count, Some(LANDMARK_COUNT));
        let counts: usize = MEDIAPIPE_478.regions.iter().map(|r| r.min_points).sum();
        assert_eq!(
            counts,
            crate::face_intelligence::providers::mediapipe_topology::FEATURE_COUNT
        );
    }

    // ---- map_face：blendshapes / 矩阵 / face_id / valid / no-face 语义 ----

    use crate::ai_engine::perception_worker::{
        Blendshape as ProtoBlendshape, FaceLandmarkResult, FacePoint, NormalizedBBox,
    };

    /// 造一张合成的 worker 人脸输出（478 点，等距铺满归一化平面）。
    fn synth_face(n_points: usize, confidence: f32) -> FaceLandmarkResult {
        let landmarks = (0..n_points)
            .map(|i| {
                let t = i as f32 / n_points.max(1) as f32;
                FacePoint {
                    x: 0.2 + t * 0.6,
                    y: 0.2 + t * 0.6,
                    z: t * 0.01,
                }
            })
            .collect();
        let blendshapes = (0..52)
            .map(|i| ProtoBlendshape {
                name: format!("bs_{i}"),
                score: i as f32 / 52.0,
            })
            .collect();
        FaceLandmarkResult {
            face_id: "face-0".into(),
            confidence,
            confidence_source: "detector".into(),
            bbox: NormalizedBBox {
                x: 0.2,
                y: 0.2,
                width: 0.6,
                height: 0.6,
            },
            landmarks,
            blendshapes,
            transformation_matrix: (0..16).map(|i| i as f32).collect(),
        }
    }

    #[test]
    fn map_face_carries_blendshapes_matrix_and_face_id() {
        let face = synth_face(LANDMARK_COUNT, 0.92);
        let result = MediaPipeFaceProvider::map_face(face, 0.5);
        // face_id 落到稳定 face_uuid
        assert_eq!(result.face_uuid, "face-0");
        // 52 blendshapes 原样带过
        assert_eq!(result.blendshapes.len(), 52);
        assert_eq!(result.blendshapes[0].name, "bs_0");
        // 4×4 列主序矩阵解析成功，元素一致
        let m = result.transformation_matrix.expect("矩阵应解析成功");
        assert_eq!(m.len(), 16);
        assert_eq!(m[0], 0.0);
        assert_eq!(m[15], 15.0);
        // 478 点、置信度达标、区域齐全 → valid
        assert!(result.valid);
        assert_eq!(result.landmarks.len(), LANDMARK_COUNT);
        // 坐标已带 z（3D）
        assert!(result.landmarks[0].z.is_finite());
    }

    #[test]
    fn map_face_invalid_when_point_count_wrong() {
        let face = synth_face(LANDMARK_COUNT - 1, 0.9);
        let result = MediaPipeFaceProvider::map_face(face, 0.5);
        assert!(!result.valid, "非 478 点必须标记 invalid，不得冒充完整拓扑");
    }

    #[test]
    fn map_face_invalid_when_confidence_below_threshold() {
        let face = synth_face(LANDMARK_COUNT, 0.1);
        let result = MediaPipeFaceProvider::map_face(face, 0.5);
        assert!(!result.valid, "低置信度必须标记 invalid，交给变形前门控");
    }

    #[test]
    fn map_face_rejects_malformed_matrix_but_keeps_points() {
        let mut face = synth_face(LANDMARK_COUNT, 0.9);
        face.transformation_matrix = vec![0.0; 15]; // 非 16 元素
        let result = MediaPipeFaceProvider::map_face(face, 0.5);
        assert!(
            result.transformation_matrix.is_none(),
            "矩阵长度非 16 必须丢弃"
        );
        assert!(result.valid, "矩阵缺失不影响 478 点拓扑有效性");
    }
}
