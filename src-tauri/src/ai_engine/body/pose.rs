//! 身体姿态 Provider（S1.4：MediaPipe Pose Landmarker Full）。
//!
//! - 通过隔离的 `PerceptionRuntime`（`pose_landmarker_full.task`，Apache-2.0）运行；
//! - 输出 33 点 image landmarks（`ImageNormalized`）、33 点 world landmarks
//!   （`WorldMetersHipCenter`）、visibility/presence、分区域门控与可选分割 mask；
//! - 低置信度、核心躯干遮挡或未检出时显式标记不可用于瘦身，绝不伪造点位。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ai_engine::cache::BudgetCache;

use crate::ai_engine::perception_worker::{
    PerceptionRuntime, PoseLandmarkResult, PoseOptions, PosePoint, PreparedImage,
};
use crate::ai_engine::segmentation::model::{ModelStatus, CATALOG};
use crate::image_engine::buffer::Image16;

pub const PROVIDER_ID: &str = "mediapipe-pose";
pub const POSE_LANDMARK_COUNT: usize = 33;
/// 低于该综合可见度/置信度门限时，禁止把姿态点交给瘦身变形算法。
pub const MIN_USABLE_POSE_CONFIDENCE: f32 = 0.50;

static POSE_CACHE: OnceLock<Mutex<BudgetCache<u64, PoseBodyAnalysis>>> = OnceLock::new();

fn pose_cache() -> &'static Mutex<BudgetCache<u64, PoseBodyAnalysis>> {
    POSE_CACHE.get_or_init(|| Mutex::new(BudgetCache::new(16 * 1024 * 1024)))
}

