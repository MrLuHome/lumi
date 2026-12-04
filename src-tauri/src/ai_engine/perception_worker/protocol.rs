//! S1.2 perception worker 的协议 v1 线格式。
//!
//! 与 `perception_worker/protocol.py` 一一对应：请求/响应是单行 JSON，图像像素
//! 不走 JSON（只带原始像素文件路径），分割 mask 由 worker 写成 `f32le` 文件、
//! 响应里只回路径与尺寸。本模块只描述线格式；进程生命周期在 [`super`]。
//!
//! 版本升级规则：`PROTOCOL_VERSION` 只在**不兼容**变更时递增；新增可选字段
//! 不算不兼容。Rust 与 Python 两侧都必须先校验版本再执行任何推理。

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::WorkerError;

/// Rust 与 worker 共同支持的协议版本。
pub const PROTOCOL_VERSION: u32 = 1;
/// worker 进程名（ready/self_test 中回显）。
pub const WORKER_NAME: &str = "lumi-perception-worker";
/// worker 侧 mask 文件的格式标签。
pub const MASK_FORMAT: &str = "f32le";

/// worker 支持的任务。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerTask {
    FaceLandmarker,
    PoseLandmarker,
}

impl WorkerTask {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FaceLandmarker => "face_landmarker",
            Self::PoseLandmarker => "pose_landmarker",
        }
    }
}

impl std::fmt::Display for WorkerTask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// handshake
// ---------------------------------------------------------------------------

/// `hello`：Rust -> worker 的第一条消息。
#[derive(Debug, Clone, Serialize)]
pub struct HelloMessage {
    pub protocol: u32,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub model_dir: String,
    pub max_workers: u32,
    pub warmup: bool,
}

impl HelloMessage {
    pub fn new(model_dir: &Path, max_workers: usize, warmup: bool) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            kind: "hello",
            model_dir: model_dir.to_string_lossy().into_owned(),
            max_workers: max_workers.max(1) as u32,
            warmup,
        }
    }
}

/// worker 回显的模型身份（id/version/sha256）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub version: String,
    pub sha256: String,
}

/// `ready`：worker 完成模型校验 + warmup 后的握手响应。
#[derive(Debug, Clone, Deserialize)]
pub struct ReadyMessage {
    pub protocol: u32,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub worker_pid: Option<u32>,
    #[serde(default)]
    pub mediapipe_version: Option<String>,
    #[serde(default)]
    pub cold_start_ms: Option<f64>,
    #[serde(default)]
    pub models: BTreeMap<String, ModelInfo>,
    #[serde(default)]
    pub error: Option<ErrorBody>,
}

/// worker 的协议错误体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

/// 单条响应/错误信封。字段全部可选，便于同时解析 `ready`/`response`/`error`。
#[derive(Debug, Clone, Deserialize)]
pub struct Envelope {
    pub protocol: u32,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub elapsed_ms: Option<f64>,
    #[serde(default)]
    pub model: Option<ModelInfo>,
    #[serde(default)]
    pub coordinate_space: Option<String>,
    #[serde(default)]
    pub image_size: Option<[u32; 2]>,
    #[serde(default)]
    pub results: Option<Value>,
    #[serde(default)]
    pub error: Option<ErrorBody>,
}

/// 推理请求的像素格式；与 Python 侧 `PIXEL_FORMATS` 保持一致。
pub const PIXEL_FORMAT_RGBA8: &str = "rgba8";

/// 请求构造：图像只传路径，绝不把 base64 塞进 JSON。
#[derive(Debug, Clone, Serialize)]
pub struct RequestMessage<'a> {
    pub protocol: u32,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub request_id: &'a str,
    pub task: &'a str,
    pub image_path: &'a str,
    pub image_width: u32,
    pub image_height: u32,
    pub pixel_format: &'static str,
    pub options: Value,
}

impl<'a> RequestMessage<'a> {
    pub fn inference(
        request_id: &'a str,
        task: WorkerTask,
        image_path: &'a str,
        width: u32,
        height: u32,
        options: Value,
    ) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            kind: "request",
            request_id,
            task: task.as_str(),
            image_path,
            image_width: width,
            image_height: height,
            pixel_format: PIXEL_FORMAT_RGBA8,
            options,
        }
    }

    pub fn self_test(request_id: &'a str) -> Value {
        serde_json::json!({
            "protocol": PROTOCOL_VERSION,
            "type": "request",
            "request_id": request_id,
            "task": "self_test",
        })
    }
}

// ---------------------------------------------------------------------------
// results
// ---------------------------------------------------------------------------

/// 响应状态。传输层错误（无响应/超时/进程退出）不会出现在这里，而是
/// [`WorkerError`]；这里只表达 worker **成功处理** 后的业务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerStatus {
    Ok,
    NoDetection,
    Unsupported,
    Error,
}

impl WorkerStatus {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "ok" => Self::Ok,
            "no_detection" => Self::NoDetection,
            "unsupported" => Self::Unsupported,
            _ => Self::Error,
        }
    }
}

/// 一次成功 IPC 的业务结果；`results` 保留原始 JSON，按需再解析成强类型。
#[derive(Debug, Clone)]
pub struct WorkerResponse {
    pub request_id: String,
    pub task: String,
    pub status: WorkerStatus,
    pub elapsed_ms: f64,
    pub model: Option<ModelInfo>,
    pub coordinate_space: Option<String>,
    pub image_size: Option<[u32; 2]>,
    pub results: Value,
}

impl WorkerResponse {
    /// 解析 face_landmarker 结果。`status == no_detection` 时返回空 `faces`。
    pub fn face_results(&self) -> Result<FaceResults, WorkerError> {
        serde_json::from_value(self.results.clone()).map_err(|error| {
            WorkerError::new(
                "E_WORKER_PROTOCOL",
                format!("face results 解析失败：{error}"),
            )
        })
    }

    /// 解析 pose_landmarker 结果。`status == no_detection` 时返回空 `poses`。
    pub fn pose_results(&self) -> Result<PoseResults, WorkerError> {
        serde_json::from_value(self.results.clone()).map_err(|error| {
            WorkerError::new(
                "E_WORKER_PROTOCOL",
                format!("pose results 解析失败：{error}"),
            )
        })
    }

    /// `self_test` 的原始 JSON。
    pub fn self_test_value(&self) -> &Value {
        &self.results
    }
}

/// 归一化坐标框（相对发送图，0..1，左上角原点）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedBBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl NormalizedBBox {
    /// 转成发送图的像素矩形；越界部分按图像边界裁剪。
    pub fn to_pixels(self, width: u32, height: u32) -> PixelRect {
        let w = width as f32;
        let h = height as f32;
        let left = (self.x * w).clamp(0.0, w);
        let top = (self.y * h).clamp(0.0, h);
        let right = ((self.x + self.width) * w).clamp(0.0, w);
        let bottom = ((self.y + self.height) * h).clamp(0.0, h);
        PixelRect {
            x: left.round() as u32,
            y: top.round() as u32,
            width: (right - left).max(0.0).round() as u32,
            height: (bottom - top).max(0.0).round() as u32,
        }
    }
}

/// 发送图像素矩形。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// MediaPipe face 的 478 个归一化 landmark。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FacePoint {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// 52 维 blendshape 分类得分。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Blendshape {
    pub name: String,
    pub score: f32,
}

/// 单张人脸的 worker 输出。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceLandmarkResult {
    #[serde(rename = "face_id")]
    pub face_id: String,
    pub confidence: f32,
    #[serde(default)]
    pub confidence_source: String,
    pub bbox: NormalizedBBox,
    pub landmarks: Vec<FacePoint>,
    #[serde(default)]
    pub blendshapes: Vec<Blendshape>,
    /// 4×4 列主序（MediaPipe 输出）变换矩阵；未请求/不可用时为空。
    #[serde(default)]
    pub transformation_matrix: Vec<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FaceResults {
    #[serde(default)]
    pub faces: Vec<FaceLandmarkResult>,
}

/// MediaPipe pose 的 33 个归一化 landmark。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PosePoint {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    #[serde(default)]
    pub visibility: f32,
    #[serde(default)]
    pub presence: f32,
}

/// 单人的 worker 输出（含 world landmarks 与可选分割 mask 文件）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseLandmarkResult {
    #[serde(rename = "pose_id")]
    pub pose_id: String,
    pub confidence: f32,
    #[serde(default)]
    pub confidence_source: String,
    pub landmarks: Vec<PosePoint>,
    #[serde(default)]
    pub world_landmarks: Vec<PosePoint>,
    #[serde(default)]
    pub region_gates: Value,
    #[serde(default)]
    pub mask_path: Option<String>,
    #[serde(default)]
    pub mask_width: Option<u32>,
    #[serde(default)]
    pub mask_height: Option<u32>,
    #[serde(default)]
    pub mask_format: Option<String>,
}