/// 分辨率无关的 16×16 图像内容指纹（预览与原图导出共享同一份归一化 Pose 结果）。
pub fn image_pose_fingerprint(image: &Image16) -> u64 {
    let (w, h) = image.dimensions();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |b: u8| {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    if w == 0 || h == 0 {
        return hash;
    }
    let aspect = ((w as f32 / h as f32) * 100.0).round() as u32;
    for byte in aspect.to_le_bytes() {
        mix(byte);
    }
    for gy in 0..16u32 {
        let y = (gy * h / 16).min(h - 1);
        for gx in 0..16u32 {
            let x = (gx * w / 16).min(w - 1);
            let p = image.get_pixel(x, y).0;
            mix((p[0] >> 8) as u8);
            mix((p[1] >> 8) as u8);
            mix((p[2] >> 8) as u8);
        }
    }
    hash
}

pub fn cached_pose_for_image(image: &Image16) -> Option<PoseBodyAnalysis> {
    let key = image_pose_fingerprint(image);
    pose_cache().lock().ok()?.get(&key).cloned()
}

pub fn store_pose_for_image(image: &Image16, analysis: PoseBodyAnalysis) {
    let key = image_pose_fingerprint(image);
    let mut stripped = analysis;
    stripped.mask = None; // 仅缓存轻量 33 点关键点与门控，避免大掩膜占预算
    if let Ok(mut c) = pose_cache().lock() {
        c.insert(key, stripped, 4096);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PoseCoordinateSpace {
    /// 图像归一化坐标 [0, 1]（左上角为原点，x 向右，y 向下，z 为相对髋部深度）。
    ImageNormalized,
    /// 世界坐标（米，以双髋中点为原点，右手坐标系）。
    WorldMetersHipCenter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PoseDetectionStatus {
    Detected,
    NoPose,
    LowConfidence,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegionGateLevel {
    Full,
    Reduced,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseRegionGate {
    pub min_visibility: f32,
    pub min_presence: f32,
    pub level: RegionGateLevel,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseLandmark {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub visibility: f32,
    pub presence: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseMask {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseBodyAnalysis {
    pub pose_id: String,
    pub confidence: f32,
    pub confidence_source: String,
    pub landmarks: Vec<PoseLandmark>,
    pub world_landmarks: Vec<PoseLandmark>,
    pub region_gates: BTreeMap<String, PoseRegionGate>,
    pub usable_for_reshape: bool,
    pub unusable_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<PoseMask>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseDetectionOutput {
    pub status: PoseDetectionStatus,
    pub provider_id: String,
    pub image_width: u32,
    pub image_height: u32,
    pub landmark_coordinate_space: PoseCoordinateSpace,
    pub world_coordinate_space: PoseCoordinateSpace,
    pub elapsed_ms: u64,
    pub poses: Vec<PoseBodyAnalysis>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoseCapability {
    pub pose_available: bool,
    pub provider: String,
    pub license: String,
    pub reason: String,
    pub note: String,
}

pub trait PoseProvider {
    fn id(&self) -> &str;
    fn available(&self) -> bool;
    fn reason(&self) -> String;
    fn detect(&self, image: &Image16, options: PoseOptions) -> Result<PoseDetectionOutput, String>;
}

pub struct MediaPipePoseProvider {
    runtime: Arc<PerceptionRuntime>,
}

impl MediaPipePoseProvider {
    pub fn new(runtime: Arc<PerceptionRuntime>) -> Self {
        Self { runtime }
    }
}

impl PoseProvider for MediaPipePoseProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn available(&self) -> bool {
        self.runtime.ready()
    }

    fn reason(&self) -> String {
        let cap = self.runtime.snapshot();
        match cap.state.as_str() {
            "ready" => "MediaPipe Pose Landmarker (Full) 已就绪：33 点图像/世界关键点、可见度门控与分割掩膜可用。".into(),
            "starting" => "MediaPipe Pose Landmarker 正在后台初始化 perception worker。".into(),
            _ => cap
                .error
                .unwrap_or_else(|| "MediaPipe Pose Landmarker 不可用。".into()),
        }
    }

    fn detect(&self, image: &Image16, options: PoseOptions) -> Result<PoseDetectionOutput, String> {
        let started = Instant::now();
        let pool = self
            .runtime
            .pool()
            .map_err(|error| format!("pose worker 未就绪：{error}"))?;
        let prepared = PreparedImage::from_image16(image, 1280)
            .map_err(|error| format!("准备姿态输入图像失败：{error}"))?;
        let (width, height) = image.dimensions();
        let results = pool
            .pose_landmarks(&prepared, options)
            .map_err(|error| format!("姿态推理失败：{error}"))?;

        if results.poses.is_empty() {
            return Ok(PoseDetectionOutput {
                status: PoseDetectionStatus::NoPose,
                provider_id: PROVIDER_ID.into(),
                image_width: width,
                image_height: height,
                landmark_coordinate_space: PoseCoordinateSpace::ImageNormalized,
                world_coordinate_space: PoseCoordinateSpace::WorldMetersHipCenter,
                elapsed_ms: started.elapsed().as_millis() as u64,
                poses: Vec::new(),
                reason: Some("未检测到人体姿态".into()),
            });
        }

        let mut poses = Vec::with_capacity(results.poses.len());
        for raw in &results.poses {
            poses.push(map_pose_result(raw)?);
        }
        let any_usable = poses.iter().any(|p| p.usable_for_reshape);
        if let Some(primary) = poses.first().filter(|p| p.usable_for_reshape) {
            store_pose_for_image(image, primary.clone());
        }
        let status = if any_usable {
            PoseDetectionStatus::Detected
        } else {
            PoseDetectionStatus::LowConfidence
        };
        let reason = if any_usable {
            None
        } else {
            poses.first().and_then(|p| p.unusable_reason.clone())
        };

        Ok(PoseDetectionOutput {
            status,
            provider_id: PROVIDER_ID.into(),
            image_width: width,
            image_height: height,
            landmark_coordinate_space: PoseCoordinateSpace::ImageNormalized,
            world_coordinate_space: PoseCoordinateSpace::WorldMetersHipCenter,
            elapsed_ms: started.elapsed().as_millis() as u64,
            poses,
            reason,
        })
    }
}

fn convert_points(points: &[PosePoint], kind: &str) -> Result<Vec<PoseLandmark>, String> {
    if points.len() != POSE_LANDMARK_COUNT {
        return Err(format!(
            "MediaPipe Pose {kind} 关键点数量异常：期望 {POSE_LANDMARK_COUNT}，实际 {}",
            points.len()
        ));
    }
    let mut out = Vec::with_capacity(POSE_LANDMARK_COUNT);
    for (idx, pt) in points.iter().enumerate() {
        if !pt.x.is_finite()
            || !pt.y.is_finite()
            || !pt.z.is_finite()
            || !pt.visibility.is_finite()
            || !pt.presence.is_finite()
        {
            return Err(format!("MediaPipe Pose {kind} 关键点 #{idx} 含非有限数值"));
        }
        out.push(PoseLandmark {
            x: pt.x,
            y: pt.y,
            z: pt.z,
            visibility: pt.visibility.clamp(0.0, 1.0),
            presence: pt.presence.clamp(0.0, 1.0),
        });
    }
    Ok(out)
}

fn parse_region_gates(value: &Value) -> BTreeMap<String, PoseRegionGate> {
    let mut gates = BTreeMap::new();
    let Some(map) = value.as_object() else {
        return gates;
    };
    for (region, entry) in map {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let min_visibility = obj
            .get("min_visibility")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32;
        let min_presence = obj
            .get("min_presence")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as f32;
        let level = match obj.get("level").and_then(|v| v.as_str()) {
            Some("full") => RegionGateLevel::Full,
            Some("reduced") => RegionGateLevel::Reduced,
            _ => RegionGateLevel::Skip,
        };
        gates.insert(
            region.clone(),
            PoseRegionGate {
                min_visibility: min_visibility.clamp(0.0, 1.0),
                min_presence: min_presence.clamp(0.0, 1.0),
                level,
            },
        );
    }
    gates
}

pub fn map_pose_result(raw: &PoseLandmarkResult) -> Result<PoseBodyAnalysis, String> {
    let landmarks = convert_points(&raw.landmarks, "image")?;
    let world_landmarks = if raw.world_landmarks.is_empty() {
        Vec::new()
    } else {
        convert_points(&raw.world_landmarks, "world")?
    };
    let region_gates = parse_region_gates(&raw.region_gates);

    let mask = if raw.mask_path.is_some() {
        let alpha = raw
            .read_mask()
            .map_err(|error| format!("读取姿态分割 mask 失败：{error}"))?;
        let width = raw.mask_width.unwrap_or(0);
        let height = raw.mask_height.unwrap_or(0);
        Some(PoseMask {
            width,
            height,
            alpha,
        })
    } else {
        None
    };

    let torso_usable = ["shoulders", "hips", "torso"]
        .iter()
        .filter_map(|k| region_gates.get(*k))
        .any(|g| g.level != RegionGateLevel::Skip);
    let gate_allows = region_gates.is_empty() || torso_usable;

    let (usable_for_reshape, unusable_reason) =
        if !raw.confidence.is_finite() || raw.confidence < MIN_USABLE_POSE_CONFIDENCE {
            (
                false,
                Some(format!(
                    "姿态置信度过低（{:.2} < {:.2}），不可用于自动瘦身",
                    raw.confidence, MIN_USABLE_POSE_CONFIDENCE
                )),
            )
        } else if !gate_allows {
            (
                false,
                Some("核心躯干关键点（肩/髋）被遮挡或超出画面，不可用于自动瘦身".into()),
            )
        } else {
            (true, None)
        };

    Ok(PoseBodyAnalysis {
        pose_id: raw.pose_id.clone(),
        confidence: raw.confidence.clamp(0.0, 1.0),
        confidence_source: raw.confidence_source.clone(),
        landmarks,
        world_landmarks,
        region_gates,
        usable_for_reshape,
        unusable_reason,
        mask,
    })
}

pub fn capability(runtime: Option<&Arc<PerceptionRuntime>>) -> PoseCapability {
    let entry = CATALOG.iter().find(|entry| entry.id == PROVIDER_ID);
    let license = entry
        .map(|entry| entry.license.to_string())
        .unwrap_or_else(|| "Apache-2.0".into());
    let verified = entry.is_some_and(|entry| entry.status == ModelStatus::Verified);

    let (pose_available, reason) = match runtime {
        Some(rt) => {
            let provider = MediaPipePoseProvider::new(Arc::clone(rt));
            (provider.available() && verified, provider.reason())
        }
        None => (
            false,
            "人体姿态推理运行时尚未初始化。身材调整可继续使用人物蒙版轮廓 + 手动锚点。".into(),
        ),
    };

    PoseCapability {
        pose_available,
        provider: PROVIDER_ID.into(),
        license,
        reason,
        note:
            "身材参数只改变人物蒙版内的轮廓，不移动背景，也不修改人脸；低置信度姿态不会驱动变形。"
                .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_points(visibility: f32, presence: f32) -> Vec<PosePoint> {
        (0..POSE_LANDMARK_COUNT)
            .map(|i| PosePoint {
                x: (i as f32) / 33.0,
                y: 0.5,
                z: 0.0,
                visibility,
                presence,
            })
            .collect()
    }

    #[test]
    fn pose_capability_is_honest_when_runtime_not_ready() {
        let runtime = Arc::new(PerceptionRuntime::new());
        let cap = capability(Some(&runtime));
        assert!(!cap.pose_available);
        assert_eq!(cap.provider, "mediapipe-pose");
        assert!(!cap.reason.is_empty());
    }

    #[test]
    fn high_confidence_pose_with_torso_gate_is_usable() {
        let raw = PoseLandmarkResult {
            pose_id: "p0".into(),
            confidence: 0.88,
            confidence_source: "visibility_derived".into(),
            landmarks: sample_points(0.92, 0.95),
            world_landmarks: sample_points(0.92, 0.95),
            region_gates: json!({
                "shoulders": { "min_visibility": 0.9, "min_presence": 0.9, "level": "full" },
                "hips": { "min_visibility": 0.85, "min_presence": 0.9, "level": "full" }
            }),
            mask_path: None,
            mask_width: None,
            mask_height: None,
            mask_format: None,
        };
        let mapped = map_pose_result(&raw).expect("valid pose");
        assert!(mapped.usable_for_reshape);
        assert!(mapped.unusable_reason.is_none());
        assert_eq!(mapped.landmarks.len(), 33);
        assert_eq!(mapped.world_landmarks.len(), 33);
    }

    #[test]
    fn low_confidence_or_occluded_torso_blocks_reshape() {
        let low_conf = PoseLandmarkResult {
            pose_id: "p0".into(),
            confidence: 0.32,
            confidence_source: "visibility_derived".into(),
            landmarks: sample_points(0.3, 0.4),
            world_landmarks: Vec::new(),
            region_gates: json!({
                "shoulders": { "min_visibility": 0.8, "min_presence": 0.9, "level": "full" }
            }),
            mask_path: None,
            mask_width: None,
            mask_height: None,
            mask_format: None,
        };
        let mapped = map_pose_result(&low_conf).expect("maps with gate");
        assert!(!mapped.usable_for_reshape);
        assert!(mapped.unusable_reason.is_some());

        let occluded_torso = PoseLandmarkResult {
            pose_id: "p0".into(),
            confidence: 0.72,
            confidence_source: "visibility_derived".into(),
            landmarks: sample_points(0.7, 0.9),
            world_landmarks: Vec::new(),
            region_gates: json!({
                "shoulders": { "min_visibility": 0.1, "min_presence": 0.2, "level": "skip" },
                "hips": { "min_visibility": 0.1, "min_presence": 0.2, "level": "skip" }
            }),
            mask_path: None,
            mask_width: None,
            mask_height: None,
            mask_format: None,
        };
        let mapped2 = map_pose_result(&occluded_torso).expect("maps with gate");
        assert!(!mapped2.usable_for_reshape);
        assert!(mapped2.unusable_reason.is_some());
    }

    #[test]
    fn rejects_invalid_landmark_count() {
        let bad = PoseLandmarkResult {
            pose_id: "p0".into(),
            confidence: 0.9,
            confidence_source: "visibility_derived".into(),
            landmarks: Vec::new(),
            world_landmarks: Vec::new(),
            region_gates: Value::Null,
            mask_path: None,
            mask_width: None,
            mask_height: None,
            mask_format: None,
        };
        assert!(map_pose_result(&bad).is_err());
    }
}