impl PoseLandmarkResult {
    /// 读取并校验 worker 写出的 `f32le` 分割 mask；读取成功后删除文件。
    ///
    /// 返回按行优先排列的 0..1 概率（`width * height` 个 f32）。
    pub fn read_mask(&self) -> Result<Vec<f32>, WorkerError> {
        let path = self
            .mask_path
            .as_deref()
            .ok_or_else(|| WorkerError::new("E_MASK_MISSING", "响应未包含临时分割 mask 路径"))?;
        let width = self
            .mask_width
            .ok_or_else(|| WorkerError::new("E_MASK_MISSING", "分割 mask 缺少宽度"))?;
        let height = self
            .mask_height
            .ok_or_else(|| WorkerError::new("E_MASK_MISSING", "分割 mask 缺少高度"))?;
        if self.mask_format.as_deref() != Some(MASK_FORMAT) {
            return Err(WorkerError::new(
                "E_MASK_FORMAT",
                format!(
                    "不支持的 mask 格式 {:?}（期望 {MASK_FORMAT}）",
                    self.mask_format
                ),
            ));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| WorkerError::new("E_MASK_FORMAT", "分割 mask 尺寸溢出"))?;
        let bytes = fs::read(path).map_err(|error| {
            WorkerError::new("E_MASK_READ", format!("读取分割 mask 失败：{error}"))
        })?;
        if bytes.len() != expected {
            return Err(WorkerError::new(
                "E_MASK_SIZE",
                format!(
                    "分割 mask 大小不符：{width}x{height} f32le 应为 {expected} 字节，实际 {}",
                    bytes.len()
                ),
            ));
        }
        let mut values = Vec::with_capacity(width as usize * height as usize);
        for chunk in bytes.chunks_exact(4) {
            let value = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            if !value.is_finite() {
                return Err(WorkerError::new("E_MASK_VALUE", "分割 mask 含非有限值"));
            }
            values.push(value.clamp(0.0, 1.0));
        }
        // 尽力清理；失败不覆盖已经拿到的数据。
        let _ = fs::remove_file(path);
        Ok(values)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PoseResults {
    #[serde(default)]
    pub poses: Vec<PoseLandmarkResult>,
}

// ---------------------------------------------------------------------------
// options
// ---------------------------------------------------------------------------

/// face_landmarker 选项；默认值与任务书 S1.3 的验收口径一致。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FaceOptions {
    pub num_faces: u32,
    pub min_face_detection_confidence: f32,
    pub min_face_presence_confidence: f32,
    pub output_blendshapes: bool,
    pub output_transformation_matrix: bool,
}

impl Default for FaceOptions {
    fn default() -> Self {
        Self {
            num_faces: 4,
            min_face_detection_confidence: 0.5,
            min_face_presence_confidence: 0.5,
            output_blendshapes: true,
            output_transformation_matrix: true,
        }
    }
}

/// pose_landmarker 选项。默认 pose 检测阈值用 0.3：S0 报告实测
/// `body_standing_01` 在 0.5 下漏检、0.3 下恢复（模型卡允许的下限内）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PoseOptions {
    pub num_poses: u32,
    pub min_pose_detection_confidence: f32,
    pub min_pose_presence_confidence: f32,
    pub output_segmentation_mask: bool,
}

impl Default for PoseOptions {
    fn default() -> Self {
        Self {
            num_poses: 1,
            min_pose_detection_confidence: 0.3,
            min_pose_presence_confidence: 0.5,
            output_segmentation_mask: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bbox_to_pixels_clamps_to_image() {
        let bbox = NormalizedBBox {
            x: -0.1,
            y: 0.2,
            width: 1.2,
            height: 0.9,
        };
        let rect = bbox.to_pixels(100, 200);
        assert_eq!(
            rect,
            PixelRect {
                x: 0,
                y: 40,
                width: 100,
                // bottom = (0.2 + 0.9) * 200 = 220 → clamp 200，height = 200 - 40。
                height: 160
            }
        );
    }

    #[test]
    fn options_match_python_defaults() {
        let face = serde_json::to_value(FaceOptions::default()).unwrap();
        assert_eq!(face["num_faces"], 4);
        assert_eq!(face["output_blendshapes"], true);
        let pose = serde_json::to_value(PoseOptions::default()).unwrap();
        assert_eq!(pose["num_poses"], 1);
        assert_eq!(pose["output_segmentation_mask"], true);
    }

    #[test]
    fn status_parses_known_values() {
        assert_eq!(WorkerStatus::parse("ok"), WorkerStatus::Ok);
        assert_eq!(
            WorkerStatus::parse("no_detection"),
            WorkerStatus::NoDetection
        );
        assert_eq!(
            WorkerStatus::parse("unsupported"),
            WorkerStatus::Unsupported
        );
        assert_eq!(WorkerStatus::parse("error"), WorkerStatus::Error);
        assert_eq!(WorkerStatus::parse("garbage"), WorkerStatus::Error);
    }

    #[test]
    fn face_results_deserialise_worker_shape() {
        let raw = serde_json::json!({
            "faces": [{
                "face_id": "f0",
                "confidence": 0.88,
                "confidence_source": "derived_quality_v1",
                "bbox": {"x": 0.1, "y": 0.2, "width": 0.3, "height": 0.4},
                "landmarks": [{"x": 0.1, "y": 0.2, "z": -0.01}],
                "blendshapes": [{"name": "eyeBlinkLeft", "score": 0.5}],
                "transformation_matrix": [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1]
            }]
        });
        let results: FaceResults = serde_json::from_value(raw).unwrap();
        assert_eq!(results.faces.len(), 1);
        assert_eq!(results.faces[0].landmarks.len(), 1);
        assert_eq!(results.faces[0].transformation_matrix.len(), 16);
    }
}
